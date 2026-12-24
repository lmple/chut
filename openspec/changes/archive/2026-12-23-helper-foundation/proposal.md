# Proposal

## Why

The session protocol is specified and model-checked, but the model assumes that
every change of state is saved atomically, and OpenMLS saves its state in several
separate writes. Building the state handling first, and testing it with real
OpenMLS state, shows whether that assumption holds before sessions depend on it.

## What Changes

- A Rust crate at the project root with two subcommands: `chut init` creates the
  identity, and `chut helper` speaks the JSON protocol.
- The helper supports `hello`, `pin`, `status` and `shutdown`, and reports its
  role. `start`, `rekey` and `irc_line` are refused as not implemented yet, and
  `send_chat` because there is no session. It never emits `send_line`.
- The state directory: identity, pin and `session.db` in separate files, a lock,
  checks of file modes and damage, and the report of an unclean stop.
- A test that stops the process at every write of an OpenMLS commit and checks that
  the saved state is entirely the old one or entirely the new one.
- `./check.sh` also runs `cargo fmt`, `clippy` and the tests.
- README: building, `chut init`, and the risks of unencrypted state files.

Not in this change: IRC frames, sessions, chat, key updates, the PSK and the
WeeChat script.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `session-lifecycle`: how the identity is created, and how fingerprints are
  written.
- `helper-protocol`: a `pinned` event that answers `pin`. Until now nothing told
  the user that it worked, or which role they have.
- `error-handling`: new codes `no_identity` and `session_lost`, what happens when
  the session file is missing, and `bad_command` being fatal before `hello`, as
  API-2 already requires.

## Impact

- New: `Cargo.toml`, `Cargo.lock`, `src/`, Rust tests in `tests/`. Changed:
  `check.sh`, `tests/check_test.sh`, `.gitignore`, `README.md`.
- Dependencies, listed with reasons in design.md: seven crates in the program, and
  five more only in tests.
- Tools: Rust 1.94 or newer, a C compiler for the bundled SQLite, `cargo-audit`.
- The TLA+ model does not change.
