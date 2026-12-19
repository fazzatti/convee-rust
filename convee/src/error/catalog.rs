//! Optional, typed application errors with stable names across languages.
use super::{Domain, bounded};
use std::{any::Any, error::Error, fmt, marker::PhantomData, sync::Arc};

/// A namespace for application failures from one component.
///
/// Create a constant catalog, then call [`define`](Self::define) once per error.
/// Two catalogs with equal domain and source strings identify the same namespace.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ErrorCatalog {
    /// Logical domain shared by the entries.
    pub domain: &'static str,
    /// Component that owns the definitions.
    pub source: &'static str,
}

impl ErrorCatalog {
    /// Bind the logical domain and source of a family of errors.
    ///
    /// Both strings are matched exactly, including case. No global registry is created.
    pub const fn new(domain: &'static str, source: &'static str) -> Self {
        Self { domain, source }
    }

    /// Declare an error code with a default message and a metadata type.
    ///
    /// The returned value is a reusable factory. Use `()` for errors with no metadata.
    /// Creating an error leaves this definition unchanged.
    pub const fn define<M>(self, code: &'static str, message: &'static str) -> ErrorKind<M> {
        ErrorKind {
            catalog: self,
            code,
            message,
            marker: PhantomData,
        }
    }
}

/// A reusable error definition with a fixed metadata type.
///
/// Calling [`create`](Self::create) consumes only the supplied metadata. Definitions
/// are cheap to copy even when the metadata itself cannot be cloned.
#[derive(Debug)]
pub struct ErrorKind<M = ()> {
    /// Domain and source used for matching.
    pub catalog: ErrorCatalog,
    /// Stable code within the catalog.
    pub code: &'static str,
    /// Default message, independent of per-occurrence overrides.
    pub message: &'static str,
    marker: PhantomData<fn(M)>,
}

impl<M> Copy for ErrorKind<M> {}
impl<M> Clone for ErrorKind<M> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<M> ErrorKind<M> {
    /// Construct a domain error with this definition and the supplied metadata.
    ///
    /// The message starts at the catalog default. The error can be returned directly
    /// from a fallible step, gate or binding.
    pub fn create(self, meta: M) -> CatalogError<M> {
        CatalogError {
            kind: self,
            meta,
            data: Arc::new(Data {
                message: self.message.into(),
                details: None,
                guidance: None,
                value: None,
                source: None,
            }),
        }
    }

    /// Check code, domain and source for an error of the expected metadata type.
    ///
    /// A custom message, an attached cause or different metadata values do not change
    /// identity. This check does not authenticate external input.
    pub fn matches(self, error: &CatalogError<M>) -> bool {
        let actual = error.kind;
        crate::core::same_catalog(
            (actual.code, actual.catalog.domain, actual.catalog.source),
            (self.code, self.catalog.domain, self.catalog.source),
        )
    }
}

/// Guidance attached to one application error.
///
/// The fields are available to a handler. They are omitted from the default
/// display and debug output, along with raw metadata and underlying causes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Guidance {
    /// Application-supplied explanation of what went wrong.
    pub root_cause: String,
    /// A possible next step for the caller.
    pub suggestion: String,
    /// Optional reference links or identifiers.
    pub materials: Vec<String>,
}

#[derive(Clone)]
struct Data {
    message: Arc<str>,
    details: Option<Arc<str>>,
    guidance: Option<Guidance>,
    value: Option<Arc<dyn Any + Send + Sync>>,
    source: Option<Arc<dyn Error + Send + Sync>>,
}

/// A typed application failure created by an [`ErrorKind`].
///
/// Return this as the error of a step. Convee wraps it in [`super::ConveeError`],
/// which adds the actual execution trace and any cleanup failures. Use
/// [`super::ConveeError::domain`] to borrow the original value.
#[derive(Clone)]
pub struct CatalogError<M = ()> {
    /// Caller-defined metadata. No formatting or serialization is required for this field.
    pub meta: M,
    kind: ErrorKind<M>,
    data: Arc<Data>,
}

/// The fallback for failures without an application definition.
///
/// It uses domain `core`, source `convee` and code `UNEXPECTED`. The original
/// value remains accessible through [`CatalogError::cause`].
pub const UNEXPECTED: ErrorKind =
    ErrorCatalog::new("core", "convee").define("UNEXPECTED", "Unexpected error");

impl CatalogError {
    /// Wrap an arbitrary value with the standard fallback definition.
    ///
    /// Use [`from_error`](Self::from_error) for a native error whose message and
    /// source chain should be available. This method never formats its input.
    pub fn unexpected(value: impl Domain) -> Self {
        UNEXPECTED.create(()).with_value(value)
    }

    /// Normalize a native error and preserve its source chain.
    ///
    /// An existing unparameterized `CatalogError` keeps its catalog, context and
    /// shared payload. For other errors the display message and debug details are
    /// bounded. A failing formatter produces a safe placeholder.
    pub fn from_error<E: Error + Send + Sync + 'static>(error: E) -> Self {
        let shared = Arc::new(error);
        Self::normalize(shared.clone(), shared)
    }

    fn normalize(value: Arc<dyn Any + Send + Sync>, error: Arc<dyn Error + Send + Sync>) -> Self {
        if let Some(existing) = error.downcast_ref::<Self>() {
            return existing.clone();
        }
        let mut wrapped = UNEXPECTED
            .create(())
            .with_message(bounded(format_args!("{error}")))
            .with_details(bounded(format_args!("{error:?}")));
        let data = Arc::make_mut(&mut wrapped.data);
        data.source = Some(error);
        data.value = Some(value);
        wrapped
    }
}

impl<M> CatalogError<M> {
    /// Return the definition, including the original default message.
    ///
    /// This copies the identity without cloning metadata or causes.
    pub fn kind(&self) -> ErrorKind<M> {
        self.kind
    }

    /// Borrow the message for this occurrence.
    ///
    /// An override takes precedence over the catalog default, even when empty.
    pub fn message(&self) -> &str {
        &self.data.message
    }

    /// Set a message for this occurrence and return the updated error.
    ///
    /// Other occurrences and previously cloned values retain their own messages.
    pub fn with_message(mut self, message: impl Into<Arc<str>>) -> Self {
        Arc::make_mut(&mut self.data).message = message.into();
        self
    }

    /// Attach explanatory text and return the updated error.
    ///
    /// The additional detail is available separately from the display message.
    pub fn with_details(mut self, details: impl Into<Arc<str>>) -> Self {
        Arc::make_mut(&mut self.data).details = Some(details.into());
        self
    }

    /// Borrow the additional detail when present.
    ///
    /// Returns `None` for a freshly created error.
    pub fn details(&self) -> Option<&str> {
        self.data.details.as_deref()
    }

    /// Attach a diagnosis and possible remediation to this occurrence.
    ///
    /// The returned error keeps the same definition, metadata and cause.
    pub fn with_guidance(mut self, guidance: Guidance) -> Self {
        Arc::make_mut(&mut self.data).guidance = Some(guidance);
        self
    }

    /// Borrow optional guidance, including any references.
    ///
    /// Returns `None` until guidance has been supplied.
    pub fn guidance(&self) -> Option<&Guidance> {
        self.data.guidance.as_ref()
    }

    /// Store a typed cause with no native error requirement.
    ///
    /// This replaces an earlier cause and clears its native source chain.
    pub fn with_value(mut self, value: impl Domain) -> Self {
        let data = Arc::make_mut(&mut self.data);
        data.value = Some(Arc::new(value));
        data.source = None;
        self
    }

    /// Attach a native cause, exposing the same allocation through `Error::source`.
    ///
    /// A previous cause is replaced. This method keeps the current message.
    pub fn with_cause<E: Error + Send + Sync + 'static>(mut self, error: E) -> Self {
        let shared = Arc::new(error);
        let data = Arc::make_mut(&mut self.data);
        data.source = Some(shared.clone());
        data.value = Some(shared);
        self
    }

    /// Borrow the stored value by its concrete type.
    ///
    /// Returns `None` for a missing cause or a type mismatch. No conversion is attempted.
    pub fn cause<T: Domain>(&self) -> Option<&T> {
        self.data.value.as_deref()?.downcast_ref()
    }
}

impl<M> fmt::Display for CatalogError<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {}", self.kind.code, self.message())
    }
}

impl<M> fmt::Debug for CatalogError<M> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CatalogError")
            .field("catalog", &self.kind.catalog)
            .field("code", &self.kind.code)
            .field("message", &self.message())
            .finish_non_exhaustive()
    }
}

impl<M> Error for CatalogError<M> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.data.source.as_deref().map(|error| error as _)
    }
}
