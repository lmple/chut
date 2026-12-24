# Design

## Context

See proposal.md for the motivation. The protocol was settled in `2026-12-23-session-protocol`:
B proposes, A commits and applies its commit when it creates it, and B confirms. The model
contains updates since then. The code builds on `2026-12-24-chat`: one transaction per command
or message, chat encrypted only when its turn has come, and an outbox that is given the time.

Measured with openmls 0.10.0 in a scratch test:

| Message | Bytes | Lines with the longest prefix and a nick of 9 characters |
|---|---|---|
| Update proposal | 1534 | 6 |
| Commit with B's update | 4094 | 16 |
| Commit of A alone | 4030 | 16 |

- While its proposal waits, B can decrypt but not encrypt.
- After the commit, late chat of the epoch before is accepted, and of two epochs before refused.
- If A commits on its own while B's proposal is on its way, B can apply that commit, and
  OpenMLS then forgets the proposal.
- An update ends the state in which more than 1000 messages were lost, in both directions.
- **OpenMLS lets A apply a commit of B.** In its source, nothing compares the signature key in
  an update with the one before either. Both checks have to be ours.

## Goals / Non-Goals

**Goals:** new keys on both sides without a new session, by command or once a day; the same
end after loss, replay, crossing messages and crashes; no chat lost because of an update.

**Non-Goals:** the script; updating while the peer is away; cancelling; new identities or
members; a limit on the age of keys.

## Decisions

### D1. Modules

| Module | New |
|---|---|
| `mls` | Make a proposal, answer it, commit alone, apply a commit; the checks of D4; the kind and epoch of an encrypted message |
| `schedule` | When the daily update is due. No I/O, no clock |
| `session` | The rules: who may start an update and when, what is saved, what confirms it |
| `helper` | Asks the schedule, and tells it when chat was sent or received |

### D2. The way of an update

```
      B                                             A
rekey, or due
make proposal, save  --- update proposal --->  check, commit, apply, save
check, apply, ack, save  <----- commit ------  (now one epoch ahead)
"updated"            --- acknowledgement --->  "updated"
```

With `rekey` on A the first line is missing. Everything in one box is one transaction.

- A applies its commit at once, so it cannot send anything that B could read before B has the
  commit. That is why its chat waits (D4 of the protocol design).
- A message confirms A's commit only if it was made in the new epoch: an acknowledgement, chat,
  or another proposal. Late chat of the old epoch does not.
- If the commit does not contain B's waiting proposal, B makes a new one in the new epoch, in
  the same transaction and after the acknowledgement, because B cannot encrypt afterwards.

### D3. What is saved
Two new columns in the row of the session, and the schema version becomes 4:

| Column | Content |
|---|---|
| `rekeying` | The exact bytes of the waiting proposal or commit of the current session |
| `rekeyed` | When B's keys were last replaced, or when the session was installed |

The offer or Welcome stays in its own column. So "set aside by start" (SES-26) needs no
copying: while a start is open the offer or Welcome is sent, otherwise what is in `rekeying`.
A new session empties it. An update has no date and never expires.

At the start the helper also checks that B's group has a waiting proposal exactly if the column
is filled. Version 3 is refused with a hint like the versions before.

*Alternative:* one column for whatever is sent, and one for what is set aside, as in the model.
Then every start and expiry would have to move it.

### D4. What an update may change
Checked before it is applied. If a check fails, the whole transaction is rolled back, also the
key that decrypted the message.

- **A, for a proposal:** it is an update, it comes from B, and B's new leaf has the pinned
  signature key and the same credential, capabilities and extensions.
- **B, for a commit:** it comes from A and has new keys for A, whose leaf is checked in the same
  way. It contains no proposal, or only B's own waiting update. The extensions of the group are
  unchanged.
- **A, for a commit:** always refused, before decryption.

Two things need no check of ours, because OpenMLS already refuses the opposite: a commit without a
proposal has new keys for its author, and it contains no update of its author.

### D5. Messages that are normal, but too late
A proposal is repeated until B has the commit, and it can cross with a commit of A. So
proposals and commits of an epoch that is over arrive in ordinary use, and are dropped without
a report (SES-18). The kind and the epoch are readable without decryption. Anyone can forge
them, but only make the helper drop the forged message. While a start is open, control messages
of the old session are dropped in the same way (SES-11). So is a proposal in a new session that A
has not confirmed yet: B repeats it, and its acknowledgement comes first.

The commit that B accepted last is recognised by its hash, as the Welcome is, and answered with
the stored acknowledgement at most once every 10 seconds (SES-17).

### D6. Chat around an update
- The outbox already finishes one message before the next, so a half-sent message goes first
  (SES-29).
- `chat_state` says that chat is held back while an update waits. The reason of `queued` names
  the update and not a start.
- Sequence numbers belong to the session and go on over an update. The window and the limit of
  1000 begin again in each epoch, because OpenMLS counts per epoch.
- If chat confirms A's commit, `updated` and `session` come before that chat.

### D7. When the daily update is due
All of this must be true on B: a session, no start and no update open, IRC connected, no chat
waiting or half sent, and

| Condition | Measured with |
|---|---|
| `rekeyed` is 24 hours ago, or lies in the future | The date, because the helper may have been off |
| The last chat, sent or received, is 5 minutes ago | The steady clock, in memory |
| The last chat from the peer is at most 1 hour ago | The steady clock, in memory |

The helper wakes up at the earliest moment at which it can become true, and never only to look.
Only chat that was decrypted counts, so nobody else can start an update. A server can hold a
message back and so choose the moment, but gains nothing from that.

A commit of A alone does not count, because B's keys stay the same.

*Alternative:* without the last condition the keys would also be replaced on quiet days. But if
the peer is away, B's chat would wait for as long, and 6 lines would be sent every 10 minutes.

### D8. More than 1000 lost
The report now suggests `rekey` instead of a new session. It works for either user, because
proposals and commits do not use the keys that were skipped.

### D9. Changes to the model
The model has updates, crossing, loss, crashes, setting aside and expiry. New are:

- a defect in which late chat of the old epoch confirms A's commit (D2). `EpochLead` must fail;
- a reachability check that a commit of A that was set aside goes on after the start expired.
  So far this is only shown for B's proposal. Here the start commands of both sides have to
  expire, because B refuses commits while its own is open;
- `SessionUpdates.cfg` and `SessionUpdatesCrash.cfg` with three updates in one session, which
  `formal/README.md` named as not covered: one with two chat messages, one with one chat message
  and two crashes. All bounds, also of larger runs by hand, are in that file.

The model keeps two variables where the code has the two columns of D3. They hold the same: the
one that is sent, and the one that is set aside.

**Left out of the model:** the schedule, dates, IRC lines and their order, the content of updates
beyond their number (D4), and the silent dropping of D5, which changes nothing.

### D10. How each requirement is checked

| Requirement | TLA+ | Rust, in this change |
|---|---|---|
| SES-11, SES-26 | `Convergence`, reachability | start during an update on either side; the update goes on after an expiry and ends with a new session |
| SES-12 | `OnlyACommits` | every scenario, with messages that OpenMLS makes and chut would not |
| SES-13 | `EpochLead`, `SameEpochSameState` | every scenario; keys before and after compared on both sides |
| SES-14 | - | every condition just met and just missed; no wake-up without a reason |
| SES-15, SES-29 | `BoundedBuffers` | order of the lines; numbers over an update |
| SES-16, SES-17 | `Convergence` | same bytes after a restart; a commit replayed 1000 times |
| SES-18 | `SameEpochSameState`, reachability | crossing on both sides |
| SES-19 | `AtMostOnce` | late chat of one and of two epochs before; replay over an update; 1001 lost and then an update |
| SES-21, SES-22 | `PersistBeforeSend`, `NoKeyReuse`, `AuthBeforeChange` | either side killed at every changed row, commit and line of an update; database compared after every rejection |
| API-5, API-12 | - | events of two running helpers |
| API-8, ERR-7 | - | search of all output for the keys of every epoch |
| ERR-5, ERR-9 | - | flood of old, changed and repeated updates and commits |

**Broken variants:** each check of D4, each condition of D7, saving before sending, the epoch of
a confirmation, and dropping without a report are removed once to see that a test fails.

## Risks / Trade-offs

- [On days without chat from the peer the keys stay the same] -> the user decided so; `rekey`
  works at any time; stated in the README.
- [The keys of the epoch before are kept until the next update, now perhaps for weeks] -> they
  can only decrypt chat of that epoch that has not arrived; needed for late chat (SES-19).
- [The steady clock stands still while B's computer sleeps, so the peer can count as present for
  longer than an hour] -> then the update perhaps begins without the peer, and chat waits until
  they are back, as with `rekey`.
- [A server that drops the commit stops chat on both sides] -> it can always stop chat; both
  users see `unconfirmed`, and nothing is sent unencrypted.
- [If the peer goes away in the middle of an update, chat waits until they are back] -> it
  would not have arrived either; it waits only in memory.
- [An update takes 28 seconds at the normal pace, without the delay of the network] -> it begins in a pause, and chat
  entered meanwhile waits.
- [Someone who changes the state, or still has access to it, also gets the new keys] ->
  compromised endpoints are out of scope; an update helps after a copy was stolen once.
