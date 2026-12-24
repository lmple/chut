# Design

## Context

See proposal.md for the motivation. The rules come from the protocol design
(`2026-12-23-session-protocol`), and the code builds on `2026-12-23-session-start`: one
transaction per command or message, groups never kept in memory, and an outbox that is
given the time.

Read in the source of openmls 0.10.0:

- **Late messages:** a group with the setting 64 accepts messages only up to 63 behind the
  newest, because the newest takes one of the 64 places. SES-19 asks for 64, so the present
  setting is wrong by one. No test covered it, since there was no chat.
- **Skipping:** a message is refused if it skips more than 1000. The refusal has its own
  error. The number it is based on is encrypted and authenticated, so nobody else can
  cause this refusal with an invented message.
- **Padding:** `padding_size` fills the encrypted part, including its signature and
  authentication tag, up to a multiple. It is part of the settings saved with each group.

## Goals / Non-Goals

**Goals:** chat in both directions over a bad channel, never shown twice, never sent
unencrypted, with every loss that can be noticed reported; key updates can be added
without changing the queue.

**Non-Goals:** key updates; sending lost chat again; receipts; saving chat on disk;
display in WeeChat.

## Decisions

### D1. Modules

| Module | New |
|---|---|
| `chat` | The queue: what waits, its limit, and which status each message has reported. No I/O, no clock |
| `mls` | The content of messages, padding, the window, and the error for too many lost messages |
| `session` | `send`: number, encrypt and save one text. `receive`: chat, gaps and late messages |
| `outbox` | Knows which chat message its lines belong to, and says when the last one was handed over |
| `helper` | Moves one message at a time from the queue to the outbox |

### D2. The way of a sent message

```
send_chat --> checks --> queue --> encrypt + save --> outbox --> send_line ... --> sent
                 |         |              |
                 +---------+--- refused --+
```

The helper takes the next message from the queue only if there is a session, no start or
control message holds chat back, IRC is connected, the outbox has nothing else to send,
and the pace allows a line now. So at most one encrypted chat message waits at any time,
and its first line leaves at once (SES-15).

The status `queued` follows if the message is not completely handed over in the same step.
Its reason names what it waits for: the start of a session, IRC, or earlier lines.

*Alternative:* encrypting as soon as the user enters it. If a session is replaced, all
that waits would be lost with the old one.

### D3. What is refused
- **At once:** no session and no open start; empty text or more than 4096 bytes; 50
  messages wait already.
- **When its turn comes:** too many lines, or OpenMLS cannot encrypt it. The transaction is
  rolled back, so neither a key nor a number is used up. The second case also gives an
  `error` with the code `refused` (ERR-1). An error of the database is `save_failed` as
  before, and ends the helper. OpenMLS reports a failed write while it encrypts only as an
  internal error of its own, so that one also counts as `save_failed` (ERR-4).
- **Later:** a line becomes shorter while a message is half sent, for example after a
  longer nick, so that it needs more than 64 lines. It is refused then, and the peer sees a gap.

### D4. start, a new pin and expiry
- **start:** the outbox already sends one message after another, so a half-sent message is
  finished before the offer or Welcome (SES-11). The peer gets it while it still has the old
  session, unless the network changes the order.
- **New pin:** the queue and the outbox are emptied before anything else is sent, and each
  message is reported as refused (SES-28). The session rules therefore return a new effect
  that means "drop everything", not only "stop the control message".
- **Expiry:** if no session is left, the queue is refused. Otherwise it is sent in the old one.

### D5. Content and size

| Byte | Acknowledgement | Chat |
|---|---|---|
| 1 | 1 | 2 |
| 2 to 9 | - | Sequence number, most significant byte first |
| 10 and later | - | Text, 1 to 4096 bytes of UTF-8 |

Measured by a test:

| Text | Message | Lines with the longest prefix and a nick of 9 characters |
|---|---|---|
| Acknowledgement, or up to 36 bytes | 190 bytes | 1 |
| Up to 99 bytes | 254 bytes | 1 |
| 4096 bytes | 4286 bytes | 17 |

*Alternatives:* steps of 128 bytes hide more, but ordinary texts would need two lines.
Filling each line exactly would need padding of our own, and the length of a line changes
with nick and server.

### D6. What is saved
Two columns in the row of the session: `chat_sent`, the number of the last message sent, and
`chat_received`, the highest number received. Both belong to `current` and become 0 when a
session is installed. Chat text is never saved.

The numbers are saved bit for bit as signed ones, because SQLite has no others. The peer
chooses its numbers, and none of them may make saving fail.

The schema version becomes 3. Version 2 is refused like version 1, without a conversion:
only test sessions exist, and their groups have the wrong window and no padding.

### D7. Receiving
After decryption, and in the same transaction, the number is compared with `chat_received`:

| Number | Result |
|---|---|
| The next one | Shown |
| Higher | `gap` with the count of skipped numbers, then shown |
| Lower | Shown as late. OpenMLS decrypts each message only once, so it cannot be a repeat |
| The same, or 0 | `rejected_message`: only a faulty peer can send it |

So no list of missing numbers is needed. The event follows after the commit (ERR-8). B's
first message in a new session confirms it even if it is chat, because the acknowledgement
may be lost or late. Chat does not replace the saved hash of the acknowledgement, so that
a repeated one is still recognised.

An invalid content uses up its key but changes nothing else, and the report gives its
length (ERR-7).

If chat confirms a new session, the `session` event comes before the chat.

### D8. More than 1000 lost
The refusal is `rejected_message` with its own text: too many messages were lost, new ones
cannot be read, and both must run start. It changes nothing and comes at most once a
minute (ERR-5). A key update will fix it too, once it exists.

### D9. Changes to the model
- `EnterChat` only queues, and `SendQueued` encrypts. So a start can come between the two
  at any time, as with a disconnected IRC.
- `Expire` empties the queue if no session is left. The new invariant `NoStrandedChat` says
  that chat is queued only while there is a session or an open start.
- A broken variant keeps the queue after an expiry. A new reachability check shows that
  chat queued in one session is shown in the next.
- The configurations with expiry have no chat, so `SessionExpiryChat.cfg` is new: chat,
  updates and one expiry together.

**Left out of the model:** IRC lines and their order, so "finish first" (SES-11) is tested
only in Rust; sequence numbers, gaps, the window and the limit of 1000; padding; a new pin.

### D10. How each requirement is checked

| Requirement | TLA+ | Rust, in this change | Left for later |
|---|---|---|---|
| SES-10 | `ConsentBeforeInstall` | chat as B's first message confirms the session | - |
| SES-11 | - | every scenario, by the order of the lines | updates |
| SES-15 | `BoundedBuffers` | every scenario; 50 and 51 messages | updates |
| SES-19 | `AtMostOnce` | replay before and after a restart; 65 and 66 reversed; 1000 and 1001 lost | the previous epoch |
| SES-20 | - | every scenario | - |
| SES-21, SES-22 | `PersistBeforeSend`, `NoKeyReuse`, `AuthBeforeChange` | killed at every changed row, commit and sent line; database compared after every rejection | updates |
| SES-23 | - | chat for a session that one side lost | - |
| SES-28 | `NoStrandedChat` | every scenario | - |
| API-4 to API-7 | `NoPlaintextOnWire` | events of two running helpers; every `send_chat` ends as sent or refused | `updating`; the script |
| API-8, ERR-7 | - | search of all output for keys, and for chat outside `chat`; search of the state directory for chat | - |
| WIRE-4, WIRE-10, WIRE-11 | - | limits; invalid content made with OpenMLS directly; measured lengths | - |
| ERR-1, ERR-4 | - | encryption or saving fails: nothing is sent | - |
| ERR-5, ERR-9 | - | flood of forged, changed and repeated chat | - |
| ERR-8 | `AtMostOnce` | killed between saving and showing | - |

**Broken variants:** the limits, the order of saving and sending, saving before showing,
each check of the content, and the refusals of D3 and D4 are removed once to see that a
test fails.

## Risks / Trade-offs

- [Queued chat may be sent hours later, when it no longer fits] -> the user decided so; each
  message is reported as queued with its reason.
- [`sent` does not mean delivered: lines are lost if IRC breaks right after them, or if the
  peer is away] -> the peer sees a gap; stated in the README.
- [Nobody notices that the last message was lost until another one arrives] -> stated in
  the README.
- [50 of the longest messages take almost half an hour at the normal pace] -> control messages
  go in between, and the pace can be changed.
- [After a crash, queued chat is gone] -> `unclean_stop`; the script will name the messages.
- [Received text can contain line breaks or control characters] -> the helper passes it on
  unchanged as JSON; the change for the script must handle it before showing it.
- [Padding hides little: times and the length of longer texts stay visible] -> metadata is
  out of scope; the README promises nothing more.
- [Entered text stays in memory until it is sent, and may be swapped to disk] -> compromised
  endpoints are out of scope.
