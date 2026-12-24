# Tasks

Every behaviour starts with a failing test. Tests use throwaway keys and WeeChat directories in
temporary places, and an IRC server on the same machine. Every group ends with `./check.sh` passing,
and with each new safeguard removed once to see that a test fails. The TLA+ model does not change.

## 1. Tools and pure part

- [x] 1.1 Add `pyproject.toml`, the four Python checks in `check.sh` and the ignored cache directories (D10); verify with `tests/check_test.sh` that a missing tool and a failing test are reported
- [x] 1.2 Safe text and formatting (D6; WEE-9, WEE-10); verify every control and direction character, and random text
- [x] 1.3 Frames, nicks, targets of outgoing lines and presence (D3, D4, D5; WEE-1, WEE-2, WEE-7, WEE-15); verify every row of D4 and every form of `/quote`
- [x] 1.4 Splitting the helper's output, commands, message states and own history (D2, D7; WEE-11 to WEE-14, WEE-19); verify a cut at every position, and each refusal

## 2. Helper and connection

- [x] 2.1 The IRC server for tests, and a way to drive a headless WeeChat (D10); verify that a test sees a plaintext message at the server and in the log when the script is not loaded
- [x] 2.2 Start, stop and unexpected end of the helper (D2, D8; WEE-3, WEE-4, WEE-18, WEE-19); verify every way to end, and programs that flood or do not read
- [x] 2.3 Lines from and to IRC, `/chut peer`, presence and following (D3, D4; WEE-1, WEE-2, WEE-5 to WEE-7); verify with and without MONITOR and echo

## 3. Buffer and commands

- [x] 3.1 The buffer, entering chat and message states (D7; WEE-10 to WEE-12); verify lines that change in place, and the arrow keys
- [x] 3.2 Nothing on disk (D7; WEE-8); verify by searching all files after logging everything and after `/upgrade -save`
- [x] 3.3 `pin`, `start`, `rekey`, `restart` and the status (WEE-13, WEE-14); verify that nothing happens without a command

## 4. Guard

- [x] 4.1 The check before the server (D5; WEE-15, WEE-16); verify every way to send, a rename by the server, and an error forced inside it
- [x] 4.2 The check of text and commands, the hint, and `/chut guard` (D5; WEE-16, WEE-17); verify that stopped text is neither shown as sent nor logged

## 5. Both sides together

- [x] 5.1 Two WeeChats pin, start, chat both ways, replace keys, rename, go offline and come back; verify what each side shows, and that no plaintext is at the server or in any file
- [x] 5.2 Kill either helper and drop, repeat and forge lines at the server during chat; verify that shown and missing messages add up and that nothing is shown twice
- [x] 5.3 README: installation, settings, commands, what the notes mean, limits; verify by following it with empty directories
- [x] 5.4 Verify `./check.sh` in a clean copy with only the jar and the fetched crates added, and that every row of D11 has a passing test

## Workflow follow-up

- If a test shows that the spec or the design is wrong: stop, show it, and decide with the user.
- Try chut by hand on a real IRC server, with both users, before relying on it.
- Archive the change after the user's review.
