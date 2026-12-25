---
summary: Build, lint, and test commands, nightly rustdoc requirements, fixture workspace contracts, and integration test helper rules
---

# Testing

## Build, test, and lint commands

- Build: `cargo build`
- Test: `cargo test` — requires a nightly toolchain, because tests generate
  rustdoc JSON via `cargo +nightly rustdoc`
  (`--output-format json -Z unstable-options --document-private-items`).
- Lint: `cargo clippy -- -D warnings`
- Remote network tests: `cargo test -- --ignored` runs the `#[ignore]`d
  crates.io tests in `tests/remote_crate_integration.rs` and
  `tests/remote_facade_integration.rs`. They need network access and
  download/compile real crates; they are excluded from a plain
  `cargo test` run.

Always read the exit status and summary before claiming a pass; a filtered
or truncated log needs its failures/warnings inspected instead.

## Fixture workspace contracts

Fixture *workspaces* live in `test_fixture/` and `test_workspace/` and are themselves
Cargo workspaces:

- `manifest_path` must point to the workspace **root** `Cargo.toml`
  (e.g. `test_fixture/Cargo.toml`, `test_workspace/Cargo.toml`), never to
  an individual member's `Cargo.toml`. `fixture_model()` in
  `tests/integration.rs` generates rustdoc JSON from the `test_fixture/`
  workspace root.
- Adding a fixture sub-crate requires registering it in **both** places:
  the `[workspace] members` list **and** a `[dependencies]` entry in the
  consuming member (see `test_fixture/Cargo.toml`). Without the workspace
  member entry, `cargo rustdoc -p <crate>` silently skips the crate.
- `test_workspace/core-lib` pins `either = "=1.15.0"` exactly, so tests
  can assert exact method signatures (e.g. `pub fn is_left(&self) -> bool`).
  Changing that pin breaks those assertions at runtime, not compile time.
- Fixture crate names (`test-fixture`, `core-lib`, `app`, `glob-source`,
  `glob-inner`, ...) and item names in `test_fixture/src/lib.rs` are string
  literals shared between `Cargo.toml` files and test assertions. Renaming
  either breaks tests at runtime.

### `tests/fixtures/` (rustdoc JSON fixtures)

Committed rustdoc JSON fixtures for the sysroot chain tests
(`tests/sysroot_chain_integration.rs`, `tests/sysroot_integration.rs`),
pinned to `format_version: 61`. They are generated, not hand-written:
regenerate with the recipe in `tests/fixtures/README.md` whenever
`rustdoc-types` is bumped and the suite fails to parse a fixture.
Exceptions: `mini.json` is a hand-written 23-byte
`{"format_version": 61}` stub (not a generated crate; it only exercises
parse/normalize paths), and `cycle_a`/`cycle_b` are hand-edited after
generation (see the README).
`external_crates[].path` values are stripped to `""` in committed
files — code reads only `external_crates[].name`, so the paths are
inert; do not re-commit machine-specific absolute paths. The gated
sysroot e2e tests additionally require the `rust-docs-json` component
(`rustup component add rust-docs-json --toolchain nightly`). Those live
sysroot e2e tests are `#[ignore]`d; run them with
`cargo test --test sysroot_integration -- --ignored`.

## Integration test helper rules

- `ApiArgs`/`SearchArgs` helpers compose `TargetArgs`, `FilterArgs`, and
  `GlobalArgs` plus per-subcommand fields, and remote mode is passed
  separately as `&RemoteOpts` — local tests pass `&RemoteOpts::default()`,
  remote tests construct `RemoteOpts { crates: true, .. }`.
  `tests/integration.rs` separates `default_filter() -> FilterArgs` from
  `default_args() -> ApiArgs`. These helpers spell out **every** field, so
  adding a field to a composed struct breaks all of them at compile time —
  update `default_filter()` and every literal construction (see the
  extension recipe for `--no-*` flags).
- Disk-only `XxxArgs` (e.g. `TsArgs`, `FeaturesArgs`, `CodeArgs`,
  `ExamplesArgs`) are **flat**: helpers like `default_ts_args()` construct
  them directly without `TargetArgs`/`FilterArgs` composition, setting
  `manifest_path` to `test_fixture/Cargo.toml` and `crate_name` to
  `"test-fixture"` to reuse the fixture.
- `render_full()` and `render_module()` hardcode `same_crate = true`.
  Cross-crate visibility tests **must** call
  `render_module_api(..., false)` directly, or they will incorrectly show
  `pub(crate)` items. Keep `args.target.at_package` consistent with the
  `same_crate` argument when calling `render_module_api` directly.
- Setting `args.depth = 0` requires `args.recursive = false` as well:
  with `recursive = true`, depth is overridden to `u32::MAX` and the
  `depth = 0` setting is silently ignored.
- `#[ignore]` attributes must be removed manually once the blocked feature
  works — there is no CI check for stale ignores.

## Current coverage gap

`pub(super)` / `pub(in path)` visibility is not yet tested from various
observer positions, even though the fixture defines them:
`test_fixture/src/lib.rs` contains `pub(super) struct InnerSuper` and
`pub(in crate::outer) struct InnerRestricted` (plus a `pub(super)` field).
No test currently verifies their visibility behavior; add observer-position
tests (same-crate descendant, same-crate sibling, cross-crate) when
touching restricted-visibility handling.
