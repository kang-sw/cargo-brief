# AGENTS.md - cargo-brief

## Project Memory

Read at every session start, before other action:

1. **Preamble** - repo identity, project map/topology, and canonical flows live in this file's `## Project Orientation` section below; read the `repo` note layer at `ai-docs/ws-notes/` (one file per key) for volatile session context, `ai-docs/manuals/` for procedures, and the ticket status directories for current work. Keep only context a session must not re-derive.
2. **Project arc** - run `git log --oneline --graph -50`.
3. **Binding anchor** - when the task touches a topic declared under `## Workflow` -> `### Binding Anchor`, read the declared anchor before answering or editing.

## Response Discipline

- **Evidence before claims.** Run verification and read output before stating success.
- **No performative agreement.** Restate the requirement, verify, then act or push back.
- **Actions over words.** Prefer "Fixed. [what changed]" or the diff. Skip filler.

## Workflow

### Approval Protocol

- **Auto-proceed:** bug fixes, pattern-following additions, tests, boilerplate, single-module refactors.
- **Ask first:** new components/protocols, architecture changes, cross-module interfaces, observable behavior changes.
- **Always ask:** deleting functionality, changing protocol/API semantics, modifying persistence schema.

### Implementation Conventions

| paths | manual |
|-------|--------|
| `src/cli.rs`, `src/lib.rs`, `src/render.rs`, `src/cross_crate.rs`, `src/search.rs`, `src/summary.rs`, `src/remote.rs`, `src/resolve.rs`, `src/rustdoc_json.rs`, `src/sysroot.rs`, `src/lsp/` | `ai-docs/manuals/extension-recipes.md` |
| `tests/`, `test_fixture/`, `test_workspace/` | `ai-docs/manuals/testing.md` |

A worker reads the manual of every row whose `paths` match a file the
ticket names or the change touches, before editing those paths; review
treats a change that contradicts a cited manual as a finding.

### Binding Anchor

<!-- Optional. Names one ticket a lead must read before answering or editing
     when the task touches one of the topics. When the project declares one,
     add a `text` code fence here holding both keys, each at the start of its
     own line:

       anchor: ai-docs/tickets/<status>/<stem>.md
       topics: [comma-separated topics]

     Both keys are required; an empty section, a section carrying only one
     key, or no section at all declares no anchor. Leave the section empty
     until the project declares one, and delete it when it declares none. -->

### Review Policy

Master is the single track; `cargo test` requires nightly rustdoc (network
tests are `#[ignore]`).

```text
review-track: master
release-boundary: none
rendezvous-backend: canary
full-suite: cargo test
```

### Commit Rules

Auto-create one commit per logical unit. Include `## AI Context` explaining why the approach was chosen.
**Version bumps must always include a `CHANGELOG.md` update and `Cargo.lock` changes.**

```text
<type>(<scope>): <summary>

<what changed - brief>

## AI Context
- <decision rationale, rejected alternatives, user directives, etc.>

## Ticket Updates                          # optional - ticket-driven only
- <ticket-stem>[: <optional-label>]
  > Forward: <future-phase finding>
```

### Context Window Discipline

- Source code is ground truth; load only docs relevant to the task.
- Update drifted docs on contact.

## Architecture Rules

1. **Visibility is the core feature.** All filtering must respect `--at-mod` / `--at-package` semantics and never show items that wouldn't compile if `use`d from the observer's position.
2. **Output is pseudo-Rust for LLMs.** Emit syntax-highlighter-valid pseudo-Rust (not machine-parseable JSON) with function bodies replaced by `;` and hidden fields by `..`.
3. **Single cargo metadata call.** Use `resolve::load_cargo_metadata()` as the single source of truth for workspace info, target dir, and package resolution, avoiding redundant subprocess calls outside the sanctioned full-dependency exceptions in `ai-docs/manuals/extension-recipes.md`.
4. **Nightly rustdoc JSON backend.** Always invoke `cargo +nightly rustdoc` with `--output-format json -Z unstable-options --document-private-items`.

## Project Orientation

- **Repo identity.** Single-crate Rust CLI/library (cargo-brief) that extracts and renders a crate's visibility-aware API surface as pseudo-Rust documentation for AI coding agents.
- **Project map / topology.** Entry orchestration in `src/lib.rs` and CLI dispatch in `src/main.rs` / `src/cli.rs`; core rustdoc JSON & rendering modules in `src/` (resolve, rustdoc_json, model, render, search, summary, cross_crate, remote, examples, ts, code, cfg_parse, sysroot, lsp/); test fixtures in `test_fixture/` and `test_workspace/`; procedures and conventions in `ai-docs/manuals/`, external facts in `ai-docs/ref/`, release config in `ai-docs/ship/cargo-brief.md`, and archived docs in `ai-docs/.old/`.
- **Canonical flows.** Subcommands: api, search, summary, examples, ts, code, features, clean, and `lsp {touch|stop|status|references|blast-radius|call-hierarchy}` (all pipelines take `(args, &RemoteOpts)`; `-C` targets crates.io); sysroot targets `std`/`core`/`alloc`/`test`/`proc_macro`/`std_detect` for api/search/summary read `rust-docs-json` component JSON via `src/sysroot.rs` (see `ai-docs/manuals/extension-recipes.md` §h); build/test commands live in `ai-docs/manuals/testing.md` and release steps in `ai-docs/ship/cargo-brief.md`.

## Project Knowledge

- Project state and cross-session context live in `ai-docs/`.
- Workflow shape and plugin-less maintenance guidance live in `ai-docs/WORKFLOW.md`; read it only if the `ws` or `wsflow` `workflow-manual` MCP tool is not in your toolbox. It is explanatory and does not override plugin runtime or MCP parser behavior.
- Before creating or editing tickets, follow the ticket conventions and the shape of existing tickets under `ai-docs/tickets/`.
- Reference tickets by stem only, never full path; stems survive status moves.
- To check ticket completion or prior phase results, use `git log --grep=<ticket-stem>` and inspect `## Ticket Updates`.
- Claude Code compatibility is `CLAUDE.md` containing `@AGENTS.md`.
- **Language:** A ticket's frontmatter `title:` uses `workflow.lang` when set, otherwise English; the rest of the ticket is English. Other AI-authored docs, plans, commits, and code comments are English. Human-facing UI strings are exempt.

<!-- Inclusion test: keep a rule in this file only if it applies to every
     path and its body is one sentence after the bold name. A rule whose
     body takes more, or that applies to some paths only, goes in
     `ai-docs/manuals/<name>.md` and is declared under `## Workflow` ->
     `### Implementation Conventions` with the paths it covers. A rule a test can check becomes a test. A trap
     tied to one site becomes a code comment at that site. A fact about an
     external system goes in `ai-docs/ref/`. Context goes in this file's
     `## Project Orientation` section or the `repo` note layer; a procedure
     goes in `ai-docs/manuals/`. -->

<!-- Template Version: v0054 -->
