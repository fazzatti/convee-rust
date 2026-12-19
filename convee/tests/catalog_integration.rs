//! Typed error construction, routing and projection across SDK boundaries.
use convee::{
    error::{CatalogError, ErrorCatalog, ErrorKind, Guidance, UNEXPECTED},
    prelude::*,
};
use std::{error::Error, fmt, io, sync::Arc};

const RUNTIME: ErrorCatalog = ErrorCatalog::new("runtime", "convee/runtime");
const INVALID: ErrorKind<&str> = RUNTIME.define("RUN_001", "Runtime entered an invalid state");

fn clone_definition<T: Clone>(value: &T) -> T {
    value.clone()
}

#[test]
fn definitions_reuse_identity_without_sharing_message_overrides() {
    let creator = clone_definition(&INVALID);
    let standard = creator.create("stopped");
    assert_eq!(standard.kind().catalog, RUNTIME);
    assert_eq!(standard.kind().code, "RUN_001");
    assert_eq!(standard.message(), creator.message);
    assert_eq!(standard.meta, "stopped");
    assert_eq!(standard.details(), None);
    assert_eq!(standard.guidance(), None);
    assert_eq!(standard.cause::<String>(), None);
    assert_eq!(standard.cause::<u32>(), None);
    assert_eq!(standard.cause::<u8>(), None);
    assert!(standard.source().is_none());

    let paused = standard
        .clone()
        .with_message("paused")
        .with_details("during checkout")
        .with_guidance(Guidance {
            root_cause: "service stopped".into(),
            suggestion: "restart the service".into(),
            materials: vec!["manual".into()],
        })
        .with_value(42u32);
    assert!(creator.matches(&paused));
    assert_eq!(paused.to_string(), "RUN_001 paused");
    assert_eq!(paused.details(), Some("during checkout"));
    assert_eq!(paused.guidance().unwrap().materials, ["manual"]);
    assert_eq!(paused.cause::<u32>(), Some(&42));
    assert_eq!(paused.cause::<u8>(), None);
    assert_eq!(paused.cause::<String>(), None);
    assert_eq!(standard.message(), INVALID.message);
    assert_eq!(standard.details(), None);
    assert_eq!(paused.clone().with_message("").message(), "");
    assert_eq!(creator.create("next").message(), creator.message);
}

#[test]
fn catalog_identity_uses_exact_code_source_and_domain() {
    fn entry(
        code: &'static str,
        domain: &'static str,
        source: &'static str,
    ) -> ErrorKind<&'static str> {
        ErrorCatalog::new(domain, source).define(code, "another default")
    }

    for code in ["RUN_001", "run_001", "RUN_001 ", "RUN_002", ""] {
        for domain in ["runtime", "step", "plugin", "pipe", "Runtime", ""] {
            for source in ["convee/runtime", "convee", "", "é", "e\u{301}"] {
                let changed = entry(code, domain, source);
                let expected = (code, domain, source) == ("RUN_001", "runtime", "convee/runtime");
                assert_eq!(changed.matches(&INVALID.create("fault")), expected);
                assert_eq!(INVALID.matches(&changed.create("fault")), expected);
            }
        }
    }

    for domain in ["step", "plugin", "pipe"] {
        let family = ErrorCatalog::new(domain, "test");
        let known = family.define("KNOWN", "known");
        let other = family.define("NOT_IN_CATALOG", "known").create(());
        assert!(!known.matches(&other));
    }
}

#[test]
fn arbitrary_causes_and_native_sources_remain_downcastable_after_conversion() {
    let unknown = CatalogError::unexpected(42u8);
    assert!(UNEXPECTED.matches(&unknown));
    assert_eq!(unknown.message(), "Unexpected error");
    assert_eq!(unknown.kind().code, "UNEXPECTED");
    assert_eq!(unknown.kind().catalog.domain, "core");
    assert_eq!(unknown.kind().catalog.source, "convee");
    assert_eq!(unknown.cause::<u8>(), Some(&42));
    assert!(unknown.source().is_none());

    let native = CatalogError::from_error(io::Error::other("failed to read"));
    assert_eq!(native.message(), "failed to read");
    assert!(native.details().unwrap().contains("failed to read"));
    let empty = UNEXPECTED.create(());
    assert!(empty.cause::<io::Error>().is_none());
    assert!(empty.cause::<u8>().is_none());
    assert!(empty.cause::<&str>().is_none());
    let cause = native.cause::<io::Error>().unwrap();
    let retained = CatalogError::from_error(native.clone());
    let again = retained
        .source()
        .unwrap()
        .downcast_ref::<io::Error>()
        .unwrap();
    assert!(std::ptr::eq(cause, again));
    let replaced = retained.with_value("missing");
    assert!(replaced.source().is_none());
    assert!(replaced.cause::<io::Error>().is_none());
    assert_eq!(replaced.cause::<&str>(), Some(&"missing"));

    let exact = RUNTIME.define("RUN_000", "Runtime failure");
    let tagged = exact
        .create(())
        .with_message("at output")
        .with_cause(native);
    let same = CatalogError::from_error(tagged);
    assert!(exact.matches(&same));
    assert_eq!(same.message(), "at output");
    assert_eq!(
        same.source().unwrap().source().unwrap().to_string(),
        "failed to read"
    );
}

#[test]
fn catalog_causes_keep_noncloneable_metadata_through_steps_and_cleanup() {
    struct Data(u32);
    const REJECT: ErrorKind<Data> = RUNTIME.define("DENIED", "order denied");
    assert!(REJECT.create(Data(0)).cause::<Arc<String>>().is_none());
    let source = Arc::new(String::from("private source"));
    let shared = source.clone();
    let deny = try_step(move |qty: u32| {
        Err::<u32, _>(REJECT.create(Data(qty)).with_value(shared.clone()))
    })
    .named("deny");
    let place = pipe(deny.clone())
        .named("place")
        .with_plugin(plugin().try_finally(|_: Context| Err("release")));
    let error = place(7).unwrap_err();
    assert_eq!(error.code(), "RT_000");
    assert_eq!(error.trace[0].step.as_ref(), "deny");
    assert_eq!(error.trace[1].step.as_ref(), "place");
    let payload = error.domain().unwrap();
    assert!(REJECT.matches(payload));
    assert_eq!(payload.meta.0, 7);
    assert!(Arc::ptr_eq(
        payload.cause::<Arc<String>>().unwrap(),
        &source
    ));
    let log = error.report().primary.unwrap();
    assert!(log.contains("DENIED"));
    assert!(!log.contains("private source"));

    let recovered = deny.with_plugin(plugin().recover(|e: CatalogError<Data>| {
        assert!(REJECT.matches(&e));
        e.meta.0
    }));
    assert_eq!(recovered(9).unwrap(), 9);
}

#[test]
fn catalog_normalization_survives_hostile_formatters_without_losing_the_source() {
    #[derive(Debug)]
    struct Bad;
    impl fmt::Display for Bad {
        fn fmt(&self, _: &mut fmt::Formatter<'_>) -> fmt::Result {
            panic!("formatter panic")
        }
    }
    impl Error for Bad {}
    let failure = CatalogError::from_error(Bad);
    assert_eq!(failure.message(), "diagnostic unavailable");
    assert_eq!(failure.details(), Some("Bad"));
    assert!(failure.source().unwrap().is::<Bad>());
    let long = CatalogError::from_error(io::Error::other("é".repeat(3000)));
    assert_eq!(long.message().chars().count(), 1024);
    assert_eq!(long.details().unwrap().chars().count(), 1024);
}
