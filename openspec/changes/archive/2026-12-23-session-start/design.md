# Design

## Context

See proposal.md for the motivation. The protocol and its state machine are settled in
`2026-12-23-session-protocol/design.md` (called "protocol design" here). These facts were
measured on 2026-12-23 with openmls 0.10.0 in a throwaway test, with suite 0x0011 and two
databases as chut uses them:

- Offer 2674 bytes, Welcome 4288 (4343 with a PSK), acknowledgement 146. With the longest
  prefix and a nick of 9 characters: 11, 17 and 1 lines. A test counts them again with two
  complete helpers.
- A wrong PSK gives another error than a changed Welcome: OpenMLS can open the part for
  B's key, but not the part that depends on the PSK. A PSK that B does not have also has
  its own error. If only B has a PSK, OpenMLS accepts the Welcome: chut has to check.
- Of every single-bit change to an offer and a Welcome, one per byte, none was accepted
  and none caused a panic. Afterwards B still accepted the genuine Welcome.
- Joining deletes the offer's private keys, and deleting a group leaves no rows of it. The
  PSK stays in OpenMLS's table until chut deletes it.
- One changed digit in a saved group was not noticed in 440 of 516 places.
- A changed counter does not repeat a key, contrary to the helper-foundation design: the
  key depends on the ratchet secret as well. Only an old copy of the state could.

Two dead ends in the specs became visible, and SES-27 closes them. After a wrong PSK on
A's side, A would have resent the same useless Welcome and ignored B's identical offer.
After an offer from a wrong clock, B would have resent it unchanged.

The random test of the rules found a third. If B's offer is not newer than one that A has
answered, A refuses it, but B does not know that and would have sent the same one for up to
12 weeks. It happens if B lost its state and its clock went back, or if both clocks were
wrong. So `start` also replaces an offer that is more than 10 minutes old.

## Goals / Non-Goals

**Goals:** two helpers create, replace and resume a session over a bad channel; every
rejected message leaves the state exactly as it was; the parts for chat and key updates
can be added without changing the state machine.

**Non-Goals:** chat, key updates, the script. Protection against someone who can change
the state files.

## Decisions

### D1. Modules

```
 helper ----> session ----> mls ----> OpenMLS
   |             |            |
   |             +---> store <+
   +---> network (frames, reassembly, outbox, reports)
```

| Module | Does |
|---|---|
| `mls` | The only one that calls OpenMLS: make an offer, answer it, join, encrypt, decrypt, delete |
| `session` | The rules: what a command or message changes, and what follows from it |
| `psk` | Reads the file `psk` |
| `store` | Database, transactions, checksum |

`session` is given the database and the time, and returns the events and what the outbox has
to do. It opens the transactions itself, so that no caller can forget to. It has no clock
and sends nothing itself.

### D2. One transaction per message
Every command or received message is handled inside one transaction. If it is rejected,
the transaction is rolled back, so "a rejected message changes nothing" (SES-22) does
not depend on when OpenMLS writes. Groups are loaded from the database for every message
and never kept in memory, so memory cannot be ahead of the disk. In the throwaway test,
each whole step took less than 20 ms without optimisation. *Alternative:* keeping the group in memory, which would have to be thrown
away after each rejection.

The outbox and the script get something only after the commit (INV-3). An error of the
database is `save_failed` and ends the helper; every other error of OpenMLS while reading
a message is a rejection.

### D3. What is saved
OpenMLS keeps its own tables. chut adds one row:

| Column | Content |
|---|---|
| `peer` | Whose session this is; must equal the pin |
| `starting` | The start command is open |
| `current` | ID of the installed group |
| `next` | A: ID of the group that B has not confirmed |
| `newest_offer` | Date of the newest offer that A has answered or B has made |
| `answered_offer` | A: the bytes of that offer until a session is installed |
| `psk_used` | A: SHA-256 of the PSK in the waiting Welcome |
| `control`, `control_date` | The waiting offer or Welcome, exactly as sent |
| `accepted` | SHA-256 of the control message (B) or acknowledgement (A) accepted last |
| `ack` | B: the acknowledgement, exactly as sent |

On opening, chut checks that the row fits the role, that the groups in it load, and that
no other group exists. The schema version becomes 2. There is no conversion from
version 1, which held nothing.

### D4. Checksum
A table `seal` holds a SHA-256 over the definition of every table and index, and over every
other table: each value and row number, with its type and length, in the order of the rows. `Store::save` computes it again in
each transaction, and opening compares it. A session is about 35 kB. It finds damage, not
an attacker and not a complete old copy. *Alternative:* SQLite's checksum extension,
which has to be compiled in separately and works per page, so it would miss a page
that went back to an old version.

### D5. How A and B use MLS
- **Offer:** a KeyPackage with only our suite, no extensions, and the fingerprint as the
  credential. `not_before` is the creation time, and `not_after` is 12 weeks and 1 hour
  later, the longest range OpenMLS accepts. The time is later than that of the last offer, unless that one was more than an hour ahead of
  the present clock.
- **Checking an offer:** suite, signature, key against the pin, credential, dates, order.
- **Answer:** a new group with a random 16-byte ID, and one commit that adds B and, if
  configured, the PSK. A applies it at once, so the session starts in epoch 1.
- **Settings:** encrypted messages only, keys of one past epoch, a window of 64 messages
  and at most 1000 ahead (SES-19). They are saved with the group, so they are set now.
- **Checking a Welcome:** the PSK exactly as configured, our suite, exactly two members
  who are the pinned peer and ourselves, signed by the pinned key, no extensions, dates.
- **PSK:** its public ID is the fixed text `chut`. It is written to OpenMLS's table and
  deleted again in the same transaction.
- **Dates:** chut checks them itself and turns OpenMLS's own check off, because the user
  must be told by how much the clocks differ. `not_after` must be exactly 12 weeks and
  1 hour after `not_before`, and an offer is valid for exactly 12 weeks.
- **OpenMLS leaves open** whether a Welcome uses a PSK that B has, how many members the
  session has, and whether an unknown extension is there. chut checks these itself.

### D6. Content of encrypted messages
The first byte is the kind: 1 is an acknowledgement, which has nothing else, and 2 will be
chat. Anything else is `rejected_message`. If B's first message is authenticated but has
an unknown kind, it still confirms the session, because only B can have sent it.

### D7. Repeated and late messages
Resending is normal, so exact copies must not alarm the user:

- B gets the accepted Welcome again: it sends the saved acknowledgement, at most every
  10 seconds.
- A gets the accepted acknowledgement again, or the offer it is answering: ignored.
- A gets an offer it has answered, and that answer expired: answered again. A keeps the
  bytes in `answered_offer` until a session is installed, so it can tell.
- An offer that is not newer than the last one answered: `rejected_message`.
- An offer of our own that the network sends back: `rejected_message`. With
  `unpinned_identity`, the user would be told to compare and pin their own key.
- A message for a group that is not ours: `unknown_session`. The text does not say that
  there is no session, because a repeated message of an earlier one looks the same.

Reports about received messages are limited as before (ERR-5). The limit is per
error code, and the count repeats the latest message. The report
for an unpinned key shows its fingerprint and says to compare it with the peer over
another channel before pinning it.

### D8. An offer before the user agrees
A keeps the newest valid offer in memory, announces it once with its date, and answers it
as soon as the user runs `start`. Otherwise A would have to wait up to 10 minutes for B
to resend it. It is one message of limited size. For the model this is the same as an
offer that arrives later.

`created` in `offer` matters because a server can hold back a genuine offer and deliver it
weeks later. Nothing wrong would follow, but A's chat would be paused for no reason.

### D9. Expiry
Checked at the start, before every attempt to send, and on every command. The outbox
wakes the helper at least every 10 minutes while connected. While disconnected, nothing
is sent, and the user is told at the next event.

The old session goes on afterwards, so running start must not discard an update or commit
that waits in it: B would make a second one in the same epoch, and A would be ahead of a B
that cannot follow. It is set aside, comes back on expiry, and is deleted when a session is
installed. No update exists before the change `key-updates`, which adds the column and
the code; the model and the spec have it now.

### D10. Changing the pin
The session is deleted first and saved, then the new pin is written. A crash in between
leaves the old pin and no session. `peer` in the row makes any other combination visible
as damage.

### D11. Changes to the model
`Session.tla` gets three actions: `Expire` (an offer or Welcome is dropped, and `start` is
closed), `RedoB` (B replaces its waiting offer) and `RedoA` (A answers the same offer again
with a new session). They are allowed at any moment, so the model does not need to know
the reasons. They do not count as a new consent, which makes `ConsentBeforeInstall`
stricter. New configurations cover them for safety and for `Convergence`; four new
reachability checks show that a session is still created after an expiry, after `RedoA` and
after `RedoB`, and that an update set aside still succeeds.
The bounds of the existing configurations stay, with the new actions switched off.

TLC found two mistakes in the first version of this plan, both after an expiry: A ignored
the offer it had to answer again (D7), and the old session went on without its update (D9).
Both are fixed in the model, and a broken variant of each shows that TLC finds it. The
update that is set aside is part of the state, so configurations with a second start and an
update have more states than before.

### D12. Dependencies

| Crate | Version | Why in the program |
|---|---|---|
| `openmls` | 0.10.0 | MLS |
| `openmls_libcrux_crypto` | 0.5.0 | Cryptography for suite 0x0011 |
| `openmls_basic_credential` | 0.7.0 | Signs with our saved identity key |
| `openmls_sqlite_storage` | 0.4.0 | OpenMLS state in our database and transaction |

`Cargo.lock` does not change. 51 crates come only with `openmls_sqlite_storage`, for its
migration tool. *Alternatives:* `openmls_memory_storage`, whose documentation says "for
testing and prototyping only"; our own storage, about 75 functions in which a mistake
could lose or keep keys unnoticed.

### D13. How each requirement is checked

| Requirement | TLA+ | Rust, in this change | Left for later |
|---|---|---|---|
| SES-1 | `PinnedPeerOnly` | offers and Welcomes from another key | - |
| SES-2 | - | pin replaced with a session; killed in between | - |
| SES-4, SES-8, SES-9 | `AuthBeforeChange` (SES-8) | every scenario; Welcomes made by a hostile A | - |
| SES-5, SES-7, SES-10 | `ConsentBeforeInstall`, `Convergence` | every scenario | - |
| SES-6, SES-16, SES-17 | `Convergence` | same bytes after a restart; Welcome replayed 1000 times | updates |
| SES-11 | `ConsentBeforeInstall` | the old session is kept while starting | chat |
| SES-21, SES-22 | `PersistBeforeSend`, `AuthBeforeChange` | each side killed at every changed row, every commit and every sent line, then connected; database compared after every rejection | chat |
| SES-23, ERR-10 | `Convergence` | either side loses its file, and both start again | - |
| SES-26, SES-27 | `Expire`, `RedoA`, `RedoB` in all properties | every scenario, with a made-up clock | - |
| API-4, API-5, API-10 | - | events of two running helpers; stop and resume | chat, updates |
| API-8, ERR-7 | - | search of all output for the identity keys, the PSK and every secret that OpenMLS saves | - |
| WIRE-8 | - | `--burst` and `--interval` seen in the running helper | - |
| WIRE-9, WIRE-10 | `Convergence` | resending after a restart; random networks that lose, reorder and repeat lines, with crashes; unknown kind | chat |
| ERR-2, ERR-5 | - | the new codes and causes | `gap` |
| ERR-6 | - | every table: one changed value is found | - |
| ERR-9 | - | random and slightly changed MLS messages | - |

**Broken variants:** each check of an offer or Welcome, the checksum, the order of saving
and sending, and each limit is removed once to see that a test fails.

**A hostile A:** some Welcomes that B must refuse cannot be made by chut. The tests make
them with OpenMLS directly: a third member, another signer, an extension, a second PSK.

## Risks / Trade-offs

- [A panic in OpenMLS on received data would stop the helper] -> random tests; the panic is
  reported as `internal` and no state is damaged, but the server could repeat it. If a test
  finds one, stop and decide with the user.
- [Anyone who saw the offer can make B report `psk_mismatch`] -> limited reports, and the
  offer is kept, so the genuine Welcome is still accepted.
- [If B accepted the first Welcome, its acknowledgement was lost, and A then answers the
  same offer again] -> only after A's PSK or clock changed. The two sides then have
  different sessions, and both users must start again. The model covers it.
- [If both clocks were far ahead when A answered an offer, A refuses every later one until
  that date] -> A's user deletes `session.db`; both start again.
- [`start` after 10 minutes replaces an offer whose Welcome is on its way] -> B refuses that
  Welcome, and A answers the new offer without another command.
- [A clock that jumps far ahead for a moment expires a waiting offer] -> reported, and
  fixed by running start again.
- [51 crates that chut does not need] -> pinned versions and `cargo audit`.
- [The suite is experimental and nothing is audited] -> stated in the README.
- [A power cut is still not tested] -> stated in the README.
