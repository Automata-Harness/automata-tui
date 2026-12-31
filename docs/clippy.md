# Rust lint policy

- `[workspace.lints.rust]`: `unsafe_code = "forbid"`, `warnings = "deny"`,
  `unused_must_use = "deny"`. The gates also run clippy with `-D warnings` and
  rustdoc with `RUSTDOCFLAGS=-Dwarnings`.
- `[workspace.lints.clippy]`: `all`, `pedantic` and `nursery` are `deny`;
  `unwrap_used`, `expect_used`, `todo` and `dbg_macro` are `deny`.
- `clippy.toml` sets `max-fn-params-bools = 0` and has no test
  relaxations: `unwrap_used` and `expect_used` stay denied in tests too.
- There are no crate-level or per-site `#[allow]`/`#[expect]` attributes
  in the workspace. `scripts/gates/lint_policy.py --root .` scans `.rs`
  files, ignores comments and literals, and fails when a file gains a
  suppression; `scripts/gates/lint_policy_test.py` proves the ratchet and
  the comment/literal handling.

## Removed suppressions

The strict pass removed the crate-level allow blocks (automata-tui lib, main and automata-tui-mcp), the
per-site and test allow blocks, and the workspace allows. The measured
baseline was 1007 (tui) + 274 (tui-mcp) findings with the crate allow lists removed.
`clippy::redundant_clone` has no allow in this workspace.

## Retained allow

`unnecessary_wraps` remains allowed at workspace level. The house test
convention returns `Result<(), Box<dyn Error>>` even when a test body
cannot fail; changing the test signatures would be a convention change.
Every other suppression is a new item with a measured reason; do not add a
blanket `#[allow]` or `#[expect]`.

## Commands

```sh
bash scripts/gates/config.sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets --all-features --locked -- -D warnings
RUSTDOCFLAGS="-Dwarnings" cargo doc --workspace --no-deps --all-features --locked
cargo test --workspace --locked
```
