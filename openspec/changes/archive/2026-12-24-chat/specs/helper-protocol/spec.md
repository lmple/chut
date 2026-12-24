# Spec Delta

## MODIFIED Requirements

### Requirement: API-5 Session states
The `state` of a `session` event SHALL be one of `none`, `waiting_for_offer` (A has started), `offered` (B has started), `welcoming` (A awaits confirmation), `active` or `updating`. `epoch` SHALL be that of the installed session, also while a new one is being started, or null if there is none. `chat_paused` MUST be true while a start command or a control message holds chat back, whatever the state of IRC. Supports INV-1.

#### Scenario: Update in progress
- **WHEN** B has proposed an update
- **THEN** the state is `updating` and `chat_paused` is true

#### Scenario: Session being replaced
- **WHEN** a session is active and its user runs start
- **THEN** `state` shows the progress of the new session, `epoch` is still that of the old one, and `chat_paused` is true

#### Scenario: IRC disconnected
- **WHEN** a session is active and IRC is disconnected
- **THEN** `chat_paused` stays false, and only `chat_status` says that chat is queued

### Requirement: API-7 Chat status
Each `send_chat` SHALL be answered with `chat_status` for its id: `refused` with a reason, `sent` when its last line has been handed over, or first `queued` with a reason if that cannot happen at once. A queued message MUST later become `sent` or `refused`. `sent` MUST NOT be described as delivered. If the helper exits, the script SHALL report every id that is neither sent nor refused as possibly not sent. Supports INV-1.

#### Scenario: Helper crashes with queued chat
- **WHEN** the helper exits while two messages are queued
- **THEN** the script reports both as possibly not sent and does not send them itself

#### Scenario: Short message on an idle connection
- **WHEN** a message that fits in one line is entered in an active session
- **THEN** its line is handed over and `sent` is the only status

#### Scenario: Message of many lines
- **WHEN** a message needs 12 lines and 4 can be sent at once
- **THEN** it is reported as `queued`, and as `sent` after the twelfth line

#### Scenario: Encryption fails
- **WHEN** a queued message cannot be encrypted when its turn comes
- **THEN** it is reported as `refused`, no line of it is sent, and the next one follows
