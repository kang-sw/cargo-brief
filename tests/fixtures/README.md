# Rustdoc JSON fixtures

Generated fixtures for `tests/sysroot_chain_integration.rs` (re-export
chain following, ticket `261219-feat-sysroot-cross-crate-following`) and
`tests/sysroot_integration.rs` (`mini.json`).

Do **not** hand-write rustdoc JSON: `rustdoc_types::Crate` deserialization
is strict about required fields. Always regenerate with rustdoc, then copy
the output here. Exceptions: `mini.json` (a hand-written stub) and
`cycle_a`/`cycle_b` (hand-edited) are described below. Regenerate when `rustdoc-types` is bumped and the suite
fails to parse a fixture.

## Generation

Each fixture is a standalone micro-crate, generated the same way:

```sh
cargo +nightly rustdoc --lib -- -Z unstable-options --output-format json
# -> target/doc/<crate>.json
cp target/doc/<crate>.json tests/fixtures/
```

The crate name must match the file stem (rustdoc names the output after
the package). Use `edition = "2021"` and a `[lib]` section. The gated
sysroot e2e tests in `tests/sysroot_integration.rs` (which parse the
real `std`/`core`/`alloc` JSONs, not these fixtures) additionally
require the component: `rustup component add rust-docs-json
--toolchain nightly`.

After copying a generated fixture here, strip machine-specific
absolute paths from it — code reads only `external_crates[].name`, and
committed fixtures must not contain the generating machine's build
directory:

```sh
python3 tests/fixtures/strip_paths.py tests/fixtures/<crate>.json
```

The script parses the JSON (no path-prefix matching), so it works
identically on macOS, Linux, and Windows. Dependency
edges only matter for resolving the re-export *source* strings; the
follow helper reads `Use.source` only, so fixtures do not need to be
built together.

## Families

### `mini.json`

Hand-written 23-byte stub, `{"format_version": 61}` — not a generated
crate. It is only used by the `find_json` / alias-normalize unit tests in
`tests/sysroot_integration.rs`, which need a file that exists and carries
the format version. Bump the number by hand when `rustdoc-types` moves.

### `chain_a` / `chain_b` / `chain_c`

A two-hop re-export chain mirroring `std -> alloc -> core`:

- `chain_c` defines `trait Write` in an `io` module.
- `chain_b` re-exports `chain_c::io::Write` at its root.
- `chain_a` re-exports `chain_b::Write` under an `io` module.

### `hop1` … `hop9`

A nine-hop chain exercising the hop cap (8): `hop1 -> hop2 -> ... ->
hop9 -> chain_c::io::Write`. Each `hopN` re-exports the next crate's
`Write` at its root; `hop9` re-exports `chain_c::io::Write`. Generate
each as an independent crate with a `pub use hop{n+1}::Write;` (the last
one pointing at `chain_c`), reusing `chain_c` as the defining crate.

### `cycle_a` / `cycle_b`

A dependency cycle for visited-set termination tests:
`cycle_a` (under `io`) re-exports `cycle_b::Write`; `cycle_b` (at root)
re-exports `cycle_a::io::Write`.

**Hand-edited after generation.** Cargo forbids dependency cycles, so
these cannot be produced by a real two-crate build. Generate the crates
as independent re-export crates and hand-edit one `Use.source` in the
JSON to close the loop. The follow helper only reads source strings,
so no build is needed.
