# Proposal

## Why

Everything chut says travels in IRC lines that a hostile server can lose, reorder,
repeat, forge or cut. The code that splits, rebuilds, paces and resends messages
reads that input before anything is authenticated. Building it alone, without keys
or OpenMLS, lets it be tested with random hostile input and reviewed by itself
before sessions depend on it.

## What Changes

- Frames: splitting a message into lines that fit, and strict parsing of received
  lines.
- Reassembly within fixed limits, with the check of the message ID.
- An outbox that paces lines, sends messages in order, and resends an unconfirmed
  control message.
- The helper reads `irc_state` and `irc_line`, and acts on timers, not only on input.
  A received message is rebuilt and then reported as `unknown_session`, because there
  are no sessions yet.
- Reports caused by the network are limited to one per code per minute, with a count.
- `chut helper --burst LINES --interval SECONDS` sets the pace.
- Random tests, including two sides over a channel that loses, reorders, repeats and
  forges lines.

Not in this change: sessions, chat and its size limit, key updates, OpenMLS, the
WeeChat script. The outbox is part of the helper, but nothing fills it yet, so the
helper still never emits `send_line`.

## Capabilities

### New Capabilities

None.

### Modified Capabilities

- `wire-format`: how each payload is encoded; what the prefix length includes; the
  longest frame accepted; what happens to a partial message when a frame contradicts
  it; where the pace is set and its limits; messages interrupted by a disconnect.
- `helper-protocol`: `prefix_len` is null while the script does not know it.

## Impact

- New: `src/frame.rs`, `src/reassembly.rs`, `src/outbox.rs`, `src/reports.rs` and tests.
  Changed: `src/helper.rs`, `src/protocol.rs`, `src/error.rs`, `src/main.rs`, `src/lib.rs`,
  `README.md`.
- Dependencies: `base64ct` in the program, which `Cargo.lock` already has, and `proptest`
  in tests only.
- The TLA+ model does not change.
