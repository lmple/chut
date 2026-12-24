# Design

## Context

See proposal.md for the motivation. The helper's interface is fixed (API-1 to API-12), and the
helper does not change. All decisions about behaviour were made with the user beforehand.

Measured with WeeChat 4.10.6 and Python 3.14, without a window, against a small IRC server on the
same machine, and with the real helper:

| Question | Result |
|---|---|
| An error inside a modifier for outgoing lines | **WeeChat sends the original text to the server** |
| Text typed in a buffer of a script | Never reaches a server, also after an error |
| `irc_out1_privmsg` and `irc_out1_notice` | See typed text, `/me`, `/msg`, `/query`, `/notice`, `/ctcp`, `/dcc`, `/quote` in any form, and automatic replies. An empty result sends nothing |
| `/quote PRIVMSG a,b :x` | One call with the whole list of targets |
| A line stopped only there, without `echo-message` | **`/msg`, `/query` and `/ctcp` are still shown as if sent, and logged** |
| `/quote` with a carriage return first | WeeChat calls no modifier with a known name, and sends it. Some servers take it for a line end |
| `hook_command_run` | Sees the `/msg` inside `/eval`, `/repeat`, `/wait`, `/command`, `/allserv` and aliases. Stops `/msg` before that, also through an alias. Stopping `/input return` leaves the text in the input line |
| `irc_out1_*` during `/quote` | Called before the command returns, also if WeeChat sends the line later |
| Logging | Every buffer is logged, unless its variable `no_log` is set |
| `/upgrade` | Writes the text of all buffers to a file, also with `no_log`. **It also writes the input history of all buffers together, which `/history clear` does not empty and scripts cannot delete from** |
| Handling Enter in the script | The text gets into no history and is not in that file. `/input split_return` is a second way to press Enter, and puts it there. No other action of `/input` does |
| `/debug dump`, and a crash | Write the last 100 lines of each buffer, the text left in the input line and its undo history to WeeChat's own log `weechat.log`. Scripts cannot prevent it |
| `hook_process` for the helper | WeeChat kills it at the end, and the next start reports `unclean_stop` |
| `subprocess` with pipes, closed at the end | Exit status 0 and no `unclean_stop`, for `/quit`, `/python unload` and `/upgrade` |
| Printing received text | A line break with a tab makes a complete forged line; a zero byte makes printing fail; WeeChat's own codes (19, 1A, 1B, 1C) are obeyed |
| `irc_color_decode` | Translates the IRC codes, and leaves 11, 19 and 1B as they are |
| A printed line | Message and prefix can be changed later |
| Text that starts with `/` | `/usr/bin/env`, `/ x` and `/* x */` are text for WeeChat. Each line of a pasted command is handled on its own |
| `/notify` | With MONITOR, reports every change at once. Without it, reports at once after `/notify add`, and otherwise within about a minute, also after connecting |
| WeeChat's flood protection | One line every 2 seconds by default |

## Goals / Non-Goals

**Goals:** plaintext reaches neither IRC nor the disk, also if the script has a bug; the user always
knows what happened to a message; a script that stays small and holds no key and no protocol state.

**Non-Goals:** several peers; saved history; delivery receipts; protection from other scripts in the
same WeeChat; versions of WeeChat other than the tested one.

## Decisions

### D1. One file in two parts
`chut.py` has pure functions and small immutable classes first, and then the part that calls WeeChat.
The pure part covers safe text, frames, targets of outgoing lines, commands, message states,
presence, nicks and splitting the helper's output. It never calls the `weechat` module, so it can be
tested without WeeChat.

The script registers only when WeeChat runs it, not when a test imports it.

*Alternative:* a package of several modules. Better to read, but harder to install and to update for
the peer.

### D2. The helper as a process
`subprocess.Popen` with pipes, without a shell. `stderr` goes to `/dev/null`, because WeeChat would
otherwise show it on the terminal; the helper reports errors as events.

- **Output:** `hook_fd`, in pieces of at most 64 KiB, joined as bytes and split at line breaks. A line
  longer than the limit ends the helper (WEE-19).
- **Input:** the pipe is non-blocking. What does not fit is kept, up to 1 MiB, and written when the
  pipe is free. A plain write could block WeeChat for ever if both sides wait for each other.
- **Stop:** close the input, wait at most 2 seconds, then kill. After a kill, the next start says
  `unclean_stop`, which is then true.
- **End:** when the output closes without a stop, or the helper no longer reads its input, it is an
  unexpected end (WEE-4). What it has written until then is still handled, since it may say why.
- The helper gets a session of its own, so that closing the terminal does not kill it before it has
  stopped cleanly.

*Alternative:* `hook_process`, which is simpler, but WeeChat kills it (see the table).

### D3. Lines from and to IRC
- **In:** the signal `<server>,irc_raw_in_privmsg`, which can hide a line before WeeChat shows, logs or
  opens anything. The line is parsed by WeeChat. A frame from the peer to the user's own nick goes
  to the helper. A frame from the user themselves is an echo and only hidden.
- **Out:** `/quote PRIVMSG <nick> :<frame>` in the server's buffer, with a mark that is set only during
  this call. Only the exact line that is being sent passes the guard.
- **`irc_state`** always has `prefix_len` null, so the helper assumes the longest prefix. That can cost a
  line in long messages, but never cuts one if the server changes the user's host.

### D4. Presence and nicks
`connected` is true if the server is connected and the peer is not known to be offline:

| Event | Effect |
|---|---|
| `irc_notify_quit` for the saved nick | Offline, unless another nick is being followed |
| `irc_notify_join` for the saved nick | Online, and back to the saved nick |
| A frame from the peer | Online until the next `irc_notify_quit` or 401 |
| 401 for the nick in use | Report. Stop following. The saved nick is offline only if WeeChat also says so, because otherwise no later signal would end it |
| Nick change of the nick in use | Follow it, online. A name that cannot be one nick, such as a channel, is reported and not followed |
| Quit of the nick in use | The same without a report: back to the saved nick, with what WeeChat knows about it |

The script adds the saved nick to `/notify`, and removes it on a new `/chut peer` only if it had added
it. A followed nick is not added, because WeeChat saves that list.

### D5. The guard
```
typed text, /msg, /me, /ctcp ...  --> 1. hook_command_run --> WeeChat --> 2. irc_out1_* --> server
                                          | hint, text kept                | dropped, reported
/quote, other scripts, replies  ------------------------------^
```

1. Checks what is entered in any buffer, and then every `/msg`, `/query` with text, `/me`, `/notice`,
   `/ctcp`, `/dcc` and `/quote`, also from aliases and other commands. Stopped at Enter, the text stays in
   the input line and out of WeeChat's history. It only prevents misleading lines, logs and history,
   with one exception: only here can a `/quote` with a carriage return be recognised.
2. Decides, for `PRIVMSG`, `NOTICE`, `CPRIVMSG` and `CNOTICE`. It drops a line unless it can show that no target is guarded: it skips tags and prefix,
   splits the targets at commas, cuts each at `!`, `@` or `%`, and compares without case. What it
   cannot read is dropped. Its whole body is inside `try`, and the answer to an error is to drop.

Guarded are the saved nick and all nicks followed since the script was loaded. Otherwise a server
could rename the peer and so take the guard away from the old name.

*Alternative:* only the second check. It is enough against sending, but WeeChat would show and log
the text as if it had been sent.

### D6. Text
```
text --> split at line breaks --> make codes visible --> irc_color_decode --> print
```
- Let through are 02, 03, 04, 0F, 16, 1D, 1E and 1F, and only in chat. Everywhere else they are made
  visible, too.
- Made visible are all other characters of the Unicode category Cc, and those that change the
  direction (202A to 202E, 2066 to 2069, 200E, 200F, 061C). Joiners stay, because emoji need them.
- Notes and the mark of further lines are in the prefix column, which the script alone writes.

### D7. The buffer
- Created with `no_log` already set. On the signal `upgrade`, the helper is stopped and the buffer
  closed, with its lines and its input line. After `/upgrade -save` the helper starts again.
- **The script handles Enter itself** (`/input return` and `split_return`), also for `/me ` and `//`,
  so WeeChat's history never gets the text. It keeps the last 100 entries for the arrow keys in memory. Other commands go to WeeChat.
- Every message has a tag with its id. A new state changes the mark in the prefix of the line with
  that tag. If that line no longer exists, the line with the reason is still shown.
- The marks are short, because WeeChat makes the column of the prefixes as wide as its longest entry,
  and leaves it so: 72 characters for the longest reason. So reasons stand elsewhere (WEE-11).
- Lines with chat have the tag `no_log` as well, in case the user removes the variable of the buffer.
- The title shows peer, session, number of waiting messages and guard.
- Closing the buffer does not stop anything. It opens again with `/chut` or the next message.

### D8. Errors
Every function that WeeChat calls has the same wrapper. It catches everything, and prints the kind of
error and the line number, never its message, because that can contain chat. WeeChat writes Python's
own reports to its log. The wrapper returns what is safe in each place: drop for the guard, hide for
an incoming frame, stop for Enter in the chut buffer.

### D9. What "sent" means
The helper reports `sent` when all lines were handed to WeeChat. WeeChat then sends one line every 2
seconds, and the helper hands over up to 4 at once. So the last lines can still wait in WeeChat for
about 6 seconds, and are lost if it quits. The next message then shows the peer a gap. WeeChat's
option is left alone, since it protects the user from being disconnected. The README names it.

### D10. Tests
- **Fast:** `pytest` imports `chut.py` with an empty `weechat` module and tests the pure part.
- **Real:** headless WeeChats with their own directories, real helpers with throwaway keys, and an IRC
  server of about 150 lines on the same machine. It can echo, know MONITOR or not, rename, drop
  and forge. Tests enter text and read buffers through a small extra script in WeeChat, the probe. They wait for conditions with a time limit, and for a fixed
  time only to show that nothing happens.
- **At the end of every test with both sides:** the words that were entered are searched in everything
  the server received and in all files of both WeeChats and helpers.
- `check.sh` runs `ruff format --check`, `ruff check`, `mypy` and `pytest`, and names a missing tool.

### D11. How each requirement is checked
The TLA+ model is about the protocol between two helpers. **It leaves out** the script completely:
WeeChat, presence, the guard, display and files. The script adds no message and no rule to the
protocol. If it loses or delays a line, that is the loss and delay the model already has.

| Requirement | Fast tests | Real WeeChat |
|---|---|---|
| WEE-1, WEE-2 | Comparison of nicks, following, return, limit | Frames of others; rename and return |
| WEE-3, WEE-4 | - | Every way to end; helper killed, stopped, missing |
| WEE-5, WEE-6 | Check of a frame | Every line at the server; echo; order |
| WEE-7 | Every row of D4 | With and without MONITOR |
| WEE-8 | - | Search of all files, also of `/upgrade -save` |
| WEE-9, WEE-10 | Every character of Cc and of direction; random text | Lines as WeeChat stores them |
| WEE-11, WEE-12 | Order of states; own history | Line changed in place; `/me` on both sides |
| WEE-13, WEE-14 | Commands and their refusals; age | Pin, offer and start with two sides |
| WEE-15 to WEE-17 | Targets, random lines | Every way in the table; an error forced in the check |
| WEE-18 | - | An error forced in each function that WeeChat calls |
| WEE-19 | Splitting at every position | Program in place of the helper that floods or does not read |

**Broken variants:** each check of the guard, the visible codes, the wrapper, the emptying before an
upgrade, handling Enter and the limits are removed once to see that a test fails.

## Risks / Trade-offs

- [The guard works only while the script is loaded] -> stated in the README. No other place exists.
- [Another script changes outgoing lines, for example FiSH with a key for the same nick] -> frames
  would arrive damaged, never as plaintext; the README says to remove that key first.
- [Text stopped in the query stays in its input line, and `/upgrade` writes that to its file] -> it is
  text typed in a buffer of WeeChat; the hint tells where to write instead.
- [A DCC chat that the user accepts goes past the IRC server and the guard] -> stated in the README.
- [Other scripts, triggers and WeeChat's relay can read the buffer] -> they run with the user's rights;
  the README names relay and scripts that log or forward notifications.
- [A command mistyped in the chut buffer, like `/ms secret`, gets into WeeChat's history] -> it is a
  command and not chat; it is not sent, but can reach the file of an upgrade.
- [After a crash, WeeChat's log has the last chat] -> stated in the README, with the file to delete.
- [WeeChat's memory can be written to swap or a crash dump] -> as with the helper: full-disk
  encryption.
- [Presence comes from the server, which can lie] -> it can only delay or lose messages, as always.
- [A followed nick has no `/notify`] -> its quit is seen in the shared channel, otherwise 401 reports
  the loss.
- [Only one version of WeeChat is tested, and no real IRC server] -> stated in the README; to be tried
  by hand before relying on chut.
