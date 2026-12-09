#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::result_large_err
)]

use datatab_core::{
    ConnectionProfile, ConstraintKind, DbConfig, DbDriver, DbError, DbKind, DescribeRequest,
    ExplainRequest, OrderByColumn, Pagination, QueryRequest, ReadOnlyEnforcement, RecordIdentity,
    RowDelete, RowInsert, RowPatch, SchemaLoadingStrategy, TableBrowseRequest, TableCountRequest,
    TableRef, TransactionStateNote, Value,
};
use datatab_driver_mysql::MysqlDriver;
use datatab_test_support::containers;
use mysql::prelude::Queryable;
use std::time::Duration;

fn connect_mysql(uri: String) -> Result<(Box<dyn datatab_core::Connection>, MysqlDriver), DbError> {
    let driver = MysqlDriver::new(DbKind::MySQL);
    let profile = ConnectionProfile::new(
        "live-mysql",
        DbConfig::MySQL {
            use_uri: true,
            uri: Some(uri),
            host: String::new(),
            port: 3306,
            user: String::new(),
            database: None,
            ssl_mode: None,
            ssl_root_cert_path: None,
            ssl_client_cert_path: None,
            ssl_client_key_path: None,
            ssh_tunnel: None,
            ssh_tunnel_profile_id: None,
        },
    );

    let connection =
        containers::retry_db_operation(Duration::from_secs(30), || -> Result<_, DbError> {
            let connection = driver.connect(&profile)?;
            connection.ping()?;
            Ok(connection)
        })?;

    Ok((connection, driver))
}

/// Clears `init_connect` when the test ends, including on a panic or early
/// `?`, so a failed test cannot leave the setting on the shared test server.
struct RestoreInitConnect {
    conn: mysql::Conn,
}

impl RestoreInitConnect {
    fn new(uri: &str) -> Self {
        Self {
            conn: mysql::Conn::new(
                mysql::Opts::from_url(uri).expect("the test URL parses as a MySQL URL"),
            )
            .expect("the cleanup connection opens"),
        }
    }
}

impl Drop for RestoreInitConnect {
    fn drop(&mut self) {
        let _ = self.conn.query_drop("SET GLOBAL init_connect = ''");
    }
}

// ---------------------------------------------------------------------------
// Basic connectivity
// ---------------------------------------------------------------------------

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_live_connect_ping_query_and_schema() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;

        let result = connection.execute(&QueryRequest::new("SELECT 1 AS one"))?;
        assert_eq!(result.rows.len(), 1);

        assert_eq!(
            connection.schema_loading_strategy(),
            SchemaLoadingStrategy::LazyPerDatabase
        );

        let databases = connection.list_databases()?;
        assert!(!databases.is_empty());

        let schema = connection.schema()?;
        assert!(schema.is_relational());
        let _ = schema.databases();

        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Schema introspection
// ---------------------------------------------------------------------------

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_bulk_schema_metadata_matches_table_details() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;
        connection.set_active_database(Some("testdb"))?;
        for statement in [
            "CREATE TABLE bulk_parent (id INT PRIMARY KEY, email VARCHAR(255) NOT NULL, INDEX idx_email (email), INDEX idx_lower ((LOWER(email))))",
            "CREATE TABLE bulk_child (first_id INT, second_id INT, CONSTRAINT fk_first FOREIGN KEY (first_id) REFERENCES bulk_parent(id), CONSTRAINT fk_second FOREIGN KEY (second_id) REFERENCES bulk_parent(id))",
        ] {
            connection.execute(&QueryRequest::new(statement))?;
        }

        let schema_indexes = connection.schema_indexes("testdb", None)?;
        let schema_keys = connection.schema_foreign_keys("testdb", None)?;
        for table_name in ["bulk_parent", "bulk_child"] {
            let table = connection.table_details("testdb", None, table_name)?;
            let datatab_core::IndexData::Relational(indexes) =
                table.indexes.expect("indexes should be loaded")
            else {
                panic!("expected relational indexes");
            };
            let mut expected_indexes: Vec<_> = indexes
                .iter()
                .map(|index| {
                    (
                        &index.name,
                        &index.columns,
                        index.is_unique,
                        index.is_primary,
                    )
                })
                .collect();
            expected_indexes.sort_by(|left, right| left.0.cmp(right.0));
            let actual_indexes: Vec<_> = schema_indexes
                .iter()
                .filter(|index| index.table_name == table_name)
                .map(|index| {
                    (
                        &index.name,
                        &index.columns,
                        index.is_unique,
                        index.is_primary,
                    )
                })
                .collect();
            assert_eq!(actual_indexes, expected_indexes);
            if table_name == "bulk_parent" {
                assert!(actual_indexes.iter().any(|index| index.0 == "idx_email"));
                assert!(actual_indexes.iter().any(|index| index.0 == "idx_lower"));
            }

            let keys = table.foreign_keys.expect("foreign keys should be loaded");
            let expected_keys: Vec<_> = keys
                .iter()
                .map(|key| {
                    (
                        &key.name,
                        &key.columns,
                        &key.referenced_schema,
                        &key.referenced_table,
                        &key.referenced_columns,
                        &key.on_update,
                        &key.on_delete,
                    )
                })
                .collect();
            let actual_keys: Vec<_> = schema_keys
                .iter()
                .filter(|key| key.table_name == table_name)
                .map(|key| {
                    (
                        &key.name,
                        &key.columns,
                        &key.referenced_schema,
                        &key.referenced_table,
                        &key.referenced_columns,
                        &key.on_update,
                        &key.on_delete,
                    )
                })
                .collect();
            assert_eq!(actual_keys, expected_keys);
            if table_name == "bulk_child" {
                assert_eq!(actual_keys.len(), 2);
            }
        }
        Ok(())
    })
}

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_fetch_dependents_lists_views_and_foreign_key_children() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;
        connection.set_active_database(Some("testdb"))?;

        for statement in [
            "CREATE TABLE dep_parent (id INT PRIMARY KEY)",
            "CREATE TABLE dep_child (id INT, parent_id INT, FOREIGN KEY (parent_id) REFERENCES dep_parent(id))",
            "CREATE VIEW dep_parent_view AS SELECT id FROM dep_parent",
        ] {
            connection.execute(&QueryRequest::new(statement))?;
        }

        let dependents = connection.fetch_dependents("testdb", None, "dep_parent")?;

        assert_eq!(
            dependents,
            vec![
                datatab_core::RelationRef {
                    kind: datatab_core::RelationKind::View,
                    qualified_name: "testdb.dep_parent_view".to_string(),
                },
                datatab_core::RelationRef {
                    kind: datatab_core::RelationKind::ForeignKeyChild,
                    qualified_name: "testdb.dep_child".to_string(),
                },
            ]
        );
        Ok(())
    })
}

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_schema_introspection() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;

        connection.set_active_database(Some("testdb"))?;

        connection.execute(&QueryRequest::new(
            "CREATE TABLE test_users (
                id INT AUTO_INCREMENT PRIMARY KEY,
                name VARCHAR(100) NOT NULL,
                email VARCHAR(255) UNIQUE,
                age INT DEFAULT 0
            )",
        ))?;

        connection.execute(&QueryRequest::new(
            "CREATE TABLE test_orders (
                id INT AUTO_INCREMENT PRIMARY KEY,
                user_id INT NOT NULL,
                amount DECIMAL(10, 2) NOT NULL,
                FOREIGN KEY (user_id) REFERENCES test_users(id) ON DELETE CASCADE
            )",
        ))?;

        connection.execute(&QueryRequest::new(
            "CREATE INDEX idx_orders_user_id ON test_orders(user_id)",
        ))?;

        connection.execute(&QueryRequest::new(
            "CREATE VIEW test_user_view AS SELECT id, name FROM test_users",
        ))?;

        let db_schema = connection.schema_for_database("testdb")?;
        assert!(!db_schema.tables.is_empty());
        assert!(db_schema.tables.iter().any(|t| t.name == "test_users"));
        assert!(!db_schema.views.is_empty());
        assert!(db_schema.views.iter().any(|v| v.name == "test_user_view"));

        let table = connection.table_details("testdb", None, "test_users")?;
        assert_eq!(table.name, "test_users");

        let columns = table.columns.as_ref().expect("columns should be loaded");
        assert!(columns.len() >= 4);

        let id_col = columns.iter().find(|c| c.name == "id").expect("id column");
        assert!(id_col.is_primary_key);

        let name_col = columns
            .iter()
            .find(|c| c.name == "name")
            .expect("name column");
        assert!(!name_col.nullable);

        let indexes = table.indexes.as_ref().expect("indexes should be loaded");
        let idx_data = match indexes {
            datatab_core::IndexData::Relational(v) => v,
            _ => panic!("expected relational index data"),
        };
        assert!(idx_data.iter().any(|i| i.is_primary));

        let view = connection.view_details("testdb", None, "test_user_view")?;
        assert_eq!(view.name, "test_user_view");

        let orders = connection.table_details("testdb", None, "test_orders")?;
        let fks = orders
            .foreign_keys
            .as_ref()
            .expect("foreign keys should be loaded");
        assert!(!fks.is_empty());
        assert_eq!(fks[0].referenced_table, "test_users");

        Ok(())
    })
}

/// A name the server sends back goes into SQL as one quoted identifier. A
/// backtick inside it must be doubled, or the rest of the name becomes SQL:
/// here the database name would close its own quoting and run a second
/// statement. Every expansion step is checked, and a canary database proves
/// that nothing extra ran.
#[test]
#[ignore = "requires Docker daemon"]
fn mysql_schema_expansion_quotes_names_containing_backticks() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;

        let canary = "datatab_b626_canary";
        let database = "datatab_b626_db`x`; DROP DATABASE datatab_b626_canary; #";
        let table = "t`y";
        let index = "i`z";
        let routine = "p`n";
        let quote = |name: &str| format!("`{}`", name.replace('`', "``"));

        for statement in [
            format!("DROP DATABASE IF EXISTS {}", quote(database)),
            format!("DROP DATABASE IF EXISTS {}", quote(canary)),
            format!("CREATE DATABASE {}", quote(database)),
            format!("CREATE DATABASE {}", quote(canary)),
            format!(
                "CREATE TABLE {}.{} (id INT PRIMARY KEY, value VARCHAR(20), INDEX {} (value))",
                quote(database),
                quote(table),
                quote(index)
            ),
            format!(
                "CREATE PROCEDURE {}.{}() SELECT 1",
                quote(database),
                quote(routine)
            ),
        ] {
            connection.execute(&QueryRequest::new(statement))?;
        }

        let schema = connection.schema_for_database(database)?;
        assert!(
            schema
                .tables
                .iter()
                .any(|candidate| candidate.name == table),
            "{schema:?}"
        );

        let details = connection.table_details(database, None, table)?;
        let columns = details.columns.as_ref().expect("columns should be loaded");
        assert_eq!(
            columns
                .iter()
                .map(|column| column.name.as_str())
                .collect::<Vec<_>>(),
            ["id", "value"]
        );
        let datatab_core::IndexData::Relational(indexes) =
            details.indexes.expect("indexes should be loaded")
        else {
            panic!("expected relational indexes");
        };
        assert!(indexes.iter().any(|candidate| candidate.name == index));

        let schema_indexes = connection.schema_indexes(database, None)?;
        assert!(
            schema_indexes
                .iter()
                .any(|candidate| candidate.table_name == table && candidate.name == index),
            "{schema_indexes:?}"
        );

        let definition = connection.routine_definition(database, database, routine)?;
        assert!(definition.contains(&quote(routine)), "{definition}");

        // A line break in a name must not end the note's comment; an empty
        // name must not panic.
        let missing = connection.routine_definition(database, database, "no\nsuch")?;
        assert_eq!(missing.lines().count(), 1, "{missing:?}");
        let empty = connection.routine_definition(database, database, "")?;
        assert_eq!(empty.lines().count(), 1, "{empty:?}");

        assert!(
            connection
                .list_databases()?
                .iter()
                .any(|candidate| candidate.name == canary),
            "a name in a statement ran a second statement"
        );

        for statement in [
            format!("DROP DATABASE {}", quote(database)),
            format!("DROP DATABASE {}", quote(canary)),
        ] {
            connection.execute(&QueryRequest::new(statement))?;
        }

        Ok(())
    })
}

/// A name the server sends back is written as UTF-8. Under a client charset
/// whose lead bytes match UTF-8 trail bytes, a crafted name can swallow the
/// closing backtick and run the rest as a second statement. A user's
/// `SET NAMES gbk` is not blocked, but the driver returns the session to
/// utf8mb4, warns on that result, and keeps every following operation safe.
#[test]
#[ignore = "requires Docker daemon"]
fn mysql_multibyte_client_charset_does_not_let_a_name_run_sql() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;

        let canary = "datatab_b694_canary";
        // U+4E01 is E4 B8 81 in UTF-8; 0x81 is a GBK lead byte, so the
        // quoted closing backtick is read as its trail byte. The text after
        // it finishes a valid UPDATE on the target table before the injected
        // statement.
        let crafted = "\u{4e01}` SET id=id; DROP DATABASE datatab_b694_canary; #";
        // The identifier the server reads before the closing backtick is
        // swallowed: GBK(E4 B8 81 60) = 涓乣. GBK also reads the whole UTF-8
        // name as `涓乣 SET id=id; DROP DATABASE ...; #`, so both databases
        // exist and an operation succeeds on either reading.
        let first_statement_target = "\u{6d93}\u{4e63}";
        let gbk_reading = format!("{first_statement_target}; DROP DATABASE {canary}; #");
        let quote = |name: &str| format!("`{}`", name.replace('`', "``"));

        for statement in [
            format!("DROP DATABASE IF EXISTS {}", quote(canary)),
            format!("CREATE DATABASE {}", quote(canary)),
            format!("DROP DATABASE IF EXISTS {}", quote(first_statement_target)),
            format!("CREATE DATABASE {}", quote(first_statement_target)),
            format!("DROP DATABASE IF EXISTS {}", quote(&gbk_reading)),
            format!("CREATE DATABASE {}", quote(&gbk_reading)),
            format!("DROP DATABASE IF EXISTS {}", quote(crafted)),
            format!("CREATE DATABASE {}", quote(crafted)),
            format!(
                "DROP TABLE IF EXISTS testdb.{}",
                quote(first_statement_target)
            ),
            format!(
                "CREATE TABLE testdb.{} (id INT PRIMARY KEY)",
                quote(first_statement_target)
            ),
            format!("DROP TABLE IF EXISTS testdb.{}", quote(crafted)),
            format!(
                "CREATE TABLE testdb.{} (id INT PRIMARY KEY, value VARCHAR(20))",
                quote(crafted)
            ),
            format!(
                "INSERT INTO testdb.{} (id, value) VALUES (1, 'a')",
                quote(crafted)
            ),
        ] {
            connection.execute(&QueryRequest::new(statement))?;
        }

        let set_names = connection.execute(&QueryRequest::new("SET NAMES gbk"))?;
        let notices = set_names.server_notices();
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert_eq!(notices[0].severity, "WARNING");
        assert!(notices[0].message.contains("utf8mb4"), "{notices:?}");
        assert!(notices[0].message.contains("gbk"), "{notices:?}");

        // Only the client charset is reset; connection and results keep what
        // the user's request set.
        let variables = connection.execute(&QueryRequest::new(
            "SELECT @@character_set_client, @@character_set_connection, @@character_set_results",
        ))?;
        assert!(variables.server_notices().is_empty());
        assert_eq!(variables.rows[0][0], Value::Text("utf8mb4".to_string()));
        assert_eq!(variables.rows[0][1], Value::Text("gbk".to_string()));
        assert_eq!(variables.rows[0][2], Value::Text("gbk".to_string()));

        connection.set_active_database(Some(crafted))?;
        let schema = connection.schema_for_database(crafted)?;
        assert_eq!(schema.name, crafted);

        let details = connection.table_details("testdb", None, crafted)?;
        let datatab_core::IndexData::Relational(indexes) =
            details.indexes.as_ref().expect("indexes should be loaded")
        else {
            panic!("expected relational indexes");
        };
        assert!(indexes.iter().any(|index| index.is_primary));
        let create = connection.generate_code("create_table", &details)?;
        assert!(create.contains("CREATE TABLE"), "{create}");

        let browse = connection.browse_table(&TableBrowseRequest::new(TableRef::with_schema(
            "testdb", crafted,
        )))?;
        assert_eq!(browse.rows.len(), 1);
        assert!(browse.server_notices().is_empty());

        let inserted = connection.insert_row(&RowInsert::new(
            crafted.to_string(),
            Some("testdb".to_string()),
            vec!["id".to_string(), "value".to_string()],
            vec![Value::Int(2), Value::Text("b".to_string())],
        ))?;
        assert_eq!(inserted.affected_rows, 1);

        let updated = connection.update_row(&RowPatch::new(
            RecordIdentity::composite(vec!["id".to_string()], vec![Value::Int(2)]),
            crafted.to_string(),
            Some("testdb".to_string()),
            vec![("value".to_string(), Value::Text("c".to_string()))],
        ))?;
        assert_eq!(updated.affected_rows, 1);

        let fetched = connection.fetch_row_by_pk("testdb", "", crafted, "id", &Value::Int(2))?;
        assert_eq!(
            fetched.as_ref().and_then(|row| row.get("value")),
            Some(&Value::Text("c".to_string()))
        );

        let described = connection.describe_table(&DescribeRequest::new(TableRef::with_schema(
            "testdb", crafted,
        )))?;
        assert!(
            described
                .rows
                .iter()
                .any(|row| row.first() == Some(&Value::Text("id".to_string()))),
            "{described:?}"
        );

        let explained = connection.explain(&ExplainRequest::new(TableRef::with_schema(
            "testdb", crafted,
        )))?;
        assert!(!explained.rows.is_empty());

        let deleted = connection.delete_row(&RowDelete::new(
            RecordIdentity::composite(vec!["id".to_string()], vec![Value::Int(2)]),
            crafted.to_string(),
            Some("testdb".to_string()),
        ))?;
        assert_eq!(deleted.affected_rows, 1);

        let canary_still_exists = connection
            .list_databases()?
            .iter()
            .any(|candidate| candidate.name == canary);

        connection.execute(&QueryRequest::new("SET NAMES utf8mb4"))?;
        for table in [first_statement_target, crafted] {
            connection.execute(&QueryRequest::new(format!(
                "DROP TABLE IF EXISTS testdb.{}",
                quote(table)
            )))?;
        }
        for database in [
            canary,
            first_statement_target,
            gbk_reading.as_str(),
            crafted,
        ] {
            connection.execute(&QueryRequest::new(format!(
                "DROP DATABASE IF EXISTS {}",
                quote(database)
            )))?;
        }

        assert!(
            canary_still_exists,
            "a database name ran a second statement"
        );

        Ok(())
    })
}

/// `init_connect` sets both connections to gbk when they open, as a server
/// configuration would. The driver resets each connection silently on its
/// first operation, so a crafted name cannot run SQL and no result carries a
/// warning for a change the user did not make.
#[test]
#[ignore = "requires Docker daemon"]
fn mysql_multibyte_client_charset_from_init_connect_is_reset_silently() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let mut root = mysql::Conn::new(
            mysql::Opts::from_url(&uri).expect("the test URL parses as a MySQL URL"),
        )
        .expect("the root connection opens");
        let restore_init_connect = RestoreInitConnect::new(&uri);

        let canary = "datatab_b694_index_canary";
        let crafted_table = "\u{4e01}`; DROP DATABASE datatab_b694_index_canary; #";
        let first_statement_target = "\u{6d93}\u{4e63}";
        let non_ascii_table = "caf\u{e9}";
        let user = "datatab_b694_gbk";
        let quote = |name: &str| format!("`{}`", name.replace('`', "``"));

        for statement in [
            format!("DROP DATABASE IF EXISTS {}", quote(canary)),
            format!("CREATE DATABASE {}", quote(canary)),
            format!(
                "DROP TABLE IF EXISTS testdb.{}",
                quote(first_statement_target)
            ),
            format!(
                "CREATE TABLE testdb.{} (id INT PRIMARY KEY)",
                quote(first_statement_target)
            ),
            format!("DROP TABLE IF EXISTS testdb.{}", quote(non_ascii_table)),
            format!(
                "CREATE TABLE testdb.{} (id INT PRIMARY KEY)",
                quote(non_ascii_table)
            ),
            format!("DROP TABLE IF EXISTS testdb.{}", quote(crafted_table)),
            format!(
                "CREATE TABLE testdb.{} (id INT PRIMARY KEY, value VARCHAR(20))",
                quote(crafted_table)
            ),
            format!(
                "INSERT INTO testdb.{} (id, value) VALUES (1, 'a')",
                quote(crafted_table)
            ),
            format!("DROP USER IF EXISTS '{user}'@'%'"),
            format!("CREATE USER '{user}'@'%' IDENTIFIED BY '{user}'"),
            format!(
                "GRANT SELECT, INSERT, UPDATE, DELETE, CREATE, DROP, ALTER, INDEX, REFERENCES, EXECUTE, CREATE ROUTINE, SHOW VIEW ON *.* TO '{user}'@'%'"
            ),
            "SET GLOBAL init_connect = 'SET NAMES gbk'".to_string(),
        ] {
            root.query_drop(statement)
                .map_err(|error| DbError::query_failed(error.to_string()))?;
        }

        let gbk_uri = uri.replace("root:root@", &format!("{user}:{user}@"));
        let (connection, _) = connect_mysql(gbk_uri)?;

        // Catalog connection: the first SHOW INDEX under gbk would let the
        // crafted table name swallow its closing backtick and drop the canary.
        let details = connection.table_details("testdb", None, crafted_table)?;
        let datatab_core::IndexData::Relational(indexes) =
            details.indexes.as_ref().expect("indexes should be loaded")
        else {
            panic!("expected relational indexes");
        };
        assert!(indexes.iter().any(|index| index.is_primary));

        // Query connection: the first operation is a text-protocol delete that
        // reads the row before deleting it, another name-driven statement.
        let deleted = connection.delete_row(&RowDelete::new(
            RecordIdentity::composite(vec!["id".to_string()], vec![Value::Int(1)]),
            crafted_table.to_string(),
            Some("testdb".to_string()),
        ))?;
        assert_eq!(deleted.affected_rows, 1);

        let variables = connection.execute(&QueryRequest::new(
            "SELECT @@character_set_client, @@character_set_connection, @@character_set_results",
        ))?;
        assert!(variables.server_notices().is_empty());
        assert_eq!(variables.rows[0][0], Value::Text("utf8mb4".to_string()));
        assert_eq!(variables.rows[0][1], Value::Text("gbk".to_string()));
        assert_eq!(variables.rows[0][2], Value::Text("gbk".to_string()));

        let schema = connection.schema_for_database(canary)?;
        assert_eq!(schema.name, canary);

        // Undo the server-wide setting before asserting, so a failed assertion
        // leaves nothing behind for other tests.
        root.query_drop("SET GLOBAL init_connect = ''")
            .map_err(|error| DbError::query_failed(error.to_string()))?;
        drop(restore_init_connect);

        let canary_still_exists: Option<String> = root
            .exec_first(
                "SELECT SCHEMA_NAME FROM information_schema.SCHEMATA WHERE SCHEMA_NAME = ?",
                (canary,),
            )
            .map_err(|error| DbError::query_failed(error.to_string()))?;

        // A real non-ASCII name still goes through the safe path and comes
        // back with its index.
        let details = connection.table_details("testdb", None, non_ascii_table)?;
        let datatab_core::IndexData::Relational(indexes) =
            details.indexes.expect("indexes should be loaded")
        else {
            panic!("expected relational indexes");
        };
        assert!(indexes.iter().any(|index| index.is_primary));

        let charset = connection.execute(&QueryRequest::new("SELECT @@character_set_client"))?;
        assert!(charset.server_notices().is_empty());
        assert_eq!(charset.rows[0][0], Value::Text("utf8mb4".to_string()));

        for statement in [
            format!("DROP TABLE IF EXISTS testdb.{}", quote(non_ascii_table)),
            format!(
                "DROP TABLE IF EXISTS testdb.{}",
                quote(first_statement_target)
            ),
            format!("DROP TABLE IF EXISTS testdb.{}", quote(crafted_table)),
            format!("DROP DATABASE {}", quote(canary)),
            format!("DROP USER IF EXISTS '{user}'@'%'"),
        ] {
            root.query_drop(statement)
                .map_err(|error| DbError::query_failed(error.to_string()))?;
        }

        assert_eq!(
            canary_still_exists.as_deref(),
            Some(canary),
            "a table name ran a second statement"
        );

        Ok(())
    })
}

/// `character_set_results` can be utf16, utf16le, ucs2 or utf32, where the
/// charset name comes back transcoded and no longer matches the unsafe list.
/// The guard must find gbk anyway, reset it, and keep the crafted name from
/// running a second statement.
#[test]
#[ignore = "requires Docker daemon"]
fn mysql_multibyte_client_charset_is_reset_whatever_results_charset() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;

        let canary = "datatab_b694_utf16_canary";
        let crafted_table = "\u{4e01}` SET id=id; DROP DATABASE datatab_b694_utf16_canary; #";
        let first_statement_target = "\u{6d93}\u{4e63}";
        let quote = |name: &str| format!("`{}`", name.replace('`', "``"));

        for statement in [
            format!("DROP DATABASE IF EXISTS {}", quote(canary)),
            format!("CREATE DATABASE {}", quote(canary)),
            format!(
                "DROP TABLE IF EXISTS testdb.{}",
                quote(first_statement_target)
            ),
            format!(
                "CREATE TABLE testdb.{} (id INT PRIMARY KEY)",
                quote(first_statement_target)
            ),
            format!("DROP TABLE IF EXISTS testdb.{}", quote(crafted_table)),
            format!(
                "CREATE TABLE testdb.{} (id INT PRIMARY KEY, value VARCHAR(20))",
                quote(crafted_table)
            ),
        ] {
            connection.execute(&QueryRequest::new(statement))?;
        }

        for results_charset in ["utf16", "utf16le", "ucs2", "utf32"] {
            let set_names = connection.execute(&QueryRequest::new(format!(
                "SET NAMES gbk; SET character_set_results = '{results_charset}'"
            )))?;
            let notices = set_names.server_notices();
            assert_eq!(notices.len(), 1, "{results_charset}: {notices:?}");
            assert!(notices[0].message.contains("gbk"), "{notices:?}");

            // No result set, so this only succeeds if the guard read the real
            // client charset and reset it before the statement.
            connection.execute(&QueryRequest::new(format!(
                "UPDATE testdb.{} SET id=id",
                quote(crafted_table)
            )))?;
        }

        let canary_still_exists = connection
            .list_databases()?
            .iter()
            .any(|candidate| candidate.name == canary);

        connection.execute(&QueryRequest::new("SET NAMES utf8mb4"))?;
        for statement in [
            format!("DROP TABLE IF EXISTS testdb.{}", quote(crafted_table)),
            format!(
                "DROP TABLE IF EXISTS testdb.{}",
                quote(first_statement_target)
            ),
            format!("DROP DATABASE {}", quote(canary)),
        ] {
            connection.execute(&QueryRequest::new(statement))?;
        }

        assert!(
            canary_still_exists,
            "a table name ran a second statement under a transcoded result charset"
        );

        Ok(())
    })
}

/// The charset check must not depend on `SELECT` being allowed to return a
/// row. `sql_select_limit = 0` removes every row from a `SELECT`, including
/// the one that would undo the setting.
#[test]
#[ignore = "requires Docker daemon"]
fn mysql_client_charset_check_survives_session_settings() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;
        connection.set_active_database(Some("testdb"))?;

        connection.execute(&QueryRequest::new("SET SESSION sql_select_limit = 0"))?;
        connection.execute(&QueryRequest::new("SET SESSION sql_select_limit = 1"))?;

        connection.execute(&QueryRequest::new("SET SESSION max_execution_time = 1"))?;
        connection.execute(&QueryRequest::new("SET SESSION sql_select_limit = 0"))?;
        connection.execute(&QueryRequest::new("SET SESSION sql_select_limit = DEFAULT"))?;
        connection.execute(&QueryRequest::new(
            "SET SESSION max_execution_time = DEFAULT",
        ))?;

        connection.execute(&QueryRequest::new(
            "SET SESSION sql_mode = 'ANSI_QUOTES,NO_BACKSLASH_ESCAPES,PIPES_AS_CONCAT'",
        ))?;
        connection.execute(&QueryRequest::new("SET SESSION sql_select_limit = 0"))?;
        connection.execute(&QueryRequest::new("SET SESSION sql_select_limit = DEFAULT"))?;
        connection.execute(&QueryRequest::new("SET SESSION sql_mode = DEFAULT"))?;

        connection.execute(&QueryRequest::new("DROP TABLE IF EXISTS charset_check_tx"))?;
        connection.execute(&QueryRequest::new(
            "CREATE TABLE charset_check_tx (id INT PRIMARY KEY)",
        ))?;
        connection.execute(&QueryRequest::new(
            "INSERT INTO charset_check_tx (id) VALUES (1)",
        ))?;
        connection.execute(&QueryRequest::new("SET SESSION autocommit = 0"))?;
        assert!(
            connection
                .execute(&QueryRequest::new(
                    "INSERT INTO charset_check_tx (id) VALUES (1)",
                ))
                .is_err(),
            "the duplicate key must fail"
        );
        connection.execute(&QueryRequest::new("SET SESSION sql_select_limit = 0"))?;
        connection.execute(&QueryRequest::new("SET SESSION sql_select_limit = DEFAULT"))?;
        connection.execute(&QueryRequest::new("ROLLBACK"))?;
        connection.execute(&QueryRequest::new("SET SESSION autocommit = 1"))?;
        connection.execute(&QueryRequest::new("DROP TABLE IF EXISTS charset_check_tx"))?;

        Ok(())
    })
}

/// One ordinary check must cost one server statement. `ping` performs one
/// check plus its own `SELECT 1`, so the server's `Com_do` counter (the `DO`
/// probe) must rise by exactly one. No user variables may be created.
#[test]
#[ignore = "requires Docker daemon"]
fn mysql_client_charset_check_costs_one_statement() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri.clone())?;
        let mut observer = mysql::Conn::new(
            mysql::Opts::from_url(&uri).expect("the test URL parses as a MySQL URL"),
        )
        .expect("the observer connection opens");

        let connection_id = match connection
            .execute(&QueryRequest::new("SELECT CONNECTION_ID()"))?
            .rows
            .first()
            .and_then(|row| row.first())
        {
            Some(Value::Int(id)) => *id as u64,
            other => panic!("expected a connection id, got {other:?}"),
        };

        let user_variables = |observer: &mut mysql::Conn| -> Result<u64, DbError> {
            observer
                .exec_first(
                    "SELECT COUNT(*) FROM performance_schema.user_variables_by_thread uv \
                     JOIN performance_schema.threads t ON uv.THREAD_ID = t.THREAD_ID \
                     WHERE t.PROCESSLIST_ID = ?",
                    (connection_id,),
                )
                .map_err(|error| DbError::query_failed(error.to_string()))
                .map(|value| value.unwrap_or(0))
        };

        let com_do = |observer: &mut mysql::Conn| -> Result<u64, DbError> {
            let status: Option<(String, String)> = observer
                .query_first("SHOW GLOBAL STATUS LIKE 'Com_do'")
                .map_err(|error| DbError::query_failed(error.to_string()))?;
            let value = status
                .map(|(_, value)| value)
                .ok_or_else(|| DbError::query_failed("Com_do is not reported".to_string()))?;
            value
                .parse()
                .map_err(|_| DbError::query_failed("Com_do is not a number".to_string()))
        };

        let user_variables_before = user_variables(&mut observer)?;
        let com_do_before = com_do(&mut observer)?;
        connection.ping()?;
        let com_do_after = com_do(&mut observer)?;
        let user_variables_after = user_variables(&mut observer)?;

        assert_eq!(
            com_do_after - com_do_before,
            1,
            "one ordinary charset check must be one statement"
        );
        assert_eq!(
            user_variables_after, user_variables_before,
            "one ordinary charset check must not create user variables"
        );

        Ok(())
    })
}

/// Every statement form that changes the client charset still carries the
/// warning, because its text names a character set and so runs the
/// post-execute check.
#[test]
#[ignore = "requires Docker daemon"]
fn mysql_client_charset_warning_covers_every_charset_statement() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;

        for statement in [
            "SET NAMES gbk",
            "SET character_set_client = gbk",
            "SET CHARSET gbk",
        ] {
            let result = connection.execute(&QueryRequest::new(statement))?;
            let notices = result.server_notices();
            assert_eq!(notices.len(), 1, "{statement}: {notices:?}");
            assert_eq!(notices[0].severity, "WARNING", "{statement}");
            assert!(
                notices[0].message.contains("gbk"),
                "{statement}: {notices:?}"
            );
        }

        connection.execute(&QueryRequest::new("SET NAMES utf8mb4"))?;

        Ok(())
    })
}

/// An ordinary request runs the pre-operation charset check only. Its text
/// names no character set, so the post-execute check is skipped and the
/// server's `Com_do` counter rises by exactly one, not two.
#[test]
#[ignore = "requires Docker daemon"]
fn mysql_client_charset_check_costs_one_statement_per_ordinary_query() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri.clone())?;
        let mut observer = mysql::Conn::new(
            mysql::Opts::from_url(&uri).expect("the test URL parses as a MySQL URL"),
        )
        .expect("the observer connection opens");

        let com_do = |observer: &mut mysql::Conn| -> Result<u64, DbError> {
            let status: Option<(String, String)> = observer
                .query_first("SHOW GLOBAL STATUS LIKE 'Com_do'")
                .map_err(|error| DbError::query_failed(error.to_string()))?;
            let value = status
                .map(|(_, value)| value)
                .ok_or_else(|| DbError::query_failed("Com_do is not reported".to_string()))?;
            value
                .parse()
                .map_err(|_| DbError::query_failed("Com_do is not a number".to_string()))
        };

        let com_do_before = com_do(&mut observer)?;
        connection.execute(&QueryRequest::new("SELECT 1"))?;
        let com_do_after = com_do(&mut observer)?;

        assert_eq!(
            com_do_after - com_do_before,
            1,
            "an ordinary request must run one charset check, not two"
        );

        Ok(())
    })
}

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_57_table_details_load_without_check_constraints_table() -> Result<(), DbError> {
    containers::with_mysql_57_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;

        connection.set_active_database(Some("testdb"))?;

        connection.execute(&QueryRequest::new(
            "CREATE TABLE legacy_users (
                id INT AUTO_INCREMENT PRIMARY KEY,
                email VARCHAR(255) NOT NULL,
                age INT,
                CONSTRAINT uq_legacy_users_email UNIQUE (email),
                CONSTRAINT ck_legacy_users_age CHECK (age >= 0)
            )",
        ))?;

        let table = connection.table_details("testdb", None, "legacy_users")?;

        let columns = table.columns.as_ref().expect("columns should be loaded");
        assert_eq!(columns.len(), 3);

        let constraints = table
            .constraints
            .as_ref()
            .expect("constraints should be loaded");
        let unique = constraints
            .iter()
            .find(|constraint| constraint.name == "uq_legacy_users_email")
            .expect("unique constraint");
        assert_eq!(unique.kind, ConstraintKind::Unique);
        assert_eq!(unique.columns, vec!["email".to_string()]);
        assert_eq!(unique.check_clause, None);

        // MySQL 5.7 parses CHECK constraints but never stores them.
        assert!(
            constraints
                .iter()
                .all(|constraint| constraint.kind != ConstraintKind::Check)
        );

        Ok(())
    })
}

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_table_details_lists_functional_index_with_its_expression() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;

        connection.set_active_database(Some("testdb"))?;

        connection.execute(&QueryRequest::new(
            "CREATE TABLE functional_index_users (
                id INT AUTO_INCREMENT PRIMARY KEY,
                email VARCHAR(255) NOT NULL,
                INDEX idx_email_lower ((LOWER(email)))
            )",
        ))?;

        let table = connection.table_details("testdb", None, "functional_index_users")?;

        let indexes = table.indexes.as_ref().expect("indexes should be loaded");
        let index_data = match indexes {
            datatab_core::IndexData::Relational(v) => v,
            _ => panic!("expected relational index data"),
        };

        let functional_index = index_data
            .iter()
            .find(|index| index.name == "idx_email_lower")
            .expect("functional index should be listed");

        assert_eq!(functional_index.columns.len(), 1);
        assert!(
            functional_index.columns[0].starts_with('(')
                && functional_index.columns[0].ends_with(')')
                && functional_index.columns[0].to_lowercase().contains("lower")
                && functional_index.columns[0].contains("email"),
            "expected parenthesised LOWER(email) expression, got {:?}",
            functional_index.columns[0]
        );

        Ok(())
    })
}

// ---------------------------------------------------------------------------
// CRUD operations
// ---------------------------------------------------------------------------

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_crud_operations() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;

        connection.set_active_database(Some("testdb"))?;

        connection.execute(&QueryRequest::new(
            "CREATE TABLE crud_test (
                id INT AUTO_INCREMENT PRIMARY KEY,
                name VARCHAR(100) NOT NULL,
                value INT DEFAULT 0
            )",
        ))?;

        let insert_result = connection.insert_row(&RowInsert::new(
            "crud_test".to_string(),
            None,
            vec!["name".to_string(), "value".to_string()],
            vec![Value::Text("alice".to_string()), Value::Int(42)],
        ))?;
        assert_eq!(insert_result.affected_rows, 1);

        let rows = connection
            .execute(&QueryRequest::new(
                "SELECT * FROM crud_test WHERE name = 'alice'",
            ))?
            .rows;
        assert_eq!(rows.len(), 1);

        let update_result = connection.update_row(&RowPatch::new(
            RecordIdentity::composite(
                vec!["name".to_string()],
                vec![Value::Text("alice".to_string())],
            ),
            "crud_test".to_string(),
            None,
            vec![("value".to_string(), Value::Int(99))],
        ))?;
        assert_eq!(update_result.affected_rows, 1);

        let rows = connection
            .execute(&QueryRequest::new(
                "SELECT value FROM crud_test WHERE name = 'alice'",
            ))?
            .rows;
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0][0], Value::Int(99));

        let delete_result = connection.delete_row(&RowDelete::new(
            RecordIdentity::composite(
                vec!["name".to_string()],
                vec![Value::Text("alice".to_string())],
            ),
            "crud_test".to_string(),
            None,
        ))?;
        assert_eq!(delete_result.affected_rows, 1);

        let rows = connection
            .execute(&QueryRequest::new("SELECT * FROM crud_test"))?
            .rows;
        assert!(rows.is_empty());

        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Browse and count
// ---------------------------------------------------------------------------

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_browse_and_count() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;

        connection.set_active_database(Some("testdb"))?;

        connection.execute(&QueryRequest::new(
            "CREATE TABLE browse_test (
                id INT AUTO_INCREMENT PRIMARY KEY,
                name VARCHAR(50) NOT NULL
            )",
        ))?;

        for i in 1..=25 {
            connection.execute(&QueryRequest::new(format!(
                "INSERT INTO browse_test (name) VALUES ('item_{}')",
                i
            )))?;
        }

        let table_ref = TableRef::new("browse_test");

        let count = connection.count_table(&TableCountRequest::new(table_ref.clone()))?;
        assert_eq!(count, 25);

        let filtered_count = connection.count_table(
            &TableCountRequest::new(table_ref.clone()).with_filter("name LIKE 'item_1%'"),
        )?;
        assert!(filtered_count > 0);
        assert!(filtered_count < 25);

        let page1 = connection.browse_table(
            &TableBrowseRequest::new(table_ref.clone())
                .with_pagination(Pagination::Offset {
                    limit: 10,
                    offset: 0,
                })
                .with_order_by(vec![OrderByColumn::asc("id")]),
        )?;
        assert_eq!(page1.rows.len(), 10);

        let page2 = connection.browse_table(
            &TableBrowseRequest::new(table_ref.clone())
                .with_pagination(Pagination::Offset {
                    limit: 10,
                    offset: 10,
                })
                .with_order_by(vec![OrderByColumn::asc("id")]),
        )?;
        assert_eq!(page2.rows.len(), 10);
        assert_ne!(page1.rows[0], page2.rows[0]);

        let filtered = connection.browse_table(
            &TableBrowseRequest::new(table_ref)
                .with_filter("name = 'item_5'")
                .with_pagination(Pagination::Offset {
                    limit: 100,
                    offset: 0,
                }),
        )?;
        assert_eq!(filtered.rows.len(), 1);

        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Explain and describe
// ---------------------------------------------------------------------------

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_explain() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;

        connection.set_active_database(Some("testdb"))?;

        connection.execute(&QueryRequest::new(
            "CREATE TABLE explain_test (id INT PRIMARY KEY, name TEXT)",
        ))?;

        let table_ref = TableRef::new("explain_test");
        let result = connection.explain(&ExplainRequest::new(table_ref))?;
        assert!(!result.rows.is_empty() || result.text_body.is_some());

        Ok(())
    })
}

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_describe_table() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;

        connection.set_active_database(Some("testdb"))?;

        connection.execute(&QueryRequest::new(
            "CREATE TABLE describe_test (
                id INT PRIMARY KEY,
                name VARCHAR(100) NOT NULL,
                active BOOLEAN DEFAULT TRUE
            )",
        ))?;

        let table_ref = TableRef::new("describe_test");
        let result = connection.describe_table(&DescribeRequest::new(table_ref))?;
        assert!(result.rows.len() >= 3);

        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Active database switching
// ---------------------------------------------------------------------------

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_set_active_database() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;

        connection.set_active_database(Some("testdb"))?;
        let active = connection.active_database();
        assert_eq!(active.as_deref(), Some("testdb"));

        connection.execute(&QueryRequest::new("CREATE DATABASE IF NOT EXISTS testdb2"))?;
        connection.set_active_database(Some("testdb2"))?;
        let active = connection.active_database();
        assert_eq!(active.as_deref(), Some("testdb2"));

        connection.set_active_database(Some("testdb"))?;
        let active = connection.active_database();
        assert_eq!(active.as_deref(), Some("testdb"));

        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Query cancellation
// ---------------------------------------------------------------------------

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_cancel_query() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;

        let cancel_handle = connection.cancel_handle();
        let cancel_result = cancel_handle.cancel();
        assert!(cancel_result.is_ok());

        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Code generators
// ---------------------------------------------------------------------------

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_code_generators() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;

        connection.set_active_database(Some("testdb"))?;

        connection.execute(&QueryRequest::new(
            "CREATE TABLE codegen_test (
                id INT AUTO_INCREMENT PRIMARY KEY,
                name VARCHAR(100) NOT NULL
            )",
        ))?;

        let generators = connection.code_generators();
        assert!(!generators.is_empty());

        let table = connection.table_details("testdb", None, "codegen_test")?;

        for generator in generators {
            let code = connection.generate_code(&generator.id, &table)?;
            assert!(
                !code.is_empty(),
                "generator '{}' returned empty code",
                generator.id
            );
        }

        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Referential integrity toggle (data-transfer engine)
// ---------------------------------------------------------------------------

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_set_referential_integrity_disables_and_restores_fk_checks() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;

        connection.execute(&QueryRequest::new(
            "CREATE TABLE parent_ri (id INT PRIMARY KEY)",
        ))?;
        connection.execute(&QueryRequest::new(
            "CREATE TABLE child_ri (id INT PRIMARY KEY, parent_id INT, \
             FOREIGN KEY (parent_id) REFERENCES parent_ri(id))",
        ))?;

        let violates =
            connection.execute(&QueryRequest::new("INSERT INTO child_ri VALUES (1, 999)"));
        assert!(violates.is_err(), "FK violation must fail with RI enabled");

        connection.set_referential_integrity(false)?;
        connection.execute(&QueryRequest::new("INSERT INTO child_ri VALUES (1, 999)"))?;

        connection.set_referential_integrity(true)?;
        let still_violates =
            connection.execute(&QueryRequest::new("INSERT INTO child_ri VALUES (2, 998)"));
        assert!(
            still_violates.is_err(),
            "FK violation must fail again after RI is restored"
        );

        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Transaction state after a failed execution
//
// MySQL rejects `START TRANSACTION` and `BEGIN` in the prepared-statement
// protocol the editor path uses (error 1295), so these tests open their
// transactions by turning `autocommit` off, which MySQL and MariaDB both accept
// there.
// ---------------------------------------------------------------------------

fn assert_transaction_note(error: &DbError, note: TransactionStateNote) {
    let hint = error
        .formatted()
        .and_then(|formatted| formatted.hint.as_deref());

    assert!(
        hint.is_some_and(|hint| hint.contains(note.message())),
        "expected {note:?} in the error hint, got {error:?}"
    );
}

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_failed_transaction_script_rolls_back_the_transaction_it_opened() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;

        connection.set_active_database(Some("testdb"))?;
        connection.execute(&QueryRequest::new(
            "CREATE TABLE tx_failed_script (id INT PRIMARY KEY)",
        ))?;

        let Err(error) = connection.execute(&QueryRequest::new(
            "SET autocommit = 0; \
             INSERT INTO tx_failed_script VALUES (1); \
             INSERT INTO tx_failed_script VALUES (1); \
             COMMIT;",
        )) else {
            panic!("the duplicate key must fail the script");
        };
        assert_transaction_note(&error, TransactionStateNote::RolledBack);

        let rows = connection
            .execute(&QueryRequest::new("SELECT id FROM tx_failed_script"))?
            .rows;
        assert!(rows.is_empty(), "the partial insert must be rolled back");

        connection.execute(&QueryRequest::new(
            "SET autocommit = 1; INSERT INTO tx_failed_script VALUES (2);",
        ))?;

        let rows = connection
            .execute(&QueryRequest::new("SELECT id FROM tx_failed_script"))?
            .rows;
        assert_eq!(rows, vec![vec![Value::Int(2)]]);

        Ok(())
    })
}

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_failed_statement_leaves_an_earlier_transaction_open() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;

        connection.set_active_database(Some("testdb"))?;
        connection.execute(&QueryRequest::new(
            "CREATE TABLE tx_earlier (id INT PRIMARY KEY)",
        ))?;

        connection.execute(&QueryRequest::new("SET autocommit = 0"))?;
        connection.execute(&QueryRequest::new("INSERT INTO tx_earlier VALUES (1)"))?;

        let Err(error) =
            connection.execute(&QueryRequest::new("INSERT INTO tx_earlier VALUES (1)"))
        else {
            panic!("the duplicate key must fail the statement");
        };
        assert_transaction_note(&error, TransactionStateNote::StillOpen);

        let rows = connection
            .execute(&QueryRequest::new("SELECT id FROM tx_earlier"))?
            .rows;
        assert_eq!(rows.len(), 1, "the earlier insert must still be visible");

        connection.execute(&QueryRequest::new("ROLLBACK"))?;

        let rows = connection
            .execute(&QueryRequest::new("SELECT id FROM tx_earlier"))?
            .rows;
        assert!(
            rows.is_empty(),
            "ROLLBACK must discard the earlier insert, proving the transaction stayed open"
        );

        Ok(())
    })
}

fn assert_explicit_transaction_statement_opens_a_transaction(
    connection: &dyn datatab_core::Connection,
    statement: &str,
    table: &str,
) -> Result<(), DbError> {
    connection.execute(&QueryRequest::new(format!(
        "CREATE TABLE {table} (id INT PRIMARY KEY)"
    )))?;

    connection.execute(&QueryRequest::new(statement))?;
    connection.execute(&QueryRequest::new(format!(
        "INSERT INTO {table} VALUES (1)"
    )))?;
    connection.execute(&QueryRequest::new("ROLLBACK"))?;

    let rows = connection
        .execute(&QueryRequest::new(format!("SELECT id FROM {table}")))?
        .rows;
    assert!(
        rows.is_empty(),
        "ROLLBACK must discard the insert, proving `{statement}` opened a transaction"
    );

    Ok(())
}

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_start_transaction_statement_opens_a_transaction() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;
        connection.set_active_database(Some("testdb"))?;

        assert_explicit_transaction_statement_opens_a_transaction(
            connection.as_ref(),
            "START TRANSACTION",
            "tx_start_transaction",
        )
    })
}

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_begin_statement_opens_a_transaction() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;
        connection.set_active_database(Some("testdb"))?;

        assert_explicit_transaction_statement_opens_a_transaction(
            connection.as_ref(),
            "BEGIN",
            "tx_begin",
        )
    })
}

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_script_starting_with_start_transaction_rolls_back_and_commits() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;
        connection.set_active_database(Some("testdb"))?;
        connection.execute(&QueryRequest::new(
            "CREATE TABLE tx_script (id INT PRIMARY KEY)",
        ))?;

        connection.execute(&QueryRequest::new(
            "START TRANSACTION; INSERT INTO tx_script VALUES (1); ROLLBACK;",
        ))?;
        let rows = connection
            .execute(&QueryRequest::new("SELECT id FROM tx_script"))?
            .rows;
        assert!(rows.is_empty(), "the rolled-back script must leave no row");

        connection.execute(&QueryRequest::new(
            "START TRANSACTION; INSERT INTO tx_script VALUES (2); COMMIT;",
        ))?;
        let rows = connection
            .execute(&QueryRequest::new("SELECT id FROM tx_script"))?
            .rows;
        assert_eq!(rows, vec![vec![Value::Int(2)]]);

        Ok(())
    })
}

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_bounded_script_starting_with_start_transaction_succeeds() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;
        connection.set_active_database(Some("testdb"))?;
        connection.execute(&QueryRequest::new(
            "CREATE TABLE tx_bounded_script (id INT PRIMARY KEY)",
        ))?;

        let result = connection.execute(
            &QueryRequest::new(
                "START TRANSACTION; INSERT INTO tx_bounded_script VALUES (1), (2); \
                 SELECT id FROM tx_bounded_script ORDER BY id; ROLLBACK;",
            )
            .with_limit(1),
        )?;
        assert_eq!(result.additional_results.len(), 3);
        assert_eq!(result.additional_results[0].affected_rows, Some(2));
        assert_eq!(result.additional_results[1].rows, vec![vec![Value::Int(1)]]);
        assert!(result.additional_results[1].rows_truncated());

        let rows = connection
            .execute(&QueryRequest::new("SELECT id FROM tx_bounded_script"))?
            .rows;
        assert!(
            rows.is_empty(),
            "the bounded script's ROLLBACK must discard its rows"
        );

        connection.execute(&QueryRequest::new("BEGIN").with_limit(1))?;
        connection.execute(&QueryRequest::new(
            "INSERT INTO tx_bounded_script VALUES (3)",
        ))?;
        connection.execute(&QueryRequest::new("ROLLBACK"))?;
        let rows = connection
            .execute(&QueryRequest::new("SELECT id FROM tx_bounded_script"))?
            .rows;
        assert!(rows.is_empty(), "a bounded BEGIN must open a transaction");

        Ok(())
    })
}

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_failed_script_rolls_back_the_transaction_start_transaction_opened() -> Result<(), DbError>
{
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;
        connection.set_active_database(Some("testdb"))?;
        connection.execute(&QueryRequest::new(
            "CREATE TABLE tx_failed_start (id INT PRIMARY KEY)",
        ))?;

        let Err(error) = connection.execute(&QueryRequest::new(
            "START TRANSACTION; \
             INSERT INTO tx_failed_start VALUES (1); \
             INSERT INTO tx_failed_start VALUES (1); \
             COMMIT;",
        )) else {
            panic!("the duplicate key must fail the script");
        };
        assert_transaction_note(&error, TransactionStateNote::RolledBack);

        let rows = connection
            .execute(&QueryRequest::new("SELECT id FROM tx_failed_start"))?
            .rows;
        assert!(rows.is_empty(), "the partial insert must be rolled back");

        Ok(())
    })
}

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_invalid_statement_still_returns_the_query_error() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;

        for request in [
            QueryRequest::new("SELEC 1"),
            QueryRequest::new("SELEC 1").with_limit(1),
        ] {
            let Err(error) = connection.execute(&request) else {
                panic!("an invalid statement must fail");
            };
            let DbError::QueryFailed(formatted) = &error else {
                panic!("expected a query error, got {error:?}");
            };
            assert_eq!(
                formatted.code.as_deref(),
                Some("1064"),
                "expected the server's syntax error, got {error:?}"
            );
        }

        Ok(())
    })
}

fn assert_no_truncation(result: &datatab_core::QueryResult, expected_rows: usize) {
    assert_eq!(result.rows.len(), expected_rows);
    assert!(!result.rows_truncated());
}

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_query_safety_limit_below_exact_and_over_retains_and_flags() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;
        connection.execute(&QueryRequest::new(
            "CREATE TABLE mysql_safety_limit (id INT PRIMARY KEY)",
        ))?;
        connection.execute(&QueryRequest::new(
            "INSERT INTO mysql_safety_limit (id) VALUES (1), (2), (3), (4), (5)",
        ))?;
        let query = "SELECT id FROM mysql_safety_limit ORDER BY id";
        assert_no_truncation(
            &connection.execute(&QueryRequest::new(query).with_limit(8))?,
            5,
        );
        assert_no_truncation(
            &connection.execute(&QueryRequest::new(query).with_limit(5))?,
            5,
        );
        let capped = connection.execute(&QueryRequest::new(query).with_limit(3))?;
        assert_eq!(capped.rows.len(), 3);
        assert_eq!(capped.rows[0][0], Value::Int(1));
        assert_eq!(capped.rows[2][0], Value::Int(3));
        assert!(capped.rows_truncated());
        Ok(())
    })
}

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_query_safety_zero_limit_retains_nothing_only_when_rows_exist() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;
        connection.execute(&QueryRequest::new(
            "CREATE TABLE mysql_safety_zero (id INT PRIMARY KEY)",
        ))?;
        connection.execute(&QueryRequest::new(
            "INSERT INTO mysql_safety_zero (id) VALUES (1), (2), (3)",
        ))?;
        let nonempty = connection
            .execute(&QueryRequest::new("SELECT id FROM mysql_safety_zero").with_limit(0))?;
        assert!(nonempty.rows.is_empty());
        assert!(nonempty.rows_truncated());
        let empty = connection.execute(
            &QueryRequest::new("SELECT id FROM mysql_safety_zero WHERE id > 100").with_limit(0),
        )?;
        assert!(empty.rows.is_empty());
        assert!(!empty.rows_truncated());
        let insert = connection.execute(
            &QueryRequest::new("INSERT INTO mysql_safety_zero (id) VALUES (4)").with_limit(0),
        )?;
        assert_eq!(insert.affected_rows, Some(1));
        assert!(!insert.rows_truncated());
        Ok(())
    })
}

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_query_safety_explicit_none_limit_keeps_uncapped_behavior() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;

        connection.execute(&QueryRequest::new(
            "CREATE TABLE mysql_safety_uncapped (id INT PRIMARY KEY)",
        ))?;
        connection.execute(&QueryRequest::new(
            "INSERT INTO mysql_safety_uncapped (id) VALUES (1), (2), (3), (4), (5), (6), (7)",
        ))?;

        let mut request = QueryRequest::new("SELECT id FROM mysql_safety_uncapped");
        request.limit = None;
        let result = connection.execute(&request)?;
        assert_no_truncation(&result, 7);

        let batch = connection.execute(&QueryRequest::new(
            "INSERT INTO mysql_safety_uncapped (id) VALUES (8); SELECT id FROM mysql_safety_uncapped",
        ))?;
        assert_eq!(batch.additional_results.len(), 1);
        assert_no_truncation(&batch.additional_results[0], 8);

        Ok(())
    })
}

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_query_safety_budget_spans_batch_and_later_mutations_execute() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;
        connection.execute(&QueryRequest::new(
            "CREATE TABLE mysql_safety_batch (n INT PRIMARY KEY)",
        ))?;
        let result = connection.execute(&QueryRequest::new(
            "SELECT n FROM mysql_safety_batch; INSERT INTO mysql_safety_batch (n) VALUES (1), (2), (3), (4); SELECT n FROM mysql_safety_batch ORDER BY n; INSERT INTO mysql_safety_batch (n) VALUES (5); SELECT n FROM mysql_safety_batch ORDER BY n"
        ).with_limit(2))?;
        assert_no_truncation(&result, 0);
        assert_eq!(result.additional_results.len(), 4);
        assert_eq!(result.additional_results[0].affected_rows, Some(4));
        assert_eq!(result.additional_results[1].rows.len(), 2);
        assert!(result.additional_results[1].rows_truncated());
        assert_eq!(result.additional_results[2].affected_rows, Some(1));
        assert!(result.additional_results[3].rows.is_empty());
        assert!(result.additional_results[3].rows_truncated());
        let count = connection.execute(&QueryRequest::new(
            "SELECT COUNT(*) FROM mysql_safety_batch",
        ))?;
        assert_eq!(count.rows[0][0], Value::Int(5));
        Ok(())
    })
}

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_query_safety_call_server_result_sets_share_budget() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri.clone())?;

        connection.execute(&QueryRequest::new(
            "CREATE TABLE mysql_safety_call (n INT PRIMARY KEY)",
        ))?;
        connection.execute(&QueryRequest::new(
            "INSERT INTO mysql_safety_call (n) VALUES (1), (2), (3), (4), (5)",
        ))?;

        // The driver's statement splitter cannot create a multi-SELECT procedure;
        // setup and cleanup use the text protocol, while CALL uses the request API.
        let setup_opts = mysql::Opts::from_url(&uri)
            .map_err(|e| DbError::query_failed(format!("setup options invalid: {e}")))?;
        let mut setup = mysql::Conn::new(setup_opts)
            .map_err(|e| DbError::query_failed(format!("setup connect failed: {e}")))?;
        setup
            .query_drop(
                "CREATE PROCEDURE datatab_safety_proc() \
                 BEGIN \
                 SELECT n FROM mysql_safety_call ORDER BY n; \
                 SELECT n + 100 FROM mysql_safety_call ORDER BY n; \
                 END",
            )
            .map_err(|e| DbError::query_failed(format!("procedure setup failed: {e}")))?;

        let call =
            connection.execute(&QueryRequest::new("CALL datatab_safety_proc()").with_limit(3))?;
        assert_eq!(call.rows.len(), 3);
        assert_eq!(call.rows[2][0], Value::Int(3));
        assert!(call.rows_truncated());

        assert_eq!(call.additional_results.len(), 2);
        let second_set = &call.additional_results[0];
        assert!(second_set.rows.is_empty());
        assert!(
            second_set.rows_truncated(),
            "the second set's rows were omitted"
        );
        let completion = &call.additional_results[1];
        assert!(completion.columns.is_empty());
        assert_eq!(completion.affected_rows, Some(0));
        assert!(!completion.rows_truncated());

        setup
            .query_drop("DROP PROCEDURE datatab_safety_proc")
            .map_err(|e| DbError::query_failed(format!("procedure cleanup failed: {e}")))?;

        Ok(())
    })
}

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_query_safety_late_stream_error_propagates_after_cap_reached() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;
        connection.execute(&QueryRequest::new(
            "CREATE TABLE mysql_safety_late (g INT PRIMARY KEY)",
        ))?;
        connection.execute(&QueryRequest::new(
            "INSERT INTO mysql_safety_late (g) VALUES (1), (2), (3), (4), (5)",
        ))?;
        let result = connection.execute(&QueryRequest::new(
            "SELECT g, CAST(CASE WHEN g = 3 THEN 'not-json' ELSE '[]' END AS JSON) AS j FROM mysql_safety_late ORDER BY g"
        ).with_limit(2));
        match result {
            Err(DbError::QueryFailed(formatted)) => assert!(
                formatted
                    .to_display_string()
                    .to_lowercase()
                    .contains("json")
            ),
            Err(other) => panic!("unexpected error kind: {other:?}"),
            Ok(result) => panic!("the cap must not hide the late stream error, got {result:?}"),
        }
        assert_eq!(
            connection
                .execute(&QueryRequest::new("SELECT 1"))?
                .rows
                .len(),
            1
        );
        Ok(())
    })
}

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_query_safety_statement_timeout_rejected_before_execution() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;
        connection.execute(&QueryRequest::new(
            "CREATE TABLE mysql_safety_timeout (n INT PRIMARY KEY)",
        ))?;
        let mut request = QueryRequest::new("INSERT INTO mysql_safety_timeout (n) VALUES (1)");
        request.statement_timeout = Some(Duration::from_secs(5));
        match connection.execute(&request) {
            Err(DbError::NotSupported(reason)) => {
                assert!(reason.to_lowercase().contains("timeout"))
            }
            Err(other) => panic!("unexpected error kind: {other:?}"),
            Ok(result) => panic!("requested deadline must be rejected, got {result:?}"),
        }
        let count = connection.execute(&QueryRequest::new(
            "SELECT COUNT(*) FROM mysql_safety_timeout",
        ))?;
        assert_eq!(count.rows[0][0], Value::Int(0));
        assert_eq!(
            connection
                .execute(&QueryRequest::new("SELECT 1"))?
                .rows
                .len(),
            1
        );
        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Read-only enforcement
// ---------------------------------------------------------------------------

fn read_only_request(sql: &str) -> QueryRequest {
    QueryRequest::new(sql).with_read_only(ReadOnlyEnforcement::Required)
}

fn read_only_fixture(connection: &dyn datatab_core::Connection) -> Result<(), DbError> {
    connection.execute(&QueryRequest::new(
        "CREATE DATABASE IF NOT EXISTS read_only_db",
    ))?;
    connection.execute(&QueryRequest::new("USE read_only_db"))?;
    connection.execute(&QueryRequest::new("DROP TABLE IF EXISTS read_only_items"))?;
    connection.execute(&QueryRequest::new(
        "CREATE TABLE read_only_items (id INT PRIMARY KEY)",
    ))?;
    connection.execute(&QueryRequest::new("INSERT INTO read_only_items VALUES (1)"))?;
    Ok(())
}

fn read_only_item_count(connection: &dyn datatab_core::Connection) -> Result<usize, DbError> {
    let result = connection.execute(&QueryRequest::new("SELECT id FROM read_only_items"))?;
    Ok(result.rows.len())
}

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_read_only_requests_cannot_write() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;
        read_only_fixture(connection.as_ref())?;

        for sql in [
            "WITH doomed AS (SELECT id FROM read_only_items) \
             DELETE FROM read_only_items WHERE id IN (SELECT id FROM doomed)",
            "EXPLAIN ANALYZE DELETE FROM read_only_items",
            "SELECT 1; DELETE FROM read_only_items",
        ] {
            let outcome = connection.execute(&read_only_request(sql));
            assert!(outcome.is_err(), "{sql} must fail, got {outcome:?}");
            assert_eq!(read_only_item_count(connection.as_ref())?, 1, "{sql}");
        }

        let error = connection
            .execute(&read_only_request("DELETE FROM read_only_items"))
            .expect_err("a plain DELETE is refused before it reaches the transaction");
        assert!(matches!(error, DbError::NotSupported(_)), "{error}");

        let error = connection
            .execute(&read_only_request(
                "WITH doomed AS (SELECT id FROM read_only_items) \
                 DELETE FROM read_only_items WHERE id IN (SELECT id FROM doomed)",
            ))
            .expect_err("a CTE DELETE fails inside the read-only transaction");
        assert!(
            error.to_string().contains("READ ONLY transaction"),
            "expected the server's read-only error, got {error}"
        );

        let hidden = connection.execute(&read_only_request(
            "/*!CREATE TABLE read_only_stolen AS*/ SELECT * FROM read_only_items",
        ));
        assert!(
            matches!(hidden, Err(DbError::NotSupported(_))),
            "{hidden:?}"
        );
        let stolen = connection.execute(&QueryRequest::new(
            "SELECT COUNT(*) FROM information_schema.tables WHERE table_name = 'read_only_stolen'",
        ))?;
        assert_eq!(
            stolen.rows[0][0],
            Value::Int(0),
            "the hidden DDL must not run"
        );

        let refused = connection.execute(&read_only_request("COMMIT; DELETE FROM read_only_items"));
        assert!(
            matches!(refused, Err(DbError::NotSupported(_))),
            "{refused:?}"
        );
        assert_eq!(read_only_item_count(connection.as_ref())?, 1);

        let read = connection.execute(&read_only_request(
            "SELECT id FROM read_only_items; SELECT 2 AS two",
        ))?;
        assert_eq!(read.rows.len(), 1);
        assert_eq!(read.additional_results.len(), 1);

        connection.execute(&QueryRequest::new("DELETE FROM read_only_items"))?;
        assert_eq!(read_only_item_count(connection.as_ref())?, 0);

        Ok(())
    })
}

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_read_only_requests_are_refused_inside_an_open_transaction() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;
        read_only_fixture(connection.as_ref())?;

        connection.execute(&QueryRequest::new("START TRANSACTION"))?;
        connection.execute(&QueryRequest::new("DELETE FROM read_only_items"))?;

        let refused = connection.execute(&read_only_request("SELECT 1"));
        assert!(
            matches!(refused, Err(DbError::NotSupported(_))),
            "{refused:?}"
        );

        connection.execute(&QueryRequest::new("ROLLBACK"))?;
        assert_eq!(read_only_item_count(connection.as_ref())?, 1);

        Ok(())
    })
}

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_read_only_requests_are_refused_when_transaction_instrumentation_is_off()
-> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;
        read_only_fixture(connection.as_ref())?;
        connection.execute(&QueryRequest::new(
            "UPDATE performance_schema.setup_consumers SET ENABLED = 'NO' \
             WHERE NAME = 'events_transactions_current'",
        ))?;

        connection.execute(&QueryRequest::new("START TRANSACTION"))?;
        connection.execute(&QueryRequest::new("DELETE FROM read_only_items"))?;

        let refused = connection.execute(&read_only_request("SELECT 1"));
        assert!(
            matches!(refused, Err(DbError::NotSupported(_))),
            "{refused:?}"
        );

        connection.execute(&QueryRequest::new("ROLLBACK"))?;
        assert_eq!(
            read_only_item_count(connection.as_ref())?,
            1,
            "the user's transaction must not have been committed"
        );

        connection.execute(&QueryRequest::new("SET autocommit = 0"))?;
        connection.execute(&QueryRequest::new("DELETE FROM read_only_items"))?;
        let refused = connection.execute(&read_only_request("SELECT 1"));
        assert!(
            matches!(refused, Err(DbError::NotSupported(_))),
            "{refused:?}"
        );
        connection.execute(&QueryRequest::new("ROLLBACK"))?;
        connection.execute(&QueryRequest::new("SET autocommit = 1"))?;
        assert_eq!(
            read_only_item_count(connection.as_ref())?,
            1,
            "an implicit autocommit = 0 transaction must not have been committed"
        );

        Ok(())
    })
}

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_read_only_requests_are_refused_while_table_locks_may_be_held() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;
        read_only_fixture(connection.as_ref())?;
        connection.execute(&QueryRequest::new(
            "CREATE TABLE read_only_other (id INT PRIMARY KEY)",
        ))?;

        connection.execute(&QueryRequest::new("LOCK TABLES read_only_items READ"))?;

        let refused = connection.execute(&read_only_request("SELECT id FROM read_only_items"));
        assert!(
            matches!(refused, Err(DbError::NotSupported(_))),
            "{refused:?}"
        );

        let outside_lock = connection.execute(&QueryRequest::new("SELECT id FROM read_only_other"));
        assert!(
            outside_lock.is_err(),
            "LOCK TABLES must still be in effect, got {outside_lock:?}"
        );

        connection.execute(&QueryRequest::new("UNLOCK TABLES"))?;
        let read = connection.execute(&read_only_request("SELECT id FROM read_only_items"))?;
        assert_eq!(read.rows.len(), 1);

        Ok(())
    })
}

// ---------------------------------------------------------------------------
// Exact numeric precision
// ---------------------------------------------------------------------------

#[test]
#[ignore = "requires Docker daemon"]
fn mysql_decimal_values_keep_exact_precision() -> Result<(), DbError> {
    containers::with_mysql_url(|uri| {
        let (connection, _) = connect_mysql(uri)?;

        let result = connection.execute(&QueryRequest::new(
            "SELECT CAST('12345678901234567.89' AS DECIMAL(20,2)) AS money, \
                    CAST('99999999999999999999' AS DECIMAL(20,0)) AS wide_integer, \
                    CAST('1123.40' AS DECIMAL(10,2)) AS trailing_zero, \
                    CAST('0.0001' AS DECIMAL(10,4)) AS small",
        ))?;

        let row = &result.rows[0];
        assert_eq!(row[0], Value::Decimal("12345678901234567.89".to_string()));
        assert_eq!(row[1], Value::Decimal("99999999999999999999".to_string()));
        assert_eq!(row[2], Value::Decimal("1123.40".to_string()));
        assert_eq!(row[3], Value::Decimal("0.0001".to_string()));

        Ok(())
    })
}
