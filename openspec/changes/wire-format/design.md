# Design

## Context

See proposal.md for the motivation. The helper now reads one command, saves, answers
and waits for the next one: it can do nothing at a given time. The specs of the wire
format are complete, but writing this design showed four gaps, which the spec delta
closes:

- After a contradiction, WIRE-5 dropped both the partial message and the new frame. If
  a message is sent again in lines of another length, that loses its first line. Chat
  is never resent, so it would be lost for good.
- WIRE-8 did not say where the pace is set. An interval of 20 seconds would let a
  partial message expire (WIRE-6) before a resend can complete it.
- API-3 had no way to say that the prefix length is unknown, although WIRE-2 needs it.
- One payload could be spelled in several ways, and a frame could be far longer than an
  IRC line.

## Goals / Non-Goals

**Goals:** no received text can crash the helper, make it hold more than a fixed
amount of memory, or stop a message that is resent without interference; all timing can
be tested without waiting.

**Non-Goals:** authentication, which is the job of MLS; saving the control message,
which comes with `session-start`; telling users about lines lost on the way.

## Decisions

### D1. Four parts without input, output or a clock

```
 irc_line --> frame --> reassembly --> message (later: MLS)
                |            |
                +---> reports (limited) --> error

 message (later: MLS) --> outbox --> frame --> send_line
```

| Module | Does |
|---|---|
| `frame` | parses one line; splits a message into lines |
| `reassembly` | keeps partial messages and returns complete ones |
| `outbox` | decides which line is sent when, and what is resent |
| `reports` | limits reports caused by the network |

`network` connects them, turns what they say into events, and knows when the next one is
due. The loop talks only to `network`.

Each is a plain value whose functions are given the current time. So tests use a made-up
clock, and hours pass in milliseconds. *Alternative:* reading the clock inside, which
would need waiting or a global fake clock.

### D2. The loop: one thread reads, one decides
A thread reads lines from stdin and passes them on through a small bounded channel. The
main thread waits for the next command or the next deadline, whichever comes first, and
alone owns state and output. "Save, then send" therefore stays in one place.
*Alternative:* an async runtime, a large dependency for one input and a few timers.

A panic while reading now happens in the other thread. The reader always says why it
ends, so a channel that closes without a reason is reported as `internal`. After a fatal
error the program exits without waiting for the reader, which may be blocked.

### D3. Frames
Each frame encodes its own bytes, so it can be checked when it arrives. Every frame but
the last holds as many bytes as fit if index and count have two digits. Up to 3
characters stay unused in the others, for a much simpler calculation. With the longest
prefix and a nick of 9 characters that is 265 bytes, and so almost 17 kB in 64 frames.

- Anything that starts with `chut` and a digit is a frame. If the number before the first
  colon is not 1, the code is `unsupported_version`; everything else that does not match is
  `bad_frame`.
- The text of `send_line` is a type that only `frame` can create. Nothing else can then
  be sent to IRC by mistake (API-6, INV-1).
- The message ID uses `sha2`, which the program already has.

### D4. Reassembly
A partial message is found by its id. A frame that contradicts it replaces it. Two
undisturbed passes then always complete a message: the first removes every forged
fragment, and the second fills what was dropped with it.

- A complete message whose hash differs from its id is dropped and reported as
  `bad_frame`.
- A complete message is returned each time it is completed. Later changes need that to
  recognise a repeated commit (SES-17); rejecting replays is the job of MLS.
- Partial messages that expire or are evicted are not reported: the sender resends
  control messages, and lost chat shows up as a gap.
- Expired messages are removed when the next frame arrives. No timer is needed, because
  the limit on their number holds at any time.
- A message that completes at once, such as one in a single frame, evicts nothing.
- At most 4 messages of 64 frames are held, and a frame of 512 bytes carries less than
  400, so about 100 kB in all.

### D5. Outbox
A queue of messages, and one slot for the control message that waits for confirmation.

- **Pace:** the outbox may send `burst` lines, and regains one every `interval`. This also
  holds across reconnects.
- **Order:** a message is sent completely before the next one starts. A message that is
  already waiting is not queued a second time.
- **Resend:** 30 seconds after the last line of the control message, then 60, 120, 240,
  480, and 600 from then on. A reconnect sends it at once and starts again at 30.
- **Unconfirmed:** when the 6th attempt is about to start, the outbox says so once per
  message. Reconnects do not reset the count.
- **Confirmed:** the message is removed, even while its lines are being sent.
- **Interrupted:** after a disconnect, or an `irc_state` that changes the line length, the
  message being sent starts again at its first line, split for the new length. A new nick
  of the same length does not matter.
- **Attempts** are counted when a message starts, so that an unstable connection, which
  never lets it finish, is noticed too.
- **Does not fit:** a message that needs more than 64 lines is never cut. The outbox
  reports it. A control message then waits for an `irc_state` with more room.

Time spent suspended does not count, because the clock used stands still. IRC then
reconnects, which triggers a resend anyway.

### D6. Why at most 10 seconds per line
The worst case: of a 64-line message only the first line arrives, and the second line
only with the resend. At 10 seconds per line, 63 lines take 630 seconds, the longest wait
is 600, and the second line of the resend follows within 20: about 21 minutes. A partial
message is kept for 30. At 20 seconds per line it would be over 31 minutes. A test
computes this with the real code. The interval is in whole seconds, and the burst at
most 20 lines: larger values are more likely a mistake than a server's limit.

### D7. Limited reports
The first report of a code is shown at once. Further ones within a minute are only
counted, and at the end of that minute one report gives the count. That report starts
the next minute, so there is never more than one per code and minute. This applies to
`bad_frame`, `unsupported_version` and `unknown_session`, which anyone on the network can
cause. Reports never contain the received text, only its length.

### D8. `irc_state` and `irc_line` for now
`irc_state` sets whether lines may be sent, and how long they may be. If less than 64
payload characters are left, the helper reports `refused` and sends nothing until the
next `irc_state`. A complete message is reported as `unknown_session`: there is no session
to read it with. `start`, `rekey` and `send_chat` stay refused.

Nothing fills the outbox yet. It is still connected to the loop, and tested there with a
message put in by the test, so that `session-start` changes only what goes in. Until
then no test can notice if the program ignored `--burst` and `--interval` after reading
them, so `session-start` has to test that.

### D9. Dependencies

| Crate | Version | Why |
|---|---|---|
| `base64ct` | 1.8.3 | Encoding of payload and id. Already in `Cargo.lock` through the test dependencies, and has no dependencies itself. *Alternative:* writing it ourselves, for no gain |
| `proptest` | 1.12.0 | Tests only, without its default features. Random input, reduced to the smallest failing case. Adds `rand_xorshift`, `unarray` and `core_detect` to `Cargo.lock`. *Alternative:* our own random loop, which cannot reduce a failure |

Cases that failed once are saved in `proptest-regressions/`, committed, and tried first
in every later run.

### D10. How each requirement is checked

The TLA+ model does not change. It treats a message as arriving whole or not at all, and
abstracts away frames, IDs, sizes, time, pace and the JSON protocol. It assumes that a
message that is sent again and again arrives in the end (`Convergence`); the random
channel test checks that for the code.

| Requirement | TLA+ | Rust, in this change | Left for later |
|---|---|---|---|
| WIRE-1, WIRE-3 | - | random messages split and rebuilt; forged and odd frames | that payloads are MLS |
| WIRE-2 | - | random prefix and target: never over 512 bytes, and no room wasted | - |
| WIRE-4 | - | the limit of 64 frames | 4096 bytes of chat |
| WIRE-5, WIRE-6 | - | random order, copies, losses and forgeries; limits; expiry | - |
| WIRE-7 | - | random text and slightly changed frames | - |
| WIRE-8 | - | random queues with a made-up clock; arguments of the program | - |
| WIRE-9 | `Convergence` | times of every attempt; two outboxes over a bad channel | saving across restarts |
| WIRE-10 | - | - | all |
| API-3 | - | `irc_state` and `irc_line` in the running helper | `start`, `rekey`, `send_chat` |
| API-6 | `NoPlaintextOnWire` | only `frame` can create the text of `send_line` | - |
| ERR-2, ERR-5 | - | the codes above; 1000 forged lines give one report and a count | other codes |
| ERR-7 | - | no received text in any report | - |
| ERR-9 | - | random lines and commands to the parts and to the running helper | random MLS messages |

**Broken variants:** each safeguard is removed once to see that a test notices. The
random channel test is also run without resending, and must then fail.

**Confirmations must be short.** They are sent once per received control message. In the
random channel, confirmations of up to 15 lines still arrived in the end, but could take
days when 44% of the lines were lost. Confirmations of one line do not have that
problem, so `session-start` has to keep the acknowledgement (SES-17) within one line.

## Risks / Trade-offs

- [Random tests can miss a case, and differ from run to run] -> failures are saved, the
  scenarios of the specs also have fixed tests, and `PROPTEST_CASES` runs more cases by
  hand. `cargo-fuzz` could be added later as a separate tool.
- [A server can always stop messages, for example by forging a fragment in every pass, or
  by evicting partial messages] -> accepted: it could as well drop everything. Nothing
  wrong is ever accepted, and after 5 attempts the user is told.
- [The outbox is not used by the program yet] -> tested in the loop, and
  `session-start` follows next.
- [A second thread] -> it only reads and passes lines on, and shares no state.
- [The real limits of the user's IRC server are unknown] -> the defaults are careful, and
  the pace can be changed. Check it on the real server once there is chat.
