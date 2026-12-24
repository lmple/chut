# Proposal

## Why

Two pinned peers can create a session, but not say anything in it. This change makes the
session useful: it sends, receives and shows encrypted chat, and tells the user when a
message was lost.

## What Changes

- `send_chat` works. The text is encrypted, saved as used, and then sent.
- Received chat is shown once, also after a restart or a replay.
- Chat that cannot be sent yet waits in memory, at most 50 messages: while a session is
  being started, while IRC is disconnected, and while earlier lines are being sent. It is
  encrypted only when its turn has come, so it goes into the session that exists then.
- A message that is half sent when `start` is run is finished first.
- Lost messages are reported at once with their number. One that still arrives is shown
  and marked as late.
- After more than 1000 lost messages in a row, the user is told that both must run start.
- Encrypted messages are padded to steps of 64 bytes, so that short answers look alike.
- **BREAKING:** a `session.db` from an earlier build is refused. After deleting it, both
  users must run start. Identity and pin stay valid.

Not in this change: key updates, so `rekey` stays refused; the WeeChat script; sending lost
chat again.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `session-lifecycle`: when chat waits and what happens to it if its session never comes,
  how a half-sent message ends, how gaps are reported, and what the user is told after too
  many lost messages.
- `helper-protocol`: when `queued` is reported, and what `chat_paused` does not say.
- `wire-format`: refusing chat that needs too many lines, the exact content, and padding.

## Impact

- New: `src/chat.rs` and tests. Changed: `src/mls.rs`, `src/session.rs`,
  `src/session/saved.rs`, `src/store.rs`, `src/outbox.rs`, `src/network.rs`,
  `src/helper.rs`, `src/protocol.rs`, their tests, `README.md`.
- No new dependency.
- The TLA+ model is changed and checked before any code is written.
