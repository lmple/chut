# chut

End-to-end encrypted 1:1 chat over IRC for WeeChat, meant to replace FiSH. For
two people with one device each.

**Not audited.** Do not rely on chut where a mistake in it could harm someone. It was tested
with WeeChat 4.10.6 and a small IRC server made for the tests, not yet with real IRC networks.

Known gap: messages are encrypted against a future quantum computer, but
identities are not. Someone who can forge Ed25519 signatures could impersonate
your peer.

## Install

Needs Rust 1.94 or newer, a C compiler for the bundled SQLite, and WeeChat with Python 3.12 or
newer. Both of you do this:

```sh
cargo install --locked --path .
chut init
mkdir --parents ~/.local/share/weechat/python/autoload
ln --symbolic "$PWD/chut.py" ~/.local/share/weechat/python/autoload/
```

`chut init` creates your identity, once, and prints its fingerprint: 64 hexadecimal digits. Then
restart WeeChat, or enter `/script load chut.py`. If WeeChat does not find the program `chut`,
set its path (see [Settings](#settings)).

If you used FiSH with this peer, remove their key there first. Otherwise it encrypts chut's lines
again, and your peer cannot read them.

## Start a session

| Step | Command in WeeChat |
|---|---|
| 1. Say who your peer is | `/chut peer <server> <nick>` |
| 2. See your own fingerprint | `/chut` |
| 3. Give it to your peer over another channel, for example by phone, and enter theirs | `/chut pin <fingerprint>` |
| 4. Start, both of you, in any order | `/chut start` |

Starting takes about a minute. When the chut buffer says "The session is active", write there. It
is still active after WeeChat or the computer was restarted.

- Your clocks may differ by up to 1 hour.
- If your peer does not answer within 12 weeks, both of you must enter `/chut start` again.
- If chut says that your peer's offer is older than one already answered, your peer enters
  `/chut start` again after 10 minutes. If that does not help, unload the script, delete
  `session.db` in the state directory, load the script, and both of you start again.

## Commands

| Command | What it does |
|---|---|
| `/chut` | Opens the buffer and shows the status |
| `/chut peer <server> <nick>` | Sets who your peer is, and adds them to WeeChat's `/notify` |
| `/chut pin [-replace] <fingerprint>` | Trusts your peer's fingerprint. Another one needs `-replace`, and deletes the session |
| `/chut start` | Agrees to one new session. An old one is kept until your peer agrees as well |
| `/chut rekey` | Replaces the keys now. One of you is enough. It cannot be cancelled |
| `/chut restart` | Starts the helper again after it has stopped |
| `/chut guard on\|off` | Turns the guard on, or off until the script is loaded again |

| In the chut buffer | What it does |
|---|---|
| Text | Sends it encrypted: 1 to 4096 bytes, with line breaks, bold and colours |
| `/me waves` | Sends an action, encrypted |
| `//text` | Sends text that starts with `/` |
| Arrow up and down | Bring back what you entered |

## What the marks mean

| Mark | Meaning |
|---|---|
| none | All of your message was given to IRC. It does not mean that your peer has it |
| `(waiting)` | It is not sent yet. The title says why |
| `(not sent)` | It was not sent, or not completely. A line below says why |
| `(not sent?)` | The helper stopped before it was sent completely. Ask your peer before you send it again |
| `(late)` | Your peer's message, which arrived after a newer one |
| `│` | A further line of the same message |

- Lost messages are not sent again. You see that the last one is missing only when another one
  arrives.
- Up to 50 messages can wait. They are lost if WeeChat stops.
- While your peer is offline, your messages wait.
- After more than 1000 lost messages in a row, one of you must enter `/chut rekey`.
- WeeChat sends one line every 2 seconds (`irc.server_default.anti_flood`). Wait some seconds
  before you quit after a long message.
- Characters that could disturb the display are shown as codes like `<U+001B>`.

## Keys

Chut replaces the keys once a day, after 5 minutes without chat, if your peer has written within
the last hour. On days on which your peer writes nothing, the keys stay the same. It takes up to 23
IRC lines, about 30 seconds, and what you write meanwhile waits. `/chut` shows an epoch, which is
the same number for both of you.

`/chut` also says whether you are side A or B. `/chut rekey` of B and the daily one replace the
keys of both, `/chut rekey` of A only those of A.

## The guard

While the script is loaded, nothing can be sent to your peer on that server without encryption:
not from the normal query, and not with `/msg`, `/me`, `/notice`, `/ctcp`, `/dcc` or `/quote`.
Channels and other nicks are not affected. It does not cover:

- a WeeChat in which the script is not loaded
- a DCC chat that your peer opens and you accept
- the same person under a nick that chut has not seen change

## What stays private

WeeChat writes no chat of the chut buffer to a file: not to its logs, not to its history and not
for `/upgrade`. The chat is gone when WeeChat ends. Exceptions:

- If WeeChat crashes, or with `/debug dump`, it writes the last 100 lines of the chut buffer and
  what stands in the input line to `~/.local/state/weechat/weechat.log`. Delete that file then.
- Clients of WeeChat's relay, and scripts that log or forward messages, get the chat as well.
- Text that the guard stops in the normal query stays in that input line, and `/upgrade` writes it
  to a file.
- A mistyped command, like `/ms text`, goes into WeeChat's history.

IRC servers see who writes to whom, when, and about how much.

## Settings

Change them with `/set plugins.var.python.chut.<name> <value>`, and then enter `/chut restart`.

| Name | Meaning |
|---|---|
| `helper` | The program `chut`, or its path, for example `~/.cargo/bin/chut` |
| `state_dir` | Another state directory |
| `burst` | At most this many IRC lines at once, 1 to 20 (default 4) |
| `interval` | Then one line every so many seconds, 1 to 10 (default 2) |

Use a smaller burst or a longer interval if your IRC server disconnects you for flooding.
`chut init --state-dir DIR` creates an identity in another directory.

## Optional pre-shared key

Both of you need the same file `psk` in the state directory before you enter `/chut start`. One of
you makes it, and gives it to the other over a safe channel, not over IRC:

```sh
(umask 077 && openssl rand -hex 32 > ~/.local/state/chut/psk)
```

It must contain exactly 64 lowercase hexadecimal digits. A changed or removed file counts
from the next start.

## The state directory

Your identity and the keys are in `$XDG_STATE_HOME/chut`, or `~/.local/state/chut`. Chat is not
saved there.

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

## Cryptography

chut writes no cryptography of its own. It uses MLS ([RFC 9420](https://www.rfc-editor.org/rfc/rfc9420)),
the IETF standard for encrypted messaging, through the library [OpenMLS](https://github.com/openmls/openmls).
A session is an MLS group of exactly two.

There is one fixed set of algorithms, `MLS_128_MLKEM768X25519_AES256GCM_SHA384_Ed25519`. It is never
negotiated, so nobody can push you to a weaker one.

| Purpose | Algorithm | Why this one |
|---|---|---|
| Agreeing on keys | X25519 and ML-KEM-768 together (X-Wing) | X25519 has long been in use, but a quantum computer would break it. ML-KEM is made to resist one, but is younger. An attacker has to break both |
| Encrypting messages | AES-256-GCM | Hides the text and detects every change to it. 256-bit keys leave a wide margin, also against quantum computers |
| Deriving keys | HKDF with SHA-384 | Gives every message a key of its own, with a margin that fits AES-256 |
| Proving who you are | Ed25519 | A signature has 64 bytes, and every message carries one. The post-quantum ML-DSA-44 needs 2420, which would be several more IRC lines for each message |
| Fingerprint | SHA-256 of the Ed25519 public key | Short enough to compare by phone, and finding another key with the same one is not feasible |
| Optional pre-shared key | 256 random bits, mixed in by MLS | A second lock: without it, breaking the key agreement or forging a signature is not enough to get into a session |

What this gives you:

- **Recorded traffic should stay secret**, even if someone has a quantum computer one day.
- **Old messages stay secret if your keys are stolen.** The key of a message is deleted after use. Keys
  of missing messages, and those of the time before the last replacement, are kept a while for late ones.
- **A theft of the keys heals.** Once both of you have replaced your keys, a thief who only copied the
  old ones cannot read what follows. One replacement takes up to 23 IRC lines, so chut does it at most
  daily by itself, and not with each message. Your identity key is never replaced: a thief who has it can
  still impersonate you.
- **Messages cannot be changed, forged or repeated** by the IRC server without chut refusing them.
- **The exact length is hidden**: messages are filled up to steps of 64 bytes.

FiSH, in comparison, encrypts with Blowfish and one shared key. It does not detect changed messages, and
whoever gets the key can read everything that was ever encrypted with it.

What to know before you trust it:

- **Identities are not safe from quantum computers**, as said at the top. That only helps an attacker who
  has one while you chat, not one who reads recordings later. A pre-shared key that stays secret covers
  this gap as well.
- **The set of algorithms is not final.** It comes from an
  [IETF draft](https://datatracker.ietf.org/doc/draft-ietf-mls-pq-ciphersuites/). If the final standard
  differs, chut has to change, and both of you need the new version and a new session.
- **The libraries are young.** Key agreement and encryption are computed by
  [libcrux](https://github.com/cryspen/libcrux). Parts of it are formally verified, but it is a pre-release.
  Signatures are made by `ed25519-dalek`.
- **Nobody has audited** how chut puts these parts together.

## Checks

Needs Java, [OpenSpec](https://github.com/Fission-AI/OpenSpec), `cargo-audit`
(Arch: `pacman -S cargo-audit`), `ruff`, `mypy`, `pytest`,
WeeChat with `weechat-headless`, the crates from `cargo fetch --locked`, and TLC, which
goes in `tools/`:

```sh
mkdir --parents tools
curl --fail --location --output tools/tla2tools.jar https://github.com/tlaplus/tlaplus/releases/download/v1.8.0/tla2tools.jar
```

| Command | What it does |
|---|---|
| `./check.sh` | Checks the Rust code and the WeeChat script, validates the specs and runs TLC on every configuration in `formal/`; offline; takes about 25 minutes on 16 cores |
| `cargo audit` | Checks the dependencies for known vulnerabilities; downloads the current advisories |
| `./tests/check_test.sh` | Tests `check.sh` itself |

## How it works

| Document | Content |
|---|---|
| [`docs/architecture.org`](docs/architecture.org) | The parts and why they are cut this way, with diagrams |
| [`docs/flows.org`](docs/flows.org) | Starting a session, sending a message, replacing the keys, step by step |
| [`docs/verification.org`](docs/verification.org) | How the protocol was checked with a formal model, and what that doesn't show |

The specification is in `openspec/specs/`. The designs behind it are in
`openspec/changes/archive/`: `2026-12-23-session-protocol/design.md` for the protocol,
`2026-12-23-helper-foundation/design.md` for the helper,
`2026-12-23-wire-format/design.md` for how messages travel in IRC lines,
`2026-12-23-session-start/design.md` for how a session starts,
`2026-12-24-chat/design.md` for how chat is sent,
`2026-12-24-key-updates/design.md` for how the keys are replaced and
`2026-12-24-weechat-script/design.md` for the WeeChat script. What the model checks, its bounds and what remains unproven are in `formal/README.md`.
