//! Wasmtime component-model bindings for WIT exports, without implicit WASI.
//! The application chooses the source, host state and the imports it grants.

use super::{Bindings,Exports,Export,Fault,Session,WasmError};
use crate::{Data,Domain,State,Step};
use sha2::{Digest,Sha256};
use std::{convert::Infallible,path::PathBuf,sync::Arc};
pub use wasmtime;
use wasmtime::{Engine, Store,component::{Component as Prepared,ComponentNamedList,Instance,Lift,Linker,Lower}};

type Source=Arc<dyn Fn()->Result<Vec<u8>,Fault>+Send+Sync>;
type Imports<T>=Arc<dyn Fn(&mut Linker<T>)->Result<(),Fault>+Send+Sync>;
type Dispose<T>=Arc<dyn Fn(&mut T)->Result<(),Fault>+Send+Sync>;

/// A typed Wasmtime binding descriptor. Construct one module per collection
/// of exports and reuse it to avoid preparing the same code repeatedly.
pub struct Component<T:'static=()>{
    engine:Engine,
    source:Source,
    digest:Option<[u8;32]>,
    init:Arc<dyn Fn()->Result<T,Fault>+Send+Sync>,
    imports:Imports<T>,
    dispose:Dispose<T>,
}

impl Component{
    /// Keep the source in memory and defer compilation until preload or first use.
    pub fn bytes(bytes:impl Into<Arc<[u8]>>)->Self{
        let bytes=bytes.into();
        Self::loader(move||Ok(bytes.to_vec()))
    }

    /// Read a local component lazily. I/O failures carry WASM_LOAD.
    pub fn file(path:impl Into<PathBuf>)->Self{
        let path=path.into();
        Self::loader(move||std::fs::read(&path).map_err(|e|Fault::new("WASM_LOAD",e.to_string())))
    }

    /// Supply a fallible byte source. Failed preparations may call this again.
    pub fn loader(load:impl Fn()->Result<Vec<u8>,Fault>+State)->Self{
        Self{
            engine:Engine::default(),source:Arc::new(load),digest:None,
            init:Arc::new(||Ok(())),imports:Arc::new(|_|Ok(())),dispose:Arc::new(|_|Ok(())),
        }
    }

    /// Create fresh host state and register WIT imports for each instance.
    /// Initialization that fails before returning a value owns its own cleanup.
    pub fn host<T:Send+'static>(
        self,init:impl Fn()->Result<T,Fault>+State,
        imports:impl Fn(&mut Linker<T>)->Result<(),Fault>+State,
    )->Component<T>{
        Component{
            source:self.source,digest:self.digest,engine:self.engine,
            init:Arc::new(init),imports:Arc::new(imports),dispose:Arc::new(|_|Ok(())),
        }
    }
}

impl<T:'static> Component<T>{
    /// Reject an integrity mismatch before parsing any component code.
    pub fn sha256(mut self,digest:[u8;32])->Self{self.digest=Some(digest);self}

    /// Supply a configured, synchronous Wasmtime engine.
    pub fn engine(mut self,engine:Engine)->Self{self.engine=engine;self}

    /// Release host resources, including after a partially initialized session.
    pub fn on_dispose(mut self,dispose:impl Fn(&mut T)->Result<(),Fault>+State)->Self{
        self.dispose=Arc::new(dispose);self
    }
}

/// Exclusive component session. Wasmtime lifts returned values into owned Rust data.
pub struct Guest<T:'static>{
    store:Store<T>,
    instance:Instance,
    dispose:Dispose<T>,
}

impl<T:Send+'static> Session for Guest<T>{
    fn dispose(mut self)->Result<(),Fault>{(self.dispose)(self.store.data_mut())}
}

impl<T:Send+'static> Bindings for Component<T>{
    type Prepared=Prepared;
    type Guest=Guest<T>;

    fn prepare(&self)->Result<Prepared,Fault>{
        let bytes=(self.source)()?;
        if self.digest.is_some_and(|expected|<[u8;32]>::from(Sha256::digest(&bytes))!=expected){
            return Err(Fault::new("WASM_INTEGRITY","component SHA-256 mismatch"))
        }
        Prepared::new(&self.engine,bytes).map_err(|e|Fault::new("WASM_LOAD",e.to_string()))
    }
    fn instantiate(&self,prepared:&Prepared)->Result<Guest<T>,Fault>{
        let mut linker=Linker::new(&self.engine);
        (self.imports)(&mut linker)?;
        let mut store=Store::new(&self.engine,(self.init)()?);
        let instance=super::boundary(||linker.instantiate(&mut store,prepared)
            .map_err(|e|Fault::new("WASM_STARTUP",e.to_string())));
        match instance{
            Ok(instance)=>Ok(Guest{store,instance,dispose:self.dispose.clone()}),
            Err(fault)=>{
                (self.dispose)(store.data_mut())?;
                Err(fault)
            }
        }
    }
}

impl<T:Send+'static> Guest<T>{
    /// Invoke a top-level function by its WIT name. Wasmtime checks the exact
    /// tuple signature and performs canonical ABI post-return cleanup.
    pub fn call<I,O>(&mut self,name:&str,input:I)->Result<O,Fault>
    where I:ComponentNamedList+Lower,O:ComponentNamedList+Lift{
        let f=self.instance.get_typed_func::<I,O>(&mut self.store,name)
            .map_err(|e|Fault::new("WASM_BINDING",e.to_string()))?;
        f.call(&mut self.store,input).map_err(|e|Fault::new("WASM_TRAP",e.to_string()))
    }

    /// Access the Wasmtime handles to invoke generated component bindings.
    pub fn parts(&mut self)->(&mut Store<T>,Instance){(&mut self.store,self.instance)}
}

impl<T:Send+'static> Exports<Component<T>>{
    /// Bind an infallible WIT export with tuple parameters and tuple results.
    /// For one parameter and one result prefer unary, or use generated bindings.
    pub fn function<I,O>(&self,name:impl Into<Arc<str>>)->Step<Export<Component<T>,I,O,Infallible>>
    where I:Data+ComponentNamedList+Lower,O:Data+ComponentNamedList+Lift{
        let name=name.into();
        self.step(name.clone(),move|s,i|Ok(s.call(&name,i)?))
    }

    /// Bind a WIT function with one argument and one output as a plain step.
    pub fn unary<I,O>(&self,name:impl Into<Arc<str>>)->Step<Export<Component<T>,I,O,Infallible>>
    where I:Data+Lower,O:Data+Lift{
        let name=name.into();
        self.step(name.clone(),move|s,i|{
            let (value,)=s.call(&name,(i,))?;
            Ok(value)
        })
    }

    /// Unwrap a WIT result as a typed application error. Traps remain distinct.
    pub fn fallible<I,O,E>(&self,name:impl Into<Arc<str>>)->Step<Export<Component<T>,I,O,E>>
    where I:Data+ComponentNamedList+Lower,O:Data+Lift,E:Domain+Lift{
        let name=name.into();
        self.step(name.clone(),move|s,i|{
            let (value,):(Result<O,E>,)=s.call(&name,i)?;
            value.map_err(WasmError::Application)
        })
    }
}
