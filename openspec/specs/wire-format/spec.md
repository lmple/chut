# wire-format Specification

## Purpose

Defines how protocol messages are carried in IRC lines of at most 512 bytes, and
how a receiver rebuilds them from an untrusted channel within fixed limits.

## Requirements

### Requirement: WIRE-1 Frame
Each line SHALL be one PRIVMSG whose text is `chut1:<id>:<index>:<count>:<payload>`. The id is 16 base64url characters, index and count are decimal without leading zeros with 1 <= index <= count <= 64, and the payload is the unpadded, canonical base64url form of one or more consecutive bytes of the message. The payload MUST be part of an MLS message. Supports INV-1.

#### Scenario: Single-line message
- **WHEN** a message fits in one line
- **THEN** it is sent as one frame with index 1 and count 1

#### Scenario: Two spellings of the same bytes
- **WHEN** the unused last bits of a payload are not zero
- **THEN** the frame is dropped and reported as `bad_frame`

### Requirement: WIRE-2 Line length
A line SHALL NOT exceed 512 bytes as delivered to the receiver, including the sender prefix the server adds, the command, the target and CRLF. The length of the prefix includes its leading colon and the space after it. When the length of its own prefix is unknown, the helper MUST assume 108 bytes. Supports INV-5.

#### Scenario: Long nick and host
- **WHEN** the script reports the actual prefix length and target
- **THEN** the payload size is computed from them and every line is at most 512 bytes

#### Scenario: No room for a payload
- **WHEN** the prefix and target leave less than 64 payload characters
- **THEN** the helper refuses to send and reports it

### Requirement: WIRE-3 Message ID
The id SHALL be the first 12 bytes of the SHA-256 of the complete message. The receiver MUST check it after reassembly and drop the message if it differs. This check only detects damage: authentication remains the job of MLS. Supports INV-4.

#### Scenario: Forged fragment
- **WHEN** one fragment of a message was replaced on the way
- **THEN** the id does not match, all fragments of that message are dropped, and a later resend can still succeed

### Requirement: WIRE-4 Size limits
A message SHALL be split into at most 64 frames, and chat text SHALL be 1 to 4096 bytes of UTF-8. The helper MUST refuse to send anything else, MUST NOT truncate it, and MUST NOT use up a key or a sequence number for it. Supports INV-1, INV-5.

#### Scenario: Oversized chat
- **WHEN** the user enters 5000 bytes of text
- **THEN** the helper refuses it, reports the limit, and sends nothing

#### Scenario: Too many lines
- **WHEN** a text of 4096 bytes needs more than 64 lines because the prefix and the target leave little room
- **THEN** the helper refuses it, sends nothing, and the next message causes no gap

#### Scenario: Empty chat
- **WHEN** the user enters an empty text
- **THEN** the helper refuses it

### Requirement: WIRE-5 Reassembly
The receiver SHALL accept the fragments of a message in any order, ignore exact duplicates, and keep the ones it has so that a resend fills the gaps. If a frame contradicts a partial message with the same id, by another payload for the same index or by another count, the receiver MUST drop that partial message and begin a new one with this frame. Supports INV-5.

#### Scenario: Lost line filled by a resend
- **WHEN** line 3 of 7 is lost and the message is sent again
- **THEN** the message is complete as soon as line 3 arrives

#### Scenario: Reordered lines
- **WHEN** all fragments arrive in reverse order
- **THEN** the message is rebuilt correctly

#### Scenario: Forged fragment before the genuine ones
- **WHEN** the server injects a false fragment of a message, and the message is then sent twice without further interference
- **THEN** the message is complete at the latest after the second time

#### Scenario: Same message in lines of another length
- **WHEN** a message was partly received and is sent again in a different number of lines
- **THEN** the old fragments are dropped, and the message is complete when all the new lines have arrived

### Requirement: WIRE-6 Reassembly limits
The receiver SHALL hold at most 4 partial messages. A fifth MUST evict the one that has gone longest without a new fragment. A partial message MUST be dropped 30 minutes after its last new fragment, which is longer than the longest resend interval. Supports INV-5.

#### Scenario: Flood of fake fragments
- **WHEN** the server injects fragments with thousands of different ids
- **THEN** memory use stays within the limit and the helper keeps running

### Requirement: WIRE-7 Strict parsing
Text that starts with `chut` followed by a digit SHALL be treated as a frame and MUST match the grammar exactly and be at most 512 bytes long, or be dropped and reported. Text without that marker MUST be ignored by the helper. Supports INV-4, INV-5.

#### Scenario: Truncated line
- **WHEN** the server cuts a line short
- **THEN** the frame is dropped, or its message fails the id check, and no state changes

#### Scenario: Unknown version
- **WHEN** a frame starting with `chut2:` arrives
- **THEN** it is dropped, the helper reports an unsupported version, and does not change its own version

#### Scenario: Line longer than IRC allows
- **WHEN** a frame of 60000 bytes arrives
- **THEN** it is dropped and reported as `bad_frame`, and nothing of it is kept

### Requirement: WIRE-8 Throttling
The helper SHALL pace all lines together: at most 4 at once, then one every 2 seconds. Both values MUST be configurable by arguments of the helper, from 1 to 20 lines and from 1 to 10 seconds, because servers differ; it MUST refuse to start with any other value. Messages SHALL be sent in order, without mixing their lines. A message interrupted by a disconnect or a change of the line length MUST be sent again from its first line. Supports INV-5.

#### Scenario: Handshake
- **WHEN** a 20-line Welcome is sent on an idle connection
- **THEN** 4 lines are sent at once and the other 16 over the next 32 seconds

#### Scenario: Slowest pace
- **WHEN** a 64-line message is sent with one line every 10 seconds, and one of its lines is lost
- **THEN** the resend completes the message before the partial message is dropped

#### Scenario: Interval too long
- **WHEN** the helper is started with an interval of 11 seconds
- **THEN** it explains its usage and exits without touching the state

#### Scenario: Disconnect in the middle of a message
- **WHEN** IRC disconnects after 5 of 12 lines, and connects again
- **THEN** no line is sent while disconnected, and afterwards all 12 lines are sent

### Requirement: WIRE-9 Resending
An unconfirmed control message SHALL be resent completely 30 seconds after its last line was sent, then at intervals that double up to 10 minutes, and once on every reconnect. Resending MUST stop while IRC is disconnected. After 5 unconfirmed attempts the user MUST be told. Supports INV-3.

#### Scenario: Peer does not answer
- **WHEN** 5 attempts have gone unconfirmed
- **THEN** the helper reports it and continues every 10 minutes

#### Scenario: Reconnect
- **WHEN** IRC reconnects while a commit is unconfirmed
- **THEN** the commit is resent once at once, within the throttle, and the interval starts again at 30 seconds

### Requirement: WIRE-10 Encrypted content
Inside MLS encryption, an application message SHALL begin with one byte for its kind: 1 for an acknowledgement, which has nothing else, or 2 for chat, which continues with its sequence number in 8 bytes, most significant first, and 1 to 4096 bytes of UTF-8 text. An authenticated message whose content does not match this format MUST NOT be shown and MUST be reported. Supports INV-1, INV-4.

#### Scenario: Unknown kind
- **WHEN** an authenticated message has an unknown kind
- **THEN** it is not shown as chat, and it is reported

#### Scenario: Invalid chat
- **WHEN** an authenticated chat message has the number 0, no text, too much text, or text that is not UTF-8
- **THEN** it is not shown, and the report gives its length and none of its content

#### Scenario: Number used twice
- **WHEN** an authenticated chat message has the number of the newest one already accepted
- **THEN** it is not shown, and it is reported

### Requirement: WIRE-11 Padding
Before encryption every application message SHALL be padded, so that its encrypted part is a multiple of 64 bytes long. The length of a line then shows the length of a short text only roughly. Longer texts still show their length in steps of 64 bytes. Supports INV-1.

#### Scenario: Short answers look alike
- **WHEN** one user sends "yes" and later a text of 30 bytes
- **THEN** both messages have the same length, which is also that of an acknowledgement

#### Scenario: Ordinary text still fits
- **WHEN** a text of 90 bytes is sent to a nick of 9 characters and the prefix length is unknown
- **THEN** it needs one line
