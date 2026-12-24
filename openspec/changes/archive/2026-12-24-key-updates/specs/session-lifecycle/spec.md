# Spec Delta

## ADDED Requirements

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

## MODIFIED Requirements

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
