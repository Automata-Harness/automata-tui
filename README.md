# replen-tui

Cell-grid Rust terminal client `replen-tui` for Replen.

## Status

Pre-1.0 public source. This repository is the thin `replen-tui` binary
package. The renderer, CLI runtime and headless MCP harness live in the
sibling `replen-tui-lib` library repository.

## Install and build

Prerequisites are Rust 1.100, Python 3.14 and Node 22; the full integration
tests also need Go 1.22 and the pinned sibling repositories from
`deps.toml`. Full prerequisites, prefix layout and extension setup are in the
umbrella [docs/install.md](https://github.com/replen-harness/replen/blob/dev/docs/install.md).

From a checkout with `replen-base` and `replen-tui-lib` beside it:

```sh
cargo build --bin replen-tui
```

The binary calls `replen_tui_lib::cli::run()` and contains no application
logic of its own. `cargo run` builds the TUI and its local path library and,
when running from a checkout target, builds or updates the sibling
`replend` binary with the same profile before starting it. Installed binaries
never auto-build; set `REPLEN_NO_AUTOBUILD=1` to disable checkout auto-build,
or `REPLEN_DAEMON` to name an explicit daemon binary.

`scripts/bootstrap-dev.sh` checks out pinned sibling repositories beside this
checkout and installs the commit hook. To install the whole Replen stack, use
the umbrella checkout:

```sh
git clone https://github.com/replen-harness/replen.git
cd replen
bash scripts/ci/checkout-submodules.sh
bash scripts/bootstrap-dev.sh
./install.sh --prefix "$HOME/.local"
export PATH="$HOME/.local/bin:$PATH"
```

## Usage

Launch the TUI from an umbrella install or a built checkout:

```sh
replen-tui --workspace ~/project
```

Render one plain-text frame without taking over the terminal:

```sh
replen-tui --workspace ~/project --width 120 --height 40 --once
```

`replen-tui` discovers the machine daemon or starts `replend serve`
detached and connects to its embedded web surface. The views, keyboard
shortcuts, styles and plugin controls are documented in the umbrella
[docs/tui.md](https://github.com/replen-harness/replen/blob/dev/docs/tui.md).

## Tests

Run the repository gates and configuration checks before review:

```sh
cargo fmt --all -- --check
cargo test --offline
cargo clippy --all-targets -- -D warnings
```

The shell, PTY and scripted TUI integration tests remain under `tests/tui/`.
Focused checks are `bash tests/tui/run.sh`, `bash tests/tui/mcp.sh` and
`node tests/tui/autostart.mjs`. They expect sibling base, daemon, plugin and
`replen-tui-mcp` sources beside the checkout and Go 1.22 for plugin fixtures.
Gate exit codes are 0 clean, 1 violation and 2 cannot-run; a missing tool is
never green.

## Documentation

- Umbrella architecture: [docs/architecture.md](https://github.com/replen-harness/replen/blob/dev/docs/architecture.md)
- TUI, views and styles: [docs/tui.md](https://github.com/replen-harness/replen/blob/dev/docs/tui.md)
- Protocol and clients: [docs/protocol.md](https://github.com/replen-harness/replen/blob/dev/docs/protocol.md), [docs/clients.md](https://github.com/replen-harness/replen/blob/dev/docs/clients.md)
- Rust lint policy: [docs/clippy.md](docs/clippy.md)
- Community: [GOVERNANCE.md](GOVERNANCE.md), [SUPPORT.md](SUPPORT.md), [MAINTAINERS.md](MAINTAINERS.md), [ROADMAP.md](ROADMAP.md), [CHANGELOG.md](CHANGELOG.md)

## Contributing

Use Angular commit messages (`type(scope): lowercase imperative description`)
with a DCO `Signed-off-by:` trailer (`git commit -s`), and open PRs against
`dev`. See [CONTRIBUTING.md](CONTRIBUTING.md), [GOVERNANCE.md](GOVERNANCE.md)
and [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md). Install the commit hook with
`bash scripts/install-hooks.sh`.

## Security

Follow [SECURITY.md](SECURITY.md) to report vulnerabilities; do not open a
public issue for an exploitable defect.

## License

Licensed under MIT OR Apache-2.0. See [LICENSE-MIT](LICENSE-MIT) and
[LICENSE-APACHE](LICENSE-APACHE).
