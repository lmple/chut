# Tasks

No Rust in this change, so the broken variants play the role of failing tests:
each property's variant is written with it and must fail in TLC. From 1.3 on,
every group ends with `./check.sh` passing.

## 1. Tooling

- [x] 1.1 Add `.gitignore` for `tools/tla2tools.jar` and TLC's output, put the pinned jar in `tools/`, and verify its SHA-256 matches D12 and `git status` does not list it
- [x] 1.2 Write a trivial TLA+ module with one passing and one failing configuration, and verify which TLC exit codes and messages identify a pass, a violated invariant, a violated temporal property and a parse error
- [x] 1.3 Write `check.sh` (strict OpenSpec validation, jar hash, every configuration with its expected result) and verify it fails when the jar is missing, the hash is wrong, a passing configuration fails, or a broken variant passes; `shellcheck` is clean
- [x] 1.4 Update `README.md` (what chut is, unaudited, known gap in authentication, `./check.sh`) and verify the documented commands run as written

## 2. Session model: one session, no faults

- [x] 2.1 Model peers, saved state, memory, unsent lines, the network set, pins, start commands, offer, Welcome and acknowledgement in `formal/Session.tla`, and verify that TLC reaches a session active on both sides
- [x] 2.2 Add chat with counters, the queue and forged messages, with `TypeOK`, `NoPlaintextOnWire`, `PinnedPeerOnly`, `ConsentBeforeInstall`, `AuthBeforeChange`, `AtMostOnce` and `BoundedBuffers`; verify each holds and each broken variant is caught
- [x] 2.3 Add update proposals and commits, with `OnlyACommits`, `SameEpochSameState` and `EpochLead`; verify each holds, each broken variant is caught, and the crossed proposal and commit is reachable

## 3. Faults

- [x] 3.1 Add crashes between saving and sending, with `PersistBeforeSend` and `NoKeyReuse`; verify both hold, both broken variants are caught, and an update completed after such a crash is reachable
- [x] 3.2 Add state loss on one side and replacement sessions; verify all safety properties still hold and that replacement after A's and after B's loss, and an old offer answered and then replaced, are reachable

## 4. Liveness

- [x] 4.1 Add the lossy network with resending and the fairness assumptions of D9, and verify `Convergence` for updates, crashes and state loss
- [x] 4.2 Verify that `Convergence` fails for each of its three broken variants, and that a commit acknowledged twice is reachable

## 5. Results

- [x] 5.1 Write `formal/README.md` with, for each configuration, its bounds, distinct states, depth and run time from an actual run, the fairness assumptions, and what remains unproven; verify the numbers against the TLC output
- [x] 5.2 Update the specs and design with anything the model changed, and verify that every requirement still appears in D11 and `./check.sh` passes from a clean checkout plus the jar

## Workflow follow-up

- On any counterexample in the real model: stop, show the trace, and decide with the user whether the spec or the model is wrong.
- Archive the change after the user's review.
