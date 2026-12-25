# Changelog

All notable changes to this project will be documented in this file.

## [Unreleased]

### Changed

- **rustdoc-types 0.57.3 → 0.61.** The parser now matches current nightly
  rustdoc JSON (`format_version: 61`), so stability data (`stability`,
  `const_stability`, `default_unstable`) is captured in the model instead of
  being silently dropped. Old-format JSON still parses (missing optional
  fields are tolerated); pre-bump bincode caches regenerate on first use.

### Added

- **Standard library exploration.** `cargo brief api/search/summary` now
  accept the sysroot crates `std`, `core`, `alloc`, `test`, `proc_macro`, and
  `std_detect` as targets, read from the `rust-docs-json` component's prebuilt
  JSON in the toolchain sysroot. No new flags, no network access, no `cargo
  rustdoc` invocation; workspace members named like a reserved crate keep
  priority. Crate-level docs are suppressed for these targets (item and
  module docs are unaffected), and rust std's internal `alloc_crate`
  alias is normalized to `alloc` in re-export paths. Requires
  `rustup component add rust-docs-json` (install hint is printed when
  missing).
- **Format-version skew warning.** When a rustdoc JSON file's
  `format_version` differs from the parser's, a warning identifying the JSON
  path is printed to stderr on both fresh parses and cached `.bin` loads
  instead of failing silently.
- **Sysroot cross-crate following.** `cargo brief api std::io::Write` now
  renders the trait definition in one invocation, following re-export
  chains through local `rust-docs-json` files (`std → alloc → core`) under
  the defining crate's header. Re-exported module targets
  (`std::vec`, `std::fmt`, `std::borrow`) are resolved the same way and
  render the defining crate's module, with glob expansion disabled so no
  `cargo rustdoc` subprocess is spawned. Any chain that cannot be followed (non-sysroot
  source, cycle, hop cap) falls back to the `pub use` line. No new flags,
  no network access, no `cargo rustdoc` invocation.
- **Foreign leaf re-exports render a `pub use` line.** A leaf target that
  is a `Use` whose target lives in another crate now renders the
  `pub use <source>;` line (or `pub use <source>::*;` for globs) instead
  of rendering nothing.
- **`-C crate::mod` search aligns with local search.** Remote search
  (`-C`) splits the spec on `::` before resolving, so the module part is
  ignored the same way local search ignores it.

## [0.12.1] - 2026-05-06

### Added

- **Search signature type filters.** `cargo brief search` now accepts
  `--in-params <PATTERN>` and `--in-returns <PATTERN>` to find functions by
  rendered parameter or return types. The filters reuse the search pattern DSL,
  including quoted exclusions such as `--in-returns "Result -Vec"`, and active
  type filters are shown in the search output header.

### Fixed

- **Renamed Rust library targets.** Rustdoc JSON lookup now accepts crates whose
  Cargo package name differs from their `[lib] name`, such as packages that
  generate `webpki.json` instead of `rustls_webpki.json`.
- **Search result counts for cross-crate re-exports.** Search headers now include
  appended cross-crate results in the displayed total instead of reporting only
  local matches.

## [0.12.0] - 2026-04-29

### Added

- **Proc-macro support across all subcommands.** Proc-macro crates (bang `name!(...)`,
  attribute `#[name]`, and derive `#[derive(Name)]` kinds) were previously invisible to
  cargo-brief. All five subcommands now surface them:
  - `api` renders each kind with its appropriate leading attribute
    (`#[proc_macro]`, `#[proc_macro_attribute]`, `#[proc_macro_derive(...)]`) followed
    by a `pub macro` pseudo-Rust declaration.
  - `search` emits kind-prefixed one-liners: `proc_macro path::name!;`,
    `attr_macro #[path::name];`, `derive_macro #[derive(path::Name)];`.
  - `summary` counts proc-macro kinds separately as `proc_macros`, `attr_macros`,
    `derive_macros`.
  - `code` accepts `proc-macro`, `attr-macro`, and `derive-macro` as KIND arguments.
  - Cross-crate search and `api` include proc-macro items from dependency crates.
- **`--no-macros` now suppresses all four macro kinds**: `macro_rules!` and the three
  proc-macro kinds (bang, attribute, derive). Previously only `macro_rules!` items
  were suppressed.

## [0.11.2] - 2026-04-26

### Fixed

- **`summary` now follows named `pub use` of modules.** Crates that re-export a
  submodule of a private parent (e.g. `aws-smithy-http-client`'s
  `pub use client::proxy;` / `pub use client::tls;` where `client` is `pub(crate)`)
  previously rendered as `// root: ...` only — every re-exported module's contents
  were silently dropped. The summary now emits `mod proxy;` / `mod tls;` lines with
  item counts, matching the access path downstream users observe. The reachability
  walk and the summary renderer were both updated.

## [0.11.1] - 2026-04-23

### Changed

- Internal lint cleanup (clippy fixes); no user-visible behaviour changes.

## [0.11.0] - 2026-04-20

### Added

- **`cargo brief features` subcommand.** Shows the feature graph for local workspace crates
  or remote crates (`-C`). Output is pseudo-TOML (`[features]` section) with alphabetical
  ordering, `default = [...]` first, and `# optional dep` comments for `dep:`-aliased entries.
- **Feature-gate annotations on `api` output.** Items annotated with `#[cfg(feature = "...")]`
  now emit a `#[cfg(...)]` attribute line above the item signature — even when the feature is
  currently enabled. Supports `all`, `any`, `not`, and mixed predicates (e.g.
  `#[cfg(all(feature = "x", unix))]`); unparseable attributes fall back to `// cfg: <raw>`.
  Controlled by the new `--no-feature-gates` flag on all commands that use `FilterArgs`.
- **`-F` pre-validation with did-you-mean suggestions.** Unknown feature names passed via
  `-F` now fail in <100ms with Jaro-Winkler-ranked suggestions (top 3, threshold 0.6) and
  the full valid feature list, replacing the previous 30s opaque `cargo rustdoc failed:` error.
- **Graceful offline degrade for remote feature graphs.** When crates.io is unreachable and no
  cached payload exists, feature graph operations warn on stderr and proceed rather than
  erroring (for `api`/`search`/`summary`) or bail cleanly (for `features`).

### Changed

- Help text updated: `--help` quick-guide includes a `features` row; remote-crate example
  block shows `cargo brief -C features serde@1`; tips updated to reference feature discovery.

## [0.10.1] - 2026-04-19

### Fixed

- **README rewritten** to reflect the current subcommand-based CLI. The previous README described the old single-command interface (`cargo brief <target> [OPTIONS]`) with a non-existent `--search` flag. All examples now use correct subcommand syntax.

## [0.10.0] - 2026-04-04

### Added

- **Nightly toolchain auto-detection and install prompt.** Commands that require `rustdoc-json` output now check whether a nightly toolchain is installed. If missing, the user is prompted to install one interactively.

### Fixed

- **LSP daemon lifecycle.** Daemon now uses `setsid()` for proper detach and blocking `touch` with `WaitForReady`, preventing orphan processes and race conditions on startup.

## [0.9.2] - 2026-03-28

### Added

- **LSP grep-based fallback symbol resolution.** When `workspace/symbol` fails to find a symbol, `resolve_symbol()` now greps workspace source files for usage sites and resolves via `textDocument/definition`. This enables:
  - External dependency types (e.g., `hecs::World`, `bevy::prelude::App`)
  - Qualified method syntax (e.g., `ActionRegistry::new`)
  - Common method names (e.g., `new`) — shown as disambiguation list
- All three query commands (`references`, `blast-radius`, `call-hierarchy`) benefit automatically.

### Changed

- Updated `lsp` help text to reflect that external deps are now supported via the fallback path.

## [0.9.1] - 2026-03-28

### Changed

- **`lsp` subcommand is now cross-platform.** Removed the `#[cfg(unix)]` gate — the module compiles on all platforms. Platform-specific IPC and process management are abstracted behind `ipc/` and `process/` modules.
- LSP daemon now tracks rust-analyzer indexing status via `$/progress` notifications. Query commands (`references`, `blast-radius`, `call-hierarchy`) wait for indexing to complete before executing (60s timeout, configurable via `CARGO_BRIEF_LSP_READY_TIMEOUT`).
- `lsp status` now shows ra indexing state (`initializing` / `indexing` / `ready`).
- Internal: replaced `libc::poll`-based stdout polling with a background reader thread (`mpsc` channel). `libc` dependency is now Unix-only; `notify` is unconditional.

## [0.9.0] - 2026-03-27

### Added

- **`lsp` subcommand**: Persistent rust-analyzer daemon with query commands. Spawns a background `rust-analyzer` process with idle timeout and filesystem watcher for VFS updates. Communicates via FIFO-based IPC with `flock` serialization.
  - **`lsp references <symbol> [-q]`**: Find all references to a symbol across the workspace.
  - **`lsp blast-radius <symbol> [--depth N]`**: Direct and transitive callers via BFS (depth 1–10).
  - **`lsp call-hierarchy <symbol> [--outgoing] [-q]`**: Incoming or outgoing call tree with arrow indicators.
  - **`lsp touch`**: Ensure the daemon is running (spawns if needed).
  - **`lsp stop`**: Shut down the daemon.
  - **`lsp status`**: Show daemon status.
  - `-q` quiet mode outputs locations only (no source context).

## [0.8.0] - 2026-03-24

### Added

- **`code` subcommand**: New source-level lookup command using pre-crafted tree-sitter queries. `cargo brief code fn spawn` finds function definitions by kind and name across the workspace.
  - **Flexible positionals**: 1-arg (`code NAME`), 2-arg (`code KIND NAME` or `code TARGET NAME`), 3-arg (`code TARGET KIND NAME`) forms.
  - **Workspace-wide self**: `code NAME` (no target) searches all workspace members, not just the current package.
  - **Dependency recursion**: Default mode searches accessible dependencies (via rustdoc JSON reachability). `--all-deps` searches all direct deps. `--no-deps` restricts to workspace only.
  - **Smart-case matching**: All-lowercase name → case-insensitive; any uppercase → case-sensitive.
  - **`--quiet` / `-q`**: Location + module context only, no source text.
  - **`--limit [OFFSET:]N`**: Paginate results.
  - **`--src-only`**: Skip examples/tests/benches directories.
- **`code --refs` / `--refs-only`**: Grep-based reference search. `--refs` appends literal grep matches after definitions. `--refs-only` skips definitions entirely. Output uses `*` markers on match lines with 2 lines of surrounding context.
- **`code --in <TYPE>`**: Filter definitions to items inside a specific type, impl block, or trait. Smart-case matching on the parent type identifier. `--in Commands` matches `impl Commands`, `impl T for Commands`, etc.

## [0.7.1] - 2026-03-22

### Added

- **`ts` subcommand: `--src-only`**: Restrict tree-sitter queries to `src/` only, skipping `examples/`, `tests/`, `benches/`.
- **`ts` subcommand: `--limit [OFFSET:]N`**: Paginate tree-sitter query results. `--limit 10` shows first 10 matches; `--limit 5:10` skips 5 then shows 10.
- **`ts` subcommand: `--quiet` / `-q`**: Output only `@file:line` locations without source text. Compatible with `--captures` and `--limit`.
- **`ts` subcommand: remote crate support (`-C`)**: `cargo brief -C ts serde@1 '(struct_item)'` queries remote crate source files.
- **`ts` subcommand: comprehensive `--help`**: Node type reference, capture semantics, predicate reference (`#eq?`, `#match?`, `#not-eq?`, `#any-of?`), practical tips, and tree-sitter playground link.

### Fixed

- **`ts` TARGET positional now required**: Fixes clap debug assert when non-required positional preceded required positional. Use `self` explicitly for the current crate.
- **`ts` no-matches output**: Now includes a link to the tree-sitter playground for exploring node types.

## [0.7.0] - 2026-03-22

### Added

- **`--members` flag for search**: `cargo brief search self --members PubStruct` expands all fields, variants, methods, and associated items of matched types. Without the flag, member items are suppressed by default unless a search token exactly matches the member's own name (e.g., `cargo brief search self pub_field` still finds the field).
- **Collapsed member display**: When members are shown, consecutive items sharing a parent path use compact `-::member` continuation lines instead of repeating the full path.
- **Cross-crate member walking**: Search now indexes struct fields, enum variants, and union fields from cross-crate dependencies (via `CrossCrateIndex`).
- **Parent context headers**: When a member matches by exact name but its parent type isn't in results, the parent is injected as a context header.

### Fixed

- Adapt test assertions for nightly rustdoc output changes (where clauses on `either` methods, trait impl collapsing).

## [0.6.0] - 2026-03-22

### Breaking Changes

- **`--crates <SPEC>` replaced by `-C` / `--crates` boolean flag**: The crate spec now goes into the TARGET positional argument. `-C` is a global flag that can appear before or after the subcommand name.
  - Before: `cargo brief api --crates serde@1 --compact`
  - After: `cargo brief -C api serde@1 --compact`
- **`--features` replaced by `-F` / `--features` global flag**: Features flag moved from per-subcommand to top-level. `-F` shorthand added.
  - Before: `cargo brief api --crates tokio@1 --features rt,net`
  - After: `cargo brief -C -F rt,net api tokio@1`
- **`--no-cache` moved to global flag**: Now requires `-C` context.
- **`--clean [SPEC]` replaced by `clean` subcommand**: `cargo brief clean [SPEC]` replaces the per-subcommand `--clean` flag.
- **`RemoteArgs` struct removed**: Tests and programmatic callers must use `RemoteOpts` (non-clap struct) passed separately to pipeline functions.

## [0.5.3] - 2026-03-21

### Fixed

- **Multi-version crate disambiguation**: Workspaces with multiple versions of the same crate (e.g., bevy pulling in `hashbrown` 0.15+0.16, `foldhash` 0.1+0.2) no longer fail with "specification is ambiguous" during batch pre-warming or cross-crate index building. `LockfilePackages` tracks all versions from `Cargo.lock` and resolves to `name@latest_version` when multiple exist.
- **Cross-crate index version resolution**: `load_or_find_source_crate` now resolves version-qualified specs upfront via `LockfilePackages::resolve_spec()`, preventing ambiguity errors for crates discovered during deep module walks (not found by pre-warming BFS).
- **Non-workspace dependency caching**: Local context builders (`cargo brief search bevy` from a game project) now cache rustdoc JSON for non-workspace-member targets instead of re-running `cargo rustdoc` on every invocation. Only workspace members (whose source may change) are always regenerated.

## [0.5.2] - 2026-03-21

### Added

- **`summary` subcommand**: `cargo brief summary` shows a compact module-level overview with item counts per kind (e.g., `mod io; // 4 traits, 15 structs, 8 fns`). Supports cross-crate facade merging for umbrella crates like bevy.
- **Search pattern DSL**: Three new operators embedded in pattern tokens, no new CLI flags:
  - `*`/`?` — glob wildcards (full-path anchored): `"Shader*Ref"`, `"*Plugin*"`
  - `=term` — exact name match (final `::` segment): `"=Router"` finds Router, not RouterService
  - `-term` — exclusion (global post-filter): `"spawn -test"` finds spawn items, excludes test-related
  - Operators combine freely: `"*Plugin*,*Resource* -test"`, `"-=Name"`
- **`--search-kind` filter**: `--search-kind fn,struct` limits search results by item kind. Comma-separated.
- **Variadic pattern arguments**: `cargo brief search bevy ShaderRef Material` now works without quotes — multiple positional args are AND-matched.

### Fixed

- Cross-crate glob expansion now follows nested `pub use crate::*` chains recursively (max depth 8, cycle-safe) with underscore/hyphen package name fallback.
- `--methods-of` uses exact parent-type segment matching instead of substring, preventing false positives.
- Zero-result sub-crate headers suppressed in normal search output.
- `--crates` positional arg correctly parses `crate::module` syntax.

### Performance

- **Batch rustdoc JSON pre-warming**: Cross-crate facade expansion (e.g., `bevy` with 44+ sub-crates) now batch-generates rustdoc JSON via a single `cargo doc` invocation with `RUSTDOCFLAGS`, instead of sequential per-crate `cargo rustdoc` calls. Package names are validated against `Cargo.lock` before batching (prevents `cargo doc` abort on invalid names). Recursive BFS discovers transitive sub-crate dependencies level by level (max depth 8). Existing per-crate calls hit the pre-warmed cache.
- Cross-crate glob expansion now caches rustdoc JSON for non-workspace dependencies (identified via `cargo metadata`). External deps locked by `Cargo.lock` are treated as immutable — repeat queries skip `cargo rustdoc` entirely.

## [0.5.1] - 2026-03-20

### Fixed

- **Glob re-export resolution**: Items inside `pub(crate)` modules that are glob-re-exported (`pub use module::*`) are now correctly included in the reachable set. Previously, `compute_reachable_set` skipped these modules entirely, making core types like `bevy_pbr::Material`, `StandardMaterial`, and `MeshMaterial3d` invisible to both `search` and `api` pipelines. This is the dominant Rust crate organization pattern (used by bevy, axum, tokio, serde, etc.).

## [0.5.0] - 2026-03-19

### Breaking

- **Subcommand CLI**: The flat CLI is replaced with subcommands. All invocations now require `api`, `search`, or `examples` as the first argument.
  - `cargo brief self` → `cargo brief api self`
  - `cargo brief --search pattern` → `cargo brief search self pattern`
  - `cargo brief --methods-of Type` → `cargo brief search self --methods-of Type`
  - `--search`, `--search-limit`, `--methods-of` flags removed from `api`; use `search` subcommand instead.

### Added

- **Smart-case search matching**: All-lowercase patterns are case-insensitive; patterns with any uppercase character are case-sensitive. Matches ripgrep/vim `smartcase` semantics.
- **Comma-separated OR search**: `"Foo,Bar"` finds items matching either term. Within each comma-group, space-separated words are AND-matched. `"World spawn,despawn"` matches (World AND spawn) OR (despawn).
- **`examples` subcommand stub**: Placeholder for future example grepping (exits with "not yet implemented").

### Changed

- `run_pipeline()` split into `run_api_pipeline()` + `run_search_pipeline()` for clearer API.
- `BriefArgs` split into per-subcommand `ApiArgs`/`SearchArgs`/`ExamplesArgs` with shared `FilterArgs`/`RemoteArgs`/`TargetArgs`/`GlobalArgs` groups.
- `--search-limit` renamed to `--limit` (on `search` subcommand).

## [0.4.1] - 2026-03-19

### Changed

- **Version-normalized cache directories**: Remote crate cache dirs now use `name[version]` format (e.g., `serde[1.0.217]/`) instead of echoing the user's spec verbatim. Different spec forms (`serde`, `serde@1`, `serde@1.0.217`) that resolve to the same version now share a single cache directory, eliminating duplicate multi-GB workspaces.
- **crates.io version resolution**: Before creating a workspace, the exact version is resolved via the crates.io REST API with `semver` matching. API responses are cached for 24 hours at `~/.cache/cargo-brief/crates/versions/`. Offline fallback uses stale cache; exact specs (`serde@1.0.200`) skip the network entirely.
- **`--clean` glob matching**: `--clean serde` now removes all `serde[*]` directories and the version cache, instead of requiring the exact spec used at creation time.
- **Bare specs auto-update**: `cargo brief --crates serde` now picks up new versions after the 24h API cache expires, instead of being permanently pinned by `Cargo.lock`.

### Added

- New dependencies: `semver` 1, `ureq` 2.

## [0.4.0] - 2026-03-18

### Added

- **Cross-crate module following**: Facade crates like `bevy` that re-export modules from sub-crates now work with module targeting, `--search`, and `--recursive`. `cargo brief --crates bevy ecs` follows the re-export chain (`bevy → bevy_internal → bevy_ecs`) to show the actual module contents. `--search` and `--recursive` automatically discover all re-exported sub-crates.
- **rustdoc JSON caching**: Remote crate (`--crates`) pipeline now skips `cargo rustdoc` if the JSON already exists in the target directory. Repeat queries are near-instant.
- **bincode binary cache**: Parsed rustdoc JSON is cached as bincode (`.bin` files alongside `.json`), giving 5-10x faster parse times on subsequent runs.
- **`--clean [SPEC]` flag**: Clear cached remote crate workspaces. `--clean` removes all caches; `--clean serde@1` removes only that crate's cache. Reports freed disk space.

## [0.3.11] - 2026-03-18

### Changed

- **Trait impl noise reduction**: Simple trait impls (no associated types/constants) are now collapsed into per-type summary comments instead of individual `impl Trait for Type { .. }` lines. Example: `// Bytes: Clone, Debug, Default, Eq, Hash, Send, Sync, ...`. Rich trait impls with associated types (e.g., `Deref`, `IntoIterator`) remain expanded. Use `--all` to restore individual impl lines. Dramatically reduces output for crates like `bytes` (120 impl lines → 8 + summary comments).

## [0.3.10] - 2026-03-18

### Added

- **Crate-level `//!` documentation**: root module doc comments are now rendered after the `// crate <name>` header using `//!` prefix. Especially useful for proc-macro crates (e.g., `thiserror`, `serde`) where usage docs live entirely in crate-level comments. Respects `--no-docs`, `--compact`, and `--doc-lines N`. Skipped in search mode.

## [0.3.9] - 2026-03-18

### Improved

- **Module not found UX**: the error message now includes a `// TIP: Try --search "<path>" ...` suggestion, helping users (and AI agents) discover search mode when targeting non-existent modules in facade crates.
- **Search zero-result hint**: when `--search` with 4+ words returns 0 results, a hint explains AND matching semantics and suggests using fewer words.
- **`--search` help text**: doc comment now notes "2-3 words work best" to set expectations upfront.

## [0.3.8] - 2026-03-18

### Fixed

- **Empty trait path in qualified types**: `<F as >::Output` now correctly renders as `F::Output` when rustdoc JSON provides an unresolved trait path.
- **`$crate::` macro hygiene leak**: Paths like `$crate::clone::Clone` from derive macros are now normalized to `clone::Clone`, eliminating confusing macro artifacts.
- **`impl Trait` desugar**: Synthetic generic params from `impl Trait` arguments are no longer shown in angle brackets. Instead, they are re-sugared back to `impl Bounds` in the parameter list (e.g., `fn f(x: impl Display)` instead of `fn f<impl Display: Display>(x: impl Display)`).

## [0.3.7] - 2026-03-18

### Added

- **Where clause / generic bound rendering**: all item types (functions, structs, enums, traits, type aliases, unions, impl blocks) now render `where` clauses from rustdoc JSON. Normal mode uses multi-line format for 2+ predicates; search mode uses compact inline format. Covers `BoundPredicate`, `LifetimePredicate`, and `EqPredicate` variants, including higher-ranked trait bounds (`for<'a>`).

## [0.3.6] - 2026-03-17

### Added

- **EXAMPLES section in `--help`**: 10 copy-pasteable example commands covering local browsing, remote crate inspection, module targeting, search, `--methods-of`, and output density flags. Significantly improves first-use success for AI agents.

## [0.3.5] - 2026-03-16

### Fixed

- **`--methods-of` stack overflow**: `run_pipeline()` no longer recurses infinitely when `--methods-of` is used — the flag is now cleared before the recursive call.

### Added

- **`--doc-lines N`**: limit doc comment rendering to the first N lines. `--doc-lines 0` suppresses all docs (like `--no-docs`). Useful for large crates where full docs dominate output but `--no-docs` loses too much context.
- **Re-export kind annotations**: `pub use` lines now show `// struct`, `// trait`, `// fn`, etc. when the target item is resolved, helping LLMs understand what a re-export refers to without drilling deeper.

## [0.3.4] - 2026-03-16

### Added

- **Attribute rendering**: API-affecting attributes are now shown in pseudo-Rust output.
  - Default: `#[deprecated]` (with `since`/`note` fields) and `#[non_exhaustive]` always rendered.
  - `--verbose-metadata` flag: additionally shows `#[must_use]`, `#[repr(...)]`, `#[no_mangle]`, `#[macro_export]`, `#[export_name]`, `#[target_feature]`.
  - Attributes render before doc comments, matching Rust convention.
- **Search mode attribute markers**: search results now show `[deprecated]` and `[non_exhaustive]` inline prefixes on matching items.

## [0.3.3] - 2026-03-15

### Fixed

- **Reexport-aware reachability filtering**: cross-crate views now correctly show only items reachable through the public API. Private modules containing publicly re-exported items (facade pattern, e.g., `hecs`, `either`) are rendered with their reachable contents, while `pub(crate)` items no longer leak. Replaces the `same_crate=true` hotfix from v0.3.2.
- Restored automatic `same_crate` detection from observer package context (was disabled by the v0.3.2 hotfix).

## [0.3.2] - 2026-03-15

### Added

- `--no-docs` flag: suppress all `///` doc comments from output, reducing token cost 30–50% on doc-heavy crates.
- `--compact` flag: dense output mode — collapses struct fields to `{ .. }`, enum variants to name-only one-liners, traits to `{ .. }`, inherent impls to `{ .. }`. Implies `--no-docs`.
- `--methods-of <TYPE>` shorthand: equivalent to `--search TYPE` with all exclusion flags except `--no-functions`, showing only methods, fields, and variants for a given type.
- **Search impl summary**: struct/enum/union search results now include an inline `// impl (N methods), impl Trait1, ...` comment showing available impls.

### Fixed

- `--crates` now generates rustdoc JSON with `--document-private-items`, fixing facade crates (e.g., hecs) that re-export from private modules showing only `pub use` lines with no type definitions. (**Note:** current fix over-exposes `pub(crate)` items; proper reachability-based filtering is planned.)

## [0.3.1] - 2026-03-15

### Added

- **Search mode** (`--search <PATTERN>`): find leaf items by name across the entire crate. Case-insensitive substring matching on full paths (e.g., `world::World::spawn`). Multiple words are AND-matched. Outputs one-line-per-item with kind prefix and full path.
  - Searches functions, methods, struct fields, enum variants, consts, statics, type aliases, macros, associated types/consts, and container types (struct, enum, trait, union).
  - Respects visibility filtering (`--at-mod`, same-crate detection) and `--no-*` exclusion flags.
  - Results sorted by kind (fn → struct → enum → trait → union → field → variant → const → static → type → macro → assoc → use), then alphabetically within each kind.
  - Re-exports (`pub use X as Y`) are surfaced in search results.
- `--search-limit` flag to cap search output. Accepts `N` (first N results) or `OFFSET:N` (skip OFFSET, show N) for paging through large result sets.
- `--features <FEATURES>` flag for `--crates` to enable specific crate features (comma-separated).

### Fixed

- Glob re-export expansion now uses normalized line matching, fixing cases where whitespace differences caused replacement failures.

## [0.3.0] - 2026-03-14

### Added

- **Remote crate support** (`--crates <spec>`): fetch any crate from crates.io and display its API. Supports version specs: `serde`, `tokio@1`, `serde@1.0.200`.
- **Workspace caching** for `--crates`: remote workspaces are persisted at `~/.cache/cargo-brief/crates/` so repeat calls reuse Cargo's build cache. Configurable via `$CARGO_BRIEF_CACHE_DIR` or `$XDG_CACHE_HOME`.
- `--no-cache` flag to force a fresh temporary workspace (skips cache).
- Glob re-export expansion now defaults to on — facade crates (serde, clap) show full inlined definitions by default. Use `--no-expand-glob` to revert to `pub use` lines. (Breaking: replaces the previous `--expand-glob` opt-in flag.)
- **Optional TARGET**: `cargo brief` with no arguments now defaults to `self` (current package).

## [0.2.2] - 2026-03-14

### Added

- **Facade crate support**: crates that use `pub use other_crate::*` (like `clap`) now show expanded individual `pub use` items instead of empty output. The source crate's public API is enumerated automatically.

### Fixed

- Crates with multiple targets (lib + bin + examples, like `clap`) no longer fail with "extra arguments to rustdoc can only be passed to one target". The `--lib` flag is now always passed to `cargo rustdoc`.

## [0.2.1] - 2026-03-14

### Fixed

- Versioned package specifiers (`pkg@version`, e.g. `cargo brief rand@0.10.0`) now work correctly. Previously the `@version` suffix was included in the JSON output filename lookup, causing a "file not found" error.
- When multiple versions of the same crate exist in the dependency tree and the bare name is ambiguous, the error message now lists the available `pkg@version` options with an example command, enabling LLM agents to retry without human intervention.

## [0.2.0] - 2026-03-12

### Changed

- **Breaking**: bare unknown names (e.g., `cargo brief hecs`) now always resolve as a package name, not as a module of the current package. Use `self::module` or file paths for own-module access.
- Visibility auto-detection: `same_crate` is now inferred from the cwd package context when `--at-package` is not specified. External crates correctly hide `pub(crate)` items.

## [0.1.3] - 2026-03-10

### Fixed

- CLI `--help` text now accurately reflects the flexible target resolution system added in v0.1.0. The first positional argument is renamed from `<CRATE_NAME>` to `<TARGET>`, and a RESOLUTION RULES section documents all 6 resolution strategies (self, self::mod, crate::mod, file paths, workspace packages, fallback).
- `--toolchain` no longer shows a redundant default value description.
- `--manifest-path` description clarified to "Path to Cargo.toml".

## [0.1.2] - 2026-03-08

### Changed

- Trait impl rendering now uses `{ .. }` instead of `;` for impls without associated items (e.g., `impl Clone for Foo { .. }`).
- Trait impls with associated types/constants that also have methods now show `// ..` after the listed items to indicate omitted methods.

## [0.1.1] - 2026-03-08

### Fixed

- Single-arg package names (e.g., `cargo brief hecs`) no longer error at virtual workspace roots or directories without a package. Unknown names are now passed through as package names instead of failing with "Cannot resolve 'self'".
- Empty struct bodies now render compactly: `{ .. }` when fields exist but are hidden, `{}` when genuinely empty (no dangling newline).
- Structs with a mix of public and private fields now show `// .. private fields` at the end of the field list (previously only triggered by rustdoc's own stripping, which was inactive under `--document-private-items`).

## [0.1.0] - 2026-03-08

### Added

- **Flexible package name resolution**: the first positional argument now supports multiple syntaxes beyond a literal crate name.
  - `self` keyword resolves to the current package (detected via cwd).
  - `crate::module` single-arg syntax (e.g., `cargo brief hecs::world`).
  - `self::module` syntax (e.g., `cargo brief self::cli`).
  - Single-arg fallback: tries workspace package first, then treats as a module of `self`.
  - Hyphen/underscore normalization when matching workspace packages.
- **File path to module path resolution**: module arguments that look like file paths (contain `/` or end with `.rs`) are automatically converted to module paths.
  - `cargo brief src/cli.rs` → resolves to `self::cli`.
  - `cargo brief self src/model.rs` → resolves to `self::model`.
  - `cargo brief cli.rs` → falls back to `src/cli.rs` if not found at cwd.
  - Handles `lib.rs` (crate root), `mod.rs` (parent directory), nested paths.
- New `src/resolve.rs` module containing all resolution logic and cargo metadata handling.
- `--version` flag support (`cargo brief --version`).

### Changed

- `run_pipeline()` now loads cargo metadata once and uses it for both target resolution and target directory lookup, eliminating a redundant `cargo metadata` call.
- `generate_rustdoc_json()` accepts a `target_dir` parameter instead of calling `cargo metadata` internally.

## [0.0.2] - 2026-03-05

### Added

- Condensed trait impl rendering: simple trait impls shown as one-liners, impls with associated types show only the types.
- README with usage documentation and AI agent setup guide (CLAUDE.md snippet).

### Fixed

- Root-level items no longer have spurious indentation.

## [0.0.1] - 2026-03-04

### Added

- Initial release.
- Core pipeline: CLI argument parsing, rustdoc JSON generation and parsing, visibility-aware API extraction, pseudo-Rust rendering.
- Visibility-aware perspective via `--at-mod` and `--at-package` flags.
- Support for all major item types: structs, enums, traits, functions, type aliases, constants, statics, unions, macros, re-exports, inherent impls, trait impls.
- Item-kind filtering with `--no-*` flags and `--all` for blanket/auto-trait impls.
- Depth control with `--depth` and `--recursive` flags.
- Doc comment preservation.
- Actionable error messages for missing toolchain, package not found, module not found.
- Integration tests and CLI smoke tests.
- MPL-2.0 license.
