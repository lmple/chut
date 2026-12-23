# Spec Delta

## MODIFIED Requirements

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
