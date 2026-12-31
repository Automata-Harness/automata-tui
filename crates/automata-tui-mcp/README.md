# automata-tui-mcp

Headless MCP server and path explorer for the Automata TUI.

[![crates.io](https://img.shields.io/crates/v/automata-tui-mcp.svg)](https://crates.io/crates/automata-tui-mcp)
[![docs.rs](https://docs.rs/automata-tui-mcp/badge.svg)](https://docs.rs/automata-tui-mcp)
[![CI](https://github.com/Automata-Harness/automata-tui/actions/workflows/ci.yml/badge.svg)](https://github.com/Automata-Harness/automata-tui/actions/workflows/ci.yml)
[![License](https://img.shields.io/crates/l/automata-tui-mcp.svg)](../../LICENSE-MIT)
[![MSRV](https://img.shields.io/badge/MSRV-1.100-blue.svg)](../../Cargo.toml)

## Status

Pre-1.0 (`0.x`) public source. The tool surface and the Rust API may change
between minor releases until 1.0. `dev` is the integration branch and `main`
is release-only. Both crates in this repository are part of the crates.io
release set. See the umbrella repository for the release plan
([README](https://github.com/Automata-Harness/automata/blob/dev/README.md)).

## Install

```sh
cargo install automata-tui-mcp --locked
```

To use the library from another crate:

```sh
cargo add automata-tui-mcp
```

MSRV is Rust 1.100. The binary needs `automata-tui` on `PATH` (or the
`program` argument of `tui_open`) to launch a TUI process.

## What it does

`automata-tui-mcp` is a stdio MCP server that drives a real `automata-tui`
process in a PTY with a protocol-aware headless terminal emulator. No display
server, tmux or daemon CLI call is required. Tests launch `automata-tui`
directly, optionally against the in-process deterministic fixture backend
(`showcase`, `empty`, `permission`, `streaming`, `long`, `error`), and every
UI-visible state change comes from PTY input.

The terminal layer tracks negotiated application modes (bracketed paste,
focus events, mouse mode and encoding, SGR pixels, application cursor, Kitty
keyboard flags, synchronized output and cursor state), captures title,
clipboard (OSC 52), links (OSC 8) and bells, and answers terminal queries from
the configured colour profile. A bounded bidirectional I/O journal records
output chunks, input, terminal replies, resizes, signals, frame commits and
clipboard changes.

The MCP tool surface includes `tui_open`, `tui_close`, `tui_list`,
`tui_keys`, `tui_mouse`, `tui_focus`, `tui_clipboard`, `tui_resize`,
`tui_signal`, `tui_find`, `tui_wait`, `tui_screen`, `tui_state`,
`tui_diff`, `tui_frames`, `tui_io`, `tui_screenshot`, `tui_fixture`,
`tui_trace` and `tui_replay`. The library exposes the fixture, MCP, screen,
session and terminal modules for integration tests.

## Quickstart

Run the server on stdio and register it with an MCP client as `automata-tui`.
With the binary on `PATH`:

```sh
automata-tui-mcp
```

The server speaks JSON-RPC over stdio. An example `tools/call` request opens
a deterministic fixture session:

```json
{
  "jsonrpc": "2.0",
  "id": 1,
  "method": "tools/call",
  "params": {
    "name": "tui_open",
    "arguments": {
      "fixture": "showcase",
      "cols": 160,
      "rows": 44,
      "style": "ayu-slate",
      "theme": "ayu-slate"
    }
  }
}
```

Pass `--help` to print usage. The full tool descriptions, protocol
behaviour and screenshot artifacts are documented in
[docs/tui.md](https://github.com/Automata-Harness/automata/blob/dev/docs/tui.md).

## Features, MSRV and platforms

No optional Cargo features are defined. The minimum supported Rust version is
1.100 (edition 2024). PTY sessions, signals and process groups use Unix APIs
through `nix` and `portable-pty`; run the server on Unix-like systems.

## Documentation

- API reference: [docs.rs/automata-tui-mcp](https://docs.rs/automata-tui-mcp)
- Source repository: [Automata-Harness/automata-tui](https://github.com/Automata-Harness/automata-tui)
- TUI and headless MCP guide: [docs/tui.md](https://github.com/Automata-Harness/automata/blob/dev/docs/tui.md)
- REPL terminal contract: [docs/repl-terminals.md](https://github.com/Automata-Harness/automata/blob/dev/docs/repl-terminals.md)
- Protocol: [docs/protocol.md](https://github.com/Automata-Harness/automata/blob/dev/docs/protocol.md)
- Repository README: [../../README.md](../../README.md)

## Contributing and security

Report vulnerabilities through [SECURITY.md](../../SECURITY.md); do not open a
public issue for an exploitable defect. See [CONTRIBUTING.md](../../CONTRIBUTING.md)
for Angular commits, DCO sign-off, the `dev` PR target and local gates.

## License

Licensed under MIT OR Apache-2.0. See [LICENSE-MIT](../../LICENSE-MIT) and
[LICENSE-APACHE](../../LICENSE-APACHE).
