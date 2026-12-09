use super::{
    is_unsafe_client_charset, routine_definition_missing_note, routine_not_found_note,
    show_index_statement,
};

#[test]
fn show_index_statement_doubles_backticks_in_database_and_table() {
    assert_eq!(
        show_index_statement("db`x", "t`y"),
        "SHOW INDEX FROM `db``x`.`t``y`"
    );
    assert_eq!(
        show_index_statement("shop", "orders"),
        "SHOW INDEX FROM `shop`.`orders`"
    );
    // An empty name keeps the text it had before the builder existed, so the
    // server reports it instead of the quoting helper asserting.
    assert_eq!(show_index_statement("", ""), "SHOW INDEX FROM ``.``");
}

#[test]
fn only_the_five_multibyte_client_charsets_are_unsafe() {
    for charset in ["gbk", "gb18030", "big5", "sjis", "cp932"] {
        assert!(is_unsafe_client_charset(charset), "{charset}");
        assert!(
            is_unsafe_client_charset(&charset.to_ascii_uppercase()),
            "{charset}"
        );
    }

    for charset in ["utf8mb4", "utf8", "latin1", "binary", "ascii"] {
        assert!(!is_unsafe_client_charset(charset), "{charset}");
    }
}

#[test]
fn routine_notes_read_the_same_for_ordinary_names() {
    assert_eq!(
        routine_not_found_note("p1", "shop"),
        "-- Routine `p1` not found in schema `shop`.\n"
    );
    assert_eq!(
        routine_definition_missing_note("f1"),
        "-- Definition for `f1` could not be retrieved (insufficient privileges?).\n"
    );
}

#[test]
fn routine_notes_keep_a_name_with_a_line_break_on_one_comment_line() {
    let not_found = routine_not_found_note("a\nb", "db\rx");
    assert_eq!(not_found.lines().count(), 1, "{not_found:?}");
    assert_eq!(not_found, "-- Routine `a b` not found in schema `db x`.\n");

    let missing = routine_definition_missing_note("f\n1");
    assert_eq!(missing.lines().count(), 1, "{missing:?}");
    assert_eq!(
        missing,
        "-- Definition for `f 1` could not be retrieved (insufficient privileges?).\n"
    );

    // An empty name reached these notes before and must still not panic.
    assert_eq!(
        routine_not_found_note("", ""),
        "-- Routine `` not found in schema ``.\n"
    );
}

/// A format placeholder wrapped in backticks means a server-provided name is
/// pasted into SQL between quotes that the name can close. The quoting helper
/// is the one place allowed to write that shape.
#[test]
fn generated_sql_never_wraps_a_format_placeholder_in_backticks() {
    assert!(has_backtick_placeholder("format!(\"`{}`\", name)"));
    assert!(has_backtick_placeholder("format!(\"USE `{db}`\")"));
    assert!(!has_backtick_placeholder("format!(\"{}\", name)"));

    let driver = include_str!("../driver.rs");
    assert!(
        driver.contains("fn mysql_quote_ident("),
        "the scan exempts a function that no longer exists"
    );

    for (path, source) in [
        ("src/driver.rs", driver),
        (
            "src/instance_catalog.rs",
            include_str!("../instance_catalog.rs"),
        ),
    ] {
        let offenders = backtick_placeholders_outside_quote_ident(source);
        assert!(offenders.is_empty(), "{path}: {offenders:?}");
    }
}

fn backtick_placeholders_outside_quote_ident(source: &str) -> Vec<String> {
    let mut offenders = Vec::new();
    let mut in_quote_ident = false;

    for line in source.lines() {
        if line.starts_with("fn mysql_quote_ident(") {
            in_quote_ident = true;
            continue;
        }
        if in_quote_ident {
            if line == "}" {
                in_quote_ident = false;
            }
            continue;
        }
        if has_backtick_placeholder(line) {
            offenders.push(line.trim().to_string());
        }
    }

    offenders
}

fn has_backtick_placeholder(line: &str) -> bool {
    let characters: Vec<char> = line.chars().collect();

    for (start, character) in characters.iter().enumerate() {
        if *character != '`' || characters.get(start + 1) != Some(&'{') {
            continue;
        }

        let Some(close_brace) = characters[start + 2..].iter().position(|c| *c == '}') else {
            continue;
        };

        if characters.get(start + 2 + close_brace + 1) == Some(&'`') {
            return true;
        }
    }

    false
}
