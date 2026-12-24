# helper-protocol Specification

## Purpose

Defines the versioned JSON lines between the WeeChat script and the helper, so
that the script stays thin and never handles keys, framing or session state.

## Requirements

### Requirement: API-1 JSON lines
Each message SHALL be one JSON object in UTF-8 on one line of at most 65536 bytes, sent on the helper's stdin (commands) or stdout (events), with a string field `type`. The helper MUST write nothing else to stdout. Supports INV-1, INV-5.

#### Scenario: Line too long
- **WHEN** the script sends a line of more than 65536 bytes
- **THEN** the helper discards it without buffering all of it and reports `bad_command`

### Requirement: API-2 Version check
The script SHALL first send `hello` with `v`: 1, and the helper SHALL answer with its own `hello`, containing `v`, its identity fingerprint, and its role if a peer is pinned. On a different version the helper MUST report `version_mismatch` and exit without touching the session. Supports INV-2.

#### Scenario: Command before hello
- **WHEN** the first line is not `hello`
- **THEN** the helper reports `bad_command` and exits

#### Scenario: Newer script
- **WHEN** the script sends `hello` with `v`: 2
- **THEN** the helper reports `version_mismatch` and exits

### Requirement: API-3 Commands
The helper SHALL accept these commands: `hello`, `irc_state` (connected, target, prefix_len, which is null if unknown), `irc_line` (text), `pin` (fingerprint), `start`, `rekey`, `send_chat` (id, text), `status` and `shutdown`. An unknown command, or an unknown, missing or mistyped field, MUST be refused with `bad_command` and have no other effect. Supports INV-2.

#### Scenario: Mistyped field
- **WHEN** the script sends `pin` without a fingerprint
- **THEN** the helper reports `bad_command` and the pin is unchanged

#### Scenario: Prefix not known yet
- **WHEN** the script sends `irc_state` with `prefix_len` null
- **THEN** the helper accepts it and assumes the longest prefix

#### Scenario: Prefix left out
- **WHEN** the script sends `irc_state` without `prefix_len`
- **THEN** the helper reports `bad_command`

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

### Requirement: API-6 Only frames reach IRC
`send_line` SHALL be the only event whose text is meant for IRC, and its text MUST always be a valid frame. No other event, and no error, may be sent to IRC. Supports INV-1.

#### Scenario: Chat without a session
- **WHEN** the script sends `send_chat` and there is no session
- **THEN** the helper answers with `chat_status` `refused` and emits no `send_line`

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

### Requirement: API-8 No secrets on the interface
Private keys, the PSK and session state SHALL never appear in any command, event, argument or environment variable. The PSK MUST be read from a file with mode 0600. Chat text appears only in `send_chat` and `chat`. Supports INV-6.

#### Scenario: PSK file readable by others
- **WHEN** the PSK file has mode 0644
- **THEN** the helper reports `state_exposed` and exits

### Requirement: API-9 One helper per state directory
The helper SHALL hold an exclusive lock on its state directory while it runs. A second helper on the same directory MUST report `state_locked` and exit without reading or changing the state. Supports INV-3.

#### Scenario: WeeChat started twice
- **WHEN** a second helper starts on a directory already in use
- **THEN** it exits with `state_locked` and the first one is unaffected

### Requirement: API-10 Stopping
On `shutdown` or end of input, the helper SHALL stop sending, release its lock and exit. Unconfirmed control messages MUST stay saved for the next start. Supports INV-3.

#### Scenario: WeeChat closes during an update
- **WHEN** stdin closes while a commit is unconfirmed
- **THEN** the helper exits, and after the next start and connection it resends that commit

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

### Requirement: API-12 Key updates
`rekey` SHALL be answered with a `session` event with the state `updating`, or with an `error` `refused` that says why. When an update is complete, each helper MUST emit `updated` once with the new epoch, before any chat sent with the new keys: B when it has accepted the commit, and A when B has confirmed it. Supports INV-2.

#### Scenario: B asks for an update
- **WHEN** B's script sends `rekey` and no message is lost
- **THEN** B reports `updating` and then `updated`, A reports the same without a command, and both name the same epoch

#### Scenario: Refused
- **WHEN** the script sends `rekey` while an update is in progress
- **THEN** the helper answers with `refused`, and the update goes on unchanged

#### Scenario: Chat confirms the update
- **WHEN** B's acknowledgement is lost and its chat arrives at A
- **THEN** A emits `updated` before that chat

#### Scenario: Crash after saving
- **WHEN** a helper is killed after saving a completed update and before reporting it
- **THEN** the next start reports `unclean_stop`, and `status` shows the new epoch
