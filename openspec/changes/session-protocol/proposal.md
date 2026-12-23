# Proposal

## Why

chut has settled goals but no written protocol. Loss, replay, crashes and state
loss interact in ways that are hard to get right in code, and OpenMLS leaves
several of them to the application. Specifying the session and model-checking it
first finds those mistakes while they are cheap.

## What Changes

- Specs for the session lifecycle, the IRC wire format, the helper's JSON
  protocol and error handling.
- A TLA+ model of the session, `formal/Session.tla`, with TLC configurations for
  safety and liveness.
- Evidence that the model is not vacuous: reachability checks, and one broken
  variant per property in which TLC finds a counterexample.
- `./check.sh`, which runs `openspec validate --all --strict` and TLC on every
  configuration.
- README: what chut is, that it is unaudited, and how to run the checks.

No Rust and no WeeChat code.

## Capabilities

### New Capabilities
- `session-lifecycle`: identities, roles, starting and replacing a session, key
  updates, confirmation, replay protection and recovery after a crash.
- `wire-format`: how protocol messages become IRC lines and back: frames,
  fragmentation, reassembly limits, throttling and resending.
- `helper-protocol`: the versioned JSON lines exchanged between the WeeChat
  script and the helper.
- `error-handling`: what happens on every kind of failure, and what the user is
  told.

### Modified Capabilities

None.

## Impact

- New: `formal/`, `check.sh`, `.gitignore`, and `tools/tla2tools.jar` (TLC
  v1.8.0, ignored by git, checked by SHA-256). Changed: `README.md`.
- Tools needed to run the checks: Java and `openspec`, both installed.
- The later Rust change implements these specs with OpenMLS 0.10.0 or newer.
