# chut

End-to-end encrypted 1:1 chat over IRC for WeeChat, meant to replace FiSH. For
two people with one device each.

**Not audited, and not usable yet.** So far there is a specification, a
model of it, and a program that can create an identity, pin a peer, start an encrypted
session and send chat in it. It cannot replace a session's keys yet, and there is no
WeeChat script. Do not rely on chut to protect anything.

Known gap: messages are encrypted against a future quantum computer, but
identities are not. Someone who can forge Ed25519 signatures could impersonate
your peer.

## Build

Needs Rust 1.94 or newer and a C compiler, for the bundled SQLite.

```sh
cargo fetch --locked
cargo build --locked --release
```

## Use

| Command | What it does |
|---|---|
| `chut init` | Creates your identity, once, and prints its fingerprint: 64 hexadecimal digits for your peer to pin |
| `chut helper` | Talks JSON lines with the WeeChat script, which will start it |

| Option | What it does |
|---|---|
| `--state-dir DIR` | Uses another directory; for both commands |
| `--burst LINES` | `helper` only: sends at most this many IRC lines at once, 1 to 20 (default 4) |
| `--interval SECONDS` | `helper` only: then sends one line every so many seconds, 1 to 10 (default 2) |

Use a smaller burst or a longer interval if your IRC server disconnects you for flooding.

### Starting a session

You and your peer each send the helper these commands, in any order:

| Command | What it does |
|---|---|
| `{"type":"pin","fingerprint":"..."}` | Trusts your peer's fingerprint. Compare it over another channel first. Pinning another one deletes the session |
| `{"type":"start"}` | Agrees to one new session. It begins when both of you have done this. An old session is kept until then |
| `{"type":"status"}` | Shows the state: `none`, `waiting_for_offer`, `offered`, `welcoming` or `active` |

- Your clocks may differ by up to 1 hour.
- If your peer does not answer within 12 weeks, both of you must run start again.
- If chut says that your peer's offer is older than one already answered, your peer runs
  start again after 10 minutes. If that does not help, stop chut, delete `session.db`, and
  both of you run start again.

### Chat

| Command | What it does |
|---|---|
| `{"type":"send_chat","id":7,"text":"..."}` | Sends text of 1 to 4096 bytes. You choose the `id`, which the status repeats |

| Event | What it means |
|---|---|
| `chat_status` with `queued` | The message waits, and `reason` says for what: the IRC connection, a new session, or lines before it |
| `chat_status` with `sent` | All its lines were given to IRC. It does not mean that your peer has it |
| `chat_status` with `refused` | It was not sent, or not completely, and `reason` says why |
| `chat` | Your peer's message. `late` means that a newer one arrived before it |
| `gap` | `count` messages of your peer are missing. They can still arrive late |

- Up to 50 messages can wait. They are lost if the helper stops.
- Lost messages are not sent again. You see that the last one is missing only when
  another one arrives.
- Pinning another peer refuses everything that waits.
- After more than 1000 lost messages in a row, both of you must run start again.

### Optional pre-shared key

Both of you need the same file `psk` in the state directory before you run start. One of
you makes it, and gives it to the other over a safe channel, not over IRC:

```sh
(umask 077 && openssl rand -hex 32 > ~/.local/state/chut/psk)
```

It must contain exactly 64 lowercase hexadecimal digits. A changed or removed file counts
from the next start.

The program is `target/release/chut`. Your identity and all chat state are in
`$XDG_STATE_HOME/chut`, or `~/.local/state/chut`.

**The state is not encrypted.** Whoever can copy that directory can impersonate you
and read messages for as long as the copied keys are valid.

- Use full-disk encryption, and leave the directory out of backups and syncing.
- Never restore an old copy of it. That is unsupported, and could make chut encrypt
  two messages with the same key.
- chut refuses to run if other users can access the directory.
- Deleted keys are overwritten, but SSDs, snapshots and some file systems can keep old
  copies.
- Protection against a power cut relies on SQLite and on a disk that writes when told
  to. It was tested by killing the program, not by cutting the power.

## Checks

Needs Java, [OpenSpec](https://github.com/Fission-AI/OpenSpec), `cargo-audit`
(Arch: `pacman -S cargo-audit`), the crates from `cargo fetch --locked`, and TLC,
which goes in `tools/`:

```sh
mkdir --parents tools
curl --fail --location --output tools/tla2tools.jar https://github.com/tlaplus/tlaplus/releases/download/v1.8.0/tla2tools.jar
```

| Command | What it does |
|---|---|
| `./check.sh` | Checks the Rust code, validates the specs and runs TLC on every configuration in `formal/`; offline; takes about 10 minutes on 16 cores |
| `cargo audit` | Checks the dependencies for known vulnerabilities; downloads the current advisories |
| `./tests/check_test.sh` | Tests `check.sh` itself |

The specification is in `openspec/specs/`. The designs behind it are in
`openspec/changes/archive/`: `2026-12-23-session-protocol/design.md` for the protocol,
`2026-12-23-helper-foundation/design.md` for the helper,
`2026-12-23-wire-format/design.md` for how messages travel in IRC lines,
`2026-12-23-session-start/design.md` for how a session starts and
`2026-12-24-chat/design.md` for how chat is sent. What the model checks,
its bounds and what remains unproven are in `formal/README.md`.
