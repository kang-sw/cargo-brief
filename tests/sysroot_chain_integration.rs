//! Sysroot re-export chain following (ticket `261219-feat-sysroot-cross-crate-following`).
//!
//! Integration tests for `follow_sysroot_use_chain` against generated
//! fixture JSONs in `tests/fixtures/`. Pipeline-level fixture tests are
//! impossible for non-reserved names (the reserved-name gate in
//! `attach_sysroot_if_reserved`), so the chain mechanics are exercised
//! directly here; the real std -> alloc -> core chain is covered by the
//! component-gated e2e tests in `tests/sysroot_integration.rs`.

use std::collections::HashMap;
use std::path::PathBuf;

use cargo_brief::model::{CrateModel, ReachableInfo};
use cargo_brief::rustdoc_json;
use cargo_brief::sysroot::follow_sysroot_use_chain;
use rustdoc_types::{ItemEnum, Use};

fn fixture_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn fixture_model(name: &str) -> CrateModel {
    let path = fixture_dir().join(format!("{name}.json"));
    CrateModel::from_crate(rustdoc_json::parse_rustdoc_json(&path).unwrap())
}

fn empty_cache() -> HashMap<String, (CrateModel, ReachableInfo)> {
    HashMap::new()
}

/// The `Use` for `io::Write` in `chain_a`, mirroring `std::io::Write`.
fn chain_a_write_use() -> Use {
    let primary = fixture_model("chain_a");
    let (_id, item) = primary.find_item_in_module("io", "Write").unwrap();
    match &item.inner {
        ItemEnum::Use(u) => u.clone(),
        other => panic!("expected Use, got {other:?}"),
    }
}

/// The `Use` re-exporting `Write` in a hop/cycle fixture.
fn root_write_use(name: &str) -> Use {
    let model = fixture_model(name);
    let (_id, item) = model.find_item_in_module("", "Write").unwrap();
    match &item.inner {
        ItemEnum::Use(u) => u.clone(),
        other => panic!("expected Use in {name}, got {other:?}"),
    }
}

fn use_from_source(source: &str) -> Use {
    Use {
        source: source.to_string(),
        name: source.rsplit("::").next().unwrap().to_string(),
        id: None,
        is_glob: false,
    }
}

#[test]
fn follow_sysroot_use_chain_walks_chain_a_to_chain_c() {
    let primary = fixture_model("chain_a");
    let mut cache = empty_cache();
    let resolved = follow_sysroot_use_chain(
        primary.crate_name(),
        &mut cache,
        &fixture_dir(),
        &chain_a_write_use(),
        false,
    );
    assert_eq!(
        resolved.as_ref().map(|(c, p)| (c.as_str(), p.as_str())),
        Some(("chain_c", "io::Write"))
    );
    // Both intermediate and defining crates were memoized.
    assert_eq!(cache.len(), 2);
    assert!(cache.contains_key("chain_b"));
    assert!(cache.contains_key("chain_c"));
}

#[test]
fn follow_sysroot_use_chain_rejects_missing_json() {
    let primary = fixture_model("chain_a");
    let mut cache = empty_cache();
    assert!(
        follow_sysroot_use_chain(
            primary.crate_name(),
            &mut cache,
            &fixture_dir(),
            &use_from_source("serde::Serialize"),
            false,
        )
        .is_none()
    );
    assert!(cache.is_empty());
}

#[test]
fn follow_sysroot_use_chain_rejects_primary_crate_cycle() {
    let primary = fixture_model("chain_a");
    let mut cache = empty_cache();
    // Source points back at the primary crate: visited set seeds it,
    // so this bails instead of looping.
    assert!(
        follow_sysroot_use_chain(
            primary.crate_name(),
            &mut cache,
            &fixture_dir(),
            &use_from_source("chain_a::io::Write"),
            false,
        )
        .is_none()
    );
}

#[test]
fn follow_sysroot_use_chain_respects_hop_cap() {
    // hop1 -> hop2 -> ... -> hop9 -> chain_c is 9 hops: over the cap.
    let primary = fixture_model("hop1");
    let mut cache = empty_cache();
    assert!(
        follow_sysroot_use_chain(
            primary.crate_name(),
            &mut cache,
            &fixture_dir(),
            &root_write_use("hop1"),
            false,
        )
        .is_none()
    );

    // hop2 -> ... -> hop9 -> chain_c is exactly 8 hops: within the cap.
    let primary = fixture_model("hop2");
    let mut cache = empty_cache();
    let resolved = follow_sysroot_use_chain(
        primary.crate_name(),
        &mut cache,
        &fixture_dir(),
        &root_write_use("hop2"),
        false,
    );
    assert_eq!(
        resolved.as_ref().map(|(c, p)| (c.as_str(), p.as_str())),
        Some(("chain_c", "io::Write"))
    );
}

#[test]
fn follow_sysroot_use_chain_rejects_intermediate_cycle() {
    // cycle_a -> cycle_b -> cycle_a -> ... (hand-edited JSONs; cargo
    // forbids dependency cycles, but the helper only reads sources).
    let primary = fixture_model("cycle_a");
    let mut cache = empty_cache();
    // cycle_a re-exports under its `io` module (as in chain_a).
    let model = fixture_model("cycle_a");
    let (_id, item) = model.find_item_in_module("io", "Write").unwrap();
    let use_item = match &item.inner {
        ItemEnum::Use(u) => u.clone(),
        other => panic!("expected Use, got {other:?}"),
    };
    assert!(
        follow_sysroot_use_chain(
            primary.crate_name(),
            &mut cache,
            &fixture_dir(),
            &use_item,
            false
        )
        .is_none()
    );
    // Only cycle_b was cached: the primary (cycle_a) is seeded in the
    // visited set and never inserted, so the first return to it is
    // rejected by `visited`, not by the hop cap. (Mutation check:
    // dropping the visited check caches cycle_a too and fails here.)
    assert_eq!(cache.len(), 1);
}

#[test]
fn follow_sysroot_use_chain_rejects_mid_chain_glob() {
    // glob_chain_a -> glob_chain_b (Write is a glob Use there), so the
    // first hop lands on a glob and the walk must bail at the
    // mid-chain guard rather than following its source.
    let primary = fixture_model("glob_chain_a");
    let mut cache = empty_cache();
    let (_id, item) = primary.find_item_in_module("io", "Write").unwrap();
    let use_item = match &item.inner {
        ItemEnum::Use(u) => u.clone(),
        other => panic!("expected Use, got {other:?}"),
    };
    assert!(
        follow_sysroot_use_chain(
            primary.crate_name(),
            &mut cache,
            &fixture_dir(),
            &use_item,
            false
        )
        .is_none()
    );
    // glob_chain_b was loaded before the glob guard fired.
    assert_eq!(cache.len(), 1);
    assert!(cache.contains_key("glob_chain_b"));
}

#[test]
fn follow_sysroot_use_chain_rejects_glob_and_bare_crate() {
    let primary = fixture_model("chain_a");
    let mut cache = empty_cache();
    let mut glob = use_from_source("chain_b::*");
    glob.is_glob = true;
    assert!(
        follow_sysroot_use_chain(
            primary.crate_name(),
            &mut cache,
            &fixture_dir(),
            &glob,
            false,
        )
        .is_none()
    );
    // Bare crate name with no remaining path is not a leaf.
    assert!(
        follow_sysroot_use_chain(
            primary.crate_name(),
            &mut cache,
            &fixture_dir(),
            &use_from_source("chain_b"),
            false,
        )
        .is_none()
    );
}
