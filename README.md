# chut

End-to-end encrypted 1:1 chat over IRC for WeeChat, meant to replace FiSH. For
two people with one device each.

**Not audited, and not usable yet.** So far there is a specification, a
model of it, and a program that can create an identity, pin a peer and put received
lines together again; there is no chat code. Do not rely on chut to protect anything.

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
| `chut helper` | Talks JSON lines with the WeeChat script, which will start it. So far it knows your identity and your peer's pin, and rebuilds received messages, but cannot read them |

| Option | What it does |
|---|---|
| `--state-dir DIR` | Uses another directory; for both commands |
| `--burst LINES` | `helper` only: sends at most this many IRC lines at once, 1 to 20 (default 4) |
| `--interval SECONDS` | `helper` only: then sends one line every so many seconds, 1 to 10 (default 2) |

Use a smaller burst or a longer interval if your IRC server disconnects you for flooding.
Nothing is sent yet, so for now the last two options have no effect.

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
| `./check.sh` | Checks the Rust code, validates the specs and runs TLC on every configuration in `formal/`; offline; takes 6 to 7 minutes on 16 cores |
| `cargo audit` | Checks the dependencies for known vulnerabilities; downloads the current advisories |
| `./tests/check_test.sh` | Tests `check.sh` itself |

The specification is in `openspec/specs/`. The designs behind it are in
`openspec/changes/archive/`: `2026-12-23-session-protocol/design.md` for the protocol,
`2026-12-23-helper-foundation/design.md` for the helper and
`2026-12-23-wire-format/design.md` for how messages travel in IRC lines. What the model
checks, its bounds and what remains unproven are in `formal/README.md`.
