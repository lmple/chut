# Spec Delta

## ADDED Requirements

### Requirement: API-11 Answer to pin
A successful `pin` SHALL be answered with one `pinned` event, containing the pinned fingerprint and this side's role, after the pin has been saved. Pinning the fingerprint that is already pinned MUST be answered the same way and change nothing. Supports INV-2, INV-3.

#### Scenario: First pin
- **WHEN** the script sends `pin` with the peer's fingerprint
- **THEN** the helper saves it and answers with `pinned` and the role

#### Scenario: Same fingerprint again
- **WHEN** the script pins the fingerprint that is already pinned
- **THEN** the helper answers with `pinned`, and any session is kept

#### Scenario: Crash while pinning
- **WHEN** the helper is killed while it saves a new pin
- **THEN** after a restart either the old or the new pin is complete, and `hello` gives the role that belongs to it

## MODIFIED Requirements

### Requirement: API-4 Events
The helper SHALL emit only these events: `hello`, `send_line` (text), `chat` (seq, text, late), `chat_status` (id, status, reason), `gap` (count), `offer` (fingerprint), `session` (state, epoch, chat_paused), `pinned` (fingerprint, role), `updated` (epoch) and `error` (code, message, fatal). `session` MUST be emitted on every change of its fields and in answer to `status`. Supports INV-2.

#### Scenario: Status
- **WHEN** the script sends `status`
- **THEN** the helper answers with one `session` event and changes nothing

#### Scenario: Offer received
- **WHEN** a valid offer from the pinned peer is waiting for the user
- **THEN** the helper emits `offer` once for that offer
