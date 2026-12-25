---
title: "Follow re-export chains across sysroot crates (std → alloc → core)"
status: done
completed: 2026-12-19
plans:
  phase1: 2026-12/19-2241.sysroot-cross-crate-following
related:
  261218-feat-std-sysroot-json: Phase 1 deferred cross-crate following (Decision #3 / out-of-scope #1); this ticket implements the limited sysroot-local form
---

# Follow re-export chains across sysroot crates

## Background

Phase 1 of `261218-feat-std-sysroot-json` renders sysroot targets from the
`rust-docs-json` component's prebuilt JSON, but stops at the first
cross-crate re-export:

```text
cargo brief api std::io::Write    →  // crate std
                                     pub use alloc::io::Write;
cargo brief api alloc::io::Write  →  // crate alloc
                                     pub use core::io::Write;
cargo brief api core::io::Write   →  // crate core
                                     pub trait Write { .. }
```

The idiomatic user path (`use std::io::Write`) needs three invocations to
reach the definition. The phase-1 ticket deferred this deliberately
(Decision #3: "Cross-crate following into std: deferred") because
following assumed `cargo rustdoc -p core` — which would violate the
no-subprocess / no-network constraints (R2/R8).

## Key insight (why this is now cheap)

The component ships every crate in the re-export chain in the same
directory:

```text
$(rustc +nightly --print sysroot)/share/doc/rust/json/
  std.json  core.json  alloc.json  test.json  proc_macro.json  std_detect.json
```

The family is closed for public re-exports: std re-exports from
alloc/core/std_detect, alloc from core (verified census below). Chains
terminate within the six files, so following is pure local file reads —
no cargo subprocess, no network. R2/R8's rationale (never shell out for
sysroot chains) is preserved; only the mechanism changes.

## Requirements

- **R1.** `cargo brief api std::io::Write` renders the `Write` trait
  definition in one invocation (resolved through alloc → core).
- **R2.** Follow only re-exports whose source crate resolves to a sysroot
  JSON file; any other external source still renders as a `pub use` line.
- **R3.** Hop cap (8, matching existing cross-crate machinery) with cycle
  protection.
- **R4.** Lazy, memoized parsing of chain crates — core.json is 97MB
  (~171ms parse); only parse crates actually referenced by a chain.
- **R5.** No cargo subprocess and no network for sysroot targets (phase-1
  R2 continues to hold).
- **R6.** `search` / `summary` behavior on sysroot targets unchanged
  unless the design phase decides otherwise.

## Decisions (resolved 2026-12-19, plan mode)

1. **Leaf-only.** Module targets (`std::io`) keep `pub use` lines. The
   frustration this ticket addresses is leaf lookups (`std::io::Write`,
   `std::io::Read`) redirecting across crates; module inlining would need
   a new module-scoped renderer (existing inlining helpers are root-only
   and glob-only) and would balloon output (34 re-exports in `std::io`).
2. **Defining-crate header.** Render against the defining crate's model,
   so `std::io::Write` carries `// crate core` — matching the existing
   cross-crate module resolution branch, no header override needed.
3. **Cache local to `run_shared_api_pipeline`.** A
   `HashMap<String, (CrateModel, ReachableInfo)>` owned by the single api
   pipeline call; `PipelineContext` is immutable and `CrateModel` is not
   `Clone`, so a context field would need interior mutability for no
   benefit (search/summary stay unchanged per R6). JSON dir = parent of
   `ctx.sysroot_json`.

## Out of scope

- Cross-crate following for non-sysroot crates (existing cargo-rustdoc
  machinery unchanged).
- Surfacing `Item::stability` / `const_stability` (separate chore-ticket
  follow-up from `261218-feat-std-sysroot-json`).
- `--sysroot <path>` escape hatch (still deferred from the phase-1 ticket).

## Phases

### Phase 1: Leaf + module resolution through sysroot chains (plan mode)

Settle the three design questions above, then implement chain following
for api leaf/module targets with the constraints in R1–R6.

**Goals:**
- Extend sysroot leaf resolution (and, pending design question 1, module
  rendering) to follow `Use` chains into other sysroot JSON files.
- Lazy memoized parsing of chain crates; hop cap + cycle protection.

**Success criteria:**
- R1–R5 satisfied with integration-test coverage (fixture-based for the
  chain mechanics; component-gated e2e for the real std chain).
- `cargo brief api std::io::Write` renders the trait definition; the
  phase-1 sysroot test suite stays green.

### Result (961f00a) - 2026-12-19

Implemented per plan `2026-12/19-2241.sysroot-cross-crate-following`:
`follow_sysroot_use_chain` + lazy `HashMap<String, (CrateModel, ReachableInfo)>`
cache local to `run_shared_api_pipeline`, hooked only into the api leaf
fallback (leaf-only, defining-crate header, hop cap 8, visited-set cycle
protection, `pub use` fallback on any chain failure). Module targets keep
`pub use` lines; `search`/`summary` unchanged.

Deviations from plan: followability is gated on `sysroot::find_json`
existence in the sysroot json dir rather than an `is_reserved` check (R2
wording), which also made the helper unit-testable with non-reserved
fixtures. Tests: 4 helper unit tests against generated
`chain_a → chain_b → chain_c` fixtures plus component-gated e2e
(`std::io::Write` → `// crate core`, `Read` → `alloc`, `Error` → `core`,
`std::io` module still `pub use`). Full `cargo test` green (one
`subprocess_integration` failure under full-suite load passed on rerun;
pre-existing flake), `cargo clippy --lib --test sysroot_integration`
clean, `cargo build` clean.

## Evidence (2026-12-19, nightly-aarch64-apple-darwin, component installed)

- Three-hop chain reproduced exactly as shown in Background.
- All six component JSONs present in `share/doc/rust/json/`.
- std.json `Use.source` census: 73 `alloc_crate::*` (internal alias —
  normalized to `alloc::` by phase 1), 306 `core::*`, 9 `std_detect::*`;
  zero canonical paths contain `alloc_crate`. Chains stay within the
  family.
- Parse costs (phase-1 ticket): std 52ms, core 171ms, alloc 19ms — lazy
  parsing matters for chains that stop before core.