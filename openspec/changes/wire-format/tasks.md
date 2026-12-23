# Tasks

Every behaviour starts with a failing test. The TLA+ model does not change, so there are
no TLA+ tasks. Every group ends with `./check.sh` passing, and with each new safeguard
removed once to see that a test fails.

## 1. Frames

- [x] 1.1 Add `base64ct` and `proptest` as in D9; verify that only the four expected crates are new in `Cargo.lock`, that `cargo tree` shows no `proptest` in the program, and that the user's `cargo audit` finds nothing new
- [x] 1.2 Parse frames (WIRE-1, WIRE-7); verify every scenario, random text, and valid frames with one changed, missing or added character
- [x] 1.3 Split messages for a prefix and target (WIRE-2, WIRE-3, WIRE-4); verify with random sizes that no line exceeds 512 bytes, at most 3 characters of a full line stay unused, more than 64 frames are refused, and less than 64 payload characters are refused

## 2. Reassembly

- [x] 2.1 Rebuild messages (WIRE-3, WIRE-5); verify every scenario, and with random order, copies and losses that the result is the exact message or none
- [x] 2.2 Handle contradictions as in D4; verify that after random forged frames two undisturbed passes always complete the message
- [x] 2.3 Enforce the limits of WIRE-6; verify the eviction order, the expiry just before and after 30 minutes, and that thousands of random ids never hold more than 4 partial messages

## 3. Sending

- [x] 3.1 Pace lines and keep messages in order (WIRE-8); verify the 20-line scenario to the second, and with random queues that no window of time holds more lines than allowed and no two messages mix
- [x] 3.2 Restart interrupted messages (D5); verify a disconnect after 5 of 12 lines, a changed line length, and a message that no longer fits
- [x] 3.3 Resend the control message (WIRE-9); verify the time of every attempt, the reconnect, the single report after 5 attempts, and that a confirmation stops it in the middle of a message
- [x] 3.4 Connect two sides through a random channel that loses, reorders, repeats and forges lines; verify that every control message arrives in the end, that it does not without resending, and the slowest pace of D6

## 4. Helper

- [x] 4.1 Read input in its own thread and wait for deadlines (D2); verify that all existing tests pass unchanged, that a panic while reading is still `internal` without its text, and that a timer fires without input
- [x] 4.2 Limit reports as in D7; verify that 1000 forged lines give one report and, a minute later, one count, without any received text
- [x] 4.3 Handle `irc_state` and `irc_line` (D8, API-3); verify null, missing and too long prefixes, that text without the marker is ignored, that a message in several lines gives `unknown_session`, and that a message put in the outbox by the test comes out as `send_line`
- [x] 4.4 Add `--burst` and `--interval` to `chut helper`; verify the limits, wrong and repeated arguments, and that `init` refuses them; document them in the README
- [x] 4.5 Send random lines and commands to the running helper; verify that it keeps answering `status`
- [x] 4.6 Verify `./check.sh` in a clean copy with only the jar and the fetched crates added, and that every row of D10 has a passing test

## Workflow follow-up

- If a test shows that a spec or the design is wrong: stop, show it, and decide with the user.
- Archive the change after the user's review.
