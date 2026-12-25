pub mod cfg_parse;
pub mod cli;
pub mod code;
pub mod cross_crate;
pub mod examples;
pub mod features;
pub mod lsp;
pub mod model;
pub mod remote;
pub mod render;
pub mod resolve;
pub mod rustdoc_json;
pub mod search;
pub mod summary;
pub mod sysroot;
pub mod ts;

/// Clean cached remote crate workspaces. Empty spec = all.
pub fn clean_cache(spec: &str) -> anyhow::Result<()> {
    remote::clean_cache(spec)
}

/// Run the features pipeline and return the rendered feature graph.
pub fn run_features_pipeline(
    args: &cli::FeaturesArgs,
    remote: &cli::RemoteOpts,
) -> anyhow::Result<String> {
    use anyhow::Context;

    if remote.crates {
        let spec = &args.crate_name;
        let (name, _) = remote::parse_crate_spec(spec);
        reject_remote_sysroot(&name)?;
        match remote::load_remote_feature_graph(spec)? {
            Some(graph) => return Ok(features::render_features(&graph)),
            None => {
                eprintln!(
                    "warning: feature graph unavailable for '{spec}'; \
                     crates.io unreachable and no cached payload found"
                );
                anyhow::bail!("Cannot show features for '{spec}': no data available offline");
            }
        }
    }

    let metadata = resolve::load_cargo_metadata(args.manifest_path.as_deref())
        .context("Failed to load cargo metadata")?;

    let target = if args.crate_name == "self" {
        metadata
            .current_package
            .as_deref()
            .context("Cannot resolve 'self': no package found for current directory")?
            .to_string()
    } else {
        args.crate_name.clone()
    };

    // `features` reads workspace Cargo.toml feature data; sysroot crates
    // have none. Reject reserved names explicitly instead of falling
    // through to the generic "No feature data found" error.
    if is_reserved_name(&target) {
        bail!(
            "'{target}' is a sysroot crate; 'features' reads Cargo.toml feature \
             data, which sysroot crates do not have.\n\
             Use the JSON-driven subcommand instead: cargo brief api {target}"
        );
    }

    let graph = metadata
        .feature_graphs
        .get(&target)
        .with_context(|| format!("No feature data found for crate '{target}'"))?;

    Ok(features::render_features(graph))
}

/// Run an LSP daemon management command (touch/stop/status).
pub fn run_lsp_command(args: &cli::LspArgs, remote: &cli::RemoteOpts) -> anyhow::Result<()> {
    lsp::run_lsp_command(args, remote)
}

use rustdoc_json::LockfilePackages;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use rustdoc_types::{ItemEnum, Use, Visibility};

use cli::{
    ApiArgs, CodeArgs, ExamplesArgs, FilterArgs, RemoteOpts, SearchArgs, SummaryArgs, TsArgs,
};
use model::{CrateModel, ReachableInfo, compute_reachable_set};

/// Result of glob re-export expansion. Contains both the item names (for Phase 1
/// individual `pub use` lines) and the full source models (for Phase 2 inlining).
struct GlobExpansionResult {
    /// Phase 1 data: source crate → sorted list of public item names
    item_names: HashMap<String, Vec<String>>,
    /// Phase 2 data: source crate → full CrateModels (direct + recursively discovered)
    /// Shared by both glob and named expansion — keyed by source crate name.
    source_models: HashMap<String, Vec<CrateModel>>,
    /// Named cross-crate re-exports: source crate → list of (item_name, full_source_path)
    named_reexports: HashMap<String, Vec<(String, String)>>,
}

/// Shared context produced after target resolution, consumed by api/search pipelines.
struct PipelineContext {
    manifest_path: Option<String>,
    target_dir: PathBuf,
    package_name: String,
    module_path: Option<String>,
    /// Observer package for same-crate detection. None → always external view.
    observer_package: Option<String>,
    toolchain: String,
    verbose: bool,
    /// Skip cargo rustdoc if JSON exists. True for non-workspace-member crates.
    use_cache: bool,
    /// Workspace member package names. Cross-crate expansion uses `use_cache: true`
    /// for crates NOT in this set (they're external deps, effectively immutable).
    workspace_members: HashSet<String>,
    /// All resolved package names/versions from Cargo.lock (for batch validation + disambiguation).
    available_packages: LockfilePackages,
    /// Pre-computed crate header with version + features (remote api only).
    crate_header: Option<String>,
    /// Prebuilt rustdoc JSON from the sysroot `rust-docs-json` component.
    /// When set, the model is parsed directly from this file — no cargo
    /// rustdoc invocation, no bincode sidecar (sysroot is read-only).
    sysroot_json: Option<PathBuf>,
    /// Holds the remote workspace alive (TempDir drops on scope exit).
    /// Trap: underscore-prefixed field is a load-bearing TempDir keepalive —
    /// dropping it deletes the remote temp workspace.
    _workspace: Option<remote::WorkspaceDir>,
}

/// Reserved-name check that accepts Cargo-style hyphenated spellings
/// (`std-detect`, `proc-macro`) by normalizing hyphens to underscores.
/// `sysroot::is_reserved` itself stays exact-match. Callers keep any
/// workspace-member comparison on the original name, so a real workspace
/// package named `std-detect` still wins.
fn is_reserved_name(name: &str) -> bool {
    sysroot::is_reserved(&name.replace('-', "_"))
}

/// Attach sysroot JSON for a reserved target name that is not a workspace
/// member. Workspace members keep priority (ticket R5): a local package
/// named `std` never reaches the sysroot branch.
///
/// Discovery is eager so missing-component errors surface at resolution
/// time rather than mid-pipeline.
fn attach_sysroot_if_reserved(
    package_name: &str,
    is_workspace_member: bool,
    toolchain: &str,
) -> Result<Option<PathBuf>> {
    if !is_reserved_name(package_name) || is_workspace_member {
        return Ok(None);
    }
    let dir = sysroot::json_dir_for_toolchain(toolchain)?;
    Ok(Some(sysroot::find_json(
        &dir,
        &package_name.replace('-', "_"),
        Some(toolchain),
    )?))
}

/// Generate rustdoc JSON, parse it (bincode-cached), build CrateModel, compute visibility.
fn generate_and_parse_model(
    ctx: &PipelineContext,
) -> Result<(CrateModel, bool, Option<ReachableInfo>)> {
    if ctx.verbose && ctx.sysroot_json.is_none() {
        eprintln!(
            "[cargo-brief] Running cargo rustdoc for '{}'...",
            ctx.package_name
        );
    }
    // Sysroot targets parse the component's prebuilt JSON directly: no cargo
    // rustdoc, no cache sidecar (read-only sysroot; parse cost is ~50-170ms).
    let krate = if let Some(path) = &ctx.sysroot_json {
        if ctx.verbose {
            eprintln!(
                "[cargo-brief] Parsing sysroot rustdoc JSON at '{}'...",
                path.display()
            );
        }
        let mut krate = rustdoc_json::parse_rustdoc_json(path).with_context(|| {
            format!(
                "Failed to parse sysroot rustdoc JSON at '{}'",
                path.display()
            )
        })?;
        // rust std spells alloc re-exports through an internal `alloc_crate`
        // alias; render the canonical name instead.
        sysroot::normalize_use_sources(&mut krate);
        krate
    } else {
        // Trap: document_private_items MUST stay true even for remote/same-crate
        // checks — false silently hides pub(crate) when same_crate=true.
        let json_path = rustdoc_json::generate_rustdoc_json(
            &ctx.package_name,
            &ctx.toolchain,
            ctx.manifest_path.as_deref(),
            true, // always document private items
            &ctx.target_dir,
            ctx.verbose,
            ctx.use_cache,
        )
        .with_context(|| format!("Failed to generate rustdoc JSON for '{}'", ctx.package_name))?;

        if ctx.verbose {
            eprintln!("[cargo-brief] Parsing rustdoc JSON...");
        }
        rustdoc_json::parse_rustdoc_json_cached(&json_path)
            .with_context(|| format!("Failed to parse rustdoc JSON at '{}'", json_path.display()))?
    };
    let model = CrateModel::from_crate(krate);

    // Sysroot crates are external by definition: an observer is never
    // inside `std`, so force the external (pub-only) view regardless of
    // `--at-package` (e.g. `--at-package std` must not flip to same-crate).
    // Trap: virtual-workspace roots yield observer_package=None in local setup
    // below -> same_crate=false, hiding pub(crate). This check normalizes
    // hyphens to underscores; render/search observer setup does not.
    let same_crate = if ctx.sysroot_json.is_some() {
        false
    } else {
        match &ctx.observer_package {
            Some(obs) => obs == &ctx.package_name || obs.replace('-', "_") == model.crate_name(),
            None => false,
        }
    };
    let reachable = if !same_crate {
        Some(compute_reachable_set(&model))
    } else {
        None
    };

    Ok((model, same_crate, reachable))
}

/// Run the API extraction pipeline and return the rendered output string.
pub fn run_api_pipeline(args: &ApiArgs, remote: &RemoteOpts) -> Result<String> {
    let ctx = if remote.crates {
        let spec = &args.target.crate_name;
        build_remote_context_api(args, spec, remote)?
    } else {
        build_local_context_api(args)?
    };

    // Sysroot crates ship large crate-level prose (std: ~200 lines) that
    // re-renders on every module/leaf target — suppress it for sysroot
    // targets, where the API surface is the value.
    let mut args = args.clone();
    if ctx.sysroot_json.is_some() {
        args.filter.no_crate_docs = true;
    }

    run_shared_api_pipeline(&ctx, &args)
}

fn build_local_context_api(args: &ApiArgs) -> Result<PipelineContext> {
    if args.global.verbose {
        eprintln!(
            "[cargo-brief] Resolving target '{}'...",
            args.target.crate_name
        );
    }
    let metadata = resolve::load_cargo_metadata(args.target.manifest_path.as_deref())
        .context("Failed to load cargo metadata")?;

    let resolved = resolve::resolve_target(
        &args.target.crate_name,
        args.target.module_path.as_deref(),
        &metadata,
    )
    .context("Failed to resolve target")?;

    // Trap: virtual workspace roots yield current_package=None here ->
    // same_crate=false downstream, hiding pub(crate); --at-package is the override.
    let observer_package = args
        .target
        .at_package
        .clone()
        .or(metadata.current_package.clone());

    let available_packages =
        rustdoc_json::load_lockfile_packages(args.target.manifest_path.as_deref());

    let is_workspace_member = metadata.workspace_packages.contains(&resolved.package_name);
    let sysroot_json = attach_sysroot_if_reserved(
        &resolved.package_name,
        is_workspace_member,
        &args.global.toolchain,
    )?;

    Ok(PipelineContext {
        manifest_path: args.target.manifest_path.clone(),
        target_dir: metadata.target_dir,
        package_name: resolved.package_name,
        module_path: resolved.module_path,
        observer_package,
        toolchain: args.global.toolchain.clone(),
        verbose: args.global.verbose,
        use_cache: !is_workspace_member,
        workspace_members: metadata.workspace_packages.into_iter().collect(),
        available_packages,
        crate_header: None,
        sysroot_json,
        _workspace: None,
    })
}

fn build_remote_context_api(
    args: &ApiArgs,
    spec: &str,
    remote: &RemoteOpts,
) -> Result<PipelineContext> {
    // With -C, crate_name IS the spec. If it contains "::", split into spec + module.
    // e.g., `bevy::ecs` → spec="bevy", module="ecs"
    //        `tokio@1::net` → spec="tokio@1", module="net"
    let (actual_spec, module_path) = if let Some(idx) = spec.find("::") {
        let rest = &spec[idx + 2..];
        let module = if rest.is_empty() {
            None
        } else {
            Some(rest.to_string())
        };
        (&spec[..idx], module)
    } else {
        (spec, args.target.module_path.clone())
    };

    let (name, _) = remote::parse_crate_spec(actual_spec);
    reject_remote_sysroot(&name)?;
    if args.global.verbose {
        eprintln!("[cargo-brief] Resolving workspace for '{name}'...");
    }
    let (workspace, resolved_version) = remote::resolve_workspace(
        actual_spec,
        remote.features.as_deref(),
        remote.no_default_features,
        remote.no_cache,
    )
    .with_context(|| format!("Failed to create workspace for '{name}'"))?;

    let manifest_path = workspace
        .path()
        .join("Cargo.toml")
        .to_string_lossy()
        .into_owned();

    // Pre-validate -F features against the crate's feature graph.
    if let Some(requested) = remote.features.as_deref() {
        match remote::load_remote_feature_graph(actual_spec) {
            Ok(Some(graph)) => features::validate_requested_features(&graph, requested)?,
            Ok(None) => eprintln!(
                "warning: feature graph unavailable for '{name}'; \
                 -F values will not be validated and feature gates will not be annotated"
            ),
            Err(_) => {} // network failure already handled inside load_remote_feature_graph
        }
    }

    let metadata = resolve::load_cargo_metadata(Some(&manifest_path))
        .context("Failed to load cargo metadata for remote crate")?;

    let crate_header = build_remote_crate_header(
        &name,
        resolved_version.as_deref(),
        workspace.path(),
        remote.features.as_deref(),
    );

    let available_packages = rustdoc_json::load_lockfile_packages(Some(&manifest_path));

    Ok(PipelineContext {
        manifest_path: Some(manifest_path),
        target_dir: metadata.target_dir,
        package_name: name,
        module_path,
        observer_package: None, // remote → always external view
        toolchain: args.global.toolchain.clone(),
        verbose: args.global.verbose,
        use_cache: true,                   // remote — versions are locked
        workspace_members: HashSet::new(), // remote has no workspace
        available_packages,
        crate_header,
        sysroot_json: None, // remote — sysroot crates are rejected above
        _workspace: Some(workspace),
    })
}

/// Reject `-C <reserved-name>`: sysroot crates are local-only concepts served
/// by the `rust-docs-json` component; `--crates` fetches from crates.io.
fn reject_remote_sysroot(name: &str) -> Result<()> {
    if is_reserved_name(name) {
        bail!(
            "'{name}' is a sysroot crate provided by the local rust-docs-json \
             component and cannot be fetched via -C (crates.io).\n\
             Use it as a local target instead: cargo brief api {name}"
        );
    }
    Ok(())
}

/// Reject sysroot targets for source-driven subcommands (`examples`, `ts`,
/// `code`): they read crate source files, which the `rust-docs-json`
/// component does not ship.
fn reject_source_sysroot(
    subcommand: &str,
    target: &str,
    metadata: &resolve::CargoMetadataInfo,
) -> Result<()> {
    if is_reserved_name(target) && !metadata.workspace_packages.iter().any(|p| p == target) {
        bail!(
            "'{target}' is a sysroot crate; '{subcommand}' reads crate source \
             files, which the rust-docs-json component does not ship.\n\
             Use the JSON-driven subcommand instead: cargo brief api {target}"
        );
    }
    Ok(())
}

/// Resolve a module path through a leading root foreign `Use` in a
/// sysroot crate, e.g. `std::vec::Vec` or `std::vec`.
///
/// `std` re-exports core/alloc modules (`vec`, `string`, `option`,
/// `mem`, ...) as root `Use` items rather than local `Module` items,
/// so `find_module` misses and the leaf fallback cannot find the
/// parent. This mirrors `cross_crate::resolve_cross_crate_module`'s
/// first strategy, but loads the defining crate from the local
/// sysroot JSON via `sysroot_chain_model` instead of invoking cargo
/// rustdoc.
///
/// Returns `(defining_crate, full_path_within_defining_crate, is_module)`
/// on success; `None` on any failure (no matching root `Use`, no JSON
/// file, unresolved path) so the caller falls through to the leaf
/// handling. Takes exactly one leading-`Use` hop; if the landed item
/// is itself a foreign `Use`, the walk delegates to
/// `follow_sysroot_use_chain`, which owns the hop cap and visited set.
/// Parsed models already have `alloc_crate::` sources rewritten to
/// `alloc::` by `normalize_use_sources`, so no alias handling is
/// needed here.
fn resolve_sysroot_module_target(
    primary: &CrateModel,
    cache: &mut HashMap<String, (CrateModel, ReachableInfo)>,
    json_dir: &Path,
    module_path: &str,
    verbose: bool,
) -> Option<(String, String, bool)> {
    let (first_segment, rest) = match module_path.split_once("::") {
        Some((first, rest)) => (first, Some(rest.to_string())),
        None => (module_path, None),
    };
    let primary_name = primary.crate_name().to_string();
    let root = primary.root_module()?;

    for (_id, child) in primary.module_children(root) {
        let ItemEnum::Use(use_item) = &child.inner else {
            continue;
        };
        if use_item.is_glob || !matches!(child.visibility, Visibility::Public) {
            continue;
        }
        let name = child.name.as_deref().unwrap_or(&use_item.name);
        if name != first_segment {
            continue;
        }
        let (def_crate, def_rest) = match use_item.source.split_once("::") {
            Some((c, r)) if !r.is_empty() && c != primary_name.as_str() => {
                (c.to_string(), r.to_string())
            }
            _ => continue,
        };
        let full_path = match &rest {
            Some(r) => format!("{def_rest}::{r}"),
            None => def_rest.clone(),
        };

        // Scope the immutable borrow of the defining model so the
        // cache can be mutated again for a delegated chain walk.
        enum Landed {
            Module,
            Leaf(String),
            ForeignUse(Use),
            Miss,
        }
        let landed = {
            let def_model = sysroot::sysroot_chain_model(cache, json_dir, &def_crate, verbose)?;
            if def_model.find_module(&full_path).is_some() {
                Landed::Module
            } else {
                let lookup = match full_path.rsplit_once("::") {
                    Some((parent, leaf)) => def_model.find_item_in_module(parent, leaf),
                    None => def_model.find_item_in_module("", &full_path),
                };
                match lookup {
                    Some((_, item)) => match &item.inner {
                        ItemEnum::Use(u) if !u.is_glob => Landed::ForeignUse(u.clone()),
                        ItemEnum::Use(_) => Landed::Miss,
                        _ => Landed::Leaf(full_path.clone()),
                    },
                    None => Landed::Miss,
                }
            }
        };

        match landed {
            Landed::Module => return Some((def_crate, full_path, true)),
            Landed::Leaf(path) => return Some((def_crate, path, false)),
            Landed::ForeignUse(u) => {
                // Seed the walk's visited set with the crate we
                // landed in, not the primary crate.
                if let Some((c, p)) =
                    sysroot::follow_sysroot_use_chain(&def_crate, cache, json_dir, &u, verbose)
                {
                    return Some((c, p, false));
                }
            }
            Landed::Miss => {}
        }
    }
    None
}

// Trap: 5-step resolution order below is load-bearing and must not change:
// local module -> cross-crate -> leaf -> leaf-not-found -> module-not-found.
// Module paths always win over leaf items; cross-crate failure (>5 hops in
// the resolver) falls through silently without a hint. Sysroot targets
// take a sysroot-local variant of step 2 (resolve_sysroot_module_target)
// before the leaf fallback instead of the cargo-rustdoc resolver.
fn run_shared_api_pipeline(ctx: &PipelineContext, args: &ApiArgs) -> Result<String> {
    let (model, same_crate, reachable) = generate_and_parse_model(ctx)?;
    // Lazy, run-scoped cache of parsed sysroot chain crates, populated only
    // when a leaf re-export chain actually references them (ticket R4).
    // One leaf is followed per invocation and the visited set admits each
    // crate once, so this is a parse-once guarantee rather than a
    // cross-leaf memo. Local to this call: PipelineContext is immutable
    // and CrateModel is not Clone.
    let mut sysroot_chain_cache: HashMap<String, (CrateModel, ReachableInfo)> = HashMap::new();
    // Sysroot targets skip cross-crate discovery/pre-warming (ticket R8):
    // std's root re-exports core/alloc items that would trigger cargo rustdoc.
    let has_cross_crate =
        ctx.sysroot_json.is_none() && cross_crate::root_has_cross_crate_reexports(&model);
    if has_cross_crate {
        pre_warm_cross_crate_json(&model, ctx);
    }

    let mut output = if let Some(ref module_path) = ctx.module_path {
        // Module targeting — try local first, then cross-crate resolution
        if model.find_module(module_path).is_some() {
            render_and_expand_globs(
                &model,
                Some(module_path),
                args,
                ctx,
                same_crate,
                reachable.as_ref(),
            )?
        } else {
            // Cross-crate module resolution
            if ctx.verbose {
                eprintln!(
                    "[cargo-brief] Module '{module_path}' not found locally, trying cross-crate resolution..."
                );
            }
            let resolution = if ctx.sysroot_json.is_none() {
                cross_crate::resolve_cross_crate_module(
                    &model,
                    module_path,
                    &ctx.toolchain,
                    ctx.manifest_path.as_deref(),
                    &ctx.target_dir,
                    ctx.verbose,
                )
            } else {
                None // sysroot targets stay within the sysroot JSON (ticket R8)
            };
            if let Some(resolution) = resolution {
                let sub_reachable = Some(compute_reachable_set(&resolution.model));
                let mut output = render::render_module_api(
                    &resolution.model,
                    resolution.inner_module_path.as_deref(),
                    args,
                    None,
                    false,
                    sub_reachable.as_ref(),
                );
                let result = expand_glob_reexports(
                    &resolution.model,
                    resolution.inner_module_path.as_deref(),
                    &ctx.toolchain,
                    ctx.manifest_path.as_deref(),
                    &ctx.target_dir,
                    ctx.verbose,
                    &ctx.workspace_members,
                );
                apply_glob_expansions(&mut output, &result, !args.no_expand_glob, &args.filter);
                output
            } else if let Some(output) = (|| -> Option<String> {
                // Sysroot targets: resolve a leading root foreign `Use`
                // (std::vec -> alloc::vec) against the local sysroot
                // JSON before the leaf fallback. Returns None on any
                // failure so leaf handling runs unchanged.
                let json_dir = ctx.sysroot_json.as_ref().and_then(|p| p.parent())?;
                let (def_crate, def_path, is_module) = resolve_sysroot_module_target(
                    &model,
                    &mut sysroot_chain_cache,
                    json_dir,
                    module_path,
                    ctx.verbose,
                )?;
                let (def_model, def_reachable) = {
                    let (m, r) = sysroot_chain_cache.get(&def_crate)?;
                    (m, Some(r))
                };
                if is_module {
                    let mut output = render::render_module_api(
                        def_model,
                        Some(&def_path),
                        args,
                        None,
                        false,
                        def_reachable,
                    );
                    let result = expand_glob_reexports(
                        def_model,
                        Some(&def_path),
                        &ctx.toolchain,
                        ctx.manifest_path.as_deref(),
                        &ctx.target_dir,
                        ctx.verbose,
                        &ctx.workspace_members,
                    );
                    apply_glob_expansions(&mut output, &result, !args.no_expand_glob, &args.filter);
                    Some(output)
                } else {
                    let (parent, leaf) = match def_path.rsplit_once("::") {
                        Some((p, l)) => (p, l),
                        None => ("", def_path.as_str()),
                    };
                    let (def_id, def_item) = def_model.find_item_in_module(parent, leaf)?;
                    // Same guard as the leaf branch below: a definition
                    // that is not reachable in its own crate must not
                    // render as an error; fall through to `pub use`.
                    if let Some(info) = def_reachable
                        && !info.reachable.contains(def_id)
                    {
                        return None;
                    }
                    Some(render::render_leaf_item(
                        def_model,
                        def_item,
                        def_id,
                        args,
                        None,
                        false,
                        def_reachable,
                    ))
                }
            })() {
                output
            } else {
                // Try leaf item resolution before falling through to error
                let leaf_result = if let Some((parent, leaf_name)) = module_path.rsplit_once("::") {
                    model.find_item_in_module(parent, leaf_name)
                } else {
                    model.find_item_in_module("", module_path)
                };

                if let Some((item_id, item)) = leaf_result {
                    // Sysroot leaf re-export: follow chains through local
                    // sysroot JSON (std -> alloc -> core) to the definition
                    // and render it against the defining crate's model.
                    // Any failure falls through to the plain `pub use`
                    // rendering below. Module targets never reach here, so
                    // they keep their `pub use` lines (leaf-only).
                    // Invariant: attach_sysroot_if_reserved always produces
                    // `<json_dir>/<name>.json` (via find_json), so parent()
                    // recovers the JSON dir for chain following
                    // (ticket 261219 Decision 3). If that shape changes,
                    // chain following breaks silently — update this site.
                    // The queried `Use` itself must be reachable from the
                    // observer position before following it (sysroot targets
                    // force the external view, so `reachable` is `Some`);
                    // otherwise fall through to the `pub use` fallback.
                    let followed = if ctx.sysroot_json.is_some()
                        && let ItemEnum::Use(u) = &item.inner
                        && !u.is_glob
                        && reachable
                            .as_ref()
                            .is_none_or(|info| info.reachable.contains(item_id))
                        && let Some(json_dir) = ctx.sysroot_json.as_ref().and_then(|p| p.parent())
                    {
                        sysroot::follow_sysroot_use_chain(
                            model.crate_name(),
                            &mut sysroot_chain_cache,
                            json_dir,
                            u,
                            ctx.verbose,
                        )
                        .and_then(|(def_crate, def_path)| {
                            let (parent, leaf) = match def_path.rsplit_once("::") {
                                Some((p, l)) => (p, l),
                                None => ("", def_path.as_str()),
                            };
                            // A successful follow never returns the primary
                            // crate (visited is seeded with it), and
                            // sysroot_chain_model always inserts into the
                            // cache before a hop succeeds — so the defining
                            // model is always in the cache.
                            let (def_model, def_reachable) = {
                                let (m, r) = sysroot_chain_cache.get(&def_crate)?;
                                (m, Some(r))
                            };
                            let (def_id, def_item) = def_model.find_item_in_module(parent, leaf)?;
                            // `render_leaf_item` returns an ERROR string (not
                            // `None`) when the definition is not reachable in
                            // its own crate — e.g. defined in a private module
                            // and only re-exported by the queried crate.
                            // Bail here so the `pub use` fallback renders
                            // instead of an error.
                            if let Some(info) = def_reachable
                                && !info.reachable.contains(def_id)
                            {
                                return None;
                            }
                            Some(render::render_leaf_item(
                                def_model,
                                def_item,
                                def_id,
                                args,
                                None,
                                false,
                                def_reachable,
                            ))
                        })
                    } else {
                        None
                    };
                    followed.unwrap_or_else(|| {
                        render::render_leaf_item(
                            &model,
                            item,
                            item_id,
                            args,
                            if same_crate {
                                args.target.at_mod.as_deref()
                            } else {
                                None
                            },
                            same_crate,
                            reachable.as_ref(),
                        )
                    })
                } else {
                    // Check if parent module exists — if so, show leaf-not-found with available items
                    let (parent_path, leaf_name) =
                        if let Some((p, l)) = module_path.rsplit_once("::") {
                            (p, l)
                        } else {
                            ("", module_path.as_str())
                        };

                    let parent_exists = if parent_path.is_empty() {
                        model.root_module().is_some()
                    } else {
                        model.find_module(parent_path).is_some()
                    };

                    if parent_exists {
                        render::render_leaf_not_found(
                            &model,
                            parent_path,
                            leaf_name,
                            same_crate,
                            reachable.as_ref(),
                        )
                    } else {
                        // Fall through to normal render (produces "module not found" error)
                        render_and_expand_globs(
                            &model,
                            Some(module_path),
                            args,
                            ctx,
                            same_crate,
                            reachable.as_ref(),
                        )?
                    }
                }
            }
        }
    } else if args.recursive && has_cross_crate {
        // Recursive mode with cross-crate expansion via accessible-path index
        let mut output =
            render_and_expand_globs(&model, None, args, ctx, same_crate, reachable.as_ref())?;
        if ctx.verbose {
            eprintln!("[cargo-brief] Building cross-crate accessible path index...");
        }
        let index = cross_crate::build_cross_crate_index(
            &model,
            &ctx.toolchain,
            ctx.manifest_path.as_deref(),
            &ctx.target_dir,
            ctx.verbose,
            &ctx.workspace_members,
            &ctx.available_packages,
        );
        let cross_output = render::render_cross_crate_api(&index, model.crate_name(), args);
        if !cross_output.is_empty() {
            output.push_str(&cross_output);
        }
        output
    } else {
        // Normal mode
        render_and_expand_globs(
            &model,
            ctx.module_path.as_deref(),
            args,
            ctx,
            same_crate,
            reachable.as_ref(),
        )?
    };

    // Enrich header with version + features if available
    if let Some(header) = &ctx.crate_header
        && let Some(first_newline) = output.find('\n')
    {
        let first_line = &output[..first_newline];
        if first_line.starts_with("// crate ") {
            output.replace_range(..first_newline, header);
        }
    }

    Ok(output)
}

/// Render module API + expand globs.
///
/// Glob expansion is a cross-crate following operation: sysroot targets skip
/// it so no `cargo rustdoc` runs for the re-exported crates (ticket R2/R8).
fn render_and_expand_globs(
    model: &CrateModel,
    module_path: Option<&str>,
    args: &ApiArgs,
    ctx: &PipelineContext,
    same_crate: bool,
    reachable: Option<&ReachableInfo>,
) -> Result<String> {
    let mut output = render::render_module_api(
        model,
        module_path,
        args,
        if same_crate {
            args.target.at_mod.as_deref()
        } else {
            None
        },
        same_crate,
        reachable,
    );
    if ctx.sysroot_json.is_some() {
        return Ok(output);
    }
    let result = expand_glob_reexports(
        model,
        module_path,
        &ctx.toolchain,
        ctx.manifest_path.as_deref(),
        &ctx.target_dir,
        ctx.verbose,
        &ctx.workspace_members,
    );
    apply_glob_expansions(&mut output, &result, !args.no_expand_glob, &args.filter);
    Ok(output)
}

/// Run the search pipeline and return the rendered output string.
pub fn run_search_pipeline(args: &SearchArgs, remote: &RemoteOpts) -> Result<String> {
    // Validate: need either a pattern or one of the search-narrowing flags
    if args.patterns.is_empty()
        && args.methods_of.is_none()
        && args.in_params.is_none()
        && args.in_returns.is_none()
    {
        anyhow::bail!("search requires a pattern, --methods-of, --in-params, or --in-returns");
    }

    let mut args = args.clone();

    // --methods-of: synthesize a name pattern when none given; narrows walk to functions only.
    // methods_of stays set — run_shared_search_pipeline uses it for exact parent matching.
    if let Some(methods_of) = &args.methods_of {
        if args.patterns.is_empty() {
            args.patterns = vec![methods_of.clone()];
        }
        apply_function_narrowing(&mut args.filter);
    }

    // --in-params / --in-returns: narrows walk to functions only; type filter applied in render.
    if args.in_params.is_some() || args.in_returns.is_some() {
        apply_function_narrowing(&mut args.filter);
    }

    let ctx = if remote.crates {
        build_remote_context_search(&args, &args.crate_name, remote)?
    } else {
        build_local_context_search(&args)?
    };
    run_shared_search_pipeline(&ctx, &args)
}

/// Set the filter flags that restrict the item walk to functions and methods only.
fn apply_function_narrowing(filter: &mut FilterArgs) {
    filter.no_structs = true;
    filter.no_enums = true;
    filter.no_traits = true;
    filter.no_unions = true;
    filter.no_constants = true;
    filter.no_macros = true;
    filter.no_aliases = true;
}

fn build_local_context_search(args: &SearchArgs) -> Result<PipelineContext> {
    if args.global.verbose {
        eprintln!("[cargo-brief] Resolving target '{}'...", args.crate_name);
    }
    let metadata = resolve::load_cargo_metadata(args.manifest_path.as_deref())
        .context("Failed to load cargo metadata")?;

    let resolved = resolve::resolve_target(&args.crate_name, None, &metadata)
        .context("Failed to resolve target")?;

    let observer_package = args.at_package.clone().or(metadata.current_package.clone());

    let available_packages = rustdoc_json::load_lockfile_packages(args.manifest_path.as_deref());
    let is_workspace_member = metadata.workspace_packages.contains(&resolved.package_name);
    let sysroot_json = attach_sysroot_if_reserved(
        &resolved.package_name,
        is_workspace_member,
        &args.global.toolchain,
    )?;

    Ok(PipelineContext {
        manifest_path: args.manifest_path.clone(),
        target_dir: metadata.target_dir,
        package_name: resolved.package_name,
        module_path: None, // search doesn't target modules
        observer_package,
        toolchain: args.global.toolchain.clone(),
        verbose: args.global.verbose,
        use_cache: !is_workspace_member,
        workspace_members: metadata.workspace_packages.into_iter().collect(),
        available_packages,
        crate_header: None,
        sysroot_json,
        _workspace: None,
    })
}

fn build_remote_context_search(
    args: &SearchArgs,
    spec: &str,
    remote: &RemoteOpts,
) -> Result<PipelineContext> {
    // With -C, crate_name IS the spec. Split on "::" before the sysroot
    // check so `core::alloc` rejects as `core` (mirrors api/summary);
    // search ignores the module part.
    let actual_spec = match spec.find("::") {
        Some(idx) => &spec[..idx],
        None => spec,
    };
    let (name, _) = remote::parse_crate_spec(actual_spec);
    reject_remote_sysroot(&name)?;
    if args.global.verbose {
        eprintln!("[cargo-brief] Resolving workspace for '{name}'...");
    }
    let (workspace, _resolved_version) = remote::resolve_workspace(
        actual_spec,
        remote.features.as_deref(),
        remote.no_default_features,
        remote.no_cache,
    )
    .with_context(|| format!("Failed to create workspace for '{name}'"))?;

    // Pre-validate -F features against the crate's feature graph.
    if let Some(requested) = remote.features.as_deref() {
        match remote::load_remote_feature_graph(actual_spec) {
            Ok(Some(graph)) => features::validate_requested_features(&graph, requested)?,
            Ok(None) => eprintln!(
                "warning: feature graph unavailable for '{name}'; \
                 -F values will not be validated and feature gates will not be annotated"
            ),
            Err(_) => {}
        }
    }

    let manifest_path = workspace
        .path()
        .join("Cargo.toml")
        .to_string_lossy()
        .into_owned();

    let metadata = resolve::load_cargo_metadata(Some(&manifest_path))
        .context("Failed to load cargo metadata for remote crate")?;

    let available_packages = rustdoc_json::load_lockfile_packages(Some(&manifest_path));

    Ok(PipelineContext {
        manifest_path: Some(manifest_path),
        target_dir: metadata.target_dir,
        package_name: name,
        module_path: None,      // search doesn't target modules
        observer_package: None, // remote → always external view
        toolchain: args.global.toolchain.clone(),
        verbose: args.global.verbose,
        use_cache: true, // remote — versions are locked
        workspace_members: HashSet::new(),
        available_packages,
        crate_header: None,
        sysroot_json: None, // remote — sysroot crates are rejected above
        _workspace: Some(workspace),
    })
}

fn run_shared_search_pipeline(ctx: &PipelineContext, args: &SearchArgs) -> Result<String> {
    let (model, same_crate, reachable) = generate_and_parse_model(ctx)?;
    let pattern = args.pattern();
    let methods_of = args.methods_of.as_deref();
    let in_params = args.in_params.as_deref();
    let in_returns = args.in_returns.as_deref();

    let search_kind = args.search_kind.as_deref();
    let members = args.members;
    let search_fn = |model: &CrateModel,
                     observer: Option<&str>,
                     same_crate: bool,
                     reachable: Option<&ReachableInfo>,
                     header_total: Option<usize>| {
        search::render_search_filtered_counted(
            model,
            &pattern,
            &args.filter,
            args.limit.as_deref(),
            observer,
            same_crate,
            reachable,
            methods_of,
            search_kind,
            members,
            in_params,
            in_returns,
            header_total,
        )
    };

    let local_output = search_fn(
        &model,
        if same_crate {
            args.at_mod.as_deref()
        } else {
            None
        },
        same_crate,
        reachable.as_ref(),
        None,
    );
    let mut output = local_output.output;

    // Cross-crate search: build unified index, search with accessible paths
    // (skipped for sysroot targets — ticket R8).
    if ctx.sysroot_json.is_none() && cross_crate::root_has_cross_crate_reexports(&model) {
        pre_warm_cross_crate_json(&model, ctx);
        if ctx.verbose {
            eprintln!("[cargo-brief] Building cross-crate accessible path index...");
        }
        let index = cross_crate::build_cross_crate_index(
            &model,
            &ctx.toolchain,
            ctx.manifest_path.as_deref(),
            &ctx.target_dir,
            ctx.verbose,
            &ctx.workspace_members,
            &ctx.available_packages,
        );
        let cross_output = search::search_cross_crate_index_counted(
            &index,
            model.crate_name(),
            &pattern,
            &args.filter,
            args.limit.as_deref(),
            search_kind,
            methods_of,
            members,
            in_params,
            in_returns,
        );
        if cross_output.total > 0 {
            output = search_fn(
                &model,
                if same_crate {
                    args.at_mod.as_deref()
                } else {
                    None
                },
                same_crate,
                reachable.as_ref(),
                Some(local_output.total + cross_output.total),
            )
            .output;
        }
        if !cross_output.output.is_empty() {
            output.push_str(&cross_output.output);
        }
    }

    Ok(output)
}

/// Run the examples pipeline and return the rendered output string.
pub fn run_examples_pipeline(args: &ExamplesArgs, remote: &RemoteOpts) -> Result<String> {
    if remote.crates {
        // Remote path — crate_name IS the spec
        let spec = &args.crate_name;
        let (name, _) = remote::parse_crate_spec(spec);
        if args.global.verbose {
            eprintln!("[cargo-brief] Resolving workspace for '{name}'...");
        }
        let (workspace, resolved_version) = remote::resolve_workspace(
            spec,
            remote.features.as_deref(),
            remote.no_default_features,
            remote.no_cache,
        )
        .with_context(|| format!("Failed to create workspace for '{name}'"))?;

        let manifest_path = workspace
            .path()
            .join("Cargo.toml")
            .to_string_lossy()
            .into_owned();

        if args.global.verbose {
            eprintln!("[cargo-brief] Finding source root for '{name}'...");
        }
        let source_root = resolve::find_dep_source_root(&manifest_path, &name)
            .with_context(|| format!("Failed to find source root for '{name}'"))?;

        let version =
            resolved_version.or_else(|| remote::resolve_crate_version(workspace.path(), &name));
        let crate_display = match version {
            Some(v) => format!("{name}[{v}]"),
            None => name.clone(),
        };

        Ok(examples::render_examples(
            &source_root,
            &crate_display,
            args,
        ))
    } else {
        // Local path
        let metadata = resolve::load_cargo_metadata(args.manifest_path.as_deref())
            .context("Failed to load cargo metadata")?;
        reject_source_sysroot("examples", &args.crate_name, &metadata)?;

        let (pkg_name, source_root) = if args.crate_name == "self" {
            let pkg = metadata.current_package.as_ref().ok_or_else(|| {
                anyhow::anyhow!(
                    "Cannot resolve 'self': no package found for the current directory."
                )
            })?;
            let dir = metadata
                .package_manifest_dirs
                .get(pkg)
                .cloned()
                .or(metadata.current_package_manifest_dir.clone())
                .ok_or_else(|| {
                    anyhow::anyhow!("Cannot find manifest directory for package '{pkg}'")
                })?;
            (pkg.clone(), dir)
        } else {
            // Look up named package in workspace
            let normalized = args.crate_name.replace('-', "_");
            let found = metadata
                .package_manifest_dirs
                .iter()
                .find(|(k, _)| k.replace('-', "_") == normalized);
            match found {
                Some((name, dir)) => (name.clone(), dir.clone()),
                None => {
                    anyhow::bail!(
                        "Package '{}' not found in workspace. Available: {}",
                        args.crate_name,
                        metadata.workspace_packages.join(", ")
                    );
                }
            }
        };

        if args.global.verbose {
            eprintln!("[cargo-brief] Scanning examples for '{pkg_name}'...");
        }

        Ok(examples::render_examples(&source_root, &pkg_name, args))
    }
}

/// Run the tree-sitter query pipeline and return the rendered output string.
pub fn run_ts_pipeline(args: &TsArgs, remote: &RemoteOpts) -> Result<String> {
    if remote.crates {
        let spec = &args.crate_name;
        let (name, _) = remote::parse_crate_spec(spec);
        if args.global.verbose {
            eprintln!("[cargo-brief] Resolving workspace for '{name}'...");
        }
        let (workspace, _resolved_version) = remote::resolve_workspace(
            spec,
            remote.features.as_deref(),
            remote.no_default_features,
            remote.no_cache,
        )
        .with_context(|| format!("Failed to create workspace for '{name}'"))?;

        let manifest_path = workspace
            .path()
            .join("Cargo.toml")
            .to_string_lossy()
            .into_owned();

        if args.global.verbose {
            eprintln!("[cargo-brief] Finding source root for '{name}'...");
        }
        let source_root = resolve::find_dep_source_root(&manifest_path, &name)
            .with_context(|| format!("Failed to find source root for '{name}'"))?;

        if args.global.verbose {
            eprintln!("[cargo-brief] Running tree-sitter query on '{name}'...");
        }

        ts::run_query(&source_root, &args.query, args)
    } else {
        let metadata = resolve::load_cargo_metadata(args.manifest_path.as_deref())
            .context("Failed to load cargo metadata")?;
        reject_source_sysroot("ts", &args.crate_name, &metadata)?;

        let (_pkg_name, source_root) = if args.crate_name == "self" {
            let pkg = metadata.current_package.as_ref().ok_or_else(|| {
                anyhow::anyhow!(
                    "Cannot resolve 'self': no package found for the current directory."
                )
            })?;
            let dir = metadata
                .package_manifest_dirs
                .get(pkg)
                .cloned()
                .or(metadata.current_package_manifest_dir.clone())
                .ok_or_else(|| {
                    anyhow::anyhow!("Cannot find manifest directory for package '{pkg}'")
                })?;
            (pkg.clone(), dir)
        } else {
            let normalized = args.crate_name.replace('-', "_");
            let found = metadata
                .package_manifest_dirs
                .iter()
                .find(|(k, _)| k.replace('-', "_") == normalized);
            match found {
                Some((name, dir)) => (name.clone(), dir.clone()),
                None => {
                    anyhow::bail!(
                        "Package '{}' not found in workspace. Available: {}",
                        args.crate_name,
                        metadata.workspace_packages.join(", ")
                    );
                }
            }
        };

        if args.global.verbose {
            eprintln!(
                "[cargo-brief] Running tree-sitter query on '{}'...",
                args.crate_name
            );
        }

        ts::run_query(&source_root, &args.query, args)
    }
}

/// Run the code lookup pipeline and return the rendered output string.
pub fn run_code_pipeline(args: &CodeArgs, remote: &RemoteOpts) -> Result<String> {
    let resolved = code::resolve_code_args(args)?;

    // Phase A — Resolve target into primary sources + dep-resolution info
    struct CodeTarget {
        /// Primary source roots to search (pkg_name, dir).
        primary_sources: Vec<(String, PathBuf)>,
        effective_manifest: String,
        target_dir: PathBuf,
        is_workspace_member: bool,
        /// Root package name for dep resolution.
        dep_root_pkg: String,
        _workspace: Option<remote::WorkspaceDir>,
    }

    let target = if remote.crates {
        // Remote mode — "self" is invalid
        if resolved.target == "self" {
            bail!("-C (remote) mode requires an explicit crate spec as TARGET");
        }
        let spec = &resolved.target;
        let (crate_name, _) = remote::parse_crate_spec(spec);
        if args.global.verbose {
            eprintln!("[cargo-brief] Resolving workspace for '{crate_name}'...");
        }
        let (workspace, _resolved_version) = remote::resolve_workspace(
            spec,
            remote.features.as_deref(),
            remote.no_default_features,
            remote.no_cache,
        )
        .with_context(|| format!("Failed to create workspace for '{crate_name}'"))?;

        let manifest_path = workspace
            .path()
            .join("Cargo.toml")
            .to_string_lossy()
            .into_owned();

        if args.global.verbose {
            eprintln!("[cargo-brief] Finding source root for '{crate_name}'...");
        }
        let source_root = resolve::find_dep_source_root(&manifest_path, &crate_name)
            .with_context(|| format!("Failed to find source root for '{crate_name}'"))?;

        // For remote crates, target_dir is needed only when searching deps
        let target_dir = if !args.no_deps {
            let meta = resolve::load_cargo_metadata(Some(&manifest_path))
                .context("Failed to load cargo metadata for remote crate")?;
            meta.target_dir
        } else {
            PathBuf::new()
        };

        CodeTarget {
            primary_sources: vec![(crate_name.to_string(), source_root)],
            effective_manifest: manifest_path,
            target_dir,
            is_workspace_member: false,
            dep_root_pkg: crate_name.to_string(),
            _workspace: Some(workspace),
        }
    } else {
        let metadata = resolve::load_cargo_metadata(args.manifest_path.as_deref())
            .context("Failed to load cargo metadata")?;
        reject_source_sysroot("code", &resolved.target, &metadata)?;

        if resolved.target == "self" {
            // "self" → all workspace members
            let mut primary_sources = Vec::new();
            for pkg in &metadata.workspace_packages {
                if let Some(dir) = metadata.package_manifest_dirs.get(pkg) {
                    primary_sources.push((pkg.clone(), dir.clone()));
                }
            }
            if primary_sources.is_empty() {
                bail!("No workspace packages found. Run from inside a Cargo project.");
            }

            let effective_manifest = args
                .manifest_path
                .clone()
                .unwrap_or_else(|| "Cargo.toml".to_string());

            let dep_root_pkg = metadata
                .current_package
                .clone()
                .or_else(|| metadata.workspace_packages.first().cloned())
                .unwrap_or_default();

            CodeTarget {
                primary_sources,
                effective_manifest,
                target_dir: metadata.target_dir,
                is_workspace_member: true,
                dep_root_pkg,
                _workspace: None,
            }
        } else {
            // Named target — single crate
            let normalized = resolved.target.replace('-', "_");
            let found = metadata
                .package_manifest_dirs
                .iter()
                .find(|(k, _)| k.replace('-', "_") == normalized);
            let (pkg_name, source_root) = match found {
                Some((name, dir)) => (name.clone(), dir.clone()),
                None => {
                    anyhow::bail!(
                        "Package '{}' not found in workspace. Available: {}",
                        resolved.target,
                        metadata.workspace_packages.join(", ")
                    );
                }
            };

            let effective_manifest = metadata
                .package_manifest_dirs
                .get(&pkg_name)
                .map(|d| d.join("Cargo.toml").to_string_lossy().into_owned())
                .or_else(|| args.manifest_path.clone())
                .unwrap_or_else(|| "Cargo.toml".to_string());

            CodeTarget {
                primary_sources: vec![(pkg_name.clone(), source_root)],
                effective_manifest,
                target_dir: metadata.target_dir,
                is_workspace_member: true,
                dep_root_pkg: pkg_name,
                _workspace: None,
            }
        }
    };

    if args.global.verbose {
        let names: Vec<&str> = target
            .primary_sources
            .iter()
            .map(|(n, _)| n.as_str())
            .collect();
        eprintln!(
            "[cargo-brief] Searching {} for code definitions...",
            names.join(", ")
        );
    }

    // Phase B — Collect dep sources
    let mut sources = target.primary_sources.clone();

    if !args.no_deps {
        let dep_sources = if args.all_deps {
            collect_all_deps_sources(&target.effective_manifest, &target.dep_root_pkg)?
        } else {
            collect_accessible_deps_sources(
                &target.dep_root_pkg,
                &target.effective_manifest,
                &target.target_dir,
                &args.global.toolchain,
                args.global.verbose,
                !target.is_workspace_member,
            )?
        };
        // Filter out deps that are already in primary sources
        let primary_names: std::collections::HashSet<&str> = target
            .primary_sources
            .iter()
            .map(|(n, _)| n.as_str())
            .collect();
        sources.extend(
            dep_sources
                .into_iter()
                .filter(|(n, _)| !primary_names.contains(n.as_str())),
        );
        if args.global.verbose {
            eprintln!("[cargo-brief] Searching {} crate(s)...", sources.len());
        }
    }

    // Phase C — Search
    let mut output = String::new();

    // Definitions (unless --refs-only)
    if !args.refs_only {
        output = code::search_code(
            &sources,
            &resolved.name,
            resolved.kind,
            args,
            args.in_type.as_deref(),
        )?;
    }

    // References (if --refs or --refs-only)
    if args.refs || args.refs_only {
        let ref_limit = if args.refs_only {
            args.limit.as_deref()
        } else {
            None
        };
        let refs = code::search_references(
            &sources,
            &resolved.name,
            args.src_only,
            args.quiet,
            ref_limit,
        );
        if !refs.is_empty() && !refs.starts_with("// no references") {
            if !output.is_empty() {
                output.push_str("\n// --- References ---\n\n");
            }
            output.push_str(&refs);
        } else if args.refs_only {
            output = refs;
        }
    }

    Ok(output)
}

/// Collect source dirs for all direct dependencies via cargo metadata.
fn collect_all_deps_sources(
    manifest_path: &str,
    root_package: &str,
) -> Result<Vec<(String, PathBuf)>> {
    let (all_dirs, direct_deps) =
        resolve::load_dep_package_dirs(Some(manifest_path), root_package)?;

    let mut result = Vec::new();
    for dep_name in &direct_deps {
        if let Some(dir) = all_dirs.get(dep_name) {
            result.push((dep_name.clone(), dir.clone()));
        }
    }
    Ok(result)
}

/// Collect source dirs for accessible dependencies via rustdoc JSON BFS.
fn collect_accessible_deps_sources(
    pkg_name: &str,
    manifest_path: &str,
    target_dir: &Path,
    toolchain: &str,
    verbose: bool,
    use_cache: bool,
) -> Result<Vec<(String, PathBuf)>> {
    // Generate rustdoc JSON for the target crate
    let json_path = rustdoc_json::generate_rustdoc_json(
        pkg_name,
        toolchain,
        Some(manifest_path),
        true, // document_private_items
        target_dir,
        verbose,
        use_cache,
    )
    .with_context(|| format!("Failed to generate rustdoc JSON for '{pkg_name}'"))?;

    let krate = rustdoc_json::parse_rustdoc_json_cached(&json_path)
        .with_context(|| format!("Failed to parse rustdoc JSON for '{pkg_name}'"))?;

    let model = CrateModel::from_crate(krate);

    // BFS discover accessible deps
    let accessible =
        discover_accessible_deps(&model, toolchain, Some(manifest_path), target_dir, verbose);

    if accessible.is_empty() {
        return Ok(Vec::new());
    }

    // Map accessible dep names to source directories
    let (all_dirs, _) = resolve::load_dep_package_dirs(Some(manifest_path), pkg_name)?;

    let mut result = Vec::new();
    for dep_name in &accessible {
        let base = dep_name.split('@').next().unwrap_or(dep_name);
        if let Some(dir) = all_dirs.get(base) {
            result.push((base.to_string(), dir.clone()));
        } else {
            // Try hyphen/underscore normalization
            let alt = base.replace('_', "-");
            if let Some(dir) = all_dirs.get(&alt) {
                result.push((alt, dir.clone()));
            }
        }
    }
    Ok(result)
}

/// Run the summary pipeline and return the rendered output string.
pub fn run_summary_pipeline(args: &SummaryArgs, remote: &RemoteOpts) -> Result<String> {
    let ctx = if remote.crates {
        let spec = &args.target.crate_name;
        build_remote_context_summary(args, spec, remote)?
    } else {
        build_local_context_summary(args)?
    };
    run_shared_summary_pipeline(&ctx)
}

fn build_local_context_summary(args: &SummaryArgs) -> Result<PipelineContext> {
    if args.global.verbose {
        eprintln!(
            "[cargo-brief] Resolving target '{}'...",
            args.target.crate_name
        );
    }
    let metadata = resolve::load_cargo_metadata(args.target.manifest_path.as_deref())
        .context("Failed to load cargo metadata")?;

    let resolved = resolve::resolve_target(
        &args.target.crate_name,
        args.target.module_path.as_deref(),
        &metadata,
    )
    .context("Failed to resolve target")?;

    let observer_package = args
        .target
        .at_package
        .clone()
        .or(metadata.current_package.clone());

    let available_packages =
        rustdoc_json::load_lockfile_packages(args.target.manifest_path.as_deref());
    let is_workspace_member = metadata.workspace_packages.contains(&resolved.package_name);
    let sysroot_json = attach_sysroot_if_reserved(
        &resolved.package_name,
        is_workspace_member,
        &args.global.toolchain,
    )?;

    Ok(PipelineContext {
        manifest_path: args.target.manifest_path.clone(),
        target_dir: metadata.target_dir,
        package_name: resolved.package_name,
        module_path: resolved.module_path,
        observer_package,
        toolchain: args.global.toolchain.clone(),
        verbose: args.global.verbose,
        use_cache: !is_workspace_member,
        workspace_members: metadata.workspace_packages.into_iter().collect(),
        available_packages,
        crate_header: None,
        sysroot_json,
        _workspace: None,
    })
}

fn build_remote_context_summary(
    args: &SummaryArgs,
    spec: &str,
    remote: &RemoteOpts,
) -> Result<PipelineContext> {
    // With -C, crate_name IS the spec. If it contains "::", split into spec + module.
    let (actual_spec, module_path) = if let Some(idx) = spec.find("::") {
        let rest = &spec[idx + 2..];
        let module = if rest.is_empty() {
            None
        } else {
            Some(rest.to_string())
        };
        (&spec[..idx], module)
    } else {
        (spec, args.target.module_path.clone())
    };

    let (name, _) = remote::parse_crate_spec(actual_spec);
    reject_remote_sysroot(&name)?;
    if args.global.verbose {
        eprintln!("[cargo-brief] Resolving workspace for '{name}'...");
    }
    let (workspace, resolved_version) = remote::resolve_workspace(
        actual_spec,
        remote.features.as_deref(),
        remote.no_default_features,
        remote.no_cache,
    )
    .with_context(|| format!("Failed to create workspace for '{name}'"))?;

    // Pre-validate -F features against the crate's feature graph.
    if let Some(requested) = remote.features.as_deref() {
        match remote::load_remote_feature_graph(actual_spec) {
            Ok(Some(graph)) => features::validate_requested_features(&graph, requested)?,
            Ok(None) => eprintln!(
                "warning: feature graph unavailable for '{name}'; \
                 -F values will not be validated and feature gates will not be annotated"
            ),
            Err(_) => {}
        }
    }

    let manifest_path = workspace
        .path()
        .join("Cargo.toml")
        .to_string_lossy()
        .into_owned();

    let metadata = resolve::load_cargo_metadata(Some(&manifest_path))
        .context("Failed to load cargo metadata for remote crate")?;

    let crate_header = build_remote_crate_header(
        &name,
        resolved_version.as_deref(),
        workspace.path(),
        remote.features.as_deref(),
    );

    let available_packages = rustdoc_json::load_lockfile_packages(Some(&manifest_path));

    Ok(PipelineContext {
        manifest_path: Some(manifest_path),
        target_dir: metadata.target_dir,
        package_name: name,
        module_path,
        observer_package: None,
        toolchain: args.global.toolchain.clone(),
        verbose: args.global.verbose,
        use_cache: true,
        workspace_members: HashSet::new(),
        available_packages,
        crate_header,
        sysroot_json: None, // remote — sysroot crates are rejected above
        _workspace: Some(workspace),
    })
}

fn run_shared_summary_pipeline(ctx: &PipelineContext) -> Result<String> {
    let (model, same_crate, reachable) = generate_and_parse_model(ctx)?;

    let mut output = summary::render_summary(
        &model,
        ctx.module_path.as_deref(),
        same_crate,
        reachable.as_ref(),
    );

    // Cross-crate: if facade and no module scoping, build accessible-path index
    // (skipped for sysroot targets — ticket R8).
    if ctx.module_path.is_none()
        && ctx.sysroot_json.is_none()
        && cross_crate::root_has_cross_crate_reexports(&model)
    {
        pre_warm_cross_crate_json(&model, ctx);
        if ctx.verbose {
            eprintln!("[cargo-brief] Building cross-crate accessible path index...");
        }
        let index = cross_crate::build_cross_crate_index(
            &model,
            &ctx.toolchain,
            ctx.manifest_path.as_deref(),
            &ctx.target_dir,
            ctx.verbose,
            &ctx.workspace_members,
            &ctx.available_packages,
        );
        let cross_summary = summary::summarize_cross_crate_index(&index);
        if !cross_summary.is_empty() {
            output.push_str(&cross_summary);
        }
    }

    // Enrich header with version + features if available
    if let Some(header) = &ctx.crate_header
        && let Some(first_newline) = output.find('\n')
    {
        let first_line = &output[..first_newline];
        if first_line.starts_with("// crate ") {
            output.replace_range(..first_newline, header);
        }
    }

    Ok(output)
}

/// Pre-warm rustdoc JSON cache for cross-crate dependencies via batch generation.
///
/// Recursive BFS: each iteration discovers new crate names from the previous batch,
/// generates them, and repeats until no new crates are found or MAX_DEPTH is reached.
/// Trap: missing Cargo.lock leaves available_packages empty, normalize yields
/// None for every seed, and pre-warm silently skips the batch (per-crate
/// generation is the fallback). MAX_DEPTH=8 here is independent of cross_crate's 5-hop limit.
fn pre_warm_cross_crate_json(model: &CrateModel, ctx: &PipelineContext) {
    // Sysroot targets never pre-warm: their JSON ships with the
    // component. Call sites already guard on this; kept here so a
    // future caller cannot forget (Q24 residue).
    if ctx.sysroot_json.is_some() {
        return;
    }
    let mut seen = HashSet::new();

    // Seed: collect external crate names from the primary model.
    // Names from rustdoc use underscores; normalize to Cargo.lock form (may be hyphenated).
    let mut batch: Vec<String> = cross_crate::collect_external_crate_names(model)
        .into_iter()
        .filter_map(|n| normalize_to_lockfile_name(&n, &ctx.available_packages))
        .collect();
    batch.sort();
    batch.dedup();
    seen.extend(batch.iter().cloned());

    const MAX_DEPTH: usize = 8;
    for _ in 0..MAX_DEPTH {
        if batch.is_empty() {
            break;
        }

        let refs: Vec<&str> = batch.iter().map(|s| s.as_str()).collect();
        rustdoc_json::batch_generate_rustdoc_json(
            &refs,
            &ctx.toolchain,
            ctx.manifest_path.as_deref(),
            &ctx.target_dir,
            ctx.verbose,
        );

        // Parse this batch's crates to discover the next level
        let mut next_batch = Vec::new();
        for name in &batch {
            let doc_dir = ctx.target_dir.join("doc");
            let Some(json_path) =
                rustdoc_json::find_lib_json_path(name, ctx.manifest_path.as_deref(), &doc_dir)
            else {
                continue;
            };
            let Ok(krate) = rustdoc_json::parse_rustdoc_json_cached(&json_path) else {
                continue;
            };
            let sub_model = CrateModel::from_crate(krate);
            for sub_name in cross_crate::collect_external_crate_names(&sub_model) {
                if let Some(pkg_name) =
                    normalize_to_lockfile_name(&sub_name, &ctx.available_packages)
                    && !seen.contains(&pkg_name)
                {
                    seen.insert(pkg_name.clone());
                    next_batch.push(pkg_name);
                }
            }
        }
        next_batch.sort();
        next_batch.dedup();
        batch = next_batch;
    }
}

/// BFS-discover accessible dependency crate names via rustdoc JSON.
/// Standalone version — takes explicit params instead of PipelineContext.
/// Returns cargo-compatible package names (possibly with @version suffix).
/// Trap: intentionally duplicates the pre-warm BFS to avoid PipelineContext
/// coupling — mirror behavioral changes in pre_warm_cross_crate_json manually.
/// Its MAX_DEPTH=8 is likewise independent of cross_crate's 5-hop limit.
fn discover_accessible_deps(
    model: &CrateModel,
    toolchain: &str,
    manifest_path: Option<&str>,
    target_dir: &Path,
    verbose: bool,
) -> HashSet<String> {
    let packages = rustdoc_json::load_lockfile_packages(manifest_path);

    // Seed: collect external crate names from the primary model.
    let mut batch: Vec<String> = cross_crate::collect_external_crate_names(model)
        .into_iter()
        .filter_map(|n| normalize_to_lockfile_name(&n, &packages))
        .collect();
    batch.sort();
    batch.dedup();
    let mut seen: HashSet<String> = batch.iter().cloned().collect();

    const MAX_DEPTH: usize = 8;
    for _ in 0..MAX_DEPTH {
        if batch.is_empty() {
            break;
        }

        let refs: Vec<&str> = batch.iter().map(|s| s.as_str()).collect();
        rustdoc_json::batch_generate_rustdoc_json(
            &refs,
            toolchain,
            manifest_path,
            target_dir,
            verbose,
        );

        let mut next_batch = Vec::new();
        for name in &batch {
            let doc_dir = target_dir.join("doc");
            let Some(json_path) = rustdoc_json::find_lib_json_path(name, manifest_path, &doc_dir)
            else {
                continue;
            };
            let Ok(krate) = rustdoc_json::parse_rustdoc_json_cached(&json_path) else {
                continue;
            };
            let sub_model = CrateModel::from_crate(krate);
            for sub_name in cross_crate::collect_external_crate_names(&sub_model) {
                if let Some(pkg_name) = normalize_to_lockfile_name(&sub_name, &packages)
                    && !seen.contains(&pkg_name)
                {
                    seen.insert(pkg_name.clone());
                    next_batch.push(pkg_name);
                }
            }
        }
        next_batch.sort();
        next_batch.dedup();
        batch = next_batch;
    }

    seen
}

/// Normalize a rustdoc crate name (underscores) to the Cargo.lock package spec.
///
/// Rustdoc `use_item.source` gives Rust identifiers (e.g. `bevy_ecs`), but
/// `cargo doc -p` expects Cargo package names (e.g. `bevy-ecs`). Returns the
/// spec that can be passed to cargo, with `@version` suffix when multiple
/// versions exist. Returns None if not found.
fn normalize_to_lockfile_name(name: &str, packages: &LockfilePackages) -> Option<String> {
    packages.resolve_spec(name)
}

/// Build an enriched `// crate name[version] features = [...]` header for remote crates.
/// Returns None if version cannot be determined.
fn build_remote_crate_header(
    crate_name: &str,
    resolved_version: Option<&str>,
    workspace_dir: &Path,
    features: Option<&str>,
) -> Option<String> {
    let version = resolved_version
        .map(|v| v.to_string())
        .or_else(|| remote::resolve_crate_version(workspace_dir, crate_name))?;
    let mut header = format!("// crate {crate_name}[{version}]");
    if let Some(feats) = features {
        let feat_list: Vec<&str> = feats.split(',').map(|s| s.trim()).collect();
        let formatted = feat_list
            .iter()
            .map(|f| format!("\"{f}\""))
            .collect::<Vec<_>>()
            .join(", ");
        header.push_str(&format!(" features = [{formatted}]"));
    }
    Some(header)
}

/// Apply glob expansion results to the rendered output.
fn apply_glob_expansions(
    output: &mut String,
    result: &GlobExpansionResult,
    expand_glob: bool,
    filter: &FilterArgs,
) {
    if expand_glob && !result.source_models.is_empty() {
        // Phase 2: inline full definitions from source crates (only glob sources)
        // Trap: MUST iterate item_names.keys(), NOT source_models.keys(), or
        // named-only crates pollute seen_names and silently skip named re-exports.
        let mut seen_names = HashSet::new();
        for source in result.item_names.keys() {
            if let Some(models) = result.source_models.get(source) {
                let mut rendered = String::new();
                for model in models {
                    rendered.push_str(&render::render_inlined_items(
                        model,
                        filter,
                        &mut seen_names,
                    ));
                }
                let pattern = format!("pub use {source}::*;");
                replace_glob_lines(output, &pattern, &rendered);
            }
        }

        // Named cross-crate re-exports (same expand_glob gate as Phase 2)
        for (source, items) in &result.named_reexports {
            if let Some(models) = result.source_models.get(source) {
                for (item_name, full_source_path) in items {
                    if let Some(rendered) = render::render_single_inlined_item(
                        models,
                        item_name,
                        filter,
                        &mut seen_names,
                    ) {
                        let pattern = format!("pub use {full_source_path};");
                        replace_glob_lines(output, &pattern, &rendered);
                    }
                }
            }
        }
    } else if !result.item_names.is_empty() {
        // Phase 1: individual pub use lines
        for (source, items) in &result.item_names {
            let pattern = format!("pub use {source}::*;");
            let mut replacement = String::new();
            for name in items {
                replacement.push_str(&format!("pub use {source}::{name};\n"));
            }
            replace_glob_lines(output, &pattern, &replacement);
        }
    }
}

/// Find and replace all lines whose normalized content matches `pattern`.
///
/// Normalization: trim whitespace, collapse multiple spaces.
/// Replacement lines inherit the original line's indentation.
fn replace_glob_lines(output: &mut String, pattern: &str, replacement: &str) {
    while let Some((start, end, indent)) = find_normalized_line(output, pattern) {
        let indented: String = replacement
            .lines()
            .map(|l| {
                if l.is_empty() {
                    "\n".to_string()
                } else {
                    format!("{indent}{l}\n")
                }
            })
            .collect();
        output.replace_range(start..end, &indented);
    }
}

/// Find the first line in `text` whose trimmed, space-collapsed content equals `pattern`.
/// Returns `(start_byte, end_byte, indent_str)`.
fn find_normalized_line(text: &str, pattern: &str) -> Option<(usize, usize, String)> {
    let mut start = 0;
    for line in text.split('\n') {
        let end = start + line.len() + 1; // +1 for '\n'
        let normalized: String = line.split_whitespace().collect::<Vec<_>>().join(" ");
        if normalized == pattern {
            let indent = &line[..line.len() - line.trim_start().len()];
            return Some((start, end.min(text.len()), indent.to_string()));
        }
        start = end;
    }
    None
}

/// Try generating rustdoc JSON for a crate, falling back to hyphenated name.
///
/// Rustdoc `use_item.source` gives Rust identifiers (underscores), but
/// `cargo rustdoc -p` expects package names (hyphens). Try the original name
/// first, then try with `_` → `-` if it fails.
/// Trap: passes document_private_items=false — pub(crate) items in same-crate
/// glob re-exports are silently omitted from the generated JSON.
fn try_generate_rustdoc_json(
    source: &str,
    toolchain: &str,
    manifest_path: Option<&str>,
    target_dir: &Path,
    verbose: bool,
    use_cache: bool,
) -> Option<PathBuf> {
    // Try original name first (works for crates without hyphens)
    if let Ok(path) = rustdoc_json::generate_rustdoc_json(
        source,
        toolchain,
        manifest_path,
        false,
        target_dir,
        verbose,
        use_cache,
    ) {
        return Some(path);
    }
    // Fallback: try hyphenated name (glob_source → glob-source)
    let hyphenated = source.replace('_', "-");
    if hyphenated != source
        && let Ok(path) = rustdoc_json::generate_rustdoc_json(
            &hyphenated,
            toolchain,
            manifest_path,
            false,
            target_dir,
            verbose,
            use_cache,
        )
    {
        return Some(path);
    }
    None
}

/// Detect glob re-exports in the target module and expand each by generating
/// rustdoc JSON for the source crate and enumerating its public items.
///
/// Returns both item names (for Phase 1 `pub use` lines) and source models
/// (for Phase 2 full definition inlining). Recursively follows cross-crate
/// glob chains (max depth 8).
fn expand_glob_reexports(
    model: &CrateModel,
    target_module_path: Option<&str>,
    toolchain: &str,
    manifest_path: Option<&str>,
    target_dir: &Path,
    verbose: bool,
    workspace_members: &HashSet<String>,
) -> GlobExpansionResult {
    let target_item = if let Some(path) = target_module_path {
        model.find_module(path)
    } else {
        model.root_module()
    };

    let Some(target_item) = target_item else {
        return GlobExpansionResult {
            item_names: HashMap::new(),
            source_models: HashMap::new(),
            named_reexports: HashMap::new(),
        };
    };

    let mut item_names = HashMap::new();
    let mut source_models = HashMap::new();

    for (_id, child) in model.module_children(target_item) {
        let ItemEnum::Use(use_item) = &child.inner else {
            continue;
        };
        if !use_item.is_glob {
            continue;
        }

        let source = &use_item.source;

        // Cache non-workspace deps (immutable once resolved via Cargo.lock)
        let dep_use_cache = !workspace_members.contains(source.as_str())
            && !workspace_members.contains(&source.replace('_', "-"));

        // Generate JSON for the source crate (pub items only, no private items)
        // Trap: JSON generation/parse failure silently continues, leaving the
        // unexpanded `pub use ...::*;` line in the output.
        let Some(json_path) = try_generate_rustdoc_json(
            source,
            toolchain,
            manifest_path,
            target_dir,
            verbose,
            dep_use_cache,
        ) else {
            continue;
        };
        let Ok(source_krate) = rustdoc_json::parse_rustdoc_json_cached(&json_path) else {
            continue;
        };

        let source_model = CrateModel::from_crate(source_krate);
        let mut all_items = Vec::new();
        let mut all_models = Vec::new();
        let mut visited = HashSet::new();
        visited.insert(source.clone());

        collect_glob_items_recursive(
            &source_model,
            toolchain,
            manifest_path,
            target_dir,
            verbose,
            workspace_members,
            &mut visited,
            &mut all_items,
            &mut all_models,
            0,
        );

        all_items.sort();
        all_items.dedup();

        // Direct source model goes first (index 0)
        let mut models = vec![source_model];
        models.extend(all_models);

        item_names.insert(source.clone(), all_items);
        source_models.insert(source.clone(), models);
    }

    // Second pass: named cross-crate re-exports
    let mut named_reexports: HashMap<String, Vec<(String, String)>> = HashMap::new();

    for (_id, child) in model.module_children(target_item) {
        let ItemEnum::Use(use_item) = &child.inner else {
            continue;
        };
        if use_item.is_glob {
            continue;
        }

        // Cross-crate: target id exists but is not in the local model's index
        let is_cross_crate = match &use_item.id {
            Some(id) => !model.krate.index.contains_key(id),
            None => continue, // unresolvable (primitive re-export) — skip
        };
        if !is_cross_crate {
            continue;
        }

        // Extract source crate name (first :: segment) and item name (last :: segment)
        let source_path = &use_item.source;
        let Some((source_prefix, item_name)) = source_path.rsplit_once("::") else {
            continue;
        };
        let crate_name = source_prefix.split("::").next().unwrap();

        // Module re-exports (e.g., `pub use serde_core::de;`) are not filtered here —
        // render_single_inlined_item returns None for modules, leaving pub use line intact.

        // Generate source model if not already present from glob processing
        if !source_models.contains_key(crate_name) {
            let dep_use_cache = !workspace_members.contains(crate_name)
                && !workspace_members.contains(&crate_name.replace('_', "-"));
            let Some(json_path) = try_generate_rustdoc_json(
                crate_name,
                toolchain,
                manifest_path,
                target_dir,
                verbose,
                dep_use_cache,
            ) else {
                continue;
            };
            let Ok(source_krate) = rustdoc_json::parse_rustdoc_json_cached(&json_path) else {
                continue;
            };
            source_models.insert(
                crate_name.to_string(),
                vec![CrateModel::from_crate(source_krate)],
            );
        }

        named_reexports
            .entry(crate_name.to_string())
            .or_default()
            .push((item_name.to_string(), source_path.clone()));
    }

    GlobExpansionResult {
        item_names,
        source_models,
        named_reexports,
    }
}

/// Recursively collect public item names and models from a source crate.
///
/// For each child of the source model's root:
/// - `is_glob=true` Use: attempt to generate rustdoc JSON for the source and recurse
/// - Non-glob Use: collect the re-exported name
/// - Direct item (non-module): collect the item name
/// - Module: skip (same as top-level expansion)
#[allow(clippy::too_many_arguments)]
fn collect_glob_items_recursive(
    source_model: &CrateModel,
    toolchain: &str,
    manifest_path: Option<&str>,
    target_dir: &Path,
    verbose: bool,
    workspace_members: &HashSet<String>,
    visited: &mut HashSet<String>,
    all_items: &mut Vec<String>,
    all_models: &mut Vec<CrateModel>,
    depth: usize,
) {
    const MAX_DEPTH: usize = 8;

    let Some(root) = source_model.root_module() else {
        return;
    };

    for (_, child) in source_model.module_children(root) {
        if !matches!(child.visibility, Visibility::Public) {
            continue;
        }
        if matches!(child.inner, ItemEnum::Module(_)) {
            continue;
        }

        if let ItemEnum::Use(use_item) = &child.inner {
            if use_item.is_glob {
                // Cross-crate glob — recurse if within depth limit
                // Trap: depth cutoff (and nested JSON failure below) silently
                // continues, leaving the nested `pub use ...::*;` unexpanded.
                if depth >= MAX_DEPTH {
                    continue;
                }
                let nested_source = &use_item.source;
                if !visited.insert(nested_source.clone()) {
                    continue; // cycle prevention
                }
                if verbose {
                    eprintln!(
                        "[cargo-brief] Following nested glob re-export: {nested_source} (depth {})",
                        depth + 1
                    );
                }
                let nested_use_cache = !workspace_members.contains(nested_source.as_str())
                    && !workspace_members.contains(&nested_source.replace('_', "-"));
                let Some(json_path) = try_generate_rustdoc_json(
                    nested_source,
                    toolchain,
                    manifest_path,
                    target_dir,
                    verbose,
                    nested_use_cache,
                ) else {
                    continue; // intra-crate path or missing dep — skip
                };
                let Ok(nested_krate) = rustdoc_json::parse_rustdoc_json_cached(&json_path) else {
                    continue;
                };
                let nested_model = CrateModel::from_crate(nested_krate);
                collect_glob_items_recursive(
                    &nested_model,
                    toolchain,
                    manifest_path,
                    target_dir,
                    verbose,
                    workspace_members,
                    visited,
                    all_items,
                    all_models,
                    depth + 1,
                );
                // Trap: post-order push (leaf before parent) is load-bearing
                // for Phase 2 replacement ordering in apply_glob_expansions.
                all_models.push(nested_model);
            } else {
                // Non-glob Use: collect the re-exported name
                if let Some(name) = child.name.as_ref().or(Some(&use_item.name)) {
                    all_items.push(name.clone());
                }
            }
        } else {
            // Direct item (struct, trait, fn, etc.)
            if let Some(name) = &child.name {
                all_items.push(name.clone());
            }
        }
    }
}
