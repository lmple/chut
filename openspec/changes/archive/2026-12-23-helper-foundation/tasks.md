# Tasks

Every behaviour starts with a failing test. The TLA+ model does not change, so there
are no TLA+ tasks. The kill test comes before the helper, because a failure there
would change the storage design. Every group ends with `./check.sh` passing.

## 1. Crate and checks

- [x] 1.1 Create the crate with a library and a binary, the pinned dependencies of D9, `Cargo.lock`, the lints of D8 and `/target/` in `.gitignore`; verify that `cargo build --locked` and an empty test run succeed, and that a trial `unwrap` and `unsafe` outside tests are refused
- [x] 1.2 Extend `tests/check_test.sh` with failing cases for unformatted code, a clippy warning and a failing test, then make `check.sh` run the three as in D10; verify all its tests pass and `shellcheck` is clean
- [x] 1.3 Run `cargo audit` on `Cargo.lock` and verify that every finding is resolved or shown to the user; add building, `cargo fetch` and `cargo audit` to the README and verify the commands run as written

## 2. Atomic state

- [x] 2.1 Write and sync files atomically (D3); verify with a process stopped before and after each step that the old or the new content is complete, with mode 0600
- [x] 2.2 Create and open `session.db` with the settings of D4; verify that the settings are in force, that an empty, truncated, foreign or altered file is `state_damaged`, and that the file is left as it was
- [x] 2.3 Write the kill test of D5 without the transaction first and verify that it finds a mixed state; keep that as the broken variant
- [x] 2.4 Add the transaction, and verify that every stop leaves the old or the new state, with at least one of each, and that a full database leaves the old one; if this fails, stop and show the user

## 3. State directory and identity

- [x] 3.1 Find the directory, check modes and take the lock; verify `state_exposed` for each file and the directory with their modes unchanged, `state_locked` for a second process, and that the lock ends when its holder is killed
- [x] 3.2 Create, save and read the identity, with its fingerprint (SES-1, SES-25); verify against a published Ed25519 test vector and an independently computed SHA-256, and that every altered byte is `state_damaged`
- [x] 3.3 Add `chut init` with every scenario of SES-24, including stops at each step; verify that its output holds only the fingerprint, and describe `init`, the state directory and the risks of unencrypted state in the README

## 4. Helper process

- [x] 4.1 Read JSON lines and parse every command of API-3; verify the limit of 65536 bytes without buffering more, unknown, missing and mistyped fields, invalid UTF-8, and a last line cut short
- [x] 4.2 Start as in D6 and answer `hello`; verify API-2, `no_identity` without creating a file, and that a version mismatch touches nothing
- [x] 4.3 Add `pin` and roles; verify SES-2, SES-3, API-11, a refused own fingerprint, a damaged pin file, and a process stopped at each step of saving
- [x] 4.4 Add `status`, `shutdown`, end of input and the refusals for commands that need a session; verify API-5 to API-7 and API-10, and that no input produces a `send_line`

## 5. Failures

- [x] 5.1 Add `unclean_stop` and `session_lost` (D7, ERR-10); verify both after a kill, neither after a clean stop, and that `session_lost` is reported once
- [x] 5.2 Handle failed saves, failed output and panics; verify `save_failed` with the old pin intact, `internal` without the panic text, and exit codes other than zero after fatal errors
- [x] 5.3 Verify that the seed appears in no output of any test run, in raw, hexadecimal or base64 form, and that every row of D11 has a passing test
- [x] 5.4 Verify `./check.sh` in a clean copy with only the jar and the fetched crates added

## Workflow follow-up

- If a test shows that a spec or the design is wrong: stop, show it, and decide with the user.
- Archive the change after the user's review.
