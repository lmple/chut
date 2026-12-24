# Tasks

Every behaviour starts with a failing test. Tests use throwaway keys in temporary
directories. Every group ends with `./check.sh` passing, and with each new safeguard
removed once to see that a test fails.

## 1. Model

- [x] 1.1 Add the defect in which late chat confirms a commit, and the reachability check of a commit that was set aside (D9); verify that TLC finds the violation and reaches the state
- [x] 1.2 Add `SessionUpdates.cfg` and `SessionUpdatesCrash.cfg` with three updates in one session (D9); verify that every property holds, and update `formal/README.md` with bounds, state counts and what remains unproven

## 2. MLS and database

- [x] 2.1 Make a proposal, answer it, commit alone and apply a commit (D2; SES-13); verify that all keys are new that should be, and correct the table of sizes if it differs
- [x] 2.2 Check what an update may change (D4; SES-12); verify every refusal with messages made directly with OpenMLS, and that nothing changes
- [x] 2.3 Read the kind and the epoch of an encrypted message (D5), and suggest `rekey` after too many lost messages (D8; SES-19); verify late chat of one and two epochs before, and 1001 lost messages followed by an update
- [x] 2.4 Add the two columns with schema version 4 (D3); verify that a version 3 file is refused with a hint and unchanged, and that what does not belong together is damage

## 3. Rules

- [x] 3.1 `rekey` on either side, the answer to a proposal, and what confirms a commit (D2; SES-13, SES-16); verify every scenario, also after a restart
- [x] 3.2 Crossing, repeated and late control messages (D5; SES-17, SES-18); verify that ordinary ones cause no report
- [x] 3.3 start, expiry and a new pin during an update (D3; SES-11, SES-26); verify each on both sides
- [x] 3.4 Add updates to the random test of the rules; verify that both sides still find a common session and that chat is shown at most once

## 4. Schedule and helper

- [x] 4.1 Decide when the daily update is due (D7; SES-14); verify every condition just met and just missed, and that the helper does not wake up without a reason
- [x] 4.2 Connect `rekey`, `updated` and `updating` (API-5, API-12), and hold chat back with its own reason (D6; SES-15, SES-29); verify every scenario by the order of the lines, and with two running helpers
- [x] 4.3 Update the README: `rekey`, the daily update, its events, what waits meanwhile, and what still does not work

## 5. Both sides together

- [ ] 5.1 Add updates to the random networks with chat, starts and crashes; verify that both sides end in the same epoch and that shown and missing messages still add up
- [ ] 5.2 Kill either helper at every write during an update; verify that nothing is sent before it is saved, and that both sides reach the same epoch
- [ ] 5.3 Flood both sides with old, changed and repeated proposals and commits; verify that the state stays the same, and search all output for the keys of every epoch
- [ ] 5.4 Verify `./check.sh` in a clean copy with only the jar and the fetched crates added, and that every row of D10 has a passing test

## Workflow follow-up

- If a test or the model shows that a spec or the design is wrong: stop, show it, and decide with the user.
- Archive the change after the user's review.
