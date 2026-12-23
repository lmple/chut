# error-handling Specification

## Purpose

Defines how every failure is handled: nothing is sent, nothing is silently
repaired, and the user learns what happened without secrets being exposed.

## Requirements

### Requirement: ERR-1 Fail closed
On any error while handling a command or a received message, the helper SHALL send nothing to IRC as a result of it and MUST report it. It MUST NOT retry with weaker protection or fall back to plaintext. Supports INV-1, INV-2.

#### Scenario: Encryption fails
- **WHEN** encrypting a chat message fails
- **THEN** no line is sent, the message is reported as refused, and an `error` is emitted

### Requirement: ERR-2 Error codes
Every error SHALL have one code from this list. Fatal: `version_mismatch`, `state_locked`, `state_exposed`, `state_damaged`, `save_failed`, `internal`. Not fatal: `bad_command`, `refused`, `bad_frame`, `rejected_message`, `unknown_session`, `unpinned_identity`, `unsupported_version`, `unsupported_suite`, `psk_mismatch`, `unconfirmed`, `unclean_stop`. Supports INV-1.

#### Scenario: Error names its cause
- **WHEN** a Welcome is refused because it lacks the configured PSK
- **THEN** the code is `psk_mismatch` and the message says what the user can do

### Requirement: ERR-3 Fatal errors
After a fatal error the helper SHALL send no further line, emit the error with `fatal` true, and exit with a non-zero status. The script MUST NOT restart it automatically. Supports INV-1, INV-2.

#### Scenario: Internal error
- **WHEN** the helper detects that its own state is inconsistent
- **THEN** it reports `internal`, exits, and nothing more is sent to IRC

### Requirement: ERR-4 Saving fails
If saving state fails, the helper SHALL NOT send any line that depends on the change, MUST report `save_failed` and exit. The previous saved state MUST remain complete and usable. Supports INV-3.

#### Scenario: Disk full
- **WHEN** the disk is full while a commit is being saved
- **THEN** the commit is not sent, and after a restart the helper is in the previous epoch

### Requirement: ERR-5 Rejected input
A frame or message that is malformed, unauthenticated, replayed or not allowed SHALL be dropped without changing session state. Reports caused by unauthenticated input MUST be limited to one per code per minute, with a count, because anyone on the network can trigger them. Supports INV-4, INV-5.

#### Scenario: Flood of forged messages
- **WHEN** 1000 forged messages arrive within one minute
- **THEN** the user sees one report, a later one gives the count, and the session still works

### Requirement: ERR-6 Damaged or exposed state
The helper SHALL refuse to run if its state is damaged or if its files are accessible to other users. It MUST NOT treat damaged state as an empty one, change the permissions itself, or delete anything. Supports INV-2, INV-6.

#### Scenario: Damaged state file
- **WHEN** the saved state cannot be read completely
- **THEN** the helper reports `state_damaged`, exits, and leaves the file as it is

### Requirement: ERR-7 No secrets in reports
Errors, logs and crash output SHALL NOT contain keys, session state, PSKs, chat text or raw received payloads. State files MUST be created with mode 0600 in a directory with mode 0700. Supports INV-6.

#### Scenario: Undecodable content
- **WHEN** an authenticated message has invalid content
- **THEN** the report gives the code and the message length, and none of the content

### Requirement: ERR-8 Unclean stop
Received chat SHALL be saved as received before it is shown, so that it is never shown twice. If the helper was not stopped cleanly, it MUST emit `unclean_stop` on the next start, saying that the last messages may not have been shown or sent. Supports INV-3, INV-5.

#### Scenario: Crash before showing a message
- **WHEN** the helper crashes after saving a received message and before showing it
- **THEN** the next start reports `unclean_stop`, and a replay of that message is rejected

### Requirement: ERR-9 Untrusted input never crashes the helper
No content received from IRC SHALL be able to crash or stop the helper, or make it use more memory than the fixed limits allow. Supports INV-5.

#### Scenario: Random input
- **WHEN** arbitrary bytes are given as frames and as reassembled messages
- **THEN** the helper rejects them and keeps running
