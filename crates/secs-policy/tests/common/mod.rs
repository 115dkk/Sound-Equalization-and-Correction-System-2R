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

pub(crate) fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut stack = vec![dir.to_path_buf()];

    while let Some(current) = stack.pop() {
        let entries =
            fs::read_dir(&current).unwrap_or_else(|error| panic!("{}: {error}", current.display()));
        for entry in entries {
            let entry = entry.unwrap_or_else(|error| {
                panic!(
                    "{}: failed to read directory entry: {error}",
                    current.display()
                )
            });
            let path = entry.path();
            if path.is_dir() {
                if path.file_name().is_some_and(|name| name == "target") {
                    continue;
                }
                stack.push(path);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                files.push(path);
            }
        }
    }

    files.sort();
    files
}

/// `CARGO_MANIFEST_DIR` in a path that [`included_paths`] returns.
const CRATE_DIR: &str = "$CARGO_MANIFEST_DIR";

/// Reads the path expression at the start of `text`: a string literal,
/// `env!("CARGO_MANIFEST_DIR")`, or a `concat!` of these. Returns the path and
/// what follows it, or `None` for anything else.
fn path_expression(text: &str) -> Option<(String, &str)> {
    let text = text.trim_start();
    if let Some(rest) = text.strip_prefix('"') {
        let (literal, rest) = rest.split_once('"')?;
        return (!literal.contains('\\')).then(|| (literal.to_owned(), rest));
    }
    if let Some(rest) = text.strip_prefix("env!(") {
        let (name, rest) = path_expression(rest)?;
        let rest = rest.trim_start().strip_prefix(')')?;
        return (name == "CARGO_MANIFEST_DIR").then(|| (CRATE_DIR.to_owned(), rest));
    }
    let mut rest = text.strip_prefix("concat!(")?;
    let mut path = String::new();
    loop {
        rest = rest.trim_start();
        if let Some(rest) = rest.strip_prefix(')') {
            return Some((path, rest));
        }
        let (part, tail) = path_expression(rest)?;
        path.push_str(&part);
        let tail = tail.trim_start();
        rest = tail.strip_prefix(',').unwrap_or(tail);
    }
}

/// Every file a source names to the compiler, as (line, path). The path is
/// `None` when the gate cannot read the expression, which is a violation too:
/// skipping it once hid four reads outside the crate (audit #266 TD-287).
pub(crate) fn included_paths(source: &str) -> Vec<(usize, Option<String>)> {
    let mut found = Vec::new();
    for opening in ["include_str!", "include_bytes!", "include!", "#[path"] {
        for (at, _) in source.match_indices(opening) {
            let line_start = source[..at].rfind('\n').map_or(0, |end| end + 1);
            let commented = source[line_start..at].trim_start().starts_with("//");
            let inside_a_name = source[..at]
                .chars()
                .next_back()
                .is_some_and(|c| c.is_alphanumeric() || c == '_');
            if commented || inside_a_name {
                continue;
            }
            let argument = source[at + opening.len()..].trim_start();
            let argument = if opening == "#[path" {
                argument.strip_prefix('=')
            } else {
                argument.strip_prefix(['(', '[', '{'])
            };
            let path = argument.and_then(path_expression).and_then(|(path, rest)| {
                let rest = rest.trim_start();
                let rest = rest.strip_prefix(',').unwrap_or(rest).trim_start();
                rest.starts_with([')', ']', '}']).then_some(path)
            });
            found.push((source[..at].matches('\n').count() + 1, path));
        }
    }
    found.sort_unstable();
    found
}

/// Every file named by the sources under `src`, and by each source they name
/// in turn: a `#[path]` module may live outside `src`. Each comes as the place
/// that names it and the file relative to the crate folder with `/`, `None`
/// when it lies outside, or why it cannot be told.
pub(crate) fn named_files(crate_dir: &Path) -> Vec<(String, Result<Option<String>, String>)> {
    let crate_dir = crate_dir
        .canonicalize()
        .unwrap_or_else(|error| panic!("{}: {error}", crate_dir.display()));
    let inside = |file: &Path| {
        let file = file.strip_prefix(&crate_dir).ok()?;
        Some(file.to_string_lossy().replace('\\', "/"))
    };
    let mut sources = rust_files(&crate_dir.join("src"));
    let mut named = Vec::new();
    let mut next = 0;
    while let Some(source) = sources.get(next).cloned() {
        next += 1;
        let code = fs::read_to_string(&source)
            .unwrap_or_else(|error| panic!("{}: {error}", source.display()));
        let shown = inside(&source).expect("sources lie in the crate");
        for (line, path) in included_paths(&code) {
            let place = format!("{shown}:{line}");
            let Some(path) = path else {
                named.push((place, Err("a path this gate cannot read".to_owned())));
                continue;
            };
            let full = path.strip_prefix(CRATE_DIR).map_or_else(
                || source.parent().expect("source folder").join(&path),
                |rest| crate_dir.join(rest.trim_start_matches('/')),
            );
            let file = full.canonicalize().map(|file| {
                let relative = inside(&file);
                if relative.is_some()
                    && file.extension().is_some_and(|extension| extension == "rs")
                    && !sources.contains(&file)
                {
                    sources.push(file);
                }
                relative
            });
            named.push((
                format!("{place} ({path})"),
                file.map_err(|error| error.to_string()),
            ));
        }
    }
    named
}
