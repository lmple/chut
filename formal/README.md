# Model of the chut session

A TLA+ model of the session state machine in
`openspec/specs/session-lifecycle/`. It models our state machine and treats MLS
as ideal, so it says nothing about the secrecy of MLS. What it leaves out, and why
it is built this way, is in D9 to D11 of
`openspec/changes/archive/2026-12-23-session-protocol/design.md`. Expiry and the repeated
start command are in D9 and D11 of
`openspec/changes/archive/2026-12-23-session-start/design.md`, and the chat queue in D9 of
`openspec/changes/archive/2026-12-24-chat/design.md`. What this model has to do with key updates
in the code is in D9 of `openspec/changes/archive/2026-12-24-key-updates/design.md`.

| File | Content |
|---|---|
| `Session.tla` | The state machine, the attacker, crashes, state loss, and the safety properties |
| `SessionLive.tla` | The same with a channel that loses messages, fairness, and `Convergence` |
| `*.cfg` | The real model: every property must hold |
| `broken/*.cfg` | One deliberate defect each: TLC must find the named property violated |
| `reach/*.cfg` | Interesting states: TLC must show that each can be reached |
| `probe/` | A tiny model that tests TLC and `check.sh`, not chut |

`./check.sh` runs all of them.

## Results

TLC v1.8.0, 16 workers on an Intel Core Ultra 7 265H, 2026-12-23 and 2026-12-24. TLC explored
every state within the bounds and found no violation. Starts are per user; the
other bounds are totals for both sides. "Repairs" are offers and Welcomes that expire
or are replaced by a repeated start. Depth and time vary a
little between runs, because several workers search at once.

Safety, all with `MaxForged` 2, and `MaxQueue` 1:

| Configuration | Starts | Chats | Updates | Crashes | State losses | Repairs | Distinct states | Depth | Time |
|---|---|---|---|---|---|---|---|---|---|
| `Session.cfg` | 2 | 2 | 2 | 0 | 0 | 0 | 4,818,560 | 43 | 102 s |
| `SessionStarts.cfg` | 3 | 1 | 1 | 0 | 0 | 0 | 189,825 | 40 | 4 s |
| `SessionCrash.cfg` | 1 | 2 | 2 | 2 | 0 | 0 | 1,298,264 | 36 | 33 s |
| `SessionLoss.cfg` | 2 | 1 | 2 | 1 | 1 | 0 | 8,066,230 | 44 | 136 s |
| `SessionLosses.cfg` | 3 | 0 | 1 | 0 | 2 | 0 | 3,336,778 | 48 | 51 s |
| `SessionExpiry.cfg` | 2 | 0 | 2 | 0 | 0 | 2 | 2,603,947 | 43 | 56 s |
| `SessionExpiryChat.cfg` | 2 | 2 | 1 | 0 | 0 | 1 | 3,658,532 | 39 | 98 s |
| `SessionExpiryFaults.cfg` | 2 | 0 | 1 | 1 | 1 | 1 | 688,682 | 38 | 26 s |
| `SessionUpdates.cfg` | 1 | 2 | 3 | 0 | 0 | 0 | 2,246,874 | 42 | 74 s |
| `SessionUpdatesCrash.cfg` | 1 | 1 | 3 | 2 | 0 | 0 | 1,302,090 | 40 | 29 s |
| by hand | 2 | 1 | 1 | 1 | 1 | 1 | 9,144,386 | 42 | 249 s |
| by hand | 1 | 2 | 3 | 1 | 0 | 0 | 11,004,652 | 43 | 434 s |
| by hand | 1 | 0 | 4 | 0 | 0 | 0 | 59,908 | 41 | 3 s |

The runs by hand are `SessionExpiryFaults.cfg` with `MaxChats` 1, and `SessionUpdates.cfg` with
`MaxCrashes` 1, and with `MaxChats` 0 and `MaxRekeys` 4.

Properties: `TypeOK`, `NoPlaintextOnWire` (INV-1), `ConsentBeforeInstall` and
`PinnedPeerOnly` (INV-2), `PersistBeforeSend` and `NoKeyReuse` (INV-3),
`AuthBeforeChange` (INV-4), `AtMostOnce` and `BoundedBuffers` (INV-5),
`NoStrandedChat`, `OnlyACommits`, `SameEpochSameState`, `EpochLead`, `ControlMatchesState`.

Liveness (`Convergence`), without chat or invented messages; the attacker still
replays everything:

| Configuration | Starts | Unneeded starts | Updates | Crashes | State losses | Repairs | Distinct states | Depth | Time |
|---|---|---|---|---|---|---|---|---|---|
| `LiveUpdate.cfg` | 2 | 0 | 2 | 2 | 0 | 0 | 61,222 | 29 | 9 s |
| `LiveLoss.cfg` | 4 | 0 | 1 | 1 | 1 | 0 | 112,960 | 32 | 14 s |
| `LiveLosses.cfg` | 5 | 0 | 0 | 0 | 2 | 0 | 185,952 | 37 | 22 s |
| `LiveRestart.cfg` | 4 | 1 | 0 | 0 | 1 | 0 | 68,386 | 34 | 7 s |
| `LiveExpiry.cfg` | 4 | 0 | 0 | 0 | 0 | 2 | 95,590 | 32 | 12 s |
| `LiveExpiryLoss.cfg` | 4 | 0 | 0 | 0 | 1 | 1 | 273,678 | 36 | 33 s |
| `LiveExpiryUpdate.cfg` | 4 | 0 | 1 | 0 | 0 | 1 | 25,590 | 30 | 3 s |
| by hand | 2 | 0 | 3 | 2 | 0 | 0 | 796,454 | 36 | 188 s |
| by hand, before Repairs existed | 4 | 1 | 1 | 1 | 1 | 0 | 3,461,620 | 43 | 545 s |

The last two runs are not part of `check.sh` because of their length. To repeat them, set
`MaxRekeys` to 3 in a copy of `LiveUpdate.cfg`, and `MaxCrashes` and `MaxRekeys` to 1 in a copy
of `LiveRestart.cfg`.

## Fairness assumptions

`Convergence` holds only if:

- both helpers keep running, and keep sending what they have to send;
- crashes, state losses, updates and unneeded start commands stop at some point;
- offers and Welcomes stop expiring at some point;
- a message that is sent again and again arrives in the end;
- a user whose start command is needed runs it in the end. Sometimes only the
  other user can tell them, because their own helper still shows a session.

A server that blocks everything breaks the third one. It can stop the chat, but not
cause a wrong state.

## What remains unproven

- **Anything beyond the bounds.** This is exhaustive checking of small cases, not a
  proof. Three updates in one session are covered, but not together with a second session, an
  expiry or lost state. A fault that needs that, or five updates, would be missed.
- **All cryptography**, including that OpenMLS behaves as the model assumes.
- **Atomic saves.** The model assumes them; the code has to provide them.
- **Not modelled:** when an update is due, what an update may change, IRC lines and their order, sequence numbers and gaps of chat, the
  window of accepted messages, padding, a new pin, fragments and reassembly, dates and throttling (an
  offer or Welcome may expire, or be replaced, at any moment), the JSON protocol, the PSK,
  the suite, group membership, limits on message counters,
  file permissions and logs (INV-6), a crash between saving and showing a received
  message, clocks that go backwards, and restored backups.
- **Chat delivery.** Chat is best-effort, and nothing here shows that queued chat
  is sent in the end.
- **That the code matches the model.** Each requirement also gets a Rust test.
