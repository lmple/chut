# session-lifecycle Specification

## Purpose

Defines how two pinned identities establish, use, update and replace one
end-to-end encrypted session over a channel that may lose, reorder, replay,
modify or inject anything.

## Requirements

### Requirement: SES-1 Pinned identities
Each side SHALL have one long-term Ed25519 identity key, whose fingerprint is the SHA-256 of the public key. The helper MUST refuse to start a session until the user has pinned the peer's fingerprint, and MUST accept handshake messages only from the pinned key. Supports INV-2.

#### Scenario: No pin yet
- **WHEN** the user asks to start a session and no peer fingerprint is pinned
- **THEN** the helper refuses, sends nothing, and reports that a fingerprint must be pinned first

#### Scenario: Offer from another key
- **WHEN** a correctly signed offer arrives from a key that is not pinned
- **THEN** the helper refuses it, reports the fingerprint it saw, and changes no state

### Requirement: SES-2 Changing the pin
Replacing a pinned fingerprint SHALL require its own explicit command, separate from starting a session. It MUST delete the existing session, because that session belongs to the old identity. Supports INV-2.

#### Scenario: Peer lost its identity key
- **WHEN** the peer sends an offer signed by a new key and the user runs the start command
- **THEN** no session is created until the user has pinned the new fingerprint

#### Scenario: Pin replaced
- **WHEN** the user pins a different fingerprint
- **THEN** the old session is deleted and the helper reports that a new session must be started

### Requirement: SES-3 Roles
The side whose fingerprint is lower, compared as bytes, SHALL be role A and the other role B. The helper MUST refuse a peer whose fingerprint equals its own. Supports INV-2.

#### Scenario: Both sides agree on roles
- **WHEN** both users have pinned each other's fingerprint
- **THEN** exactly one helper reports role A and the other reports role B

#### Scenario: Own fingerprint pinned
- **WHEN** the user pins their own fingerprint
- **THEN** the helper refuses it

### Requirement: SES-4 One ciphersuite
Sessions SHALL use only MLS_128_MLKEM768X25519_AES256GCM_SHA384_Ed25519 (0x0011). The suite MUST NOT be negotiated, and an offer or Welcome for any other suite MUST be refused and reported. Supports INV-2.

#### Scenario: Different suite offered
- **WHEN** an offer signed by the pinned key names another suite
- **THEN** the helper refuses it, reports the suite, and does not fall back

### Requirement: SES-5 Consent from both users
A session, first or replacement, SHALL be created only after both users have run the start command. On each side, one start command SHALL allow at most one session to be installed there, and stays open until that happens or its offer or Welcome expires (SES-26). Receiving a message MUST NOT count as consent. Supports INV-2.

#### Scenario: Only B's user has started
- **WHEN** a valid offer from B arrives and A's user has not run start
- **THEN** A reports that B wants a new session, keeps its state, and sends nothing

#### Scenario: Only A's user has started
- **WHEN** A's user runs start and no offer has arrived
- **THEN** A sends nothing, waits, and reports that B's user must run start too

#### Scenario: Offer replayed after the session is installed
- **WHEN** an old offer from B is replayed while A has a session and no open start command
- **THEN** A keeps its session and sends no Welcome

#### Scenario: B starts again before A has a confirmation
- **WHEN** A has answered an offer, B's confirmation has not arrived, and B's user runs start again
- **THEN** A answers the newer offer without another command, and installs one session for its one start command

### Requirement: SES-6 Offer
When B's user runs start, B SHALL send an offer: an MLS KeyPackage signed by its identity key and carrying a signed creation time later than that of any earlier offer it remembers. Running start again while an offer is waiting MUST resend the same offer, except as SES-27 says. Supports INV-2, INV-3.

#### Scenario: Start repeated
- **WHEN** B's user runs start twice within 10 minutes and before a Welcome arrives
- **THEN** B sends the same offer again and creates no second one

### Requirement: SES-7 Newest offer wins
While A has an open start command, it SHALL answer an offer that is newer, by its creation time, than every offer it has answered before, and MUST ignore any other, except as SES-27 says or if its answer to that same offer expired. A newer offer MUST replace an unconfirmed Welcome. Supports INV-2, INV-5.

#### Scenario: Old offer replayed first
- **WHEN** an old offer is replayed to A before B's current offer arrives
- **THEN** A may answer the old one, and replaces that answer when the current offer arrives

#### Scenario: Old offer replayed afterwards
- **WHEN** A is answering B's current offer and an older one is replayed
- **THEN** A ignores the older one

#### Scenario: B's clock moved backwards
- **WHEN** an offer is not newer than the newest one A has answered and is not identical to it
- **THEN** A ignores it and reports that B's offer is older than one already answered

#### Scenario: Answer expired
- **WHEN** A's Welcome expired, A's user runs start again, and B still sends the offer that A had answered
- **THEN** A answers it with a new Welcome

#### Scenario: Offer arrives before the user agrees
- **WHEN** a valid offer arrived and A's user runs start afterwards
- **THEN** A answers that offer at once, without waiting for B to send it again

### Requirement: SES-8 Welcome checks
B SHALL accept a Welcome only if it answers B's waiting offer, is signed by the pinned key, uses the fixed suite, and describes a group of exactly the two pinned identities. Any other Welcome MUST be rejected without changing state. Supports INV-2, INV-4.

#### Scenario: Welcome without a waiting offer
- **WHEN** a Welcome arrives and B has no waiting offer that it answers
- **THEN** B rejects it and keeps its state

#### Scenario: Extra member
- **WHEN** a Welcome describes a group with a third member
- **THEN** B rejects it, reports it, and keeps its waiting offer

### Requirement: SES-9 Optional pre-shared key
If a PSK is configured, the session SHALL include it through MLS's external PSK mechanism, and B MUST refuse a Welcome that omits it. If none is configured, B MUST refuse a Welcome that names one. The PSK is the file `psk` in the state directory and MUST be exactly 64 lowercase hexadecimal digits, with an optional newline. Its public ID MUST NOT be derived from it. Supports INV-2.

#### Scenario: PSK on B only
- **WHEN** B has a PSK and receives a Welcome that names none
- **THEN** B refuses it and reports that A has no PSK configured

#### Scenario: PSK on A only
- **WHEN** B has no PSK and receives a Welcome that names one
- **THEN** B refuses it and reports that a PSK is required

#### Scenario: Different PSKs
- **WHEN** both sides have a PSK but the values differ
- **THEN** B refuses the Welcome, reports a possible PSK mismatch, and no session is installed

#### Scenario: Passphrase instead of a key
- **WHEN** the file `psk` contains anything but 64 lowercase hexadecimal digits and the user runs start
- **THEN** the helper refuses, sends nothing, and reports what the file must contain

#### Scenario: PSK changed during a session
- **WHEN** the file `psk` is changed or removed while a session is active
- **THEN** the session goes on, and the change takes effect when a session is started again

### Requirement: SES-10 Switching sessions
A SHALL keep its old session until it authenticates a message from B in the new one, and only then install the new session and delete the old. B SHALL install the new session and delete the old when it accepts the Welcome. Supports INV-2, INV-4.

#### Scenario: Welcome never arrives
- **WHEN** A has sent a Welcome and B has not confirmed it
- **THEN** A still has its old session and keeps resending the Welcome

#### Scenario: B confirms
- **WHEN** A authenticates B's first message in the new session
- **THEN** A installs the new session, deletes the old one, and reports the change

### Requirement: SES-11 Old session while starting
After its user runs start, a side SHALL begin no chat message in the old session and MUST ignore the old session's control messages. If some lines of a message are already sent, it MUST finish that message before it sends the offer or Welcome. It SHALL still decrypt and show chat that arrives in the old session. Supports INV-1, INV-2.

#### Scenario: Peer has not started yet
- **WHEN** B's user has run start and A sends chat in the old session
- **THEN** B shows that chat, and B's own chat stays queued

#### Scenario: Start while a message is half sent
- **WHEN** 5 of 12 lines of a message are sent, 2 more messages are queued, and the user runs start
- **THEN** the other 7 lines are sent, then the offer or Welcome, and the 2 messages stay queued

#### Scenario: Disconnect after start
- **WHEN** IRC disconnects after 5 of 12 lines, the user runs start, and IRC connects again
- **THEN** all 12 lines are sent, and then the offer or Welcome

### Requirement: SES-12 Only role A commits
Only role A SHALL create commits. A MUST reject every commit it receives, and every proposal except an update of B's keys. B MUST reject a commit unless it comes from A, replaces A's keys, and contains nothing else but B's own waiting update. An update MUST NOT change an identity, a member, the PSK, the suite or an extension. External commits and external proposals MUST be rejected. Supports INV-2, INV-4.

#### Scenario: Commit from B
- **WHEN** A receives a commit signed by B
- **THEN** A rejects and reports it, and its epoch does not change

#### Scenario: Commit that changes membership
- **WHEN** B receives a commit from A that adds or removes a member
- **THEN** B rejects and reports it, and its epoch does not change

#### Scenario: Update with another identity key
- **WHEN** an update proposal or commit is authentic but names another signature key or credential for its sender
- **THEN** it is rejected and reported, and neither epoch nor keys change

#### Scenario: Other proposal
- **WHEN** A receives an authentic proposal from B to add, remove or re-initialise anything
- **THEN** A rejects and reports it, and creates no commit

### Requirement: SES-13 Key update
To replace keys, B SHALL send an update proposal, and A SHALL answer it with a commit that also replaces A's own keys. On a request from its own user, A SHALL commit without a proposal, replacing only its own keys. A MUST NOT create a commit while an earlier one is unconfirmed; an update proposal made in the new epoch confirms it. A request without a session or while a start or an update is open MUST be refused. Supports INV-2, INV-3.

#### Scenario: Full update
- **WHEN** B proposes an update and no message is lost
- **THEN** both sides reach the next epoch, both sides' keys are new, and both report the update

#### Scenario: Update already running
- **WHEN** a user asks for an update while one is unconfirmed
- **THEN** the helper refuses and reports that an update is in progress

#### Scenario: No session or a start is open
- **WHEN** a user asks for an update and there is no session, or a start command is open
- **THEN** the helper refuses and says why

#### Scenario: Proposal instead of the acknowledgement
- **WHEN** B accepted A's commit, its acknowledgement was lost, and B's proposal in the new epoch arrives
- **THEN** A takes its commit as confirmed and answers the proposal

### Requirement: SES-14 Update schedule
B's helper SHALL start an update by itself when 24 hours have passed since B's keys were last replaced, chat has been idle for 5 minutes, chat from the peer has arrived within the last hour, and IRC is connected. A restart forgets when chat arrived. If the saved date lies in the future, the 24 hours count as passed. Either user can also ask for one. Every completed update MUST be reported to the user on both sides. Supports INV-2.

#### Scenario: Conversation in progress
- **WHEN** 24 hours have passed but chat was exchanged one minute ago
- **THEN** B waits until chat has been idle for 5 minutes

#### Scenario: Peer is away
- **WHEN** 24 hours have passed and the last chat from the peer arrived 2 hours ago
- **THEN** B starts no update until chat from the peer arrives again and then pauses for 5 minutes

#### Scenario: Only A's keys were replaced
- **WHEN** A's user asked for an update 1 hour ago, and B's own keys are 24 hours old
- **THEN** B's update is still due

#### Scenario: Clock was wrong
- **WHEN** B's keys were replaced while its clock was a year ahead, and the clock is correct now
- **THEN** the next update is due at once, and is not put off for a year

### Requirement: SES-15 Chat waits for control messages
A side SHALL send no chat while it waits for a control message to be confirmed. Chat that is entered then, while IRC is disconnected or while earlier lines wait, MUST be queued in memory, reported as queued, and sent in order afterwards. A message MUST NOT be encrypted before its first line can be sent. The queue SHALL hold at most 50 messages and further ones MUST be refused. Supports INV-1, INV-5.

#### Scenario: Chat during an update
- **WHEN** B's user sends chat after B proposed an update and before the commit arrives
- **THEN** it is reported as queued and is sent in the new epoch

#### Scenario: Queue full
- **WHEN** 50 messages are queued and the user enters another
- **THEN** that message is refused and reported, and the queued ones are kept

#### Scenario: IRC disconnected
- **WHEN** the user enters chat in an active session while IRC is disconnected
- **THEN** it is reported as queued, and is sent after IRC connects again

#### Scenario: No session and no start
- **WHEN** the user enters chat and there is neither a session nor an open start command
- **THEN** it is refused and not queued

### Requirement: SES-16 Reliable control messages
An offer, Welcome, update proposal or commit SHALL be stored as exact bytes and resent unchanged until authenticated proof of receipt arrives: a valid Welcome, B's first message in the new session, A's commit, or B's first message in the new epoch, respectively. Only that proof, the user running start, or expiry (SES-26) SHALL end the resending. Supports INV-3, INV-4.

#### Scenario: Commit lost
- **WHEN** A's commit is lost
- **THEN** A resends the same bytes until it authenticates a message from B in the new epoch

#### Scenario: Forged confirmation
- **WHEN** a forged message claims that the commit arrived
- **THEN** A rejects it and keeps resending

### Requirement: SES-17 Acknowledgements
After accepting a Welcome or commit, B SHALL send an encrypted acknowledgement as its first message in the new session or epoch, and store its exact bytes. If the control message it accepted last arrives again, B MUST send the same bytes again, at most once every 10 seconds, without any change of session state. Supports INV-3, INV-5.

#### Scenario: Acknowledgement lost
- **WHEN** B's acknowledgement is lost and A resends the commit
- **THEN** B recognises the commit, stays in its epoch, and sends the stored acknowledgement again

#### Scenario: Commit replayed thousands of times
- **WHEN** the server replays an accepted commit for hours and drops every acknowledgement
- **THEN** B's message counter does not move, and A still accepts B's next chat message

### Requirement: SES-18 Stale update proposal
A SHALL ignore an update proposal from an epoch other than its current one. When B accepts a commit that does not include its waiting proposal, B MUST discard that proposal and make a new one in the new epoch. B MUST NOT discard a waiting proposal for any other reason, except that a new session replaces the old one. While a start is open the proposal is kept but not sent (SES-26). Supports INV-2.

#### Scenario: Commit and proposal cross
- **WHEN** A commits on its own while B's proposal is on its way
- **THEN** B accepts the commit, proposes again in the new epoch, and both sides end in the same epoch

### Requirement: SES-19 Replay and reordering
Each chat message SHALL be accepted at most once, including across restarts. Within an epoch, messages up to 64 behind the newest MUST still be accepted. A message that skips more than 1000 MUST be rejected, and the user MUST be told that too many were lost and how to go on. Each side SHALL keep the keys of one past epoch. Supports INV-5.

#### Scenario: Replayed chat
- **WHEN** a chat message already shown is delivered again, before or after a restart
- **THEN** it is rejected and not shown

#### Scenario: Late chat from the previous epoch
- **WHEN** chat sent before an update arrives after it
- **THEN** it is accepted and shown once

#### Scenario: 1000 lost in a row
- **WHEN** 1000 messages in a row are lost and the next one arrives
- **THEN** it is shown, and 1000 missing messages are reported

#### Scenario: More than 1000 lost in a row
- **WHEN** 1001 messages in a row are lost and the next one arrives
- **THEN** it is rejected without changing state, the report suggests replacing the keys, and chat works again after an update by either user

#### Scenario: Order reversed
- **WHEN** 65 messages arrive in reverse order
- **THEN** all are shown, and with 66 the oldest one is rejected

### Requirement: SES-20 Gaps are reported
Every chat message SHALL carry an encrypted sequence number, counted from 1 per sender and session. When one or more numbers are skipped, the helper MUST report at once how many messages are missing, before it shows the message that revealed it. A missing message that arrives late MUST be shown and marked as late. Supports INV-5.

#### Scenario: Message lost
- **WHEN** message 7 arrives after message 5
- **THEN** message 7 is shown and one missing message is reported

#### Scenario: Last message lost
- **WHEN** the newest message is lost and nothing follows it
- **THEN** no gap is reported until a later message arrives

#### Scenario: First messages lost
- **WHEN** the first message that arrives in a session has number 3
- **THEN** two missing messages are reported, and it is shown

#### Scenario: Message late
- **WHEN** messages arrive in the order 5, 7, 6
- **THEN** one missing message is reported before 7, 6 is shown as late, and nothing else is reported

#### Scenario: Restart in between
- **WHEN** the receiving helper restarts after message 5 and message 7 arrives
- **THEN** one missing message is reported

#### Scenario: Acknowledgements are not chat
- **WHEN** B sends an acknowledgement and then its first chat message
- **THEN** no gap is reported

### Requirement: SES-21 Persist before sending
Every change of session state SHALL be saved atomically before any line that depends on it is sent. After a crash at any point, the helper MUST resume from a complete saved state and MUST NOT encrypt two different messages with the same key and nonce. Supports INV-3.

#### Scenario: Crash after saving a commit
- **WHEN** A crashes after saving a commit and before sending it
- **THEN** after a restart A is in the new epoch and sends the saved commit

#### Scenario: Crash after encrypting chat
- **WHEN** a helper crashes after saving and before sending a chat message
- **THEN** that message's keys are never used again, and the peer sees a gap once a later message arrives

### Requirement: SES-22 Authenticate before changing state
A received message SHALL change session state only after it has been fully authenticated and checked against these rules. A rejected message MUST leave the saved state and the keys needed for genuine messages unchanged. Supports INV-4.

#### Scenario: Tampered message
- **WHEN** a modified copy of a genuine message arrives before the genuine one
- **THEN** the copy is rejected and the genuine message is still accepted

### Requirement: SES-23 Lost state is never repaired silently
A helper that has no session, or receives messages for a session it does not have, SHALL report it and tell the user to run start. It MUST NOT start a session by itself. Restoring an old copy of the state is unsupported, and the user documentation MUST say so. Supports INV-2.

#### Scenario: One side lost its session
- **WHEN** B lost its session state and A sends chat
- **THEN** B reports a message for an unknown session, sends nothing, and A's session is unchanged

#### Scenario: Recovery
- **WHEN** both users run start after B lost its session state
- **THEN** a new session is installed on both sides

### Requirement: SES-24 Creating the identity
The identity key SHALL be created only by the `init` command, which the user runs outside the helper protocol. `init` MUST print the new fingerprint, and MUST refuse without changing anything if the state directory already holds an identity, a pin or a session. A helper that finds no identity MUST report `no_identity` and exit without creating anything. Supports INV-2.

#### Scenario: First use
- **WHEN** the user runs `init` and the state directory is missing or empty
- **THEN** an identity is created and its fingerprint is printed

#### Scenario: Init repeated
- **WHEN** the user runs `init` and an identity exists
- **THEN** it refuses, and the identity is unchanged

#### Scenario: Wrong or lost directory
- **WHEN** the helper starts on a directory that is missing or holds no identity
- **THEN** it reports `no_identity`, exits, and creates no file

#### Scenario: Only the identity was lost
- **WHEN** the user runs `init` and a pin or a session exists without an identity
- **THEN** it refuses and names the files it found

#### Scenario: Crash during init
- **WHEN** `init` is killed at any point
- **THEN** there is either a complete identity, or none and `init` can be run again

### Requirement: SES-25 Fingerprint format
A fingerprint SHALL be shown and accepted only as exactly 64 lowercase hexadecimal digits. A shortened or otherwise different form MUST be refused, never completed or converted. Supports INV-2.

#### Scenario: Shortened fingerprint
- **WHEN** the script sends `pin` with the first 16 digits of a fingerprint
- **THEN** the helper reports `bad_command` and the pin is unchanged

### Requirement: SES-26 Dates of offers and Welcomes
An offer or Welcome SHALL carry a signed creation time and be valid for 12 weeks from then. The receiver MUST refuse one that is expired or dated more than 1 hour ahead of its own clock, change nothing, and tell the user. A side whose own waiting offer or Welcome expires MUST delete it and its keys, close the start command, report that both users must run start again, and continue any old session, with an update or commit that waited there. Supports INV-2, INV-3, INV-5.

#### Scenario: Clock wrong by two hours
- **WHEN** an offer is dated 2 hours ahead of A's clock
- **THEN** A refuses it, keeps its state, and reports that one of the clocks is wrong and by how much they differ

#### Scenario: Small difference
- **WHEN** an offer or Welcome is dated 59 minutes ahead of the receiver's clock
- **THEN** it is accepted

#### Scenario: Offer never answered
- **WHEN** 12 weeks have passed since B made its waiting offer
- **THEN** B stops sending it, deletes its private keys, keeps any old session, and reports `expired`

#### Scenario: Update waiting when start was run
- **WHEN** B's update had not been answered when B's user ran start, and B's offer then expires
- **THEN** B sends that same update again in the old session and makes no second one for the same epoch

#### Scenario: Old offer replayed after months
- **WHEN** the server delivers an offer that was made 13 weeks ago
- **THEN** A refuses it and does not announce it to the user

### Requirement: SES-27 Repeating start
Running start while an offer or Welcome is waiting SHALL resend it, except in these cases. If it is dated more than 1 hour ahead of the sender's own clock, or is an offer more than 10 minutes old, or a Welcome and A's PSK has changed since, then B MUST make a new offer dated by its present clock, and A MUST answer the same offer again with a new Welcome that replaces the old one. The start command still allows only one session. Supports INV-2.

#### Scenario: PSK corrected on A
- **WHEN** B refused A's Welcome because A had no PSK, and A's user adds the file and runs start again
- **THEN** A answers the same offer with a new Welcome that uses the PSK, and B accepts it

#### Scenario: PSK corrected on B
- **WHEN** B refused A's Welcome because B had no PSK, and B's user adds the file
- **THEN** B accepts the same Welcome when it arrives again

#### Scenario: Clock corrected on B
- **WHEN** B made its offer while its clock was a year ahead, and B's user corrects the clock and runs start again
- **THEN** B replaces the offer by one with the correct date, and A accepts it

#### Scenario: B's offer is older than one already answered
- **WHEN** B lost its session state, its clock went back 5 minutes, A refuses B's new offer as older than one already answered, and B's user runs start again more than 10 minutes later
- **THEN** B replaces the offer by one with its present date, and A answers it

#### Scenario: Start repeated without a reason
- **WHEN** A's user runs start again while an unchanged Welcome is waiting
- **THEN** A sends the same Welcome again and creates no second one

### Requirement: SES-28 Queued chat and its peer
Queued chat SHALL be encrypted in the session with the same peer that is active when its turn comes. When the pin is replaced, or a start expires and leaves no session, the helper MUST refuse all queued chat with a reason. After a new pin it MUST also send no further line of a message already begun. Supports INV-1, INV-2.

#### Scenario: New session before its turn
- **WHEN** two messages are queued in the old session and a new one is installed
- **THEN** both are encrypted and sent in the new session

#### Scenario: Pin replaced
- **WHEN** two messages are queued, a third has 5 of 12 lines sent, and the user pins another fingerprint
- **THEN** all three are reported as refused, no further line is sent, and none of them ever reaches the new peer

#### Scenario: Start expires without a session
- **WHEN** chat is queued during the first start and that start expires
- **THEN** each queued message is reported as refused

#### Scenario: Start expires with an old session
- **WHEN** chat is queued while a session is being replaced and that start expires
- **THEN** the queued chat is sent in the old session

### Requirement: SES-29 Chat around an update
If some lines of a chat message are already sent when an update begins, a side SHALL finish that message before it sends the update proposal or commit. All other chat MUST wait and be encrypted with the new keys. An update that has begun MUST NOT be cancelled, because the peer may have applied it already. Supports INV-1, INV-3.

#### Scenario: Update while a message is half sent
- **WHEN** 5 of 12 lines of a message are sent, 2 more messages are queued, and the user asks for an update
- **THEN** the other 7 lines are sent, then the proposal or commit, and the 2 messages follow with the new keys

#### Scenario: Peer is away
- **WHEN** the user asks for an update while the peer is away, and enters chat
- **THEN** the chat stays queued, the update is reported as unconfirmed after a while, and both succeed when the peer is back

#### Scenario: Restart while an update waits
- **WHEN** a helper restarts while its proposal or commit is unconfirmed
- **THEN** it sends the same bytes again, and chat still waits

#### Scenario: Numbers go on
- **WHEN** chat number 5 is lost, an update follows, and number 6 arrives
- **THEN** one missing message is reported, as without the update
