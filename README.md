# chut

End-to-end encrypted 1:1 chat over IRC for WeeChat, meant to replace FiSH. For
two people with one device each.

**Not audited, and not usable yet.** So far there is a specification and a
model of it; there is no chat code. Do not rely on chut to protect
anything.

Known gap: messages are encrypted against a future quantum computer, but
identities are not. Someone who can forge Ed25519 signatures could impersonate
your peer.

## Build

Needs Rust 1.94 or newer and a C compiler, for the bundled SQLite.

```sh
cargo fetch --locked
cargo build --locked --release
```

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

The specification is in `openspec/specs/`, and the design behind it in
`openspec/changes/archive/2026-12-23-session-protocol/design.md`. What the model checks,
its bounds and what remains unproven are in `formal/README.md`.
