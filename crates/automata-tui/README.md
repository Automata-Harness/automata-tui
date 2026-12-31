# automata-tui

Cell-grid Rust terminal client for Automata.

[![crates.io](https://img.shields.io/crates/v/automata-tui.svg)](https://crates.io/crates/automata-tui)
[![docs.rs](https://docs.rs/automata-tui/badge.svg)](https://docs.rs/automata-tui)
[![CI](https://github.com/Automata-Harness/automata-tui/actions/workflows/ci.yml/badge.svg)](https://github.com/Automata-Harness/automata-tui/actions/workflows/ci.yml)
[![License](https://img.shields.io/crates/l/automata-tui.svg)](../../LICENSE-MIT)
[![MSRV](https://img.shields.io/badge/MSRV-1.100-blue.svg)](../../Cargo.toml)

## Status

Pre-1.0 (`0.x`) public source. The CLI flags and the Rust API may change
between minor releases until 1.0. `dev` is the integration branch and `main`
is release-only. Both crates in this repository are part of the crates.io
release set. See the umbrella repository for the release plan
([README](https://github.com/Automata-Harness/automata/blob/dev/README.md)).

## Install

For the `automata-tui` binary:

```sh
cargo install automata-tui --locked
```

To use the library from another crate:

```sh
cargo add automata-tui
```

The binary needs Rust 1.100 or newer to build. It discovers the machine
daemon or starts `automatad serve` detached, so a full install (umbrella
`install.sh`) or `automatad` on `PATH` is needed unless `--backend` points at
an existing backend.

## What it does

`automata-tui` is the terminal client for Automata. A retained scene snapshot
renders into a 2D cell buffer, then a dirty-cell diff emits minimal ANSI. The
same renderer is shared by the interactive terminal loop and the
snapshot/golden-frame tests.

The interactive client connects to the workspace daemon and shows six views:
Conversation, REPL / Terminals, Context, Symbols, Subagents and Debug raw.
It supports keyboard and mouse navigation, a command palette, themes and
skins, per-terminal run and journal views, plugin tabs and read-only observer
sessions. The library exposes the cell buffer, renderer, keymap, view state
and shared UI document resolution for scripted and headless rendering.

## Quickstart

Launch the TUI against the workspace `~/project`:

```sh
automata-tui --workspace ~/project
```

Render one plain-text frame without taking over the terminal:

```sh
automata-tui --workspace ~/project --width 120 --height 40 --once
```

Useful flags include `--backend`, `--style`, `--theme`, `--keymap`,
`--repl-style` and `--no-start`. Run `automata-tui --help` for the complete
list. Views, shortcuts, styles, themes and plugin controls are documented in
[docs/tui.md](https://github.com/Automata-Harness/automata/blob/dev/docs/tui.md).

## Features, MSRV and platforms

No optional Cargo features are defined. The minimum supported Rust version is
1.100 (edition 2024). The TUI runs in a terminal through `crossterm` and
targets Unix-like systems.

## Documentation

- API reference: [docs.rs/automata-tui](https://docs.rs/automata-tui)
- Source repository: [Automata-Harness/automata-tui](https://github.com/Automata-Harness/automata-tui)
- TUI guide: [docs/tui.md](https://github.com/Automata-Harness/automata/blob/dev/docs/tui.md)
- REPL terminal contract: [docs/repl-terminals.md](https://github.com/Automata-Harness/automata/blob/dev/docs/repl-terminals.md)
- Protocol and clients: [docs/protocol.md](https://github.com/Automata-Harness/automata/blob/dev/docs/protocol.md), [docs/clients.md](https://github.com/Automata-Harness/automata/blob/dev/docs/clients.md)
- Repository README: [../../README.md](../../README.md)

## Contributing and security

Report vulnerabilities through [SECURITY.md](../../SECURITY.md); do not open a
public issue for an exploitable defect. See [CONTRIBUTING.md](../../CONTRIBUTING.md)
for Angular commits, DCO sign-off, the `dev` PR target and local gates.

## License

Licensed under MIT OR Apache-2.0. See [LICENSE-MIT](../../LICENSE-MIT) and
[LICENSE-APACHE](../../LICENSE-APACHE).
