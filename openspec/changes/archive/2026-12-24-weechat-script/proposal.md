# Proposal

## Why

The helper can do everything the protocol needs, but only by JSON lines typed by hand. This change
adds `chut.py`, the WeeChat script that makes chut usable, and that keeps plaintext away from IRC
and from the disk.

## What Changes

- A chut buffer for encrypted chat with one peer, separate from the normal query.
- `/chut` with `peer`, `pin`, `start`, `rekey`, `restart` and `guard`. Without an argument it shows
  the status. The script never pins or starts by itself.
- The helper starts and stops with the script. After an unexpected end, only `/chut restart`
  starts it again.
- A guard stops everything that would reach the peer unencrypted, also from the normal query.
- Chat is never written to disk: not to logs, not to the input history, not to the file of
  `/upgrade`.
- Each message shows what happened to it: waiting, not sent, or possibly not sent. While the peer
  is offline, messages wait.
- Colours, bold and similar formatting work as in IRC. Other control characters are made visible.
- `check.sh` also checks the Python code, and tests two WeeChats with two real helpers.

Not in this change: more than one peer, groups, saving history, an installer or a package.

## Capabilities

### New Capabilities

- `weechat-script`: what the user sees and can do in WeeChat, which lines pass between IRC and the
  helper, and what the script must keep away from IRC and from the disk.

### Modified Capabilities

None. The helper, its interface and the protocol stay as they are.

## Impact

- New: `chut.py`, `pyproject.toml` (settings of the tools only), `tests/python/`.
  Changed: `check.sh`, `tests/check_test.sh`, `README.md`, `.gitignore`.
- No Rust code changes, and no change to the TLA+ model.
- `chut.py` uses only Python's standard library. For development only: `pytest` 9.0.3, `mypy` 1.19.1
  and `ruff` 0.15.14, agreed with the user. `check.sh` also needs WeeChat.
- WeeChat's configuration gets the script's settings, and the peer's nick in the list of
  `/notify`.
