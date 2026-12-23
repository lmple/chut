# Design

## Context

See proposal.md for the motivation. Facts that shaped the design, checked on
2026-12-23 in the published source of openmls 0.10.0 and
openmls_libcrux_crypto 0.5.0, but not yet by running them:

- OpenMLS has no delivery service. Ordering, resending, confirmation and roles
  are ours.
- `create_message` fails while any proposal is pending, so B cannot send between
  its proposal and A's commit. If B clears the proposal and A already committed
  it, B can never process that commit.
- By default no past-epoch keys are kept.
- One operation makes several separate storage writes.
- Versions before 0.9.2 could advance the receive ratchet for a rejected message
  (GHSA-p276-g3f3-wwgh), which would break INV-4.

## Goals / Non-Goals

**Goals:** a state machine small enough to check exhaustively, and a check for
every requirement.

**Non-Goals:** proving anything about MLS or its primitives; the Rust module
structure; the script's commands and display; compatibility with other software.

## Decisions

### D1. Suite 0x0011 instead of 0x004D
Same KEM (X25519 + ML-KEM-768) and signatures. 0x004D is not in
draft-ietf-mls-pq-ciphersuites-08, and OpenMLS calls it legacy after changing its
key derivation in 0.5.0. 0x0011 is in the draft and in both OpenMLS providers, so
one can be tested against the other. *Alternative:* 0x0020 (ChaCha20, ML-DSA-44)
also gives post-quantum authentication, but adds about 2.4 KB per signature,
chat included.

### D2. Resend whole control messages; no fragment requests
The receiver keeps what it has, so each resend fills gaps. With 5% line loss a
20-line message is complete after one pass 36% of the time, after two about 95%.
*Alternative:* asking for missing fragments saves lines, but the request cannot be
authenticated before a session exists, and it adds states.

### D3. Confirmation is always an authenticated MLS message

```
 B                                   A
 |-- offer (KeyPackage) ------------>|   confirmed by the Welcome
 |<------------------- Welcome ------|   confirmed by B's first message
 |-- ack (encrypted) --------------->|   A installs the session
 |            ...chat...             |
 |-- update proposal --------------->|   confirmed by the commit
 |<-------------------- commit ------|   confirmed by B's message in epoch n+1
 |-- ack (encrypted) --------------->|
```

Each side has at most one unconfirmed control message, so the saved outbox has
one slot. A repeated acknowledgement is the same bytes again. A new one each time
would let a server that replays a commit use up B's message counters until A
rejects B's chat for skipping more than 1000 messages.

### D4. A applies its commit when it creates it
A saves the new epoch, the commit bytes and the previous epoch's keys together,
then sends. It sends no chat until B confirms, so B never has to buffer messages
from an epoch it has not reached, and A is at most one epoch ahead. *Alternative:*
apply on confirmation. A could not read the confirmation without the new keys.

### D5. Offers are ordered by a signed creation time
A cannot tell an old signed offer from a fresh one. If it answered whichever came
last, the server could alternate old offers and block a session forever. With
"newest wins", B's current offer is final once it arrives. A counter would not
survive B losing its state; a clock normally does. *Cost:* if B's clock is set
back, its offer is refused and reported until the clock has caught up.

### D6. No cancel command
Once a user has run start, chat in the old session is paused until the peer also
starts. Cancelling after a Welcome was sent could leave the two sides in different
sessions. Leaving it out keeps the state machine small.

### D7. Message ID is a hash of the message
A resend has the same ID without extra bookkeeping, and a forged fragment is
noticed before MLS parses anything. It reveals nothing beyond the ciphertext.

### D8. Identity and pin are stored apart from the session
Losing the session then needs only a new start. Losing the identity key needs a
new pin as well.

### D9. The model

`formal/Session.tla` holds the state machine and the safety properties.
`formal/SessionLive.tla` extends it with a lossy channel, fairness and liveness. A
`Bug` constant selects a deliberate defect ("none" in the real model).

- **State per peer:** saved state, memory, and lines computed but not yet sent.
  Handling an event saves; sending is a separate step. A crash can happen between
  them: it discards memory and unsent lines.
- **Safety network:** a set of every message ever sent, and nothing is removed.
  Any message can be delivered at any time, any number of times, or never. This
  covers loss, reordering, duplication and replay.
- **Attacker:** can also deliver forged messages of every kind. They fail
  authentication, because MLS is modelled as ideal.
- **Liveness network:** the copy on its way can be lost, and the message must then
  be sent again. The attacker can still replay everything.
- **Budgets:** chat messages, updates, starts, crashes and state losses are
  bounded by constants. `formal/README.md` records the values and state counts.

**Fairness for liveness:** both helpers keep taking enabled steps (weak
fairness); a message that is sent again and again is eventually delivered (strong
fairness); a user whose start is needed eventually runs it, told by the other user
if necessary; crashes and state losses are finite, which their budgets ensure.

**Abstracted away:** cryptography and secrecy; bytes, fragments, IDs and line
lengths (a message arrives whole or not at all); real time, timers, throttling
and the update schedule; the JSON protocol; PSK values; clocks going backwards;
restored backups; the peer's identity key changing; group membership and
extensions; the limits on message counters (SES-19); a crash between saving a
received message and showing it (ERR-8). Counters are small numbers.

### D10. Properties, broken variants and reachability

| Property | Checks | Broken variant |
|---|---|---|
| `NoPlaintextOnWire` | INV-1 | chat falls back to plaintext without a session |
| `ConsentBeforeInstall` | INV-2 | A answers an offer without its user |
| `PinnedPeerOnly` | INV-2 | A skips the pin check |
| `PersistBeforeSend` | INV-3 | send first, save afterwards |
| `NoKeyReuse` | INV-3 | the send counter is not saved |
| `AuthBeforeChange` | INV-4 | the receive counter moves before authentication |
| `AtMostOnce` | INV-5 | no replay check on chat |
| `BoundedBuffers` | INV-5 | no limit on queued chat |
| `SameEpochSameState` | same session and epoch imply the same group state | B also commits |
| `OnlyACommits` | role rule | B also commits |
| `EpochLead` | A is 0 or 1 epoch ahead of B | A commits before confirmation |
| `Convergence` | liveness: both reach the same session and epoch again | no resend; no repeated ack; any offer wins |

Reachability checks, each of which must succeed: a completed update; an update
completed after A crashed between saving and sending; crossed proposal and
commit; a replaced session after A, and after B, lost its state; an old offer
answered first and then replaced; a commit acknowledged twice; late chat shown
after an update.

`check.sh` treats a broken or reachability configuration as passed only if TLC
reports the expected property as violated. Any other failure is a failure.

### D11. How each requirement is checked

"Rust" means a test in the later Rust change.

| Requirement | TLA+ | Rust |
|---|---|---|
| SES-1, SES-2 | `PinnedPeerOnly` (SES-1) | yes |
| SES-3, SES-4, SES-9 | - | yes |
| SES-5, SES-23 | `ConsentBeforeInstall`, `Convergence` | yes |
| SES-6, SES-7 | `Convergence` | yes |
| SES-8 | `AuthBeforeChange` | yes |
| SES-10, SES-11 | `ConsentBeforeInstall`, `SameEpochSameState` | yes |
| SES-12 | `OnlyACommits` | yes |
| SES-13, SES-18 | `EpochLead`, `SameEpochSameState`, `Convergence` | yes |
| SES-14 | - | yes, with a fake clock |
| SES-15 | `BoundedBuffers` | yes; that queued chat is sent in the end only here |
| SES-16, SES-17 | `Convergence` | yes; replayed commits and B's counter only here |
| SES-19 | `AtMostOnce` | yes; window sizes only here |
| SES-20 | - | yes |
| SES-21 | `PersistBeforeSend`, `NoKeyReuse` | yes, killing the process |
| SES-22 | `AuthBeforeChange` | yes |
| WIRE-1 to WIRE-10 | - | yes, property tests; resending also `Convergence` |
| API-1 to API-10 | `NoPlaintextOnWire` (API-6) | yes |
| ERR-1 | `NoPlaintextOnWire` | yes |
| ERR-4, ERR-8 | `PersistBeforeSend`, `AtMostOnce` | yes, with failing storage |
| ERR-2, ERR-3, ERR-5 to ERR-7, ERR-9 | - | yes; ERR-9 also by fuzzing |

INV-6 and the fragment part of INV-5 are therefore not covered by the model.

### D12. TLC as a pinned jar
`tools/tla2tools.jar`, v1.8.0, SHA-256
`b6cd3c359d6b9f5ee8af6699fb8e0e87606cbbff644954fbe79fd8f4b68da6f7`, ignored by
git. `check.sh` checks the hash and never downloads: if the jar is missing it
prints the command. *Alternative:* a system package, whose updates could change
the reported state counts.

## Risks / Trade-offs

- [A model can pass because it is too weak] -> broken variants, reachability
  checks, and the list of abstractions in D9.
- [The state space may be too large for useful bounds] -> split configurations by
  scenario and report what each covers. Bounds are never reduced to hide a
  counterexample.
- [The model and the later code can differ] -> D11 also gives every requirement a
  Rust test.
- [A server that blocks or floods can stop the chat] -> accepted: it can never
  cause a wrong state, and the user is told.
- [A replayed Welcome after A lost its state can put B in a session A does not
  have] -> safe, but both users must start again. The model checks that this
  recovers.
- [Authentication is classical] -> documented. The optional PSK also protects
  against someone who can forge Ed25519 signatures but does not have the PSK.
- [Suite numbers can change before the RFC] -> one constant, and a new session.
- [Resending to a nick that is gone or was taken by someone else] -> they see only
  ciphertext, at most every 10 minutes.

## Open Questions

- Real line counts. Estimates: offer 10-12, Welcome 17-22, proposal 7, commit 16,
  short chat 1. The limit of 64 leaves room; the end-to-end test will measure it.
- Whether the KeyPackage's own validity start can serve as the signed creation
  time, or a separate signed field is needed. The behaviour in SES-6 is the same.
