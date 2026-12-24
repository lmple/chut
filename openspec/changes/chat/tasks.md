# Tasks

Every behaviour starts with a failing test. Tests use throwaway keys in temporary
directories. Every group ends with `./check.sh` passing, and with each new safeguard
removed once to see that a test fails.

## 1. Model

- [ ] 1.1 Let `EnterChat` only queue, let `Expire` empty a queue that has no session, and add `NoStrandedChat` (D9); verify with TLC that every property still holds in every configuration
- [ ] 1.2 Add the broken variant and the reachability check of D9; verify that TLC finds the violation and reaches the state; update `formal/README.md` with the new state counts

## 2. MLS and database

- [ ] 2.1 Read and write the content of chat (D5; WIRE-4, WIRE-10); verify the limits and every invalid form
- [ ] 2.2 Correct the window to 65 and give too many lost messages their own refusal (D8; SES-19); verify 65 and 66 messages in reverse order, and 1000 and 1001 lost ones
- [ ] 2.3 Pad to 64 bytes (WIRE-11); verify the lengths and lines in D5, and correct the table if they differ
- [ ] 2.4 Add the two columns with schema version 3 (D6); verify that a version 2 file is refused with a hint and unchanged, and that the numbers must fit the row

## 3. Rules

- [ ] 3.1 Send: number, encrypt and save one text (D3; SES-20, SES-21); verify that a refused text uses up neither a key nor a number
- [ ] 3.2 Receive: gaps, late and repeated messages (D7; SES-19, SES-20); verify every scenario, also across a restart
- [ ] 3.3 Chat and starting (SES-10, SES-11, SES-23); verify chat as B's first message, chat that arrives in the old session, and numbers that begin again in the new one

## 4. Queue and helper

- [ ] 4.1 Add the queue and the reasons for waiting (D2; SES-15); verify its limit, its order, and that every message ends as sent or refused
- [ ] 4.2 Let the outbox say when the last line of a chat message was handed over; verify a disconnect in the middle and lines that become shorter
- [ ] 4.3 Connect `send_chat`, `chat`, `gap` and `chat_status` (API-4, API-5, API-7, ERR-1, ERR-4); verify the events of two running helpers, and that nothing is sent if saving fails
- [ ] 4.4 `start`, a new pin and expiry (D4; SES-11, SES-28); verify every scenario by the order of the lines
- [ ] 4.5 Update the README: `send_chat`, its status, gaps, the limits, and what still does not work

## 5. Both sides together

- [ ] 5.1 Chat in both directions over random networks, with starts and crashes in between; verify that nothing is shown twice or changed, that shown and missing messages add up, and that every status is final
- [ ] 5.2 Kill either helper at every write while it sends and receives chat; verify that nothing is sent before it is saved, that no key is used twice, and that nothing is shown twice
- [ ] 5.3 Search everything printed for keys and for chat outside `chat`, and the state directory for chat; verify that nothing appears
- [ ] 5.4 Verify `./check.sh` in a clean copy with only the jar and the fetched crates added, and that every row of D10 has a passing test

## Workflow follow-up

- If a test or the model shows that a spec or the design is wrong: stop, show it, and decide with the user.
- Archive the change after the user's review.
