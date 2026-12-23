# Spec Delta

## ADDED Requirements

### Requirement: SES-24 Creating the identity
The identity key SHALL be created only by the `init` command, which the user runs outside the helper protocol. `init` MUST print the new fingerprint, and MUST refuse without changing anything if the state directory already holds an identity, a pin or a session. A helper that finds no identity MUST report `no_identity` and exit without creating anything. Supports INV-2.

#### Scenario: First use
- **WHEN** the user runs `init` and the state directory is missing or empty
- **THEN** an identity is created and its fingerprint is printed

#### Scenario: Init repeated
- **WHEN** the user runs `init` and an identity exists
- **THEN** it refuses, and the identity is unchanged

#### Scenario: Wrong or lost directory
- **WHEN** the helper starts on a directory that is missing or holds no identity
- **THEN** it reports `no_identity`, exits, and creates no file

#### Scenario: Only the identity was lost
- **WHEN** the user runs `init` and a pin or a session exists without an identity
- **THEN** it refuses and names the files it found

#### Scenario: Crash during init
- **WHEN** `init` is killed at any point
- **THEN** there is either a complete identity, or none and `init` can be run again

### Requirement: SES-25 Fingerprint format
A fingerprint SHALL be shown and accepted only as exactly 64 lowercase hexadecimal digits. A shortened or otherwise different form MUST be refused, never completed or converted. Supports INV-2.

#### Scenario: Shortened fingerprint
- **WHEN** the script sends `pin` with the first 16 digits of a fingerprint
- **THEN** the helper reports `bad_command` and the pin is unchanged
