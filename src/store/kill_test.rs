//! Does an OpenMLS commit reach the disk as a whole or not at all?
//!
//! OpenMLS saves a commit in many separate writes. A child process makes one and is
//! killed at every changed row in turn. What it leaves must be the complete old
//! state, or a new state that the other side can really continue with.

use super::{FILE, Json, Store, StoreError, configure, connect};
use crate::crash;
use crate::crash::testing::{child_dir, child_finishes};
use ed25519_dalek::SigningKey;
use openmls::prelude::tls_codec::{DeserializeBytes, Serialize as _};
use openmls::prelude::{
    BasicCredential, Ciphersuite, CredentialWithKey, GroupId, KeyPackage, LeafNodeParameters,
    MlsGroup, MlsGroupCreateConfig, MlsGroupJoinConfig, MlsMessageBodyIn, MlsMessageIn,
    MlsMessageOut, OpenMlsProvider, ProcessedMessageContent, SignatureScheme, StagedWelcome,
};
use openmls_basic_credential::SignatureKeyPair;
use openmls_libcrux_crypto::CryptoProvider;
use openmls_sqlite_storage::SqliteStorageProvider;
use rusqlite::Connection;
use rusqlite::types::Value;
use std::error::Error;
use std::fs;
use std::path::Path;
use tempfile::TempDir;

const SUITE: Ciphersuite = Ciphersuite::MLS_128_MLKEM768X25519_AES256GCM_SHA384_Ed25519;
const FILES: [&str; 4] = ["a/session.db", "a/seed", "b/session.db", "b/seed"];

type Failure = Box<dyn Error>;

struct Provider<'a> {
    crypto: CryptoProvider,
    storage: SqliteStorageProvider<Json, &'a Connection>,
}

impl<'a> Provider<'a> {
    fn new(connection: &'a Connection) -> Result<Self, Failure> {
        Ok(Self {
            crypto: CryptoProvider::new()?,
            storage: SqliteStorageProvider::new(connection),
        })
    }
}

impl<'a> OpenMlsProvider for Provider<'a> {
    type CryptoProvider = CryptoProvider;
    type RandProvider = CryptoProvider;
    type StorageProvider = SqliteStorageProvider<Json, &'a Connection>;

    fn storage(&self) -> &Self::StorageProvider {
        &self.storage
    }

    fn crypto(&self) -> &Self::CryptoProvider {
        &self.crypto
    }

    fn rand(&self) -> &Self::RandProvider {
        &self.crypto
    }
}

fn group_id() -> GroupId {
    GroupId::from_slice(b"kill test")
}

/// The throwaway identity key of one side.
fn signer(dir: &Path) -> SignatureKeyPair {
    let seed: [u8; 32] = fs::read(dir.join("seed")).unwrap().try_into().unwrap();
    let public = SigningKey::from_bytes(&seed).verifying_key();
    SignatureKeyPair::from_raw(
        SignatureScheme::ED25519,
        seed.to_vec(),
        public.to_bytes().to_vec(),
    )
}

fn credential(name: &str, signer: &SignatureKeyPair) -> CredentialWithKey {
    CredentialWithKey {
        credential: BasicCredential::new(name.into()).into(),
        signature_key: signer.public().into(),
    }
}

fn new_side(dir: &Path) -> Store {
    fs::create_dir(dir).unwrap();
    let mut seed = [0; 32];
    getrandom::fill(&mut seed).unwrap();
    fs::write(dir.join("seed"), seed).unwrap();
    Store::create(dir).unwrap();
    let mut store = Store::open(dir).unwrap();
    store
        .save(|connection| connection.execute_batch("CREATE TABLE outbox (message BLOB NOT NULL)"))
        .unwrap();
    store
}

fn receive(message: &MlsMessageOut) -> Result<MlsMessageIn, Failure> {
    Ok(MlsMessageIn::tls_deserialize_exact_bytes(
        &message.tls_serialize_detached()?,
    )?)
}

/// Opens the database without comparing the checksum, which would hide what a kill left.
fn open_unchecked(dir: &Path) -> Store {
    let connection = connect(&dir.join(FILE)).unwrap();
    configure(&connection).unwrap();
    Store { connection }
}

/// Two sides, A and B, with one group between them.
fn prepare() -> TempDir {
    let root = tempfile::tempdir().unwrap();
    let (dir_a, dir_b) = (root.path().join("a"), root.path().join("b"));
    let (mut store_a, mut store_b) = (new_side(&dir_a), new_side(&dir_b));
    let result: Result<(), Failure> = store_a.save(|connection_a| {
        store_b.save(|connection_b| {
            connect_sides(connection_a, &signer(&dir_a), connection_b, &signer(&dir_b));
            Ok(())
        })
    });
    result.unwrap();
    root
}

fn connect_sides(
    connection_a: &Connection,
    signer_a: &SignatureKeyPair,
    connection_b: &Connection,
    signer_b: &SignatureKeyPair,
) {
    let (a, b) = (
        Provider::new(connection_a).unwrap(),
        Provider::new(connection_b).unwrap(),
    );

    let offer = KeyPackage::builder()
        .build(SUITE, &b, signer_b, credential("b", signer_b))
        .unwrap();
    let config = MlsGroupCreateConfig::builder()
        .ciphersuite(SUITE)
        .use_ratchet_tree_extension(true)
        .max_past_epochs(1)
        .build();
    let mut group =
        MlsGroup::new_with_group_id(&a, signer_a, &config, group_id(), credential("a", signer_a))
            .unwrap();
    let (_, welcome, _) = group
        .add_members(&a, signer_a, &[offer.key_package().clone()])
        .unwrap();
    group.merge_pending_commit(&a).unwrap();

    let MlsMessageBodyIn::Welcome(welcome) = receive(&welcome).unwrap().extract() else {
        panic!("not a Welcome");
    };
    StagedWelcome::new_from_welcome(&b, &MlsGroupJoinConfig::default(), welcome, None)
        .unwrap()
        .into_group(&b)
        .unwrap();
}

fn copy(root: &Path) -> TempDir {
    let copy = tempfile::tempdir().unwrap();
    for side in ["a", "b"] {
        fs::create_dir(copy.path().join(side)).unwrap();
    }
    for file in FILES {
        fs::copy(root.join(file), copy.path().join(file)).unwrap();
    }
    copy
}

fn load(provider: &Provider<'_>) -> Result<MlsGroup, Failure> {
    MlsGroup::load(provider.storage(), &group_id())?.ok_or_else(|| "no group".into())
}

/// What A does for a key update: commit, apply it, and store the message to send.
fn update(connection: &Connection, signer: &SignatureKeyPair) -> Result<(), Failure> {
    let provider = Provider::new(connection).unwrap();
    let mut group = load(&provider)?;
    let commit = group
        .self_update(&provider, signer, LeafNodeParameters::default())?
        .into_commit();
    group.merge_pending_commit(&provider)?;
    connection.execute(
        "INSERT INTO outbox (message) VALUES (?1)",
        [commit.tls_serialize_detached()?],
    )?;
    Ok(())
}

/// Every table with its definition and all its rows.
fn contents(connection: &Connection) -> Vec<(String, Vec<Vec<Value>>)> {
    let mut tables = connection
        .prepare("SELECT name, sql FROM sqlite_schema WHERE type = 'table' ORDER BY name")
        .unwrap();
    let tables: Vec<(String, Option<String>)> = tables
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    tables
        .into_iter()
        .map(|(name, sql)| {
            let mut statement = connection
                .prepare(&format!("SELECT * FROM \"{name}\" ORDER BY rowid"))
                .unwrap();
            let columns = statement.column_count();
            let rows = statement
                .query_map([], |row| (0..columns).map(|i| row.get(i)).collect())
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap();
            (sql.unwrap_or(name), rows)
        })
        .collect()
}

fn send(
    text: &[u8],
    from: (&mut MlsGroup, &Provider<'_>, &SignatureKeyPair),
    to: (&mut MlsGroup, &Provider<'_>),
) -> Result<(), Failure> {
    let message = from.0.create_message(from.1, from.2, text)?;
    let message = receive(&message)?.try_into_protocol_message()?;
    let ProcessedMessageContent::ApplicationMessage(received) =
        to.0.process_message(to.1, message)?.into_content()
    else {
        return Err("the message is not chat".into());
    };
    if received.into_bytes() != text {
        return Err("another text was received".into());
    }
    Ok(())
}

/// Checks that A is in the next epoch, and that B can follow with the stored commit.
fn check_new(root: &Path, old_epoch: u64) -> Result<(), Failure> {
    let (dir_a, dir_b) = (root.join("a"), root.join("b"));
    let (store_a, store_b) = (open_unchecked(&dir_a), Store::open(&dir_b)?);
    let (a, b) = (
        Provider::new(&store_a.connection).unwrap(),
        Provider::new(&store_b.connection).unwrap(),
    );
    let (mut group_a, mut group_b) = (load(&a)?, load(&b)?);
    if group_a.epoch().as_u64() != old_epoch + 1 || group_a.pending_commit().is_some() {
        return Err("A has not completed the commit".into());
    }

    let commit: Vec<u8> =
        store_a
            .connection
            .query_row("SELECT message FROM outbox", [], |row| row.get(0))?;
    let commit = MlsMessageIn::tls_deserialize_exact_bytes(&commit)?.try_into_protocol_message()?;
    match group_b.process_message(&b, commit)?.into_content() {
        ProcessedMessageContent::StagedCommitMessage(staged) => {
            group_b.merge_staged_commit(&b, *staged)?;
        }
        _ => return Err("the stored message is not a commit".into()),
    }
    if group_a.epoch_authenticator().as_slice() != group_b.epoch_authenticator().as_slice() {
        return Err("A and B differ".into());
    }
    send(
        b"to B",
        (&mut group_a, &a, &signer(&dir_a)),
        (&mut group_b, &b),
    )?;
    send(
        b"to A",
        (&mut group_b, &b, &signer(&dir_b)),
        (&mut group_a, &a),
    )
}

#[derive(Debug, Default)]
struct Counts {
    /// Kills that left a partly written database, which SQLite had to roll back.
    interrupted: usize,
    old: usize,
    new: usize,
    /// What the checksum found.
    refused: usize,
    mixed: Vec<String>,
}

/// Kills the test `child` at each point in turn and judges what it leaves.
fn kill_everywhere(child: &str) -> Counts {
    let template = prepare();
    let (before, old_epoch) = {
        let store = Store::open(&template.path().join("a")).unwrap();
        let epoch = load(&Provider::new(&store.connection).unwrap())
            .unwrap()
            .epoch();
        (contents(&store.connection), epoch.as_u64())
    };
    let untouched = fs::read(template.path().join("a/session.db")).unwrap();
    let mut counts = Counts::default();
    for stop_at in 1.. {
        let copy = copy(template.path());
        let dir_a = copy.path().join("a");
        let finished = child_finishes(child, &dir_a, stop_at);

        if dir_a.join("session.db-journal").exists()
            && fs::read(dir_a.join("session.db")).unwrap() != untouched
        {
            counts.interrupted += 1;
        }
        // This also applies the journal.
        match Store::open(&dir_a) {
            Ok(_) => {}
            Err(StoreError::Damaged(_)) => counts.refused += 1,
            Err(error) => panic!("stop {stop_at}: {error}"),
        }
        let mut store = open_unchecked(&dir_a);
        if contents(&store.connection) == before {
            counts.old += 1;
            // The old state must also be usable.
            store
                .save(|connection| update(connection, &signer(&dir_a)))
                .unwrap();
            drop(store);
            check_new(copy.path(), old_epoch).unwrap();
        } else {
            drop(store);
            match check_new(copy.path(), old_epoch) {
                Ok(()) => counts.new += 1,
                Err(error) => counts.mixed.push(format!("stop {stop_at}: {error}")),
            }
        }
        if finished {
            break;
        }
    }
    println!("{child}: {counts:#?}");
    counts
}

/// With almost no cache, SQLite writes to the file during the transaction. It would
/// otherwise do so only while committing, where no kill can be placed.
fn use_small_cache(store: &Store) {
    store
        .connection
        .execute_batch("PRAGMA cache_size = 1; PRAGMA cache_spill = 1")
        .unwrap();
}

/// Makes every changed row a point at which the child can be killed.
fn add_points(store: &mut Store) {
    use_small_cache(store);
    store
        .connection
        .update_hook(Some(|_, _: &str, _: &str, _| crash::point()))
        .unwrap();
}

fn open_with_points(dir: &Path) -> Store {
    let mut store = Store::open(dir).unwrap();
    add_points(&mut store);
    store
}

#[test]
fn child_without_transaction() {
    if let Some(dir) = child_dir() {
        update(&open_with_points(&dir).connection, &signer(&dir)).unwrap();
    }
}

/// The broken variant: it shows that this test can see a half-saved commit.
#[test]
fn without_a_transaction_a_kill_leaves_a_mixed_state() {
    let counts = kill_everywhere("store::kill_test::child_without_transaction");
    assert!(!counts.mixed.is_empty(), "{counts:?}");
    assert!(counts.refused >= counts.mixed.len(), "{counts:?}");
}

#[test]
fn child_with_transaction() {
    if let Some(dir) = child_dir() {
        open_with_points(&dir)
            .save(|connection| update(connection, &signer(&dir)))
            .unwrap();
    }
}

#[test]
fn a_kill_leaves_the_old_or_the_new_state() {
    let counts = kill_everywhere("store::kill_test::child_with_transaction");
    assert!(counts.mixed.is_empty(), "{counts:?}");
    assert_eq!(counts.refused, 0, "{counts:?}");
    assert!(counts.old > 0 && counts.new > 1, "{counts:?}");
    assert!(counts.interrupted > 0, "{counts:?}");
}

/// Lets the database grow by one more page each time. The update alone needs hardly
/// any new page, so a large last write makes the disk full after it as well.
#[test]
fn a_full_disk_leaves_the_old_state() {
    let template = prepare();
    let (mut during_update, mut after_update) = (0, 0);
    for extra_pages in 0.. {
        let copy = copy(template.path());
        let dir = copy.path().join("a");
        let mut store = Store::open(&dir).unwrap();
        use_small_cache(&store);
        let before = contents(&store.connection);
        let pages: i64 = store
            .connection
            .query_row("PRAGMA page_count", [], |row| row.get(0))
            .unwrap();
        let limit = pages + extra_pages;
        store
            .connection
            .query_row(&format!("PRAGMA max_page_count = {limit}"), [], |_| Ok(()))
            .unwrap();

        let mut updated = false;
        let result = store.save(|connection| {
            update(connection, &signer(&dir))?;
            updated = true;
            connection.execute("INSERT INTO outbox (message) VALUES (zeroblob(50000))", [])?;
            Ok::<_, Failure>(())
        });

        let Err(error) = result else { break };
        if updated {
            after_update += 1;
        } else {
            during_update += 1;
        }
        // OpenMLS wraps SQLite's error, so its text alone does not give the cause.
        assert!(format!("{error:?}").contains("DiskFull"), "{error:?}");
        assert_eq!(contents(&store.connection), before);
        drop(store);
        assert_eq!(contents(&Store::open(&dir).unwrap().connection), before);
    }
    println!("disk full: {during_update} during the update, {after_update} after it");
    assert!(during_update > 0 && after_update > 0);
}
