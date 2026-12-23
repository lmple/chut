# wire-format Specification

## Purpose

Defines how protocol messages are carried in IRC lines of at most 512 bytes, and
how a receiver rebuilds them from an untrusted channel within fixed limits.

## Requirements

### Requirement: WIRE-1 Frame
Each line SHALL be one PRIVMSG whose text is `chut1:<id>:<index>:<count>:<payload>`. The id is 16 base64url characters, index and count are decimal without leading zeros with 1 <= index <= count <= 64, and the payload is unpadded base64url. The payload MUST be part of an MLS message. Supports INV-1.

#### Scenario: Single-line message
- **WHEN** a message fits in one line
- **THEN** it is sent as one frame with index 1 and count 1

### Requirement: WIRE-2 Line length
A line SHALL NOT exceed 512 bytes as delivered to the receiver, including the sender prefix the server adds, the command, the target and CRLF. When the length of its own prefix is unknown, the helper MUST assume 108 bytes. Supports INV-5.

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
A message SHALL be split into at most 64 frames, and chat text SHALL be at most 4096 bytes of UTF-8. The helper MUST refuse to send anything larger, and MUST NOT truncate it. Supports INV-1, INV-5.

#### Scenario: Oversized chat
- **WHEN** the user enters 5000 bytes of text
- **THEN** the helper refuses it, reports the limit, and sends nothing

### Requirement: WIRE-5 Reassembly
The receiver SHALL accept the fragments of a message in any order, ignore exact duplicates, and keep the ones it has so that a resend fills the gaps. If two different payloads arrive for the same id and index, it MUST drop that partial message. Supports INV-5.

#### Scenario: Lost line filled by a resend
- **WHEN** line 3 of 7 is lost and the message is sent again
- **THEN** the message is complete as soon as line 3 arrives

#### Scenario: Reordered lines
- **WHEN** all fragments arrive in reverse order
- **THEN** the message is rebuilt correctly

### Requirement: WIRE-6 Reassembly limits
The receiver SHALL hold at most 4 partial messages. A fifth MUST evict the one that has gone longest without a new fragment. A partial message MUST be dropped 30 minutes after its last new fragment, which is longer than the longest resend interval. Supports INV-5.

#### Scenario: Flood of fake fragments
- **WHEN** the server injects fragments with thousands of different ids
- **THEN** memory use stays within the limit and the helper keeps running

### Requirement: WIRE-7 Strict parsing
Text that starts with `chut` followed by a digit SHALL be treated as a frame and MUST match the grammar exactly, or be dropped and reported. Text without that marker MUST be ignored by the helper. Supports INV-4, INV-5.

#### Scenario: Truncated line
- **WHEN** the server cuts a line short
- **THEN** the frame is dropped, or its message fails the id check, and no state changes

#### Scenario: Unknown version
- **WHEN** a frame starting with `chut2:` arrives
- **THEN** it is dropped, the helper reports an unsupported version, and does not change its own version

### Requirement: WIRE-8 Throttling
The helper SHALL pace all lines together: at most 4 at once, then one every 2 seconds. Both values MUST be configurable, because servers differ. Messages SHALL be sent in order, without mixing their lines. Supports INV-5.

#### Scenario: Handshake
- **WHEN** a 20-line Welcome is sent on an idle connection
- **THEN** 4 lines are sent at once and the other 16 over the next 32 seconds

### Requirement: WIRE-9 Resending
An unconfirmed control message SHALL be resent completely 30 seconds after its last line was sent, then at intervals that double up to 10 minutes, and once on every reconnect. Resending MUST stop while IRC is disconnected. After 5 unconfirmed attempts the user MUST be told. Supports INV-3.

#### Scenario: Peer does not answer
- **WHEN** 5 attempts have gone unconfirmed
- **THEN** the helper reports it and continues every 10 minutes

#### Scenario: Reconnect
- **WHEN** IRC reconnects while a commit is unconfirmed
- **THEN** the commit is resent once at once, within the throttle, and the interval starts again at 30 seconds

### Requirement: WIRE-10 Encrypted content
Inside MLS encryption, an application message SHALL carry a kind, either chat or acknowledgement. Chat also carries its sequence number and UTF-8 text. An authenticated message whose content does not match this format MUST NOT be shown and MUST be reported. Supports INV-1, INV-4.

#### Scenario: Unknown kind
- **WHEN** an authenticated message has an unknown kind
- **THEN** it is not shown as chat, and it is reported
