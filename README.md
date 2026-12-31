# automata-tui

Cell-grid Rust terminal client `automata-tui` and headless
`automata-tui-mcp` server for Automata.

## Status

Pre-1.0 public source. `dev` is the default integration branch and `main` is
release-only. Feature and fix PRs target `dev` and are squash-merged; release
PRs target `main` from `dev` with a merge commit. Both crates are part of the
crates.io release set.

## Install and build

Prerequisites are Rust 1.100, Python 3.14 and Node 22; the full test gate also
needs Go 1.22 and the pinned sibling repositories from `deps.toml`. Full
prerequisites, prefix layout and extension setup are in the umbrella
[docs/install.md](https://github.com/Automata-Harness/automata/blob/dev/docs/install.md).

From a checkout:

```sh
git clone https://github.com/Automata-Harness/automata-tui.git
cd automata-tui
bash scripts/bootstrap-dev.sh
cargo build --workspace --locked --bins
```

`scripts/bootstrap-dev.sh` checks out the pinned sibling repositories beside
this checkout and installs the commit hook. The full gate builds the sibling
daemon web bundle when the `automata-daemon` checkout is present. To install
the whole Automata stack, use the umbrella checkout:

```sh
git clone https://github.com/Automata-Harness/automata.git
cd automata
bash scripts/ci/checkout-submodules.sh
bash scripts/bootstrap-dev.sh
./install.sh --prefix "$HOME/.local"
export PATH="$HOME/.local/bin:$PATH"
```

## What is inside

| Crate              | Binary             | Purpose                                           | Distribution          |
| ------------------ | ------------------ | ------------------------------------------------- | --------------------- |
| `automata-tui`     | `automata-tui`     | Cell-grid Rust terminal client for Automata       | crates.io release set |
| `automata-tui-mcp` | `automata-tui-mcp` | Headless MCP server and path explorer for the TUI | crates.io release set |

## Usage

Launch the TUI from an umbrella install or a built checkout:

```sh
automata-tui
```

`automata-tui` discovers the machine daemon or starts `automatad serve`
detached and connects to its embedded web surface. The views, keyboard
shortcuts, styles and plugin controls are documented in the umbrella
[docs/tui.md](https://github.com/Automata-Harness/automata/blob/dev/docs/tui.md).

## Tests

Run the repository gates and config checks before review:

```sh
bash scripts/ci/gates.sh
bash scripts/gates/config.sh
python3 scripts/ci/hygiene.py
```

Focused checks are `cargo test --workspace --locked`, `bash tests/tui/mcp.sh`,
`bash tests/tui/run.sh` and `node tests/tui/autostart.mjs`. The gate expects
sibling base, daemon and plugin sources beside the checkout and Go 1.22 for
plugin fixtures. Gate exit codes are 0 clean, 1 violation and 2 cannot-run; a
missing tool is never green.

## Documentation

- Umbrella architecture: [docs/architecture.md](https://github.com/Automata-Harness/automata/blob/dev/docs/architecture.md)
- TUI, views and styles: [docs/tui.md](https://github.com/Automata-Harness/automata/blob/dev/docs/tui.md)
- Protocol and clients: [docs/protocol.md](https://github.com/Automata-Harness/automata/blob/dev/docs/protocol.md), [docs/clients.md](https://github.com/Automata-Harness/automata/blob/dev/docs/clients.md)
- Getting started and support: [docs/install.md](https://github.com/Automata-Harness/automata/blob/dev/docs/install.md), [docs/tutorial.md](https://github.com/Automata-Harness/automata/blob/dev/docs/tutorial.md), [docs/troubleshooting.md](https://github.com/Automata-Harness/automata/blob/dev/docs/troubleshooting.md), [docs/faq.md](https://github.com/Automata-Harness/automata/blob/dev/docs/faq.md)
- Extensions: [docs/extensions.md](https://github.com/Automata-Harness/automata/blob/dev/docs/extensions.md), [docs/plugin-authoring.md](https://github.com/Automata-Harness/automata/blob/dev/docs/plugin-authoring.md)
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
