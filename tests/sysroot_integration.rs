//! Sysroot JSON integration tests (ticket `261218-feat-std-sysroot-json`).
//!
//! Covers reserved-name resolution, the injectable-dir `find_json` seam,
//! workspace priority, remote/source-driven rejections, and gated e2e
//! rendering against the real `rust-docs-json` component (skipped when the
//! component is absent).

use std::path::PathBuf;

use cargo_brief::cli::{
    ApiArgs, CodeArgs, ExamplesArgs, FeaturesArgs, FilterArgs, GlobalArgs, RemoteOpts, SearchArgs,
    SummaryArgs, TargetArgs, TsArgs,
};
use cargo_brief::sysroot;

fn fixture_json() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/mini.json")
}

fn default_filter() -> FilterArgs {
    FilterArgs {
        no_structs: false,
        no_enums: false,
        no_traits: false,
        no_functions: false,
        no_aliases: false,
        no_constants: false,
        no_unions: false,
        no_macros: false,
        no_docs: false,
        no_crate_docs: false,
        doc_lines: None,
        compact: false,
        verbose_metadata: false,
        all: false,
        no_feature_gates: false,
    }
}

fn api_args(crate_name: &str, module_path: Option<&str>) -> ApiArgs {
    ApiArgs {
        target: TargetArgs {
            crate_name: crate_name.to_string(),
            module_path: module_path.map(str::to_string),
            at_package: None,
            at_mod: None,
            manifest_path: Some("test_fixture/Cargo.toml".to_string()),
        },
        filter: default_filter(),
        global: GlobalArgs {
            toolchain: "nightly".to_string(),
            verbose: false,
        },
        depth: 1,
        recursive: false,
        no_expand_glob: false,
    }
}

/// Whether the `rust-docs-json` component is installed for `toolchain`.
fn sysroot_component_available(toolchain: &str) -> bool {
    sysroot::json_dir_for_toolchain(toolchain)
        .ok()
        .and_then(|dir| sysroot::find_json(&dir, "std", Some(toolchain)).ok())
        .is_some()
}

// === Unit: reserved-name table ===

#[test]
fn test_is_reserved_table() {
    for name in sysroot::RESERVED {
        assert!(sysroot::is_reserved(name), "'{name}' should be reserved");
    }
    for name in ["serde", "test_fixture", "stdx", "STD", "std_detect2", ""] {
        assert!(
            !sysroot::is_reserved(name),
            "'{name}' should not be reserved"
        );
    }
}

// === Unit: find_json (injectable dir) ===

#[test]
fn test_find_json_locates_fixture() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(fixture_json(), dir.path().join("mini.json")).unwrap();

    let path = sysroot::find_json(dir.path(), "mini", None).unwrap();
    assert_eq!(path, dir.path().join("mini.json"));
    assert!(path.is_file());
}

#[test]
fn test_find_json_missing_file_has_component_hint() {
    let dir = tempfile::tempdir().unwrap();

    let err = sysroot::find_json(dir.path(), "std", Some("nightly")).unwrap_err();
    let msg = format!("{err:#}");
    assert!(
        msg.contains("rustup component add rust-docs-json --toolchain nightly"),
        "missing file should carry the install hint with the toolchain:\n{msg}"
    );
    assert!(
        msg.contains("std"),
        "error should name the missing crate:\n{msg}"
    );
}

#[test]
fn test_json_dir_bad_toolchain_has_install_hint() {
    let err = sysroot::json_dir_for_toolchain("definitely-not-a-toolchain").unwrap_err();
    let msg = format!("{err:#}");
    assert!(
        msg.contains("rustup toolchain install definitely-not-a-toolchain"),
        "bad toolchain should carry the install hint:\n{msg}"
    );
}

// === Unit: internal alias normalization ===

#[test]
fn test_normalize_sysroot_alias() {
    use std::collections::HashMap;

    use rustdoc_types::{Crate, ExternalCrate, Id, Item, ItemEnum, Target, Use, Visibility};

    let use_item = |id: u32, source: &str| Item {
        id: Id(id),
        crate_id: 0,
        name: None,
        span: None,
        visibility: Visibility::Public,
        docs: None,
        links: HashMap::new(),
        attrs: vec![],
        deprecation: None,
        stability: None,
        const_stability: None,
        inner: ItemEnum::Use(Use {
            source: source.to_string(),
            name: "x".to_string(),
            id: None,
            is_glob: false,
        }),
    };

    let mut krate = Crate {
        root: Id(0),
        crate_version: None,
        includes_private: true,
        index: HashMap::new(),
        paths: HashMap::new(),
        external_crates: HashMap::new(),
        target: Target {
            triple: "test".to_string(),
            target_features: vec![],
        },
        format_version: 61,
    };
    krate
        .index
        .insert(Id(1), use_item(1, "alloc_crate::io::Read"));
    krate.index.insert(Id(2), use_item(2, "alloc_crate"));
    krate.index.insert(Id(3), use_item(3, "core::fmt::Debug"));

    let source_of = |krate: &Crate, id: u32| match &krate.index[&Id(id)].inner {
        ItemEnum::Use(u) => u.source.clone(),
        _ => panic!("not a Use item"),
    };

    // `alloc` not listed as external → alias left untouched
    sysroot::normalize_use_sources(&mut krate);
    assert_eq!(source_of(&krate, 1), "alloc_crate::io::Read");
    assert_eq!(source_of(&krate, 3), "core::fmt::Debug");

    // `alloc` external → alias rewritten, canonical paths untouched
    krate.external_crates.insert(
        99,
        ExternalCrate {
            name: "alloc".to_string(),
            html_root_url: None,
            path: "/liballoc.rmeta".into(),
        },
    );
    sysroot::normalize_use_sources(&mut krate);
    assert_eq!(source_of(&krate, 1), "alloc::io::Read");
    assert_eq!(source_of(&krate, 2), "alloc");
    assert_eq!(source_of(&krate, 3), "core::fmt::Debug");
}

// === Gated e2e: real sysroot JSON ===

#[test]
#[ignore = "requires rust-docs-json component on nightly"]
fn test_api_std_sysroot_e2e() {
    if !sysroot_component_available("nightly") {
        eprintln!("skipping: rust-docs-json component not installed");
        return;
    }

    // Root render — crate-level docs are suppressed for sysroot targets
    let out = cargo_brief::run_api_pipeline(&api_args("std", None), &RemoteOpts::default())
        .expect("api std should succeed");
    assert!(out.contains("// crate std"), "expected std crate header");
    assert!(out.len() > 100, "expected non-empty output");
    assert!(
        !out.contains("# The Rust Standard Library"),
        "crate-level docs should be suppressed for sysroot targets"
    );

    // Module subtree: io-specific re-export lines (root render collapses modules)
    let out = cargo_brief::run_api_pipeline(&api_args("std", Some("io")), &RemoteOpts::default())
        .expect("api std::io should succeed");
    assert!(out.contains("// crate std"), "expected std crate header");
    assert!(
        out.contains("pub use alloc::io::Read;"),
        "expected io module subtree:\n{}",
        &out[..out.len().min(2000)]
    );
    assert!(
        !out.contains("alloc_crate"),
        "internal alloc_crate alias should be normalized"
    );

    // Leaf: re-export chains are followed through sysroot crates
    // (ticket 261219) and render the definition under the defining
    // crate's header, not a pub use line.
    let out =
        cargo_brief::run_api_pipeline(&api_args("std", Some("io::Error")), &RemoteOpts::default())
            .expect("api std::io::Error should succeed");
    assert!(
        out.contains("// crate core"),
        "expected io::Error defined in core:\n{}",
        &out[..out.len().min(2000)]
    );
    assert!(
        !out.contains("pub use alloc::io::Error;"),
        "leaf should follow the chain, not render a pub use line:\n{out}"
    );
}

#[test]
#[ignore = "requires rust-docs-json component on nightly"]
fn test_api_std_at_package_forces_external_view_e2e() {
    if !sysroot_component_available("nightly") {
        eprintln!("skipping: rust-docs-json component not installed");
        return;
    }

    // `--at-package std` must not flip a sysroot target to same-crate view:
    // sysroot crates are external by definition (Q6/Q7). The render must
    // be identical to the `--at-package`-less render.
    for module_path in [Some("io"), Some("io::Error")] {
        let default =
            cargo_brief::run_api_pipeline(&api_args("std", module_path), &RemoteOpts::default())
                .expect("api std without --at-package should succeed");
        let mut at_package_args = api_args("std", module_path);
        at_package_args.target.at_package = Some("std".to_string());
        let at_package = cargo_brief::run_api_pipeline(&at_package_args, &RemoteOpts::default())
            .expect("api std --at-package std should succeed");
        assert_eq!(
            default, at_package,
            "--at-package std must render identically to the default for {module_path:?}"
        );
    }

    // Leaf following still resolves to the defining crate under the
    // forced external view.
    let mut at_package_args = api_args("std", Some("io::Error"));
    at_package_args.target.at_package = Some("std".to_string());
    let out = cargo_brief::run_api_pipeline(&at_package_args, &RemoteOpts::default())
        .expect("api std::io::Error --at-package std should succeed");
    assert!(
        out.contains("// crate core"),
        "expected io::Error defined in core:\n{}",
        &out[..out.len().min(2000)]
    );
}

#[test]
#[ignore = "requires rust-docs-json component on nightly"]
fn test_api_std_detect_hyphenated_e2e() {
    if !sysroot_component_available("nightly") {
        eprintln!("skipping: rust-docs-json component not installed");
        return;
    }

    // Cargo-style hyphenated spelling resolves to the sysroot crate
    // (file is std_detect.json), not a cargo-rustdoc error (Q22).
    let out = cargo_brief::run_api_pipeline(&api_args("std-detect", None), &RemoteOpts::default())
        .expect("api std-detect should succeed");
    assert!(
        out.contains("// crate std_detect"),
        "expected std_detect crate header:\n{}",
        &out[..out.len().min(2000)]
    );
}

#[test]
#[ignore = "requires rust-docs-json component on nightly"]
fn test_api_std_cross_crate_leaf_following_e2e() {
    if !sysroot_component_available("nightly") {
        eprintln!("skipping: rust-docs-json component not installed");
        return;
    }

    // std::io::Write is defined in core (std -> alloc -> core).
    let out =
        cargo_brief::run_api_pipeline(&api_args("std", Some("io::Write")), &RemoteOpts::default())
            .expect("api std::io::Write should succeed");
    assert!(
        out.contains("// crate core"),
        "expected Write defined in core:\n{}",
        &out[..out.len().min(2000)]
    );
    assert!(
        out.contains("trait Write"),
        "expected Write trait definition:\n{}",
        &out[..out.len().min(2000)]
    );
    assert!(
        !out.contains("pub use alloc::io::Write;"),
        "leaf should follow the chain, not render a pub use line:\n{out}"
    );

    // std::io::Read is defined in alloc (std -> alloc).
    let out =
        cargo_brief::run_api_pipeline(&api_args("std", Some("io::Read")), &RemoteOpts::default())
            .expect("api std::io::Read should succeed");
    assert!(
        out.contains("// crate alloc"),
        "expected Read defined in alloc:\n{}",
        &out[..out.len().min(2000)]
    );
    assert!(
        out.contains("trait Read"),
        "expected Read trait definition:\n{}",
        &out[..out.len().min(2000)]
    );

    // Module targets stay leaf-only: pub use lines are preserved.
    let out = cargo_brief::run_api_pipeline(&api_args("std", Some("io")), &RemoteOpts::default())
        .expect("api std::io should succeed");
    assert!(
        out.contains("pub use alloc::io::Write;"),
        "module target should keep pub use lines:\n{}",
        &out[..out.len().min(2000)]
    );
}

#[test]
#[ignore = "requires rust-docs-json component on nightly"]
fn test_api_all_reserved_crates_render_e2e() {
    if !sysroot_component_available("nightly") {
        eprintln!("skipping: rust-docs-json component not installed");
        return;
    }
    // One stable item per crate (verified against live output), so a
    // regression that renders only a header for a crate fails.
    let expected: &[(&str, &str)] = &[
        ("std", "pub struct PathBuf"),
        ("core", "pub enum Option<T>"),
        ("alloc", "pub struct String"),
        ("test", "pub use crate::cli::TestOpts"),
        ("proc_macro", "pub use panic_message::PanicMessage;"),
        ("std_detect", "pub fn features()"),
    ];
    for (name, item) in expected {
        assert!(sysroot::RESERVED.contains(name), "{name} must be reserved");
        let out = cargo_brief::run_api_pipeline(&api_args(name, None), &RemoteOpts::default())
            .unwrap_or_else(|e| panic!("api {name} should succeed: {e:#}"));
        assert!(
            out.contains(&format!("// crate {name}")),
            "expected {name} crate header:\n{}",
            &out[..out.len().min(2000)]
        );
        assert!(
            out.contains(item),
            "expected {name} render to contain `{item}`:\n{}",
            &out[..out.len().min(2000)]
        );
    }
}

#[test]
#[ignore = "requires rust-docs-json component on nightly"]
fn test_search_and_summary_std_sysroot_e2e() {
    if !sysroot_component_available("nightly") {
        eprintln!("skipping: rust-docs-json component not installed");
        return;
    }

    let args = SearchArgs {
        crate_name: "std".to_string(),
        patterns: vec!["HashMap".to_string()],
        filter: default_filter(),
        global: GlobalArgs {
            toolchain: "nightly".to_string(),
            verbose: false,
        },
        at_package: None,
        at_mod: None,
        manifest_path: Some("test_fixture/Cargo.toml".to_string()),
        limit: None,
        methods_of: None,
        search_kind: None,
        members: false,
        in_params: None,
        in_returns: None,
    };
    let out = cargo_brief::run_search_pipeline(&args, &RemoteOpts::default())
        .expect("search std should succeed");
    // Assert a real result line, not the pattern echoed in the header
    // (`// crate std — search: "HashMap" ...`), which would pass even
    // with zero results.
    assert!(
        out.contains("struct collections::hash::map::HashMap"),
        "expected the HashMap struct in std search results:\n{out}"
    );
    assert!(
        !out.contains("pub(crate)"),
        "sysroot search must use external visibility:\n{out}"
    );

    let args = SummaryArgs {
        target: TargetArgs {
            crate_name: "alloc".to_string(),
            module_path: None,
            at_package: None,
            at_mod: None,
            manifest_path: Some("test_fixture/Cargo.toml".to_string()),
        },
        global: GlobalArgs {
            toolchain: "nightly".to_string(),
            verbose: false,
        },
    };
    let out = cargo_brief::run_summary_pipeline(&args, &RemoteOpts::default())
        .expect("summary alloc should succeed");
    assert!(
        out.contains("// crate alloc"),
        "expected alloc header:\n{out}"
    );
    assert!(
        out.contains("mod vec;"),
        "expected alloc summary to list the vec module:\n{out}"
    );
}

fn search_args(crate_name: &str) -> SearchArgs {
    SearchArgs {
        crate_name: crate_name.to_string(),
        patterns: vec!["Write".to_string()],
        filter: default_filter(),
        global: GlobalArgs {
            toolchain: "nightly".to_string(),
            verbose: false,
        },
        at_package: None,
        at_mod: None,
        manifest_path: Some("test_fixture/Cargo.toml".to_string()),
        limit: None,
        methods_of: None,
        search_kind: None,
        members: false,
        in_params: None,
        in_returns: None,
    }
}

#[test]
fn test_remote_search_rejects_sysroot_names() {
    let remote = RemoteOpts {
        crates: true,
        features: None,
        no_default_features: false,
        no_cache: false,
    };

    // `core::alloc` must reject as `core` (the `::` split happens before
    // the sysroot check), not slip through as a crates.io spec.
    for spec in ["std", "std@1.0", "core::alloc", "alloc::vec"] {
        let err = cargo_brief::run_search_pipeline(&search_args(spec), &remote).unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains("sysroot"),
            "'{spec}' rejection should explain:\n{msg}"
        );
    }
}

// === Workspace priority (ticket R5) ===

#[test]
fn test_workspace_member_named_std_takes_priority() {
    let ws = tempfile::tempdir().unwrap();
    std::fs::write(
        ws.path().join("Cargo.toml"),
        "[workspace]\nmembers = [\"std\"]\nresolver = \"2\"\n",
    )
    .unwrap();
    std::fs::create_dir_all(ws.path().join("std/src")).unwrap();
    std::fs::write(
        ws.path().join("std/Cargo.toml"),
        "[package]\nname = \"std\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    std::fs::write(
        ws.path().join("std/src/lib.rs"),
        "//! Local stand-in for the sysroot std.\n\n/// A member-local marker type.\npub struct LocalMarker;\n",
    )
    .unwrap();

    let manifest = ws.path().join("Cargo.toml");
    let mut args = api_args("std", None);
    args.target.manifest_path = Some(manifest.to_string_lossy().into_owned());

    let out = cargo_brief::run_api_pipeline(&args, &RemoteOpts::default())
        .expect("workspace member 'std' should resolve");
    assert!(
        out.contains("LocalMarker"),
        "workspace member should render, not sysroot:\n{out}"
    );
    assert!(
        !out.contains("The Rust Standard Library"),
        "sysroot std docs should not appear for a workspace member"
    );
}

// === Remote rejection (ticket R6) ===

#[test]
fn test_remote_crates_rejects_sysroot_names() {
    let remote = RemoteOpts {
        crates: true,
        features: None,
        no_default_features: false,
        no_cache: false,
    };

    for spec in ["std", "std@1.0", "core::alloc"] {
        let mut args = api_args(spec, None);
        args.target.module_path = None;
        let err = cargo_brief::run_api_pipeline(&args, &remote).unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains("sysroot"),
            "'{spec}' rejection should explain:\n{msg}"
        );
        assert!(
            msg.contains("cargo brief api"),
            "'{spec}' rejection should point at local usage:\n{msg}"
        );
    }
}

// === Source-driven subcommand rejection (ticket R7) ===

#[test]
fn test_source_subcommands_reject_sysroot_names() {
    let manifest = Some("test_fixture/Cargo.toml".to_string());
    let global = GlobalArgs {
        toolchain: "nightly".to_string(),
        verbose: false,
    };

    let args = ExamplesArgs {
        crate_name: "std".to_string(),
        patterns: vec![],
        global: global.clone(),
        manifest_path: manifest.clone(),
        context: "2".to_string(),
        tests: None,
        benches: None,
    };
    let err = cargo_brief::run_examples_pipeline(&args, &RemoteOpts::default()).unwrap_err();
    let msg = format!("{err:#}");
    assert!(msg.contains("sysroot"), "examples rejection:\n{msg}");
    assert!(
        msg.contains("cargo brief api std"),
        "examples rejection:\n{msg}"
    );

    let args = TsArgs {
        crate_name: "std".to_string(),
        query: "(source_file) @f".to_string(),
        global: global.clone(),
        manifest_path: manifest.clone(),
        captures: false,
        context: "0".to_string(),
        src_only: false,
        limit: None,
        quiet: false,
    };
    let err = cargo_brief::run_ts_pipeline(&args, &RemoteOpts::default()).unwrap_err();
    let msg = format!("{err:#}");
    assert!(msg.contains("sysroot"), "ts rejection:\n{msg}");
    assert!(msg.contains("cargo brief api std"), "ts rejection:\n{msg}");

    let args = CodeArgs {
        args: vec!["std".to_string(), "fn".to_string(), "foo".to_string()],
        global,
        manifest_path: manifest,
        src_only: false,
        no_deps: true,
        all_deps: false,
        limit: None,
        quiet: false,
        refs: false,
        refs_only: false,
        in_type: None,
    };
    let err = cargo_brief::run_code_pipeline(&args, &RemoteOpts::default()).unwrap_err();
    let msg = format!("{err:#}");
    assert!(msg.contains("sysroot"), "code rejection:\n{msg}");
    assert!(
        msg.contains("cargo brief api std"),
        "code rejection:\n{msg}"
    );
}

#[test]
fn test_features_rejects_sysroot_names() {
    let args = FeaturesArgs {
        crate_name: "std".to_string(),
        global: GlobalArgs {
            toolchain: "nightly".to_string(),
            verbose: false,
        },
        manifest_path: Some("test_fixture/Cargo.toml".to_string()),
    };

    // Local path: sysroot-specific rejection before any metadata lookup.
    let err = cargo_brief::run_features_pipeline(&args, &RemoteOpts::default()).unwrap_err();
    let msg = format!("{err:#}");
    assert!(
        msg.contains("'std'"),
        "local rejection should name the crate:\n{msg}"
    );
    assert!(
        msg.contains("cargo brief api std"),
        "local rejection should point at api:\n{msg}"
    );
    assert!(
        !msg.contains("No feature data found"),
        "local rejection should not use the generic error:\n{msg}"
    );

    // Remote path: rejected before any crates.io access.
    let remote = RemoteOpts {
        crates: true,
        ..RemoteOpts::default()
    };
    let err = cargo_brief::run_features_pipeline(&args, &remote).unwrap_err();
    let msg = format!("{err:#}");
    assert!(
        msg.contains("'std'"),
        "remote rejection should name the crate:\n{msg}"
    );
    assert!(
        msg.contains("cannot be fetched via -C"),
        "remote rejection should use the -C message:\n{msg}"
    );
}

#[test]
#[ignore = "requires rust-docs-json component on nightly"]
fn test_api_std_reexported_module_leaves_e2e() {
    if !sysroot_component_available("nightly") {
        eprintln!("skipping: rust-docs-json component not installed");
        return;
    }

    // Leaves reached through root foreign `Use` items (std re-exports
    // core/alloc modules) resolve against the defining crate.
    let cases: [(&str, &str, &str); 4] = [
        ("std::vec::Vec", "// crate alloc", "pub struct Vec"),
        ("std::option::Option", "// crate core", "pub enum Option"),
        ("std::string::String", "// crate alloc", "pub struct String"),
        ("std::mem::swap", "// crate core", "pub const fn swap"),
    ];
    for (path, crate_header, signature) in cases {
        // api_args takes the module path relative to the crate.
        let relative = path.strip_prefix("std::").expect("std:: prefix");
        let out =
            cargo_brief::run_api_pipeline(&api_args("std", Some(relative)), &RemoteOpts::default())
                .unwrap_or_else(|e| panic!("api {path} should succeed: {e}"));
        assert!(
            out.contains(crate_header),
            "api {path} should render against the defining crate:\n{out}"
        );
        assert!(
            out.contains(signature),
            "api {path} should render `{signature}`:\n{out}"
        );
    }
}

#[test]
#[ignore = "requires rust-docs-json component on nightly"]
fn test_api_std_reexported_module_targets_e2e() {
    if !sysroot_component_available("nightly") {
        eprintln!("skipping: rust-docs-json component not installed");
        return;
    }

    // Bare module targets through re-exported `Use` items render the
    // defining crate's module, not just the `vec!` macro docs.
    let out = cargo_brief::run_api_pipeline(&api_args("std", Some("vec")), &RemoteOpts::default())
        .expect("api std::vec should succeed");
    assert!(
        out.contains("// crate alloc"),
        "std::vec should render alloc:\n{out}"
    );
    assert!(
        out.contains("pub struct Vec"),
        "std::vec should list Vec:\n{out}"
    );

    let out =
        cargo_brief::run_api_pipeline(&api_args("std", Some("boxed")), &RemoteOpts::default())
            .expect("api std::boxed should succeed");
    assert!(
        out.contains("// crate alloc"),
        "std::boxed should render alloc:\n{out}"
    );
    assert!(
        out.contains("pub struct Box"),
        "std::boxed should list Box:\n{out}"
    );

    // Unresolvable paths still fall through to an error, not a panic.
    let out = cargo_brief::run_api_pipeline(
        &api_args("std", Some("definitely_not_a_module")),
        &RemoteOpts::default(),
    )
    .expect("api std::definitely_not_a_module should render an error string");
    assert!(out.contains("// ERROR"), "expected an error:\n{out}");
}

#[test]
#[ignore = "requires rust-docs-json component on nightly"]
fn test_api_std_reexported_module_spawns_no_cargo_rustdoc_e2e() {
    if !sysroot_component_available("nightly") {
        eprintln!("skipping: rust-docs-json component not installed");
        return;
    }

    // Regression: module targets reached through root foreign `Use` items
    // must not run glob expansion (which spawned failing
    // `cargo +nightly rustdoc -p core` subprocesses).
    for target in ["std::fmt", "std::borrow"] {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_cargo-brief"))
            .args(["api", "-v", target])
            .output()
            .expect("spawn cargo-brief");
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "api -v {target} should exit 0:\n{stderr}"
        );
        assert!(
            stdout.starts_with("// crate "),
            "api {target} should render a crate header:\n{stdout}"
        );
        if target == "std::fmt" {
            assert!(
                stdout.contains("fmt::Display"),
                "api std::fmt should list Display:\n{stdout}"
            );
        } else {
            assert!(
                stdout.contains("Borrow"),
                "api std::borrow should list Borrow:\n{stdout}"
            );
        }
        for bad in [
            "package ID specification",
            "cargo rustdoc",
            "cargo +nightly rustdoc",
        ] {
            assert!(
                !stderr.contains(bad),
                "api -v {target} stderr must not mention `{bad}`:\n{stderr}"
            );
        }
    }
}
