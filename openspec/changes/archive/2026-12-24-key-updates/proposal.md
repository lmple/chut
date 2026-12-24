# Proposal

## Why

A session keeps the same key material for its whole life. Someone who copies it once could
follow the session from then on. This change replaces the keys while the session goes on,
as the protocol design has planned from the beginning.

## What Changes

- `rekey` works. If B's user runs it, both sides get new keys. If A's user runs it, A's keys
  are replaced.
- B's helper starts an update by itself once a day, but only when chat has just paused and
  the peer has written within the last hour. If the peer is away, nothing starts by itself.
- Both users are told when an update is complete.
- Chat waits while keys are replaced, and is sent with the new keys. A message that is half
  sent is finished first.
- An unanswered update is sent again until it is confirmed, also after a crash or a restart.
  It cannot be cancelled. Running `start` sets it aside, and it goes on if the start expires.
- After more than 1000 lost messages in a row, chut suggests `rekey`. One user is enough.
- Each side checks that an update replaces keys and nothing else.
- **BREAKING:** a `session.db` from an earlier build is refused. After deleting it, both
  users must run start. Identity and pin stay valid.

Not in this change: the WeeChat script.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `session-lifecycle`: what an update may change, who can start one and when, when the daily
  update begins, how chat and updates follow each other, and what helps after too many lost
  messages.
- `helper-protocol`: the answers to `rekey`, and when `updated` is reported.

## Impact

- New: `src/schedule.rs`. Changed: `src/mls.rs`, `src/session.rs`, `src/session/saved.rs`,
  `src/store.rs`, `src/network.rs`, `src/helper.rs`, `src/protocol.rs`, their tests, `README.md`.
- No new dependency.
- The TLA+ model already contains updates. It gets two more checks before any code is written.
