//! `session.db`: everything that changes with the session.

use crate::{crash, files};
use openmls_sqlite_storage::{Codec, SqliteStorageProvider};
use rusqlite::{Connection, ErrorCode, OpenFlags, TransactionBehavior};
use serde::{Serialize, de::DeserializeOwned};
use std::fmt;
use std::fs::File;
use std::io::{self, ErrorKind, Read};
use std::path::Path;

mod seal;

/// The name of the database in the state directory.
pub const FILE: &str = "session.db";

/// Marks a database as ours: "chut" in ASCII.
const APPLICATION_ID: u32 = 0x6368_7574;
const SCHEMA_VERSION: u32 = 4;
const SCHEMA: &str = "
    CREATE TABLE helper (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        running INTEGER NOT NULL CHECK (running IN (0, 1))
    ) STRICT;
    INSERT INTO helper (id, running) VALUES (1, 0);

    -- The one session and what is needed to start it. The keys are in OpenMLS's tables.
    CREATE TABLE session (
        id INTEGER PRIMARY KEY CHECK (id = 1),
        -- The fingerprint of the peer it belongs to.
        peer BLOB CHECK (length(peer) = 32),
        -- The start command of the user is still open.
        starting INTEGER NOT NULL CHECK (starting IN (0, 1)),
        -- The ID of the installed group.
        current BLOB,
        -- A: the ID of the group that B has not confirmed yet.
        next BLOB,
        -- The date of the newest offer that A has answered or B has made.
        newest_offer INTEGER,
        -- A: the bytes of that offer until a session exists.
        answered_offer BLOB,
        -- A: SHA-256 of the pre-shared key in the waiting Welcome.
        psk_used BLOB CHECK (length(psk_used) = 32),
        -- The waiting offer or Welcome, exactly as sent, and its date.
        control BLOB,
        control_date INTEGER,
        -- SHA-256 of the control message or acknowledgement accepted last.
        accepted BLOB CHECK (length(accepted) = 32),
        -- B: the acknowledgement, exactly as sent.
        ack BLOB,
        -- The number of the last chat message sent in the current session, and the highest
        -- one received. 0 if there was none.
        chat_sent INTEGER NOT NULL DEFAULT 0,
        chat_received INTEGER NOT NULL DEFAULT 0,
        -- The proposal of B or the commit of A that waits in the current session, exactly as
        -- sent. While a start command is open it is kept, but not sent.
        rekeying BLOB,
        -- B: when its keys were last replaced, or when the session was installed.
        rekeyed INTEGER,
        CHECK ((control IS NULL) = (control_date IS NULL)),
        CHECK (next IS NULL OR control IS NOT NULL),
        CHECK (current IS NOT NULL OR (chat_sent = 0 AND chat_received = 0
            AND rekeying IS NULL AND rekeyed IS NULL))
    ) STRICT;
    INSERT INTO session (id, starting) VALUES (1, 0);
";

/// How OpenMLS writes its values into the database.
#[derive(Default)]
pub struct Json;

impl Codec for Json {
    type Error = serde_json::Error;

    fn to_vec<T: Serialize>(value: &T) -> Result<Vec<u8>, Self::Error> {
        serde_json::to_vec(value)
    }

    fn from_slice<T: DeserializeOwned>(slice: &[u8]) -> Result<T, Self::Error> {
        serde_json::from_slice(slice)
    }
}

/// Why the database cannot be used.
#[derive(Debug)]
pub enum StoreError {
    /// There is no database.
    Missing,
    /// The file exists but is not a complete database of ours.
    Damaged(&'static str),
    /// The file system failed.
    Io(io::Error),
    /// SQLite failed for another reason.
    Database(rusqlite::Error),
    /// The tables of OpenMLS could not be created.
    Tables(String),
}

impl fmt::Display for StoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => write!(formatter, "{FILE} is missing"),
            Self::Damaged(reason) => write!(formatter, "{FILE} is damaged: {reason}"),
            Self::Io(error) => write!(formatter, "{FILE}: {error}"),
            Self::Database(error) => write!(formatter, "{FILE}: {error}"),
            Self::Tables(error) => write!(formatter, "{FILE}: {error}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<io::Error> for StoreError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<rusqlite::Error> for StoreError {
    fn from(error: rusqlite::Error) -> Self {
        match error.sqlite_error_code() {
            Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => {
                Self::Damaged("SQLite cannot read it")
            }
            _ => Self::Database(error),
        }
    }
}

/// An open database. The caller holds the lock on the state directory.
pub struct Store {
    connection: Connection,
}

impl Store {
    /// Creates the database, which must not exist yet.
    pub fn create(dir: &Path) -> Result<(), StoreError> {
        if dir.join(FILE).try_exists()? {
            return Err(io::Error::from(ErrorKind::AlreadyExists).into());
        }
        // SQLite would apply a journal left by a deleted database to the new one.
        files::remove_if_present(&dir.join(format!("{FILE}-journal")))?;
        let temporary = files::temporary(dir, FILE);
        files::remove_if_present(&temporary)?;
        files::remove_if_present(&dir.join(format!("{FILE}.new-journal")))?;
        crash::point();
        // SQLite would create the file with the user's default mode.
        drop(files::create_private(&temporary)?);
        crash::point();
        let mut connection = connect(&temporary)?;
        configure(&connection)?;
        SqliteStorageProvider::<Json, _>::new(&mut connection)
            .run_migrations()
            .map_err(|error| StoreError::Tables(error.to_string()))?;
        crash::point();
        let transaction = connection.transaction()?;
        transaction.pragma_update(None, "application_id", APPLICATION_ID)?;
        transaction.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        transaction.execute_batch(SCHEMA)?;
        transaction.execute_batch(seal::SCHEMA)?;
        seal::write(&transaction)?;
        crash::point();
        transaction.commit()?;
        connection.close().map_err(|(_, error)| error)?;
        crash::point();
        files::publish(dir, FILE)?;
        Ok(())
    }

    /// Opens the database and checks that it is complete. A damaged one is left
    /// as it is.
    pub fn open(dir: &Path) -> Result<Self, StoreError> {
        let path = dir.join(FILE);
        check_header(&path)?;
        let connection = connect(&path)?;
        check_contents(&connection).map_err(|error| match error {
            // SQLite's code for, among others, a schema it does not understand.
            StoreError::Database(error)
                if error.sqlite_error_code() == Some(ErrorCode::Unknown) =>
            {
                StoreError::Damaged("SQLite does not understand it")
            }
            error => error,
        })?;
        Ok(Self { connection })
    }

    /// Notes that a helper is running. Returns whether one already was, which means
    /// that it was not stopped cleanly.
    pub fn mark_running(&mut self) -> Result<bool, rusqlite::Error> {
        self.save(|connection| {
            let was_running = running(connection)?;
            connection.execute("UPDATE helper SET running = 1", [])?;
            Ok(was_running)
        })
    }

    /// Notes that the helper stopped cleanly.
    pub fn mark_stopped(&mut self) -> Result<(), rusqlite::Error> {
        self.save(|connection| connection.execute("UPDATE helper SET running = 0", []))
            .map(|_| ())
    }

    /// Reads something without changing anything.
    pub fn read<T>(&self, read: impl FnOnce(&Connection) -> T) -> T {
        read(&self.connection)
    }

    /// Makes several changes and saves all of them, or none if one fails.
    pub fn save<T, E: From<rusqlite::Error>>(
        &mut self,
        change: impl FnOnce(&Connection) -> Result<T, E>,
    ) -> Result<T, E> {
        let transaction = self
            .connection
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let value = change(&transaction)?;
        seal::write(&transaction)?;
        crash::point();
        transaction.commit()?;
        crash::point();
        Ok(value)
    }
}

/// Checks the header without SQLite, which would accept an empty file as an empty
/// database, and could write next to a file that is not ours.
fn check_header(path: &Path) -> Result<(), StoreError> {
    let mut header = [0; 100];
    match File::open(path).and_then(|mut file| file.read_exact(&mut header)) {
        Err(error) if error.kind() == ErrorKind::NotFound => return Err(StoreError::Missing),
        Err(error) if error.kind() == ErrorKind::UnexpectedEof => {
            return Err(StoreError::Damaged("it is too short"));
        }
        result => result?,
    }
    // The offsets are fixed by SQLite's file format. 1, 1 means a rollback journal.
    if !header.starts_with(b"SQLite format 3\0") || header.get(18..20) != Some(&[1, 1]) {
        return Err(StoreError::Damaged("it is not a database of chut"));
    }
    if header.get(68..72) != Some(&APPLICATION_ID.to_be_bytes()) {
        return Err(StoreError::Damaged("it belongs to another program"));
    }
    let version = header.get(60..64).and_then(<[u8]>::first_chunk);
    match version.copied().map(u32::from_be_bytes) {
        Some(SCHEMA_VERSION) => Ok(()),
        Some(1..SCHEMA_VERSION) => Err(StoreError::Damaged(
            "an earlier version of chut made it, and this one cannot use it. Delete it, and \
             then you and your peer must both run start. Your identity and pin stay valid",
        )),
        _ => Err(StoreError::Damaged("its version is unknown")),
    }
}

fn connect(path: &Path) -> Result<Connection, rusqlite::Error> {
    // Without SQLITE_OPEN_CREATE, a missing file is an error.
    Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
}

fn check_contents(connection: &Connection) -> Result<(), StoreError> {
    configure(connection)?;
    let result: String = connection.query_row("PRAGMA integrity_check(1)", [], |row| row.get(0))?;
    if result != "ok" {
        return Err(StoreError::Damaged("its structure is inconsistent"));
    }
    if !seal::is_intact(connection)? {
        return Err(StoreError::Damaged(
            "its content has changed since it was saved",
        ));
    }
    Ok(())
}

fn running(connection: &Connection) -> Result<bool, rusqlite::Error> {
    connection.query_row("SELECT running FROM helper", [], |row| row.get(0))
}

fn configure(connection: &Connection) -> Result<(), StoreError> {
    connection.pragma_update(None, "trusted_schema", false)?;
    connection.pragma_update(None, "cell_size_check", true)?;
    // EXTRA also syncs the directory after a commit. With FULL, a power cut could
    // undo a commit whose message was already sent, and its key would be used twice.
    connection.pragma_update(None, "synchronous", "EXTRA")?;
    let synchronous: i64 = connection.query_row("PRAGMA synchronous", [], |row| row.get(0))?;
    let journal: String =
        connection.query_row("PRAGMA journal_mode = DELETE", [], |row| row.get(0))?;
    let secure_delete: i64 =
        connection.query_row("PRAGMA secure_delete = ON", [], |row| row.get(0))?;
    // SQLite ignores a setting it does not know or cannot apply.
    if (synchronous, journal.as_str(), secure_delete) != (3, "delete", 1) {
        return Err(StoreError::Database(rusqlite::Error::InvalidQuery));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) mod kill_test;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crash::testing::{child_dir, child_finishes};
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use tempfile::TempDir;

    fn new_store() -> TempDir {
        let dir = tempfile::tempdir().unwrap();
        Store::create(dir.path()).unwrap();
        dir
    }

    fn set_running(store: &mut Store) {
        store
            .save(|connection| connection.execute("UPDATE helper SET running = 1", []))
            .unwrap();
    }

    #[test]
    fn the_settings_are_in_force() {
        let dir = new_store();
        let store = Store::open(dir.path()).unwrap();
        let number = |sql: &str| -> i64 {
            store
                .connection
                .query_row(sql, [], |row| row.get(0))
                .unwrap()
        };
        let journal: String = store
            .connection
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .unwrap();
        assert_eq!(number("PRAGMA synchronous"), 3);
        assert_eq!(number("PRAGMA secure_delete"), 1);
        assert_eq!(number("PRAGMA trusted_schema"), 0);
        assert_eq!(journal, "delete");
    }

    #[test]
    fn a_saved_change_is_there_after_reopening() {
        let dir = new_store();
        set_running(&mut Store::open(dir.path()).unwrap());
        assert_eq!(
            running(&Store::open(dir.path()).unwrap().connection),
            Ok(true)
        );
    }

    #[test]
    fn a_failed_change_leaves_nothing() {
        let dir = new_store();
        let mut store = Store::open(dir.path()).unwrap();
        let result = store.save(|connection| {
            connection.execute("UPDATE helper SET running = 1", [])?;
            connection.execute("UPDATE helper SET running = 2", [])
        });
        assert!(result.is_err());
        assert_eq!(running(&store.connection), Ok(false));
    }

    #[test]
    fn the_database_and_its_journal_are_private() {
        let dir = new_store();
        let mut store = Store::open(dir.path()).unwrap();
        let modes = store
            .save(|connection| {
                connection.execute("UPDATE helper SET running = 1", [])?;
                let modes: Vec<(String, u32)> = fs::read_dir(dir.path())
                    .unwrap()
                    .map(|entry| {
                        let entry = entry.unwrap();
                        let mode = entry.metadata().unwrap().permissions().mode() & 0o777;
                        (entry.file_name().into_string().unwrap(), mode)
                    })
                    .collect();
                Ok::<_, rusqlite::Error>(modes)
            })
            .unwrap();
        assert_eq!(modes.len(), 2, "{modes:?}");
        assert!(modes.iter().all(|(_, mode)| *mode == 0o600), "{modes:?}");
    }

    #[test]
    fn a_missing_database_is_not_created() {
        let dir = tempfile::tempdir().unwrap();
        assert!(matches!(Store::open(dir.path()), Err(StoreError::Missing)));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn an_existing_database_is_not_replaced() {
        let dir = new_store();
        set_running(&mut Store::open(dir.path()).unwrap());
        assert!(Store::create(dir.path()).is_err());
        assert_eq!(
            running(&Store::open(dir.path()).unwrap().connection),
            Ok(true)
        );
    }

    /// The file must be refused as damaged, and nothing in the directory changed.
    fn assert_damaged(what: &str, contents: &[u8]) -> String {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        fs::write(&path, contents).unwrap();
        let result = Store::open(dir.path()).map(|_| ());
        let Err(StoreError::Damaged(message)) = result else {
            panic!("{what}: {result:?}");
        };
        assert_eq!(fs::read(&path).unwrap(), contents, "{what} was changed");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1, "{what}");
        message.to_owned()
    }

    #[test]
    fn damage_is_reported_and_left_alone() {
        let good = fs::read(new_store().path().join(FILE)).unwrap();
        assert_damaged("empty", b"");
        assert_damaged("cut in the header", &good[..50]);
        assert_damaged("cut after the first page", &good[..4096]);
        assert_damaged("text", "not a database\n".repeat(20).as_bytes());

        let mut wrecked = good.clone();
        wrecked[4096..4196].fill(0xff);
        assert_damaged("second page overwritten", &wrecked);

        let mut newer = good.clone();
        newer[63] = 5;
        assert_damaged("newer version", &newer);

        for version in [1, 2, 3] {
            let mut older = good.clone();
            older[63] = version;
            let message = assert_damaged("older version", &older);
            assert!(message.contains("Delete it"), "{message}");
            assert!(message.contains("both run start"), "{message}");
        }

        let mut unreadable = good.clone();
        unreadable[47] = 0xff;
        assert_damaged("unknown schema format", &unreadable);
    }

    #[test]
    fn a_foreign_database_is_damage() {
        for journal in ["DELETE", "WAL"] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("foreign");
            let foreign = Connection::open(&path).unwrap();
            foreign
                .query_row(&format!("PRAGMA journal_mode = {journal}"), [], |_| Ok(()))
                .unwrap();
            foreign.execute_batch("CREATE TABLE t (x)").unwrap();
            foreign.close().unwrap();
            assert_damaged(journal, &fs::read(&path).unwrap());
        }
    }

    #[test]
    fn a_database_without_its_row_is_damage() {
        let dir = new_store();
        Store::open(dir.path())
            .unwrap()
            .connection
            .execute("DELETE FROM helper", [])
            .unwrap();
        assert_damaged("no row", &fs::read(dir.path().join(FILE)).unwrap());
    }

    #[test]
    fn child_creates() {
        if let Some(dir) = child_dir() {
            Store::create(&dir).unwrap();
        }
    }

    #[test]
    fn a_kill_while_creating_leaves_a_complete_database_or_none() {
        let (mut none, mut complete) = (0, 0);
        for stop_at in 1.. {
            let dir = tempfile::tempdir().unwrap();
            let finished = child_finishes("store::tests::child_creates", dir.path(), stop_at);
            match Store::open(dir.path()) {
                Ok(_) => complete += 1,
                Err(StoreError::Missing) => {
                    none += 1;
                    Store::create(dir.path()).unwrap();
                    Store::open(dir.path()).unwrap();
                }
                Err(error) => panic!("after stop {stop_at}: {error}"),
            }
            if finished {
                break;
            }
        }
        assert!(none > 0 && complete > 1, "none {none}, complete {complete}");
    }

    #[test]
    fn child_changes() {
        if let Some(dir) = child_dir() {
            set_running(&mut Store::open(&dir).unwrap());
        }
    }

    #[test]
    fn a_journal_of_a_deleted_database_is_not_applied_to_a_new_one() {
        let dir = new_store();
        assert!(!child_finishes(
            "store::tests::child_changes",
            dir.path(),
            1
        ));
        let journal = dir.path().join(format!("{FILE}-journal"));
        assert!(journal.exists(), "the kill left no journal");
        fs::remove_file(dir.path().join(FILE)).unwrap();

        Store::create(dir.path()).unwrap();

        assert!(!journal.exists());
        assert_eq!(
            running(&Store::open(dir.path()).unwrap().connection),
            Ok(false)
        );
    }
}
