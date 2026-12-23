//! A checksum over the whole database, because SQLite does not notice a changed value.
//!
//! It finds damage. It does not stop anyone who can write the file, and it does not
//! notice a complete older copy.

use rusqlite::types::ValueRef;
use rusqlite::{Connection, OptionalExtension};
use sha2::{Digest, Sha256};

/// The table with the checksum, the only one whose rows are not part of it.
pub const SCHEMA: &str = "
    CREATE TABLE seal (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        checksum BLOB NOT NULL CHECK (length(checksum) = 32)
    ) STRICT;
";

/// Saves the checksum of the present content.
pub fn write(connection: &Connection) -> Result<(), rusqlite::Error> {
    connection.execute(
        "INSERT OR REPLACE INTO seal (id, checksum) VALUES (1, ?1)",
        [checksum(connection)?],
    )?;
    Ok(())
}

/// Whether the content is what was there when the checksum was saved.
pub fn is_intact(connection: &Connection) -> Result<bool, rusqlite::Error> {
    let saved: Option<[u8; 32]> = connection
        .query_row("SELECT checksum FROM seal", [], |row| row.get(0))
        .optional()?;
    Ok(saved == Some(checksum(connection)?))
}

fn checksum(connection: &Connection) -> Result<[u8; 32], rusqlite::Error> {
    let mut hash = Sha256::new();
    add_rows(
        &mut hash,
        connection,
        "SELECT type, name, tbl_name, sql FROM sqlite_schema ORDER BY type, name",
    )?;
    let tables: Vec<String> = connection
        .prepare(
            "SELECT name FROM sqlite_schema WHERE type = 'table' AND name <> 'seal' ORDER BY name",
        )?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    for table in tables {
        let name = table.replace('"', "\"\"");
        let rows = format!("SELECT rowid, * FROM \"{name}\" ORDER BY rowid");
        add_rows(&mut hash, connection, &rows)?;
    }
    Ok(hash.finalize().into())
}

/// Adds every value with its type and length, and marks where the rows end, so that
/// different contents never give the same input. The number of columns needs no mark,
/// because the definitions of all tables come first.
fn add_rows(hash: &mut Sha256, connection: &Connection, rows: &str) -> Result<(), rusqlite::Error> {
    let mut statement = connection.prepare(rows)?;
    let columns = statement.column_count();
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        for column in 0..columns {
            let (kind, bytes): (u8, &[u8]) = match row.get_ref(column)? {
                ValueRef::Null => (1, &[]),
                ValueRef::Integer(value) => (2, &value.to_be_bytes()),
                ValueRef::Real(value) => (3, &value.to_bits().to_be_bytes()),
                ValueRef::Text(value) => (4, value),
                ValueRef::Blob(value) => (5, value),
            };
            hash.update([kind]);
            hash.update(bytes.len().to_be_bytes());
            hash.update(bytes);
        }
    }
    hash.update([0]);
    Ok(())
}

#[cfg(test)]
mod tests;
