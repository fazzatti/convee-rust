//! Wasmtime component-model bindings for WIT exports, without implicit WASI.
//! The application chooses the source, host state and the imports it grants.

use super::{Bindings, Export, Exports, Fault, Session, WasmError};
use crate::{Data, Domain, State, Step};
use sha2::{Digest, Sha256};
use std::{borrow::Cow, convert::Infallible, io::Read, path::PathBuf, sync::Arc};
pub use wasmtime;
use wasmtime::{
    Engine, Store,
    component::{Component as Prepared, ComponentNamedList, Instance, Lift, Linker, Lower},
};

enum Source {
    Bytes(Arc<[u8]>),
    Load(Box<dyn Fn(usize) -> Result<Vec<u8>, Fault> + Send + Sync>),
}

impl Source {
    fn read(&self, limit: usize) -> Result<Cow<'_, [u8]>, Fault> {
        match self {
            Self::Bytes(bytes) => Ok(Cow::Borrowed(bytes)),
            Self::Load(load) => load(limit).map(Cow::Owned),
        }
    }
}

type Configure<T> = Arc<dyn Fn(&mut Store<T>) -> Result<(), Fault> + Send + Sync>;
type Imports<T> = Arc<dyn Fn(&mut Linker<T>) -> Result<(), Fault> + Send + Sync>;
type Dispose<T> = Arc<dyn Fn(&mut T) -> Result<(), Fault> + Send + Sync>;

/// A typed Wasmtime binding descriptor. Construct one module per collection
/// of exports and reuse it to avoid preparing the same code repeatedly.
///
/// `T` is the per-instance host state. By default it is `()` with no application imports.
/// Use `host` to configure explicit linkages and state.
pub struct Component<T: 'static = ()> {
    engine: Engine,
    source: Source,
    digest: Option<[u8; 32]>,
    max_bytes: usize,
    fuel: Option<u64>,
    configure: Configure<T>,
    init: Arc<dyn Fn() -> Result<T, Fault> + Send + Sync>,
    imports: Imports<T>,
    dispose: Dispose<T>,
}

impl Component {
    /// Keep the source in memory and defer compilation until preload or first use.
    ///
    /// Pass component bytes or component text accepted by Wasmtime. The descriptor holds a
    /// shared buffer. Invalid code is reported as `WASM_LOAD` during preparation.
    pub fn bytes(bytes: impl Into<Arc<[u8]>>) -> Self {
        Self::from_source(Source::Bytes(bytes.into()))
    }

    /// Read a local component lazily. I/O failures carry WASM_LOAD.
    ///
    /// The descriptor stores the path until preparation. Configure `max_source_bytes` to
    /// limit file reads before compilation. A successful preparation caches code even if
    /// the file later changes.
    pub fn file(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        Self::from_source(Source::Load(Box::new(move |limit| {
            let mut file = std::fs::File::open(&path).map_err(load_error)?;
            read_source(&mut file, limit)
        })))
    }

    /// Supply a fallible byte source. Failed preparations may call this again.
    ///
    /// The callback returns owned component bytes or a `Fault`. Its allocations occur
    /// before size validation. Use `file` for a bounded local file read.
    pub fn loader(load: impl Fn() -> Result<Vec<u8>, Fault> + State) -> Self {
        Self::from_source(Source::Load(Box::new(move |_| load())))
    }

    fn from_source(source: Source) -> Self {
        Self {
            engine: Engine::default(),
            source,
            digest: None,
            max_bytes: usize::MAX,
            fuel: None,
            configure: Arc::new(|_| Ok(())),
            init: Arc::new(|| Ok(())),
            imports: Arc::new(|_| Ok(())),
            dispose: Arc::new(|_| Ok(())),
        }
    }

    /// Create fresh host state and register WIT imports for each instance.
    /// Initialization that fails before returning a value owns its own cleanup.
    ///
    /// The returned descriptor uses the new state type. Imports are linked before `init`
    /// constructs state. Apply `configure_store` and `on_dispose` after this call, since
    /// they depend on that type. A callback error stops instantiation.
    pub fn host<T: Send + 'static>(
        self,
        init: impl Fn() -> Result<T, Fault> + State,
        imports: impl Fn(&mut Linker<T>) -> Result<(), Fault> + State,
    ) -> Component<T> {
        Component {
            source: self.source,
            digest: self.digest,
            engine: self.engine,
            max_bytes: self.max_bytes,
            fuel: self.fuel,
            configure: Arc::new(|_| Ok(())),
            init: Arc::new(init),
            imports: Arc::new(imports),
            dispose: Arc::new(|_| Ok(())),
        }
    }
}

fn load_error(e: std::io::Error) -> Fault {
    Fault::new("WASM_LOAD", e.to_string())
}

fn read_source(source: &mut dyn Read, limit: usize) -> Result<Vec<u8>, Fault> {
    let mut bytes = Vec::new();
    source
        .take((limit as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(load_error)?;
    Ok(bytes)
}

impl<T: 'static> Component<T> {
    /// Bound the file read and reject oversized assets before parsing.
    /// In-memory and custom loaders own any allocations before this check.
    ///
    /// Supply the inclusive byte limit for a single component. A source exceeding it fails
    /// preparation with `WASM_LOAD` before hash verification or compilation.
    pub fn max_source_bytes(mut self, limit: usize) -> Self {
        self.max_bytes = limit;
        self
    }

    /// Give initialization and each export step their own fuel budget.
    /// Use an engine configured with Config::consume_fuel(true).
    /// Exhaustion traps and retires the guest. Rust imports run outside this budget.
    pub fn fuel_per_call(mut self, fuel: u64) -> Self {
        self.fuel = Some(fuel);
        self
    }

    /// Configure each new store before guest initialization. Use after host()
    /// to install store limits or other application-specific resource policies.
    /// A failure goes through the same disposal path as failed instantiation.
    pub fn configure_store(
        mut self,
        setup: impl Fn(&mut Store<T>) -> Result<(), Fault> + State,
    ) -> Self {
        self.configure = Arc::new(setup);
        self
    }

    /// Reject an integrity mismatch before parsing any component code.
    ///
    /// Supply the exact 32-byte digest of the source as read. A mismatch returns
    /// `WASM_INTEGRITY` during preparation. The caller is responsible for obtaining the
    /// expected digest.
    pub fn sha256(mut self, digest: [u8; 32]) -> Self {
        self.digest = Some(digest);
        self
    }

    /// Read an expected SHA-256 digest in the lowercase format used by Convee for TypeScript.
    ///
    /// This parses the expected digest without loading the source. It covers the entire
    /// component supplied to this host. A Jco core asset has its own, different bytes.
    /// The most recent call to this method or [`Self::sha256`] sets the expected digest.
    ///
    /// # Errors
    ///
    /// Returns `WASM_CONFIG` unless the text contains exactly 64 lowercase hexadecimal
    /// digits. Preparation returns `WASM_INTEGRITY` if the actual bytes do not match.
    pub fn sha256_hex(self, text: &str) -> Result<Self, Fault> {
        let invalid = || Fault::new("WASM_CONFIG", "expected 64 lowercase hexadecimal digits");
        let bytes: &[u8; 64] = text.as_bytes().try_into().map_err(|_| invalid())?;
        let mut digest = [0; 32];
        for (pair, slot) in bytes.as_chunks::<2>().0.iter().zip(&mut digest) {
            *slot = crate::core::hex_pair(pair[0], pair[1]).ok_or_else(invalid)?;
        }
        Ok(self.sha256(digest))
    }

    /// Supply a configured, synchronous Wasmtime engine.
    ///
    /// The returned descriptor uses the given engine for compilation and all its stores.
    /// Enable fuel metering on this engine before setting a per-call fuel budget.
    pub fn engine(mut self, engine: Engine) -> Self {
        self.engine = engine;
        self
    }

    /// Release host resources, including after a partially initialized session.
    ///
    /// Set this after selecting the host state type. The callback borrows that state
    /// mutably during retirement. Return a fault if releasing a handle fails. Failed
    /// cleanup prevents reopening.
    pub fn on_dispose(mut self, dispose: impl Fn(&mut T) -> Result<(), Fault> + State) -> Self {
        self.dispose = Arc::new(dispose);
        self
    }
}

/// Exclusive component session. Wasmtime lifts returned values into owned Rust data.
///
/// Obtain this value by borrowing it in a custom export binding. A persistent resource
/// holds one guest until a fault or explicit retirement.
pub struct Guest<T: 'static> {
    store: Store<T>,
    instance: Instance,
    fuel: Option<u64>,
    dispose: Dispose<T>,
}

impl<T: Send + 'static> Session for Guest<T> {
    fn begin_call(&mut self) -> Result<(), Fault> {
        set_budget(&mut self.store, self.fuel)
    }
    fn dispose(mut self) -> Result<(), Fault> {
        (self.dispose)(self.store.data_mut())
    }
}

fn set_budget<T: 'static>(store: &mut Store<T>, budget: Option<u64>) -> Result<(), Fault> {
    if let Some(fuel) = budget {
        store
            .set_fuel(fuel)
            .map_err(|e| Fault::new("WASM_CONFIG", e.to_string()))?;
    }
    Ok(())
}

impl<T: Send + 'static> Bindings for Component<T> {
    type Prepared = Prepared;
    type Guest = Guest<T>;

    fn prepare(&self) -> Result<Prepared, Fault> {
        use crate::core::{SourceRejection, validate_source};

        let bytes = self.source.read(self.max_bytes)?;
        validate_source(bytes.len(), self.max_bytes, self.digest, || {
            Sha256::digest(&bytes).into()
        })
        .map_err(|error| match error {
            SourceRejection::TooLarge => {
                Fault::new("WASM_LOAD", "component exceeds maximum source size")
            }
            SourceRejection::Integrity => {
                Fault::new("WASM_INTEGRITY", "component SHA-256 mismatch")
            }
        })?;
        Prepared::new(&self.engine, bytes).map_err(|e| Fault::new("WASM_LOAD", e.to_string()))
    }
    fn instantiate(&self, prepared: &Prepared) -> Result<Guest<T>, Fault> {
        let mut linker = Linker::new(&self.engine);
        (self.imports)(&mut linker)?;
        let mut store = Store::new(&self.engine, (self.init)()?);
        let instance = super::boundary(|| {
            (self.configure)(&mut store)?;
            set_budget(&mut store, self.fuel)?;
            linker
                .instantiate(&mut store, prepared)
                .map_err(|e| Fault::new("WASM_STARTUP", e.to_string()))
        });
        match instance {
            Ok(instance) => Ok(Guest {
                store,
                instance,
                fuel: self.fuel,
                dispose: self.dispose.clone(),
            }),
            Err(fault) => match super::boundary(|| (self.dispose)(store.data_mut())) {
                Ok(()) => Err(fault),
                Err(release) => Err(Fault::cleanup(fault, release)),
            },
        }
    }
}

impl<T: Send + 'static> Guest<T> {
    /// Invoke a top-level function by its WIT name. Wasmtime checks the exact
    /// tuple signature and performs canonical ABI post-return cleanup.
    ///
    /// `I` and `O` are component parameter and result tuples. Use `()` for an empty list
    /// and `(T,)` for a single element. The returned values are owned.
    ///
    /// # Errors
    ///
    /// Missing names and mismatched types return `WASM_BINDING`. A failed call returns
    /// `WASM_TRAP`. Propagate either fault so the host retires the session.
    pub fn call<I, O>(&mut self, name: &str, input: I) -> Result<O, Fault>
    where
        I: ComponentNamedList + Lower,
        O: ComponentNamedList + Lift,
    {
        let f = self
            .instance
            .get_typed_func::<I, O>(&mut self.store, name)
            .map_err(|e| Fault::new("WASM_BINDING", e.to_string()))?;
        f.call(&mut self.store, input)
            .map_err(|e| Fault::new("WASM_TRAP", e.to_string()))
    }

    /// Access the Wasmtime handles to invoke generated component bindings.
    ///
    /// Use the mutable store and its matching instance during the current binding callback.
    /// Convert generated call failures to a `Fault` so the host can retire the affected
    /// guest.
    pub fn parts(&mut self) -> (&mut Store<T>, Instance) {
        (&mut self.store, self.instance)
    }
}

impl<T: Send + 'static> Exports<Component<T>> {
    /// Bind an infallible WIT export with tuple parameters and tuple results.
    /// For one parameter and one result prefer unary, or use generated bindings.
    ///
    /// The name is resolved on invocation. `I` and `O` are the complete tuple types.
    /// Binding failures and traps reach the resulting step as faults.
    pub fn function<I, O>(
        &self,
        name: impl Into<Arc<str>>,
    ) -> Step<Export<Component<T>, I, O, Infallible>>
    where
        I: Data + ComponentNamedList + Lower,
        O: Data + ComponentNamedList + Lift,
    {
        let name = name.into();
        self.step(name.clone(), move |s, i| Ok(s.call(&name, i)?))
    }

    /// Bind a WIT function with one argument and one output as a plain step.
    ///
    /// Specify the plain Rust input and output types. The adapter supplies and removes
    /// their tuple wrappers. Missing names, mismatched signatures and traps surface as
    /// `WasmError::Fault`.
    pub fn unary<I, O>(
        &self,
        name: impl Into<Arc<str>>,
    ) -> Step<Export<Component<T>, I, O, Infallible>>
    where
        I: Data + Lower,
        O: Data + Lift,
    {
        let name = name.into();
        self.step(name.clone(), move |s, i| {
            let (value,) = s.call(&name, (i,))?;
            Ok(value)
        })
    }

    /// Unwrap a WIT result as a typed application error. Traps remain distinct.
    ///
    /// Pass the export name and select its parameter tuple, success type and error type.
    /// The step returns `O` on success or `WasmError::Application(E)` for a declared error.
    /// A binding or engine failure retires the session.
    pub fn fallible<I, O, E>(
        &self,
        name: impl Into<Arc<str>>,
    ) -> Step<Export<Component<T>, I, O, E>>
    where
        I: Data + ComponentNamedList + Lower,
        O: Data + Lift,
        E: Domain + Lift,
    {
        let name = name.into();
        self.step(name.clone(), move |s, i| {
            let (value,): (Result<O, E>,) = s.call(&name, i)?;
            value.map_err(WasmError::Application)
        })
    }
}

#[cfg(test)]
mod unit_tests;
