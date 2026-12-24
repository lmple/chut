# Spec Delta

## ADDED Requirements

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
