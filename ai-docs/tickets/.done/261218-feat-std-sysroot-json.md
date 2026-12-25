---
title: "Standard library exploration via rust-docs-json sysroot component"
status: done
completed: 2026-12-19
plans:
  phase1: 2026-12/19-1545.std-sysroot-json
related:
  261218-chore-rustdoc-types-061-upgrade: sysroot JSON parses cleanly under rustdoc-types 0.61 (fmt 61, stability data preserved; added warn-only format_version guard)
---

# Standard library exploration via rust-docs-json sysroot component

## Background

cargo-brief is package-centric: every JSON source goes through
`generate_rustdoc_json()`, which either finds a cached file under
`<target_dir>/doc/` or runs `cargo +nightly rustdoc -p <crate>`. `std`,
`core`, and `alloc` live in the sysroot, not in any cargo package, so they
can never be targeted today.

The `rust-docs-json` component ships prebuilt rustdoc JSON in the sysroot:

```
$(rustc +nightly --print sysroot)/share/doc/rust/json/
  std.json  core.json  alloc.json  test.json  proc_macro.json  std_detect.json
```

The directory also contains `std.index` and `.rkyv` sidecars — both must be
ignored (select `<name>.json` exactly).

Verified state (2026-12-19, nightly-aarch64-apple-darwin, component
installed):

- `rustdoc-types` 0.61 (locked) parses sysroot `std.json` (`format_version:
  61`) cleanly with stability data preserved — see
  `261218-chore-rustdoc-types-061-upgrade`.
- Parse cost is negligible: std 52ms, core 171ms, alloc 19ms (release
  build). No cache layer is worthwhile.
- File sizes: std 18M, core 97M, alloc 9.3M, test 1.7M, proc_macro 2.1M,
  std_detect 385K.

## Gaps

1. **No ingestion path.** Nothing accepts an arbitrary JSON path or
   discovers the sysroot directory.
2. **Ingestion fails on reserved names.** `resolve_target()` already treats a
   bare `std` as a package name (fallback case); the failure happens later,
   when `generate_rustdoc_json()` runs `cargo rustdoc -p std` and cargo
   reports the package not found.
3. **Bincode sidecar cache.** `parse_rustdoc_json_cached()` writes a `.bin`
   next to the JSON; the sysroot is read-only. Moot for sysroot targets:
   parse cost is ~50–170ms, so the sysroot path parses with
   `parse_rustdoc_json()` directly (no sidecar writes).

## Decisions (resolved 2026-12-19, design discussion)

1. **Interface: auto-detect reserved target names.** No new flags. Target
   names `std`, `core`, `alloc`, `test`, `proc_macro`, `std_detect` fall back
   to sysroot lookup when they are not workspace members. Workspace packages
   keep priority (a local package named `std` still resolves as today).
2. **Scope: all six component crates.** The lookup is a name → file table,
   so supporting all shipped crates costs nothing extra.
3. **Cross-crate following into std: deferred.** Dependency/facade JSON that
   references std items stays unresolved in v1; sysroot ingestion is for
   direct targets only. Follow-up candidate.
4. **Subcommand surface: api / search / summary** (the JSON-driven
   subcommands). Source-driven subcommands (code, ts, examples) fail
   cleanly with an explanatory message. `lsp` takes no package target,
   so it is unaffected.
5. **No cache layer; direct parse** via `parse_rustdoc_json()`.
6. **Format drift: warn-only**, inherited from the existing `format_version`
   guard in `parse_rustdoc_json()` (added by
   `261218-chore-rustdoc-types-061-upgrade`).
7. **Toolchain**: sysroot discovered via `rustc +<toolchain> --print sysroot`
   (`--toolchain` defaults to `nightly`). Missing component → actionable
   error hinting `rustup component add rust-docs-json` (no auto-install in
   v1; the TTY prompt pattern exists for toolchains but is out of scope).
8. **Remote mode**: `--crates <reserved-name>` is rejected with an
   explanatory message — sysroot is a local-only concept.

## Requirements

- **R1.** `cargo brief api std` renders the std API surface; module/leaf
  paths (`std::io`, `std::io::Error`) render the subtree/item. Same for
  `core`, `alloc`, `test`, `proc_macro`, `std_detect`.
- **R2.** No network access for sysroot targets; no `cargo rustdoc`
  invocation.
- **R3.** Visibility = external-crate semantics: `--at-mod` degenerates to
  pub-only; no new visibility rules.
- **R4.** Missing component / missing JSON produces an error with the install
  hint `rustup component add rust-docs-json --toolchain <toolchain>`.
- **R5.** Workspace members named like a reserved crate take priority over
  the sysroot.
- **R6.** `--crates <reserved-name>` fails cleanly with an explanatory
  message.
- **R7.** `code` / `ts` / `examples` with a sysroot target fail cleanly
  (message names the subcommand's source dependency; no stack trace).
  `lsp` is unaffected (no package target).
- **R8.** Cross-crate discovery/pre-warming is skipped for sysroot targets.
- **R9.** Cross-platform path handling for sysroot discovery (no hardcoded
  separators).

## Out of scope (follow-up candidates)

- Cross-crate following into std from dependency/facade JSON.
- Surfacing `Item::stability` / `const_stability` in output (chore-ticket
  follow-up; more relevant now that std is browsable).
- `--sysroot <path>` escape hatch for non-rustup setups.
- Auto-install of a missing component.

## Phases

### Phase 1: Sysroot JSON ingestion + reserved-name targets (plan mode)

**Goals:**
- Add sysroot discovery (`rustc +<toolchain> --print sysroot` →
  `share/doc/rust/json/<name>.json`) and wire it into the api/search/summary
  pipelines so reserved names resolve when they are not workspace members.
- Parse with `parse_rustdoc_json()` (no bincode sidecar; read-only sysroot).
- Clean errors for missing component, remote mode, and source-driven
  subcommands.

**Success criteria:**
- R1–R9 above, with integration-test coverage for the resolution/fallback
  rule and the error messages.
- `cargo brief api std` / `core` / `alloc` render with no network access.
- `cargo brief api std::io` renders the io module subtree.
- Missing component produces the actionable `rustup component add` hint.
- `--crates std` fails cleanly with an explanatory message.

### Result (6083acd) - 2026-12-19

Implemented per the plan with one addition beyond its letter:

- New `src/sysroot.rs`: `RESERVED` name table, `is_reserved`,
  `json_dir_for_toolchain` (rustc subprocess; toolchain-install hint),
  `find_json(dir, name)` test seam (component hint on miss). `PathBuf::join`
  only (R9).
- `PipelineContext.sysroot_json` + `attach_sysroot_if_reserved` wired into
  the three local context builders after `resolve_target`; eager discovery
  surfaces missing-component errors at resolution time. Workspace priority
  (R5) falls out of the `!is_workspace_member` guard.
- `generate_and_parse_model` parses sysroot JSON directly (no cargo
  rustdoc, no bincode sidecar); the "Running cargo rustdoc" verbose line is
  suppressed on that path.
- Cross-crate skip (R8): `root_has_cross_crate_reexports` guards in the
  api/search/summary pipelines, `resolve_cross_crate_module` guard, and
  glob-expansion skip in `render_and_expand_globs` — otherwise std's
  core/alloc re-exports would trigger `cargo rustdoc` (R2).
- Remote rejection (R6) in all three remote context builders after
  `parse_crate_spec` (handles `std@1.0` forms); source-driven rejection
  (R7) in `examples`/`ts`/`code` local paths; lsp confirmed unaffected.
- **Addition**: `render_item` (leaf renderer) gained a `Use` arm —
  cross-crate re-export leaves (`std::io::Error` ← alloc) previously
  rendered nothing (the chain in `find_item_in_module` stops at foreign
  ids). They now render as a `pub use` line, mirroring module-level
  handling. Full item rendering for such leaves remains deferred with
  cross-crate following.
- Tests: `tests/fixtures/mini.json` (generated per the appendix recipe,
  108 KB, fmt 61) + `tests/sysroot_integration.rs` (9 tests): reserved
  table, `find_json` happy/miss, bad-toolchain hint, gated e2e (all six
  crates render; `std::io` subtree; `std::io::Error` leaf; search/summary),
  workspace-priority micro-workspace, `-C` rejection (`std`, `std@1.0`,
  `core::alloc`), examples/ts/code rejection.

Verification:

- `cargo test`: 532 passed, 0 failed (523 existing unaffected + 9 new).
- `cargo clippy --lib --bins -- -D warnings` clean; new test file clean.
  Note: `tests/integration.rs` has 7 pre-existing `--all-targets` clippy
  errors on this branch (verified present without these changes); left
  untouched as out of scope.
- Manual: all six reserved crates render; `-v` on `core` shows direct
  sysroot parse with no cargo invocation; `std::io::Error` renders
  `pub use alloc_crate::io::Error;`.
- Spec: `261218-std-sysroot-targets` 🚧 removed; module-paths bullet
  corrected to describe re-export-leaf behavior accurately.
- Post-completion tweak: `run_api_pipeline` forces `no_crate_docs` for
  sysroot targets — measurement showed std's crate prose (214 lines)
  re-renders on every module/leaf target (`std::io::Error` output was
  100% crate docs). Summary/search never render crate docs; unaffected.
- Post-completion tweak 2: `sysroot::normalize_use_sources` rewrites
  rust std's internal `extern crate alloc as alloc_crate` alias (73
  `Use.source` occurrences) to canonical `alloc::` at sysroot parse
  time — guarded on `alloc` being listed in the JSON's `external_crates`.