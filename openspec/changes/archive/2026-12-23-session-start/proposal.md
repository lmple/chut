# Proposal

## Why

The helper has an identity, a pin and a tested way to carry messages, but nothing to
say. This change lets two pinned peers create one MLS session, the base for chat and
key updates. It is the first code that handles session keys, so it is kept apart from
both.

## What Changes

- `start` works. B sends an offer, A answers with a Welcome, B confirms with an encrypted
  acknowledgement. Only then does A replace its old session.
- Both users must run `start`. An offer that arrives earlier is announced and kept, and
  answered as soon as A's user agrees.
- Offers and Welcomes are saved before they are sent, resent until confirmed, and
  resumed after a restart.
- An optional PSK from the file `psk` in the state directory.
- Limits on dates: 1 hour of difference between the clocks, and expiry after 12 weeks.
- `start` can be repeated to get out of two dead ends that the specs left: a PSK that was
  corrected on A's side, and an offer or Welcome made while the clock was wrong.
- The session database gets a checksum. A changed value is reported as damage.
- Pinning another fingerprint deletes the session.
- **BREAKING:** a `session.db` from an earlier build is refused. It holds nothing yet, so it
  can be deleted. Identity and pin stay valid.

Not in this change: chat, key updates, the WeeChat script. `send_chat` and `rekey` stay
refused, and a session is not useful by itself yet.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `session-lifecycle`: when an offer or Welcome expires, what repeating `start` does, how
  wrong clocks are handled, what happens to a waiting update when `start` is run, and the
  form of the PSK file.
- `helper-protocol`: `offer` also says when the offer was made; what `epoch` means while a
  session is being replaced.
- `error-handling`: the code `expired`; a changed value in the saved session is damage.

## Impact

- New: `src/mls.rs`, `src/session.rs`, `src/psk.rs`, `src/hex.rs` and tests. Changed: `src/store.rs`,
  `src/helper.rs`, `src/network.rs`, `src/reports.rs`, `src/protocol.rs`, `src/error.rs`,
  `src/pin.rs`, `Cargo.toml`, `README.md`.
- Dependencies: `openmls`, `openmls_libcrux_crypto`, `openmls_basic_credential` and
  `openmls_sqlite_storage` move from the tests into the program, which is then built from
  172 crates instead of 48. `Cargo.lock` does not change.
- The TLA+ model gets expiry and the repeated `start`, and is checked before any code is
  written.
