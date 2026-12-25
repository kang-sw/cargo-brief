//! Sysroot JSON discovery for the `rust-docs-json` component.
//!
//! The component ships prebuilt rustdoc JSON for the standard library crates
//! under `<sysroot>/share/doc/rust/json/`. This module resolves those files
//! for reserved target names (`std`, `core`, ...). JSON discovery is a
//! pure utility (no dependencies on resolve/render); chain following
//! additionally depends on `model` and `rustdoc_json` to load and walk
//! the defining crates' JSON.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use rustdoc_types::{ItemEnum, Use};

use crate::model::{CrateModel, ReachableInfo, compute_reachable_set};
use crate::rustdoc_json;

/// Crate names shipped by the `rust-docs-json` component.
///
/// These match the `<name>.json` files exactly; `std.index` and `.rkyv`
/// sidecars in the same directory are ignored by exact-name lookup.
pub const RESERVED: [&str; 6] = ["std", "core", "alloc", "test", "proc_macro", "std_detect"];

/// Whether `name` is a sysroot crate served by the `rust-docs-json` component.
pub fn is_reserved(name: &str) -> bool {
    RESERVED.contains(&name)
}

/// Resolve the component's JSON directory for `toolchain`.
///
/// Runs `rustc +<toolchain> --print sysroot` and joins
/// `share/doc/rust/json`. Verifies the directory exists.
pub fn json_dir_for_toolchain(toolchain: &str) -> Result<PathBuf> {
    let output = std::process::Command::new("rustc")
        .arg(format!("+{toolchain}"))
        .args(["--print", "sysroot"])
        .output()
        .with_context(|| format!("Failed to run `rustc +{toolchain} --print sysroot`"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!(
            "Toolchain '{toolchain}' not available (`rustc +{toolchain} --print sysroot` failed).\n\
             Install it with: rustup toolchain install {toolchain}\n\
             rustc said: {}",
            stderr.trim()
        );
    }

    let sysroot = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let dir = Path::new(&sysroot).join("share/doc/rust/json");
    if !dir.is_dir() {
        bail!(
            "rust-docs-json component not found in toolchain '{toolchain}' \
             ({} does not exist).\n\
             Install it with: rustup component add rust-docs-json --toolchain {toolchain}",
            dir.display()
        );
    }
    Ok(dir)
}

/// Resolve `<dir>/<name>.json`, verifying the file exists.
///
/// `dir` is injectable for tests; production callers obtain it from
/// [`json_dir_for_toolchain`].
pub fn find_json(dir: &Path, name: &str, toolchain: Option<&str>) -> Result<PathBuf> {
    let path = dir.join(format!("{name}.json"));
    if path.is_file() {
        return Ok(path);
    }
    match toolchain {
        Some(tc) => bail!(
            "No rustdoc JSON for '{name}' in {}.\n\
             Install the component with: rustup component add rust-docs-json \
             --toolchain {tc}",
            dir.display()
        ),
        None => bail!(
            "No rustdoc JSON for '{name}' in {}.\n\
             Install the component with: rustup component add rust-docs-json",
            dir.display()
        ),
    }
}

/// Source-level crate aliases rewritten to canonical names in sysroot JSON.
///
/// rust std declares `extern crate alloc as alloc_crate;` (library/std/src/
/// lib.rs) and spells every alloc re-export with that alias, so `Use.source`
/// strings read `alloc_crate::*`. The alias is internal build machinery and
/// meaningless to consumers.
const INTERNAL_ALIASES: [(&str, &str); 1] = [("alloc_crate", "alloc")];

/// Rewrite internal crate aliases in `Use` sources to canonical names.
///
/// A rewrite only applies when the canonical name is actually listed in the
/// crate's `external_crates` — a real crate that happens to share an alias
/// spelling is never touched.
pub fn normalize_use_sources(krate: &mut rustdoc_types::Crate) {
    let external: HashSet<&str> = krate
        .external_crates
        .values()
        .map(|c| c.name.as_str())
        .collect();
    let applicable: Vec<(&str, &str)> = INTERNAL_ALIASES
        .iter()
        .copied()
        .filter(|(_, canonical)| external.contains(canonical))
        .collect();
    if applicable.is_empty() {
        return;
    }

    for item in krate.index.values_mut() {
        let ItemEnum::Use(use_item) = &mut item.inner else {
            continue;
        };
        for &(alias, canonical) in &applicable {
            if use_item.source == alias {
                use_item.source = (*canonical).to_string();
            } else if let Some(rest) = use_item.source.strip_prefix(&format!("{alias}::")) {
                use_item.source = format!("{canonical}::{rest}");
            }
        }
    }
}

/// Load (or reuse from `cache`) the model for a sysroot chain crate.
///
/// `json_dir` is the sysroot `share/doc/rust/json/` directory — existence
/// of `<json_dir>/<name>.json` is what makes a source followable (ticket
/// R2). Parse failures return `None` so the caller degrades to the `pub use`
/// fallback instead of erroring.
pub(crate) fn sysroot_chain_model<'c>(
    cache: &'c mut HashMap<String, (CrateModel, ReachableInfo)>,
    json_dir: &Path,
    crate_name: &str,
    verbose: bool,
) -> Option<&'c CrateModel> {
    if !cache.contains_key(crate_name) {
        let path = find_json(json_dir, crate_name, None).ok()?;
        if verbose {
            eprintln!(
                "[cargo-brief] Following sysroot re-export into '{}' ({})...",
                crate_name,
                path.display()
            );
        }
        let mut krate = rustdoc_json::parse_rustdoc_json(&path).ok()?;
        normalize_use_sources(&mut krate);
        let model = CrateModel::from_crate(krate);
        let reachable = compute_reachable_set(&model);
        cache.insert(crate_name.to_string(), (model, reachable));
    }
    cache.get(crate_name).map(|(model, _)| model)
}

/// Follow a foreign `Use` chain through sysroot crates to its definition.
///
/// Walks `Use.source` hop by hop (max 8 hops, visited-crate set for cycle
/// protection). `find_item_in_module` already follows intra-crate `Use`
/// chains via item ids and returns a foreign `Use` as-is, so each
/// iteration either yields the definition or the next hop's source.
///
/// Returns `(defining_crate_name, full_path_within_defining_crate)` on
/// success; `None` on any failure (no JSON file for the source in
/// `json_dir`, parse error, cycle, hop cap, glob) so the caller renders
/// the `pub use` fallback. The primary crate is seeded into the visited
/// set, so chains never re-enter it. The 8-hop cap is independent of
/// `cross_crate`'s 5-hop limit — do not unify them; they govern
/// different traversals (local JSON chains vs cargo rustdoc).
pub fn follow_sysroot_use_chain(
    primary_crate_name: &str,
    cache: &mut HashMap<String, (CrateModel, ReachableInfo)>,
    json_dir: &Path,
    use_item: &Use,
    verbose: bool,
) -> Option<(String, String)> {
    let mut current_source = use_item.source.clone();
    let mut visited: HashSet<String> = HashSet::from([primary_crate_name.to_string()]);
    for _ in 0..8 {
        let (crate_name, rest) = current_source.split_once("::")?;
        if rest.is_empty() || !visited.insert(crate_name.to_string()) {
            return None;
        }
        let model = sysroot_chain_model(cache, json_dir, crate_name, verbose)?;
        let (parent, leaf) = match rest.rsplit_once("::") {
            Some((p, l)) => (p, l),
            None => ("", rest),
        };
        let (_id, item) = model.find_item_in_module(parent, leaf)?;
        if let ItemEnum::Use(next) = &item.inner {
            // Defensive: `find_item_in_module` skips glob `Use` items
            // (see `src/model.rs`), so a name lookup never lands on one.
            // Only an intra-crate id-chain can reach a glob `Use` here;
            // following its source would not name a single definition.
            if next.is_glob {
                return None;
            }
            current_source = next.source.clone();
            continue;
        }
        return Some((crate_name.to_string(), rest.to_string()));
    }
    None
}
