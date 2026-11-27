// The shared fixture exposes helpers this test does not call. Other test
// crates use them; they are not dead in the suite.
#[allow(dead_code)]
mod support;

use std::cmp::Ordering;
use std::path::Path;

use proptest::prelude::*;
use rusqlite::{Connection, OpenFlags};
use support::fixture::{Options, build};
use tempfile::TempDir;
use wa_mcp::source::mapping::{self, Column};
use wa_mcp::source::schema::{self, Error as SchemaError};

fn open_ro(path: &Path) -> Connection {
    Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY).expect("open read only")
}

fn qualified(column: &Column) -> String {
    format!("{}.{}", column.table, column.name)
}

/// Byte order on the table name, then on the column name.
fn by_table_then_name(left: &Column, right: &Column) -> Ordering {
    left.table
        .as_bytes()
        .cmp(right.table.as_bytes())
        .then(left.name.as_bytes().cmp(right.name.as_bytes()))
}

fn by_qualified(left: &str, right: &str) -> Ordering {
    let (left_table, left_name) = left.split_once('.').expect("TABLE.COLUMN");
    let (right_table, right_name) = right.split_once('.').expect("TABLE.COLUMN");
    left_table
        .as_bytes()
        .cmp(right_table.as_bytes())
        .then(left_name.as_bytes().cmp(right_name.as_bytes()))
}

fn assert_lists_required(err: &SchemaError, missing: &[String]) {
    let SchemaError::MissingRequired(listed) = err else {
        panic!("expected missing required columns, got {err}");
    };
    assert_eq!(listed, missing, "error list");
    let rendered = err.to_string();
    assert!(
        rendered.contains(&missing.join(", ")),
        "display should list the missing columns unquoted: {rendered}"
    );
    for item in missing {
        assert!(rendered.contains(item), "display omits {item}: {rendered}");
    }
}

fn assert_missing_optional(got: &[&Column], expected: &[&Column]) {
    assert_eq!(got, expected);
    for column in got {
        assert_eq!(
            schema::warning(column),
            format!("missing optional column {}.{}", column.table, column.name)
        );
    }
}

fn expected_optional(ids: &[&str]) -> Vec<&'static Column> {
    let mut columns: Vec<&Column> = mapping::OPTIONAL
        .iter()
        .filter(|column| ids.iter().any(|id| *id == qualified(column)))
        .collect();
    columns.sort_by(|left, right| by_table_then_name(left, right));
    columns
}

fn fixture(dir: &TempDir, drop_optional: &[&str], drop_required: Option<&str>) -> Connection {
    let built = build(
        dir.path(),
        &Options {
            messages: 1,
            drop_optional: drop_optional
                .iter()
                .map(|name| (*name).to_string())
                .collect(),
            drop_required: drop_required.map(str::to_string),
        },
    )
    .expect("fixture");
    open_ro(&built.chat_storage)
}

fn quote_ident(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn source_columns() -> impl Iterator<Item = &'static Column> {
    mapping::REQUIRED.iter().chain(mapping::OPTIONAL.iter())
}

/// Create every mapped ChatStorage table. `table_name` and `column_name` choose
/// the declared identifier spellings.
fn create_layout(
    conn: &Connection,
    table_name: impl Fn(&str) -> String,
    column_name: impl Fn(&str, &str) -> String,
) {
    let mut tables: Vec<&str> = Vec::new();
    for column in source_columns() {
        if !tables.contains(&column.table) {
            tables.push(column.table);
        }
    }
    for table in tables {
        let mut defs = Vec::new();
        for column in source_columns() {
            if column.table == table {
                defs.push(format!(
                    "{} TEXT",
                    quote_ident(&column_name(column.table, column.name))
                ));
            }
        }
        let sql = format!(
            "CREATE TABLE {} ({})",
            quote_ident(&table_name(table)),
            defs.join(", ")
        );
        conn.execute(&sql, []).expect("create layout table");
    }
}

#[test]
fn complete_layout_has_no_warnings() {
    let dir = TempDir::new().expect("temp dir");
    let conn = fixture(&dir, &[], None);
    let missing = schema::check(&conn).expect("complete ChatStorage layout");
    assert!(missing.is_empty(), "{missing:?}");
}

#[test]
fn each_missing_required_column_is_an_error_listing_only_that_column() {
    for column in mapping::REQUIRED {
        let id = qualified(column);
        let dir = TempDir::new().expect("temp dir");
        let conn = fixture(&dir, &[], Some(&id));
        let err = schema::check(&conn).expect_err(&id);
        assert_lists_required(&err, &[id]);
    }
}

#[test]
fn missing_required_columns_are_listed_in_table_then_name_byte_order() {
    let dir = TempDir::new().expect("temp dir");
    let built = build(
        dir.path(),
        &Options {
            messages: 1,
            drop_optional: Vec::new(),
            drop_required: None,
        },
    )
    .expect("fixture");
    let writer = Connection::open(&built.chat_storage).expect("open writer");
    writer
        .execute_batch(
            "ALTER TABLE \"ZWACHATSESSION\" DROP COLUMN \"ZPARTNERNAME\";
             ALTER TABLE \"ZWAMESSAGE\" DROP COLUMN \"ZTEXT\";
             ALTER TABLE \"ZWAMESSAGE\" DROP COLUMN \"ZISFROMME\";",
        )
        .expect("drop required columns");
    drop(writer);

    let conn = open_ro(&built.chat_storage);
    let err = schema::check(&conn).expect_err("three required columns");
    let mut expected = vec![
        "ZWACHATSESSION.ZPARTNERNAME".to_string(),
        "ZWAMESSAGE.ZISFROMME".to_string(),
        "ZWAMESSAGE.ZTEXT".to_string(),
    ];
    expected.sort_by(|left, right| by_qualified(left, right));
    assert!(by_qualified("ZWACHATSESSION.ZPARTNERNAME", "ZWAMESSAGE.ZISFROMME") == Ordering::Less);
    assert!(by_qualified("ZWAMESSAGE.ZISFROMME", "ZWAMESSAGE.ZTEXT") == Ordering::Less);
    let reversed: Vec<String> = expected.iter().rev().cloned().collect();
    assert_ne!(expected, reversed);
    assert_lists_required(&err, &expected);
}

#[test]
fn empty_database_lists_every_required_column_and_no_optional_column() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("empty.sqlite");
    Connection::open(&path).expect("create empty database");
    let conn = open_ro(&path);
    let err = schema::check(&conn).expect_err("no source tables");
    let mut expected: Vec<String> = mapping::REQUIRED.iter().map(qualified).collect();
    expected.sort_by(|left, right| by_qualified(left, right));
    assert_lists_required(&err, &expected);
    let SchemaError::MissingRequired(missing) = &err else {
        unreachable!("assert_lists_required matched MissingRequired");
    };
    for column in mapping::OPTIONAL {
        let id = qualified(column);
        assert!(
            !missing.iter().any(|item| item == &id),
            "{id} is optional and must not be in the required error: {missing:?}"
        );
    }
}

#[test]
fn missing_optional_columns_warn_and_do_not_fail() {
    let dropped = [
        "ZWAMESSAGE.ZMESSAGETYPE",
        "ZWACHATSESSION.ZARCHIVED",
        "ZWAMEDIAITEM.ZMEDIALOCALPATH",
        "ZWAGROUPMEMBER.Z_PK",
        "ZWAGROUPMEMBER.ZMEMBERJID",
        "ZWAGROUPMEMBER.ZCONTACTNAME",
    ];
    let dir = TempDir::new().expect("temp dir");
    let conn = fixture(&dir, &dropped, None);
    let missing = schema::check(&conn).expect("optional columns only");
    assert_missing_optional(&missing, &expected_optional(&dropped));
    let text: String = conn
        .query_row(
            "SELECT \"ZTEXT\" FROM \"ZWAMESSAGE\" WHERE \"ZTEXT\" IS NOT NULL LIMIT 1",
            [],
            |row| row.get(0),
        )
        .expect("fixture message text");
    assert!(!text.is_empty());
    for column in &missing {
        let warning = schema::warning(column);
        assert!(
            !warning.contains(&text),
            "schema warning contains message text {text:?}: {warning}"
        );
    }
}

#[test]
fn missing_required_column_does_not_report_optional_warnings() {
    let dir = TempDir::new().expect("temp dir");
    let conn = fixture(&dir, &["ZWAMESSAGE.ZMESSAGETYPE"], Some("ZWAMESSAGE.ZTEXT"));
    let err = schema::check(&conn).expect_err("required column");
    assert_lists_required(&err, &["ZWAMESSAGE.ZTEXT".to_string()]);
    let rendered = err.to_string();
    assert!(
        !rendered.contains("ZMESSAGETYPE"),
        "required failure must not list the optional column: {rendered}"
    );
}

#[test]
fn unknown_extra_column_is_not_a_warning() {
    let dir = TempDir::new().expect("temp dir");
    let built = build(
        dir.path(),
        &Options {
            messages: 1,
            drop_optional: Vec::new(),
            drop_required: None,
        },
    )
    .expect("fixture");
    let writer = Connection::open(&built.chat_storage).expect("open writer");
    writer
        .execute(
            "ALTER TABLE \"ZWAMESSAGE\" ADD COLUMN \"ZNOTINMAPPING\" INTEGER",
            [],
        )
        .expect("add unknown column");
    drop(writer);
    let conn = open_ro(&built.chat_storage);
    let missing = schema::check(&conn).expect("extra column is ignored");
    assert!(missing.is_empty(), "{missing:?}");
}

#[test]
fn lowercase_tables_and_columns_match() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("lower.sqlite");
    let writer = Connection::open(&path).expect("create lowercase layout");
    create_layout(
        &writer,
        |table| table.to_ascii_lowercase(),
        |_table, column| column.to_ascii_lowercase(),
    );
    let declared: String = writer
        .query_row(
            "SELECT name FROM pragma_table_info('zwamessage') WHERE cid = 0",
            [],
            |row| row.get(0),
        )
        .expect("lowercase column name");
    assert_eq!(declared, declared.to_ascii_lowercase());
    assert_ne!(declared, declared.to_ascii_uppercase());
    drop(writer);
    let conn = open_ro(&path);
    let missing = schema::check(&conn).expect("lowercase layout");
    assert!(missing.is_empty(), "{missing:?}");
}

#[test]
fn lowercase_column_in_uppercase_table_matches() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("mixed.sqlite");
    let writer = Connection::open(&path).expect("create mixed layout");
    create_layout(
        &writer,
        |table| table.to_string(),
        |table, column| {
            if table == mapping::message::TABLE && column == mapping::message::ZTEXT {
                "ztext".to_string()
            } else {
                column.to_string()
            }
        },
    );
    let declared: String = writer
        .query_row(
            "SELECT name FROM pragma_table_info('ZWAMESSAGE') WHERE lower(name) = 'ztext'",
            [],
            |row| row.get(0),
        )
        .expect("mixed-case column");
    assert_eq!(declared, "ztext");
    drop(writer);
    let conn = open_ro(&path);
    let missing = schema::check(&conn).expect("lowercase ZTEXT");
    assert!(missing.is_empty(), "{missing:?}");
}

#[test]
fn view_exposing_message_columns_passes() {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("view.sqlite");
    let writer = Connection::open(&path).expect("create view layout");
    create_layout(
        &writer,
        |table| table.to_string(),
        |_table, column| column.to_string(),
    );
    writer
        .execute_batch(
            "ALTER TABLE \"ZWAMESSAGE\" RENAME TO \"message_store\";
             CREATE VIEW \"ZWAMESSAGE\" AS SELECT * FROM \"message_store\";",
        )
        .expect("replace ZWAMESSAGE with a view");
    let kind: String = writer
        .query_row(
            "SELECT type FROM sqlite_master WHERE name = 'ZWAMESSAGE'",
            [],
            |row| row.get(0),
        )
        .expect("ZWAMESSAGE object type");
    assert_eq!(kind, "view");
    let exposed: i64 = writer
        .query_row(
            "SELECT COUNT(*) FROM pragma_table_info('ZWAMESSAGE') WHERE name = 'ZTEXT'",
            [],
            |row| row.get(0),
        )
        .expect("view column count");
    assert_eq!(exposed, 1);
    drop(writer);
    let conn = open_ro(&path);
    let missing = schema::check(&conn).expect("view exposes ZWAMESSAGE columns");
    assert!(missing.is_empty(), "{missing:?}");
}

proptest! {
    #[test]
    fn any_subset_of_missing_optional_columns_warns_exactly_for_them(
        mask in 0u32..(1u32 << mapping::OPTIONAL.len())
    ) {
        let ids: Vec<String> = mapping::OPTIONAL.iter().map(qualified).collect();
        prop_assert!(ids.len() <= 31);
        let mut dropped = Vec::new();
        for (index, id) in ids.iter().enumerate() {
            if mask & (1u32 << index) != 0 {
                dropped.push(id.clone());
            }
        }
        let dir = TempDir::new().expect("temp dir");
        let built = build(
            dir.path(),
            &Options {
                messages: 0,
                drop_optional: dropped.clone(),
                drop_required: None,
            },
        )
        .expect("fixture");
        let conn = open_ro(&built.chat_storage);
        let missing = schema::check(&conn).expect("optional subset");
        let dropped_refs: Vec<&str> = dropped.iter().map(String::as_str).collect();
        let expected = expected_optional(&dropped_refs);
        prop_assert_eq!(&missing, &expected);
        for column in &missing {
            prop_assert_eq!(
                schema::warning(column),
                format!("missing optional column {}.{}", column.table, column.name)
            );
        }
    }
}
