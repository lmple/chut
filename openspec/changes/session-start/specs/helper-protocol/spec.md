# Spec Delta

## MODIFIED Requirements

### Requirement: API-4 Events
The helper SHALL emit only these events: `hello`, `send_line` (text), `chat` (seq, text, late), `chat_status` (id, status, reason), `gap` (count), `offer` (fingerprint, created), `session` (state, epoch, chat_paused), `pinned` (fingerprint, role), `updated` (epoch) and `error` (code, message, fatal). `session` MUST be emitted on every change of its fields and in answer to `status`. Supports INV-2.

#### Scenario: Status
- **WHEN** the script sends `status`
- **THEN** the helper answers with one `session` event and changes nothing

#### Scenario: Offer received
- **WHEN** a valid offer from the pinned peer is waiting for the user
- **THEN** the helper emits `offer` once for that offer, with its creation time in seconds since 1970

#### Scenario: Offer held back by the server
- **WHEN** the server delivers a genuine offer 3 days after it was made
- **THEN** `created` lets the script show the user that the offer is 3 days old

### Requirement: API-5 Session states
The `state` of a `session` event SHALL be one of `none`, `waiting_for_offer` (A has started), `offered` (B has started), `welcoming` (A awaits confirmation), `active` or `updating`. `epoch` SHALL be that of the installed session, also while a new one is being started, or null if there is none. `chat_paused` MUST be true whenever chat would be queued rather than sent. Supports INV-1.

#### Scenario: Update in progress
- **WHEN** B has proposed an update
- **THEN** the state is `updating` and `chat_paused` is true

#### Scenario: Session being replaced
- **WHEN** a session is active and its user runs start
- **THEN** `state` shows the progress of the new session, `epoch` is still that of the old one, and `chat_paused` is true
