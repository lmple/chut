# Spec Delta

## MODIFIED Requirements

### Requirement: ERR-2 Error codes
Every error SHALL have one code from this list. Fatal: `version_mismatch`, `no_identity`, `state_locked`, `state_exposed`, `state_damaged`, `save_failed`, `internal`. Not fatal: `bad_command`, `refused`, `bad_frame`, `rejected_message`, `unknown_session`, `unpinned_identity`, `unsupported_version`, `unsupported_suite`, `psk_mismatch`, `unconfirmed`, `expired`, `unclean_stop`, `session_lost`. `bad_command` is fatal only before `hello`. Supports INV-1.

#### Scenario: Error names its cause
- **WHEN** a Welcome is refused because it lacks the configured PSK
- **THEN** the code is `psk_mismatch` and the message says what the user can do

#### Scenario: Bad command before and after hello
- **WHEN** an unknown command arrives as the first line, or later
- **THEN** `bad_command` has `fatal` true and the helper exits in the first case, and `fatal` false in the second

### Requirement: ERR-6 Damaged or exposed state
The helper SHALL refuse to run if its state is damaged or if its files are accessible to other users. It MUST NOT treat damaged state as an empty one, change the permissions itself, or delete anything. Supports INV-2, INV-6.

#### Scenario: Damaged state file
- **WHEN** the saved state cannot be read completely
- **THEN** the helper reports `state_damaged`, exits, and leaves the file as it is

#### Scenario: One value changed
- **WHEN** a single digit in the saved session has changed since it was saved
- **THEN** the helper reports `state_damaged` at the next start and exits, although the file can still be read
