# Design

## Context

See proposal.md for the motivation. The specs already fix the key type, pinning,
roles, file modes, the lock and the JSON protocol. Facts checked on 2026-12-23 in
published source, but not yet by running them:

- `openmls_sqlite_storage` 0.4.0 opens no transactions and expects the caller to.
  It borrows a `rusqlite` connection, so our own rows can share its transaction.
- It needs `rusqlite` 0.41; the newest is 0.44.
- `SignatureKeyPair::from_raw` builds an OpenMLS signer from a key we store.
- SQLite 3.54.1 creates its journal with the permissions of the database file.
- With a rollback journal and the default `synchronous=FULL`, SQLite does not sync
  the directory after deleting the journal. Only `EXTRA` does.

## Goals / Non-Goals

**Goals:** state that is always complete after a crash; a clear answer on whether
OpenMLS state can be saved atomically; code the session change can build on.

**Non-Goals:** the schema for sessions, the outbox and counters; fingerprint
display in WeeChat; systems other than Linux.

## Decisions

### D1. Files
```
$XDG_STATE_HOME/chut, or ~/.local/state/chut   0700
  lock         empty, held while a process uses the directory
  identity     written once by init
  pin          replaced only by pin
  session.db   SQLite
```
Separate files follow D8 of session-protocol: a damaged `session.db` costs neither
identity nor pin. `--state-dir DIR` selects another directory. A relative
`XDG_STATE_HOME` is ignored, as its specification requires. *Alternative:* one
database for everything is simpler, but damage would then cost the identity too.

### D2. Identity and pin files
`identity` holds a version line, the 32-byte seed and the 32-byte public key. The
public key is derived again on reading, and a difference means damage. `pin` holds a
version line, the fingerprint and its SHA-256: without the hash, one flipped digit
would be a different but valid pin. Any other length or content is
`state_damaged`.

### D3. Replacing a file atomically
Write `NAME.new` with mode 0600, sync it, rename it, sync the directory. A `.new`
file left by a crash is overwritten the next time and otherwise ignored.
`session.db` is also prepared as `session.db.new`, so an empty or half-made one
never has the real name. `init` holds the lock, checks that nothing exists, then
writes `identity` first and `session.db` second. A crash between the two causes one
harmless `session_lost` report.

### D4. SQLite settings
- `journal_mode=DELETE` and `synchronous=EXTRA`. With `FULL`, a power cut could
  undo a commit after its message was sent, and the same key would encrypt a second
  message (INV-3). *Alternative:* WAL with `FULL` is also safe, but adds two files
  to check and is only faster under load we do not have.
- `secure_delete=ON`, best effort: the journal, snapshots and SSDs can keep old
  copies.
- Our own `application_id` and a schema version, checked with `integrity_check` on
  opening. SQLite accepts an empty file as an empty database; we must not.
- A journal left by a deleted `session.db` is removed before a new one is created.
  SQLite would otherwise write the old pages into it.
- After any failed save the process exits (ERR-4). It never continues with memory
  that is ahead of the disk.

### D5. The kill test
The test process holds peer B. It prepares A's database with a real group in suite
0x0011, using throwaway keys. A child process opens a copy, and in one transaction
makes a commit, applies it, and stores the commit's bytes in a test-only table. A
SQLite hook kills the child at the Nth changed row, for every N until the child
finishes, and once more just before the transaction commits. The child has almost no
cache, so that SQLite writes to the file during the transaction; the test requires
kills that left a partly written file.

After each kill one of these must hold:

- **old:** every row of every table equals the copy made before; or
- **new:** the group loads in the next epoch, the stored commit is accepted by B,
  and each side can decrypt a message from the other.

The child is stopped with SIGKILL, so no core dump is written. **Broken variant:** without the
transaction, the test must find a state that is neither old nor new; otherwise it
proves nothing. **Disk full:** a page limit makes the save fail, at every size at which
it can, and the old state must remain.

If the test fails on correct use of the libraries, work stops and the storage design
goes back to the user.

### D6. Helper structure
A pure function takes the state and one command and returns events and the change to
save. The outer loop reads a line, saves, then writes the events. This keeps
"save, then send" in one place, and lets most rules be tested without a process.

Starting order: read `hello`, check that an identity exists, check modes, lock, read
identity and pin, open `session.db`, answer `hello`, then report `unclean_stop` or
`session_lost`. A version mismatch therefore touches nothing, and is recognised even
if the other version's `hello` has unknown fields. An `id` is an unsigned integer, and
the limit of 65536 bytes does not count the newline. A last line without a
newline is not executed, because it may be cut short.

### D7. Clean and unclean stops
`session.db` has a flag that is set, and saved, before `hello` is answered, and
cleared on `shutdown` or end of input. If it is already set at the start, the last
stop was unclean. It stays set after a fatal error or if the output cannot be
written.

If `session.db` is missing, `session_lost` is reported before the file is created
again. A crash in between then reports it twice, and never not at all.

### D8. Panics and secrets
`unsafe` is forbidden, and lints refuse `unwrap`, `expect`, `panic` and unchecked
indexing outside tests. If a dependency still panics, the helper reports `internal`
with the source location, not the panic text, which could contain data. The program
also replaces Rust's own panic report, which would print that text. Types holding
keys have no `Debug` and are wiped when dropped.

### D9. Dependencies
Exact versions, and `Cargo.lock` is committed.

| Crate | Version | Why |
|---|---|---|
| `ed25519-dalek` | 3.0.0 | Identity key |
| `sha2` | 0.11.3 | Fingerprint; already used by `ed25519-dalek` |
| `getrandom` | 0.4.4 | Random seed from the operating system |
| `zeroize` | 1.9.2 | Wipe buffers that held the seed |
| `rusqlite` | 0.41.1 | `session.db`; feature `bundled`, so both users run the tested SQLite |
| `serde`, `serde_json` | 1.0.230, 1.0.157 | JSON lines |
| `openmls` | 0.10.0 | Tests only: real group state |
| `openmls_libcrux_crypto` | 0.5.0 | Tests only: provider for suite 0x0011 |
| `openmls_sqlite_storage` | 0.4.0 | Tests only: OpenMLS state in our database |
| `openmls_basic_credential` | 0.7.0 | Tests only: sign with our stored key |
| `tempfile` | 3.27.0 | Tests only: throwaway directories |

Tests also enable `rusqlite`'s `hooks` feature. The standard library provides the
lock and file modes, and two subcommands need no argument parser.

### D10. Checks
`check.sh` runs `cargo fmt --check`, `clippy` with warnings as errors, and the
tests, with `--locked --offline`, before the slower TLC runs. It still never
downloads; `cargo fetch --locked` does that once. `cargo audit` is a separate
command, because it needs the current advisories.

### D11. How each requirement is checked

The TLA+ model does not change. It treats saving as one atomic step and abstracts
away files, SQLite, the JSON protocol and how the identity is created. The kill test
checks that first assumption, on which `PersistBeforeSend` and `NoKeyReuse` rest.

| Requirement | TLA+ | Rust, in this change | Left for later |
|---|---|---|---|
| SES-1 | `PinnedPeerOnly` | key, fingerprint, `start` without a pin | offers |
| SES-2 | - | the pin changes only by `pin` | deleting the old session |
| SES-3 | - | all | - |
| SES-21 | `PersistBeforeSend`, `NoKeyReuse` | kill test | sending |
| SES-24, SES-25 | - | all; `init` stopped at each step | - |
| API-1, API-2, API-9, API-11 | - | all | - |
| API-3 | - | parsing of every command | `start`, `rekey`, IRC commands |
| API-4, API-5 | - | `hello`, `pinned`, `session` `none`, `error`, `chat_status` | the rest |
| API-6, API-7 | `NoPlaintextOnWire` | chat without a session is refused | sending |
| API-8 | - | no secret in any output | PSK file |
| API-10 | - | `shutdown` and end of input | resending |
| ERR-1 | `NoPlaintextOnWire` | errors never cause a `send_line` | encryption errors |
| ERR-2, ERR-3 | - | codes used here | the others |
| ERR-4 | `PersistBeforeSend` | failed saves of pin and database | - |
| ERR-6, ERR-10 | - | all | - |
| ERR-7 | - | modes, no secret in any output or panic | received content |
| ERR-8 | `AtMostOnce` | `unclean_stop` | received chat |

**For the session change:** replacing a pin must delete the old session first and
write the new pin second. A crash between them then leaves the old pin and no
session, which is safe.

## Risks / Trade-offs

- [Killing a process does not simulate a power cut] -> rely on SQLite's journal with
  `EXTRA`, and on disks that honour a sync. Not tested, and the README says so.
- [SQLite detects a damaged structure, but has no checksums: a changed value can go
  unnoticed] -> harmless here, as there is no session yet. Later, a changed key only
  makes messages fail authentication, but a changed counter could repeat a message
  key. The session change must decide on a checksum over the session state.
- [Unencrypted state: whoever copies it can impersonate the user] -> modes, and a
  README that recommends disk encryption and no backups of the directory.
- [Deleted keys can survive on disk] -> `secure_delete`, documented as best effort.
- [Bundled SQLite gets no fixes from pacman] -> `cargo audit`, and updating the crate.
- [OpenMLS holds `rusqlite` at 0.41] -> update them together.
- [`openmls_libcrux_crypto` and suite 0x0011 are experimental] -> only in tests here;
  the session change decides on them with the results of this one.
