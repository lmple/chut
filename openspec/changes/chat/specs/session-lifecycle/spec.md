# Spec Delta

## ADDED Requirements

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

## MODIFIED Requirements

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
- **THEN** it is rejected without changing state, the report says that both users must run start, and chat works again in the new session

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
