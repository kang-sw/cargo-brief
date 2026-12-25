---
summary: Cross-file extension checklists for flags, item types, pipelines, search members, LSP queries, remote features, sysroot targets (§h), and sanctioned cargo metadata exceptions
---

# Extension Recipes

Concrete, cross-file checklists for the recurring change shapes in this
codebase. Every symbol named here was verified against `src/` at migration
time; re-grep before relying on a name after a refactor.

## a) Adding a `--no-*` filter flag

1. Add the field to `FilterArgs` in `src/cli.rs`:
   `#[arg(long, help_heading = "Filtering")] pub no_x: bool`.
   Clap derives `--no-x` from the field name.
2. Add the `match` arm to `should_render_item(item, args)` in
   `src/render.rs` (this is the local-crate gate; unmatched kinds fall
   through to `_ => true`).
3. Mirror it in `should_skip_kind(kind, filter)` in `src/search.rs`, which
   is the cross-crate equivalent used by `search_cross_crate_index`.
   Omitting this arm makes cross-crate search ignore the new flag.
4. Update every `FilterArgs { .. }` literal construction in tests — they
   spell out all fields and fail to compile otherwise. The central helper
   is `default_filter()` in `tests/integration.rs`; literal constructions
   also exist in `tests/workspace_integration.rs`,
   `tests/external_crate_integration.rs`,
   `tests/facade_crate_integration.rs`,
   `tests/remote_crate_integration.rs`,
   `tests/remote_facade_integration.rs`, and
   `tests/version_cache_integration.rs`. Set the new field to `false`.
5. Add a fixture item and an integration test exercising the flag on and
   off (see `ai-docs/manuals/testing.md`).

## b) Adding a new item type

Touch every one of these sites; missing any one fails silently, not at
compile time (except where a match is exhaustive):

1. `src/render.rs` — add the renderer (a `render_*` function plus its arm
   in the item dispatch), and route it through the `is_visible_from` gate
   (`is_visible_from` itself is defined in `src/model.rs`; its call sites
   are in `src/render.rs`). **Skipping the gate leaks privately-visible
   items to observers who should not see them.**
2. `src/render.rs` — handle the kind in `render_virtual_tree`, the
   cross-crate virtual-tree renderer, or cross-crate module output omits
   the item.
3. `src/cross_crate.rs` — add the variant to `AccessibleItemKind` and the
   arm in `AccessibleItemKind::from_item`. **A missing arm returns `None`,
   and the item is silently omitted from all cross-crate output.**
4. `src/search.rs` — add the kind mapping in `search_cross_crate_index`
   (`AccessibleItemKind` → `LeafKind`).
5. `src/summary.rs` — add the kind mapping in
   `summarize_cross_crate_index` (`AccessibleItemKind` → `ItemKind`).
6. `test_fixture/src/lib.rs` — add a fixture instance of the new type.
7. `tests/integration.rs` — add assertions covering local rendering,
   cross-crate visibility, and summary/search counts.

Exhaustive matches elsewhere (for example the kind-string match in
`src/render.rs` and `classify_item` in `src/summary.rs`) will fail to
compile and point at the remaining sites — fix those too rather than
adding catch-all arms that hide the item.

## c) Adding a disk-only pipeline

For pipelines that read source/metadata from disk instead of running the
rustdoc-JSON rendering pipeline (the shape used by `features`, `ts`, and
`code`):

1. `src/cli.rs` — define a flat `XxxArgs` struct (disk-only args are flat;
   they do not compose `TargetArgs`/`FilterArgs` the way `ApiArgs` and
   `SearchArgs` do) and add the `BriefCommand::Xxx(XxxArgs)` variant.
2. `src/lib.rs` — add `pub mod xxx;` and
   `pub fn run_xxx_pipeline(args: &XxxArgs, remote: &RemoteOpts) -> Result<String>`.
   All pipelines take `(args, &RemoteOpts)` so the `-C` remote path can be
   handled inside the pipeline. **Do not build a `PipelineContext`** —
   call `resolve::load_cargo_metadata()` directly (see
   `run_features_pipeline` and `run_ts_pipeline` for the pattern).
3. `src/main.rs` — add the `BriefCommand::Xxx(args)` dispatch arm calling
   `cargo_brief::run_xxx_pipeline(args, &remote)`.
4. `tests/integration.rs` — add a flat `default_xxx_args()` helper that
   constructs `XxxArgs` directly, with
   `manifest_path: Some("test_fixture/Cargo.toml".to_string())` and
   `crate_name: "test-fixture"` to reuse the existing fixture, and pass
   `&RemoteOpts::default()` for local mode.

## d) Adding a search member kind

Search members are the children of a type that `--members` expansion and
collapsed display handle specially:

1. `src/search.rs` — extend `is_member(leaf)`. Current rule: `Field`,
   `Variant`, `AssocType`, and `AssocConst` are always members; `Function`
   is a member only when its context is `ImplMethod`.
2. `src/search.rs` — add the match arm in `render_collapsed_member`.
   **A missing arm emits nothing for the new member kind in collapsed
   output (silent blank line).**
3. Wire the kind into both `--members` expansion blocks: the local path
   (`render_search_inner`, reached via `render_search_filtered`) and the
   cross-crate path (`search_cross_crate_index`), including any child-walk
   needed to populate leaves cross-crate.
4. Mirror any filter change across both `render_search_filtered` and
   `search_cross_crate_index` — they take a `members: bool` final argument
   and must stay in lockstep, or local and cross-crate results diverge
   silently.

## e) Adding an LSP daemon query

The LSP command surface is cross-platform; do not guard any of this with
`#[cfg(unix)]`:

1. `src/cli.rs` — add the variant to `LspCommand` on `LspArgs`.
2. `src/lsp/protocol.rs` — add the `DaemonRequest` variant (and a new
   `DaemonResponse` variant only if the existing `QueryResult`/`Ok`/
   `Error` shapes cannot carry the result).
3. `src/lsp/daemon.rs` — add the arm in `handle_request`, and add the
   variant to the `wait_timeout` match in the daemon main loop so the
   daemon waits for rust-analyzer readiness before dispatching
   (`WaitForReady` gets `Duration::MAX`; query variants get the ready
   timeout).
4. `src/lsp/query.rs` — implement `handle_xxx(transport, workspace_root, ...)`
   following `handle_references` / `handle_call_hierarchy` /
   `handle_blast_radius`. Format all output inside the daemon and return
   it as a pre-formatted string.
5. `src/lsp/mod.rs` — add the `run_lsp_command` dispatch arm. Query
   commands go through `cmd_query`, which ensures the daemon and sends
   the request with `QUERY_TIMEOUT` (120s).
6. `src/main.rs` — this should need no change: the existing
   `BriefCommand::Lsp(args)` arm routes every `lsp` subcommand through
   `cargo_brief::run_lsp_command`. Verify the arm still covers the new
   subcommand; do not add a `#[cfg(unix)]` guard there — the whole LSP
   surface is cross-platform.

## f) Remote sub-crate feature propagation

Today `-F`/`--features` applies only to the primary remote crate:
`write_workspace_files` in `src/remote.rs` writes the features /
`default-features = false` table for the single workspace dependency.

To propagate features to sub-crates discovered during cross-crate
resolution, modify `write_workspace_files` in `src/remote.rs` to accept
per-dependency feature lists (write additional `[dependencies]` table
entries with their own `features = [...]`) instead of only the primary
crate's `features: Option<&str>` / `no_default_features: bool` pair, and
thread the per-dep lists through `resolve_workspace`.

## g) Sanctioned exceptions to Architecture Rule 3

Rule 3 requires `resolve::load_cargo_metadata()` (a single
`cargo metadata --no-deps` call) as the single source of truth. The
following full-dependency-graph calls are sanctioned exceptions — each
needs packages that `--no-deps` does not return. Do not add new
full-graph calls outside this list without amending the rule:

- `resolve::find_dep_source_root(manifest_path, crate_name)` in
  `src/resolve.rs` — runs `cargo metadata` **without** `--no-deps` to
  locate a dependency's source directory on disk (used by the disk-only
  pipelines in remote mode).
- `resolve::load_dep_package_dirs(manifest_path, root_package)` in
  `src/resolve.rs` — runs `cargo metadata` **without** `--no-deps` and
  returns every resolved package's manifest directory plus the root
  package's direct dependency names.
- `rustdoc_json::find_lib_json_path(crate_spec, manifest_path, doc_dir)`
  in `src/rustdoc_json.rs` — resolves the actual lib/proc-macro target
  name for a crate spec. Its helper `load_lib_target_names(manifest_path)`
  (crate-private, in the same module) runs `cargo metadata` **without**
  `--no-deps` so external crates are visible in the packages list; results
  are cached per manifest in process.

## h) Sysroot targets (`std`/`core`/`alloc` via the `rust-docs-json` component)

The `api`, `search`, and `summary` pipelines accept the reserved sysroot
crates `std`, `core`, `alloc`, `test`, `proc_macro`, and `std_detect`
(tickets `261218-feat-std-sysroot-json`, `261219-feat-sysroot-cross-crate-following`).
Discovery and name normalization live in `src/sysroot.rs`; `src/lib.rs`
attaches the JSON path to `PipelineContext::sysroot_json` only when the
target is a reserved name and *not* a workspace member, so a workspace
package named `std` keeps priority.

Behavior to preserve:

- **Source of truth:** prebuilt JSON from the toolchain sysroot
  (`rustc +<toolchain> --print sysroot` → `share/doc/rust/json/<name>.json`),
  parsed directly — no `cargo rustdoc`, no network, no bincode sidecar
  (the sysroot is read-only). Missing component errors with a
  `rustup component add rust-docs-json --toolchain <toolchain>` hint.
- **Visibility:** sysroot crates are external crates; `--at-mod` degenerates
  to pub-only. No new visibility rules.
- **Leaf following:** leaf targets that are re-exports from another sysroot
  crate are followed through the `Use` chain to the definition in one
  invocation (hop cap 8, cycle-protected; only sources with a sysroot JSON
  file). Other external sources still render as `pub use` lines.
  Internal source aliases
  (rust std's `alloc_crate`) are normalized to the canonical crate name
  (`alloc`) by `sysroot::normalize_use_sources`.
- **Re-exported module traversal:** a target whose root segment is a
  foreign `Use` (e.g. `std::vec` -> `alloc::vec`) is resolved via the local
  sysroot JSON: one hop, then `follow_sysroot_use_chain`
  (`resolve_sysroot_module_target`). The module wins over a same-named leaf
  for bare module targets (`std::vec`, `std::boxed`) and renders against the
  defining crate. Glob expansion stays disabled on this path, so no
  `cargo rustdoc` subprocess is spawned (regression-tested by
  `test_api_std_reexported_module_spawns_no_cargo_rustdoc_e2e`).
- **Suppression:** crate-level docs are suppressed for sysroot targets
  (std's ~200 lines of prose re-render on every target); cross-crate
  pre-warming, accessible-path indexing, and glob expansion are disabled
  (std re-exports core/alloc items that would otherwise trigger
  `cargo rustdoc`).
- **Rejections:** `--crates <sysroot-name>` (`-C`) is rejected, as are
  `code`, `ts`, and `examples` targets, which read crate source files the
  component does not ship; both point at `cargo brief api <name>`.
