# Spec Delta

## ADDED Requirements

### Requirement: ERR-10 Missing session file
If the identity exists but the file holding the session is missing, the helper SHALL report `session_lost`, continue without a session, and tell the user that both users must run start. It MUST NOT start a session by itself, and MUST keep the identity and the pin. Supports INV-2.

#### Scenario: Session file deleted
- **WHEN** the helper starts and only the session file is missing
- **THEN** it reports `session_lost` once, its state is `none`, and identity and pin are unchanged

#### Scenario: Session file emptied
- **WHEN** the session file exists but is empty
- **THEN** the helper reports `state_damaged` and exits, and does not treat it as missing

## MODIFIED Requirements

### Requirement: ERR-2 Error codes
Every error SHALL have one code from this list. Fatal: `version_mismatch`, `no_identity`, `state_locked`, `state_exposed`, `state_damaged`, `save_failed`, `internal`. Not fatal: `bad_command`, `refused`, `bad_frame`, `rejected_message`, `unknown_session`, `unpinned_identity`, `unsupported_version`, `unsupported_suite`, `psk_mismatch`, `unconfirmed`, `unclean_stop`, `session_lost`. `bad_command` is fatal only before `hello`. Supports INV-1.

#### Scenario: Error names its cause
- **WHEN** a Welcome is refused because it lacks the configured PSK
- **THEN** the code is `psk_mismatch` and the message says what the user can do

#### Scenario: Bad command before and after hello
- **WHEN** an unknown command arrives as the first line, or later
- **THEN** `bad_command` has `fatal` true and the helper exits in the first case, and `fatal` false in the second
