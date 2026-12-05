use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use serde_json::Value;

#[test]
fn workspace_dependencies_follow_architectural_layers() {
    let metadata = cargo_metadata();
    let packages = metadata["packages"]
        .as_array()
        .expect("cargo metadata packages");
    let dependency_map = packages
        .iter()
        .filter_map(|package| {
            let name = package["name"].as_str()?;
            if !name.starts_with("osh-") {
                return None;
            }
            let dependencies = package["dependencies"]
                .as_array()?
                .iter()
                .filter(|dependency| dependency["kind"].is_null())
                .filter_map(|dependency| dependency["name"].as_str())
                .filter(|dependency| dependency.starts_with("osh-"))
                .map(str::to_owned)
                .collect::<BTreeSet<_>>();
            Some((name.to_owned(), dependencies))
        })
        .collect::<BTreeMap<_, _>>();

    let expected = BTreeMap::from([
        ("osh-protocol".to_owned(), BTreeSet::new()),
        (
            "osh-parser".to_owned(),
            BTreeSet::from(["osh-protocol".to_owned()]),
        ),
        (
            "osh-engine".to_owned(),
            BTreeSet::from(["osh-parser".to_owned(), "osh-protocol".to_owned()]),
        ),
        (
            "osh-primitives".to_owned(),
            BTreeSet::from(["osh-protocol".to_owned()]),
        ),
        (
            "osh-runtime".to_owned(),
            BTreeSet::from(["osh-protocol".to_owned()]),
        ),
        (
            "osh-shell".to_owned(),
            BTreeSet::from(["osh-protocol".to_owned()]),
        ),
        (
            "osh-mcp".to_owned(),
            BTreeSet::from([
                "osh-engine".to_owned(),
                "osh-protocol".to_owned(),
                "osh-runtime".to_owned(),
            ]),
        ),
        (
            "osh-cli".to_owned(),
            BTreeSet::from([
                "osh-engine".to_owned(),
                "osh-mcp".to_owned(),
                "osh-parser".to_owned(),
                "osh-primitives".to_owned(),
                "osh-protocol".to_owned(),
                "osh-runtime".to_owned(),
                "osh-shell".to_owned(),
            ]),
        ),
    ]);

    assert_eq!(dependency_map, expected);
}

#[test]
fn protocol_parser_and_engine_do_not_import_os_execution_apis() {
    let root = workspace_root();
    for crate_name in ["osh-protocol", "osh-parser", "osh-engine"] {
        let source_root = root.join("crates").join(crate_name).join("src");
        for file in rust_files(&source_root) {
            let source = fs::read_to_string(&file).expect("read source");
            for forbidden in ["std::fs", "std::process", "tokio::process", "use nix::"] {
                if forbidden == "std::process"
                    && matches!(
                        file.file_name().and_then(|name| name.to_str()),
                        Some("expand.rs" | "session.rs")
                    )
                {
                    // Command substitution recursively invokes the local Osh binary.
                    continue;
                }
                assert!(
                    !source.contains(forbidden),
                    "{} must not contain `{forbidden}`",
                    file.display()
                );
            }
        }
    }
}

#[test]
fn production_sources_never_spawn_a_system_shell() {
    let crates_root = workspace_root().join("crates");
    for entry in fs::read_dir(crates_root).expect("read crates directory") {
        let source_root = entry.expect("read crate directory").path().join("src");
        if !source_root.is_dir() {
            continue;
        }
        for file in rust_files(&source_root) {
            let source = fs::read_to_string(&file).expect("read source");
            for forbidden in [
                "Command::new(\"sh\")",
                "Command::new(\"bash\")",
                "Command::new(\"zsh\")",
                "Command::new(\"cmd\")",
                "Command::new(\"powershell\")",
            ] {
                assert!(
                    !source.contains(forbidden),
                    "{} must not spawn a system shell",
                    file.display()
                );
            }
        }
    }
}

fn cargo_metadata() -> Value {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo)
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .current_dir(workspace_root())
        .output()
        .expect("run cargo metadata");
    assert!(
        output.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("parse cargo metadata")
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

fn rust_files(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect_rust_files(root, &mut files);
    files
}

fn collect_rust_files(root: &Path, files: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(root).expect("read source directory") {
        let path = entry.expect("read directory entry").path();
        if path.is_dir() {
            if path.file_name().and_then(|name| name.to_str()) != Some("target") {
                collect_rust_files(&path, files);
            }
        } else if path.extension().and_then(|extension| extension.to_str()) == Some("rs") {
            files.push(path);
        }
    }
}
