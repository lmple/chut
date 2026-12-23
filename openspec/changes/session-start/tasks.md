# Tasks

Every behaviour starts with a failing test. Tests use throwaway keys in temporary
directories. Every group ends with `./check.sh` passing, and with each new safeguard
removed once to see that a test fails.

## 1. Model

- [x] 1.1 Add `Expire`, `RedoA` and `RedoB` to `Session.tla` as in D11, switched off in the existing configurations; verify that their state counts do not change
- [x] 1.2 Fix the two mistakes TLC found (D9, D7), and add safety and liveness configurations with the new actions and four reachability checks; verify with TLC that every property holds and all four states are reached
- [x] 1.3 Add broken variants: `RedoA` keeps the old Welcome, `RedoB` without an open start, a dropped update, and no second answer after an expiry; verify that TLC finds the violation it should; update `formal/README.md` with bounds and state counts

## 2. Database

- [x] 2.1 Move the four OpenMLS crates into the program (D12); verify that `Cargo.lock` is unchanged and that the user's `cargo audit` finds nothing new
- [x] 2.2 Create OpenMLS's tables and chut's row with schema version 2 (D3); verify that a version 1 file is refused and unchanged, and that a kill while creating leaves a complete file or none
- [x] 2.3 Add the checksum (D4); verify that one changed value in any table is `state_damaged`, that the file is left alone, and that every way of saving updates the checksum

## 3. MLS

- [ ] 3.1 Make and check offers (D5; SES-4, SES-6, SES-26); verify each check with an offer that fails only that one
- [ ] 3.2 Answer offers and join (SES-8, SES-9); verify every scenario and the Welcomes of a hostile A, and that the PSK is in no table afterwards
- [ ] 3.3 Read the file `psk`; verify the exact form, a missing file, and that no error shows its content
- [ ] 3.4 Encrypt and read acknowledgements (D6); verify an unknown kind, a repeated message, and a message of another group
- [ ] 3.5 Read random and slightly changed messages; verify that nothing panics, nothing is accepted, and the database stays the same

## 4. Rules

- [ ] 4.1 `start` and offers (SES-5, SES-6, SES-7, D8); verify every scenario, in both orders of the two users
- [ ] 4.2 Welcome, acknowledgement and switching (SES-10, SES-11, SES-17); verify every scenario, and that 1000 replayed Welcomes change nothing
- [ ] 4.3 Expiry and repeated start (SES-26, SES-27); verify every scenario with a made-up clock
- [ ] 4.4 Changing the pin and lost state (SES-2, SES-23, D10); verify every scenario, a kill between the two saves, and that a row that does not fit the role, the pin or the saved groups is damage (D3)

## 5. Helper

- [ ] 5.1 Connect the rules with commands, events, outbox and reports (API-4, API-5, ERR-2, ERR-5); verify the events of a complete start, and that nothing is sent if saving fails
- [ ] 5.2 Resume after a restart (API-10, WIRE-9); verify that the same bytes are sent again and that the start command stays open
- [ ] 5.3 Verify that `--burst` and `--interval` reach the outbox
- [ ] 5.4 Update the README: `start`, the file `psk`, the date limits, and what still does not work

## 6. Both sides together

- [ ] 6.1 Connect two running helpers through a channel that loses, reorders and repeats lines; verify that both reach the same session, and record the real numbers of lines
- [ ] 6.2 Kill either helper at every write during a start; verify that both reach the same session after a restart, and that no line was sent before its state was saved
- [ ] 6.3 Search everything printed for the identity key, the PSK and session secrets; verify that none appears
- [ ] 6.4 Verify `./check.sh` in a clean copy with only the jar and the fetched crates added, and that every row of D13 has a passing test

## Workflow follow-up

- If a test or the model shows that a spec or the design is wrong: stop, show it, and decide with the user.
- Archive the change after the user's review.
