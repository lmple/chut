# Spec Delta

## ADDED Requirements

### Requirement: WIRE-11 Padding
Before encryption every application message SHALL be padded, so that its encrypted part is a multiple of 64 bytes long. The length of a line then shows the length of a short text only roughly. Longer texts still show their length in steps of 64 bytes. Supports INV-1.

#### Scenario: Short answers look alike
- **WHEN** one user sends "yes" and later a text of 30 bytes
- **THEN** both messages have the same length, which is also that of an acknowledgement

#### Scenario: Ordinary text still fits
- **WHEN** a text of 90 bytes is sent to a nick of 9 characters and the prefix length is unknown
- **THEN** it needs one line

## MODIFIED Requirements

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
