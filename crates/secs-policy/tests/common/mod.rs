use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

pub(crate) fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("repository root must be accessible")
}

pub(crate) fn read_toml(path: &Path) -> toml::Value {
    let text = fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("{}: failed to read TOML: {error}", path.display()));
    toml::from_str(&text)
        .unwrap_or_else(|error| panic!("{}: failed to parse TOML: {error}", path.display()))
}

pub(crate) fn workspace_member_dirs() -> Vec<PathBuf> {
    let root = repo_root();
    let workspace = read_toml(&root.join("Cargo.toml"));
    let members = workspace
        .get("workspace")
        .and_then(|workspace| workspace.get("members"))
        .and_then(toml::Value::as_array)
        .expect("root Cargo.toml must declare [workspace].members");
    let mut directories = BTreeSet::new();

    for member in members {
        let pattern = member
            .as_str()
            .unwrap_or_else(|| panic!("workspace member must be a string: {member}"));
        if let Some(parent) = pattern.strip_suffix("/*") {
            assert!(
                !parent.contains(['*', '?', '[', ']']),
                "unsupported workspace member pattern: {pattern}"
            );
            let parent = root.join(parent);
            let entries = fs::read_dir(&parent)
                .unwrap_or_else(|error| panic!("{}: {error}", parent.display()));
            for entry in entries {
                let directory = entry
                    .unwrap_or_else(|error| {
                        panic!("{}: failed to read member: {error}", parent.display())
                    })
                    .path();
                if directory.is_dir() && directory.join("Cargo.toml").is_file() {
                    directories.insert(directory);
                }
            }
        } else {
            assert!(
                !pattern.contains(['*', '?', '[', ']']),
                "unsupported workspace member pattern: {pattern}"
            );
            let directory = root.join(pattern);
            assert!(
                directory.join("Cargo.toml").is_file(),
                "workspace member has no Cargo.toml: {pattern}"
            );
            directories.insert(directory);
        }
    }

    directories.into_iter().collect()
}

fn publish_value(value: Option<&toml::Value>, location: &str) -> bool {
    match value {
        None => true,
        Some(toml::Value::Boolean(value)) => *value,
        Some(toml::Value::Array(registries)) => {
            assert!(
                registries.iter().all(toml::Value::is_str),
                "{location} must contain registry names"
            );
            registries
                .iter()
                .any(|registry| registry.as_str() == Some("crates-io"))
        }
        Some(value) => panic!("{location} has an unsupported value: {value}"),
    }
}

pub(crate) fn publishes(manifest: &toml::Value, workspace: &toml::Value) -> bool {
    let package = manifest
        .get("package")
        .and_then(toml::Value::as_table)
        .expect("manifest must have a [package] table");
    let publish = package.get("publish");
    if let Some(toml::Value::Table(table)) = publish {
        assert!(
            table.len() == 1 && table.get("workspace").and_then(toml::Value::as_bool) == Some(true),
            "package.publish has an unsupported value: {}",
            toml::Value::Table(table.clone())
        );
        let inherited = workspace
            .get("workspace")
            .and_then(|workspace| workspace.get("package"))
            .and_then(|package| package.get("publish"));
        return publish_value(inherited, "workspace.package.publish");
    }
    publish_value(publish, "package.publish")
}
