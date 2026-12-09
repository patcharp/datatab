use super::{first_path_entry, may_open_block, prepend_schema, selected_schema};
use datatab_core::ExecutionContext;

#[test]
fn reads_the_first_path_entry_as_the_engine_does() {
    assert_eq!(
        first_path_entry("\"other\", public").as_deref(),
        Some("other")
    );
    assert_eq!(
        first_path_entry("\"odd\"\"name\", public").as_deref(),
        Some("odd\"name")
    );
    assert_eq!(
        first_path_entry("\"$user\", public").as_deref(),
        Some("$user")
    );
    // An unquoted identifier folds to lowercase in the engine.
    assert_eq!(first_path_entry("Other, public").as_deref(), Some("other"));
    assert_eq!(
        first_path_entry("\"Other\", public").as_deref(),
        Some("Other")
    );
    assert_eq!(
        first_path_entry("  my-schema  ").as_deref(),
        Some("my-schema")
    );
    assert_eq!(first_path_entry(""), None);
    assert_eq!(first_path_entry("   "), None);
    assert_eq!(first_path_entry("\"unterminated"), None);
}

#[test]
fn quotes_schema_and_keeps_the_base() {
    assert_eq!(
        prepend_schema("odd\"name", "\"$user\", public"),
        "\"odd\"\"name\", \"$user\", public"
    );
    assert_eq!(prepend_schema("other", ""), "\"other\"");
    assert_eq!(prepend_schema("other", "  \t  "), "\"other\"");
}

#[test]
fn flags_transaction_openers_even_within_other_text() {
    assert!(may_open_block("/* comment */ bEgIn"));
    assert!(may_open_block("SELECT 1; StArT TRANSACTION"));
    assert!(may_open_block("SELECT 'restart'"));
    assert!(!may_open_block("COMMIT AND CHAIN"));
}

#[test]
fn skips_missing_empty_and_public_schemas() {
    assert_eq!(selected_schema(None), None);
    for (schema, expected) in [
        (None, None),
        (Some(""), None),
        (Some("public"), None),
        (Some("Public"), Some("Public")),
        (Some("other"), Some("other")),
    ] {
        let context = ExecutionContext {
            schema: schema.map(str::to_owned),
            ..Default::default()
        };
        assert_eq!(selected_schema(Some(&context)), expected);
    }
}
