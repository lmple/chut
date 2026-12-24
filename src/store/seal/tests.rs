use super::super::{FILE, Store, StoreError, connect};
use rusqlite::Connection;
use rusqlite::types::Value;
use std::fs;
use std::path::Path;
use tempfile::TempDir;

fn tables(connection: &Connection) -> Vec<String> {
    connection
        .prepare("SELECT name FROM sqlite_schema WHERE type = 'table' ORDER BY name")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// The name and declared type of every column.
fn columns(connection: &Connection, table: &str) -> Vec<(String, String)> {
    connection
        .prepare("SELECT name, type FROM pragma_table_info(?1)")
        .unwrap()
        .query_map([table], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// A database that has a row in every table.
fn full_store() -> TempDir {
    let dir = tempfile::tempdir().unwrap();
    Store::create(dir.path()).unwrap();
    let mut store = Store::open(dir.path()).unwrap();
    store
        .save(|connection| {
            for table in tables(connection) {
                let is_empty: bool = connection.query_row(
                    &format!("SELECT NOT EXISTS (SELECT 1 FROM {table})"),
                    [],
                    |row| row.get(0),
                )?;
                if !is_empty {
                    continue;
                }
                let values: Vec<&str> = columns(connection, &table)
                    .iter()
                    .map(|(name, kind)| match (name.as_str(), kind.as_str()) {
                        ("data_type", _) => "'tree'",
                        ("secret_type", _) => "'pprf'",
                        (_, "BLOB") => "x'313233'",
                        (_, "INTEGER") => "7",
                        _ => "'123'",
                    })
                    .collect();
                let values = values.join(", ");
                connection.execute(&format!("INSERT INTO {table} VALUES ({values})"), [])?;
            }
            Ok::<_, rusqlite::Error>(())
        })
        .unwrap();
    drop(store);
    let store = Store::open(dir.path()).unwrap();
    for table in tables(&store.connection) {
        let count: i64 = store
            .connection
            .query_row(&format!("SELECT count(*) FROM {table}"), [], |row| {
                row.get(0)
            })
            .unwrap();
        assert!(count > 0, "{table} is empty");
    }
    dir
}

/// Changes a copy of the database without chut. The copy must be a sound database for
/// SQLite, but chut must refuse it and leave it as it is.
fn assert_noticed(original: &Path, change: &str) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(FILE);
    fs::copy(original.join(FILE), &path).unwrap();
    let connection = connect(&path).unwrap();
    connection
        .execute_batch(&format!("PRAGMA ignore_check_constraints = 1; {change}"))
        .unwrap_or_else(|error| panic!("{change}: {error}"));
    connection.close().unwrap();
    let changed = fs::read(&path).unwrap();
    assert_ne!(changed, fs::read(original.join(FILE)).unwrap(), "{change}");
    let result = Store::open(dir.path()).map(|_| ());
    assert!(
        matches!(result, Err(StoreError::Damaged(_))),
        "{change}: {result:?}"
    );
    assert_eq!(fs::read(&path).unwrap(), changed, "{change}");
}

#[test]
fn every_changed_value_is_damage() {
    let dir = full_store();
    let store = Store::open(dir.path()).unwrap();
    let mut changed = 0;
    for table in tables(&store.connection) {
        for (column, kind) in columns(&store.connection, &table) {
            let other = match kind.as_str() {
                "BLOB" => "CAST(replace(hex(coalesce(\"@\", x'00')), '3', '4') || '5' AS BLOB)",
                "INTEGER" => "coalesce(\"@\", 0) + 1",
                _ => "coalesce(\"@\", '') || '1'",
            }
            .replace('@', &column);
            assert_noticed(
                dir.path(),
                &format!("UPDATE {table} SET \"{column}\" = {other}"),
            );
            changed += 1;
        }
    }
    assert!(changed > 40, "{changed}");
}

#[test]
fn other_changes_are_damage_too() {
    let dir = full_store();
    for change in [
        // The same digits as another type.
        "UPDATE openmls_group_data SET group_data = CAST(group_data AS TEXT)",
        // The same bytes, but divided differently between two columns.
        "UPDATE openmls_group_data SET group_id = x'31', group_data = x'3233313233'",
        "UPDATE openmls_key_packages SET rowid = 9",
        "DELETE FROM openmls_group_data",
        "INSERT INTO openmls_group_data VALUES (1, x'00', 'tree', x'00')",
        "DELETE FROM session",
        "DELETE FROM helper",
        "DELETE FROM seal",
        "DROP TABLE seal",
        "DROP TABLE openmls_psks",
        "CREATE TABLE more (x)",
        "CREATE INDEX more ON openmls_psks (psk_bundle)",
        "CREATE TRIGGER more AFTER UPDATE ON helper BEGIN DELETE FROM session; END",
    ] {
        assert_noticed(dir.path(), change);
    }
}

/// Pairs of contents that would look the same without the lengths, or without a mark
/// after the last row of a table.
#[test]
fn contents_that_are_divided_differently_are_told_apart() {
    for (saved, changed) in [
        (
            "INSERT INTO openmls_psks VALUES (1, x'31', x'320533')",
            "UPDATE openmls_psks SET psk_id = x'310532', psk_bundle = x'33'",
        ),
        (
            "INSERT INTO openmls_psks (rowid, provider_version, psk_id, psk_bundle)
                VALUES (1, 1, x'31', x'32');
             INSERT INTO openmls_signature_keys
                (rowid, provider_version, public_key, signature_key) VALUES (2, 1, x'33', x'34')",
            "INSERT INTO openmls_signature_keys
                (rowid, provider_version, public_key, signature_key) VALUES (1, 1, x'31', x'32');
             DELETE FROM openmls_psks",
        ),
    ] {
        let dir = tempfile::tempdir().unwrap();
        Store::create(dir.path()).unwrap();
        Store::open(dir.path())
            .unwrap()
            .save(|connection| connection.execute_batch(saved))
            .unwrap();
        Store::open(dir.path()).unwrap();
        assert_noticed(dir.path(), changed);
    }
}

#[test]
fn every_way_of_saving_keeps_the_checksum_right() {
    let dir = tempfile::tempdir().unwrap();
    let reopen = || Store::open(dir.path()).unwrap();
    Store::create(dir.path()).unwrap();
    assert!(!reopen().mark_running().unwrap());
    assert!(reopen().mark_running().unwrap());
    reopen().mark_stopped().unwrap();
    reopen()
        .save(|connection| connection.execute("UPDATE session SET starting = 1", []))
        .unwrap();
    let failed: Result<(), _> = reopen().save(|connection| {
        connection.execute("UPDATE session SET starting = 0", [])?;
        Err(rusqlite::Error::InvalidQuery)
    });
    assert!(failed.is_err());
    let starting: bool = reopen()
        .connection
        .query_row("SELECT starting FROM session", [], |row| row.get(0))
        .unwrap();
    assert!(starting);
}

/// All rows of all tables, read directly.
fn contents(connection: &Connection) -> Vec<Vec<Value>> {
    tables(connection)
        .iter()
        .flat_map(|table| {
            let mut statement = connection
                .prepare(&format!("SELECT rowid, * FROM {table} ORDER BY rowid"))
                .unwrap();
            let columns = statement.column_count();
            statement
                .query_map([], |row| (0..columns).map(|i| row.get(i)).collect())
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        })
        .collect()
}

/// Flips one bit in each part of the file. Chut must refuse it, or read exactly what was
/// saved, because the bit was in unused space.
#[test]
fn a_flipped_bit_anywhere_is_noticed_or_changes_nothing() {
    let dir = full_store();
    let good = fs::read(dir.path().join(FILE)).unwrap();
    let saved = contents(&Store::open(dir.path()).unwrap().connection);
    let (mut refused, mut harmless) = (0, 0);
    // A prime step hits every offset within a page sooner or later.
    for position in (0..good.len()).step_by(47) {
        let copy = tempfile::tempdir().unwrap();
        let path = copy.path().join(FILE);
        let mut bad = good.clone();
        bad[position] ^= 1 << (position % 8);
        fs::write(&path, &bad).unwrap();
        match Store::open(copy.path()) {
            Ok(store) => {
                assert_eq!(contents(&store.connection), saved, "byte {position}");
                harmless += 1;
            }
            Err(StoreError::Damaged(_)) => refused += 1,
            Err(error) => panic!("byte {position}: {error}"),
        }
        assert_eq!(fs::read(&path).unwrap(), bad, "byte {position}");
    }
    println!("{refused} refused, {harmless} harmless");
    assert!(refused > 100 && harmless > 0);
}
