# Spec Delta

## MODIFIED Requirements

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
