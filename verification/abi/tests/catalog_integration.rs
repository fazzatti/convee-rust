//! Compare catalog errors against the original TypeScript constructors and guards.
use convee::error::ErrorCatalog;

#[test]
fn catalog_guards_and_overrides_agree_for_all_identity_combinations() {
    let raw = include_str!("../../../examples/document/generated/catalog.json");
    type Row = (String, String, String, u8, String, bool, bool);
    let mut rows = serde_json::from_str::<Vec<Row>>(raw).unwrap().into_iter();
    for domain in ["step", "plugin", "pipe", "runtime", "core", ""] {
        for source in ["convee", "env/io", "λ", "e\u{301}", "é", ""] {
            for code in ["RUN_001", "run_001", "🛠", ""] {
                let kind = ErrorCatalog::new(domain, source).define(code, "failed");
                for mask in 0u8..8 {
                    let error = kind.create(mask);
                    let error = if mask & 1 == 0 {
                        error
                    } else {
                        error.with_message("custom")
                    };
                    let change = |text, bit: u8| if mask & bit == 0 { text } else { " " };
                    let other = ErrorCatalog::new(change(domain, 4), change(source, 2))
                        .define(change(code, 1), "different")
                        .create(mask);
                    let expected = rows.next().unwrap();
                    assert_eq!(expected.0, domain);
                    assert_eq!(expected.1, source);
                    assert_eq!(expected.2, code);
                    assert_eq!(expected.3, error.meta);
                    assert_eq!(expected.4, error.message());
                    assert_eq!(expected.5, kind.matches(&other));
                    assert_eq!(expected.6, kind.matches(&error));
                    assert_eq!(expected.5, mask == 0);
                    assert!(expected.6);
                }
            }
        }
    }
    assert!(rows.next().is_none());
}
