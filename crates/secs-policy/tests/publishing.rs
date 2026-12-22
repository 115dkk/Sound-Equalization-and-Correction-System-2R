#![forbid(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

mod common;

const PUBLISHED: [&str; 16] = [
    "sound-equalization-and-correction-system-rust-api",
    "secs-types",
    "secs-dsp",
    "secs-compute",
    "secs-engine",
    "secs-jos",
    "secs-mdat",
    "secs-project",
    "secs-dirac",
    "secs-export",
    "secs-graph",
    "secs-camilla",
    "secs-filters",
    "secs-rew",
    "secs-audio",
    "secs-service",
];

fn root() -> PathBuf {
    common::repo_root()
}

fn manifest(path: &Path) -> toml::Value {
    common::read_toml(path)
}

fn packages() -> BTreeMap<String, (PathBuf, toml::Value)> {
    let mut packages = BTreeMap::new();
    for dir in common::workspace_member_dirs() {
        let path = dir.join("Cargo.toml");
        let value = manifest(&path);
        let name = value["package"]["name"]
            .as_str()
            .unwrap_or_else(|| panic!("{}: package.name", path.display()))
            .to_owned();
        assert!(packages.insert(name, (dir, value)).is_none());
    }
    packages
}

fn publish_allowed(value: &toml::Value) -> bool {
    common::publishes(value, &manifest(&root().join("Cargo.toml")))
}

#[test]
fn exactly_the_internal_library_set_allows_publishing() {
    let actual: BTreeSet<_> = packages()
        .into_iter()
        .filter(|(_, (_, value))| publish_allowed(value))
        .map(|(name, _)| name)
        .collect();
    let expected = PUBLISHED.into_iter().map(str::to_owned).collect();
    assert_eq!(actual, expected);
}

#[test]
fn publishing_rule_cases() {
    let cases = [
        ("missing", "", "", true),
        ("true", "publish = true", "", true),
        ("false", "publish = false", "", false),
        ("crates-io list", "publish = [\"crates-io\"]", "", true),
        ("other list", "publish = [\"other\"]", "", false),
        ("empty list", "publish = []", "", false),
        (
            "workspace false",
            "publish.workspace = true",
            "publish = false",
            false,
        ),
        ("workspace missing", "publish.workspace = true", "", true),
    ];

    for (description, package_publish, workspace_publish, expected) in cases {
        let package: toml::Value =
            toml::from_str(&format!("[package]\nname = \"case\"\n{package_publish}\n")).unwrap();
        let workspace: toml::Value =
            toml::from_str(&format!("[workspace.package]\n{workspace_publish}\n")).unwrap();
        assert_eq!(
            common::publishes(&package, &workspace),
            expected,
            "{description}"
        );
    }
}

fn dependency_package(alias: &str, specification: &toml::Value, workspace: &toml::Table) -> String {
    let table = specification.as_table();
    if let Some(package) = table
        .and_then(|table| table.get("package"))
        .and_then(toml::Value::as_str)
    {
        return package.to_owned();
    }
    if table
        .and_then(|table| table.get("workspace"))
        .and_then(toml::Value::as_bool)
        == Some(true)
    {
        return workspace
            .get(alias)
            .and_then(toml::Value::as_table)
            .and_then(|table| table.get("package"))
            .and_then(toml::Value::as_str)
            .unwrap_or(alias)
            .to_owned();
    }
    alias.to_owned()
}

fn dependency_version<'a>(
    alias: &str,
    specification: &'a toml::Value,
    workspace: &'a toml::Table,
) -> Option<&'a str> {
    let table = specification.as_table()?;
    if table.get("workspace").and_then(toml::Value::as_bool) == Some(true) {
        return workspace.get(alias)?.as_table()?.get("version")?.as_str();
    }
    table.get("version")?.as_str()
}

fn dependency_tables(value: &toml::Value) -> Vec<(&str, &toml::Table)> {
    let mut tables = Vec::new();
    for section in ["dependencies", "build-dependencies", "dev-dependencies"] {
        if let Some(table) = value.get(section).and_then(toml::Value::as_table) {
            tables.push((section, table));
        }
    }
    if let Some(targets) = value.get("target").and_then(toml::Value::as_table) {
        for target in targets.values() {
            for section in ["dependencies", "build-dependencies", "dev-dependencies"] {
                if let Some(table) = target.get(section).and_then(toml::Value::as_table) {
                    tables.push((section, table));
                }
            }
        }
    }
    tables
}

/// ADR 0019 and 0023: PyPI ships `secs-py` as `secs2r`, under the published
/// crates' licence and version. The release gate moves its version and its
/// exact API requirement only when both match the API crate's version.
#[test]
fn python_package_follows_the_public_crate() {
    let root = root();
    let python = root.join("bindings/python");
    let cargo = manifest(&python.join("Cargo.toml"));
    let pyproject = manifest(&python.join("pyproject.toml"));
    let api = manifest(&root.join("crates/secs-api/Cargo.toml"));
    let api_version = api["package"]["version"].as_str().expect("API version");
    let mut violations = Vec::new();

    if cargo["package"]["license"].as_str() != Some("AGPL-3.0-only") {
        violations.push("bindings/python/Cargo.toml: license must be AGPL-3.0-only".to_owned());
    }
    if pyproject["project"]["license"].as_str() != Some("AGPL-3.0-only") {
        violations.push("bindings/python/pyproject.toml: license must be AGPL-3.0-only".to_owned());
    }
    let root_license = fs::read(root.join("LICENSE-AGPL")).expect("root LICENSE-AGPL");
    if fs::read(python.join("LICENSE")).ok().as_deref() != Some(root_license.as_slice()) {
        violations.push("bindings/python/LICENSE must equal the root LICENSE-AGPL".to_owned());
    }
    if cargo["package"]["version"].as_str() != Some(api_version) {
        violations.push(format!(
            "bindings/python/Cargo.toml: version must equal the API crate's {api_version}"
        ));
    }
    let requirement = cargo["dependencies"]["secs"]["version"].as_str();
    if requirement != Some(format!("={api_version}").as_str()) {
        violations.push(format!(
            "bindings/python/Cargo.toml: the API requirement must be ={api_version}, found {requirement:?}"
        ));
    }
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

/// The texts of every `<name>` element, attributes allowed (`<Version
/// Condition="...">`), for the few fields of the C# project the policy reads.
fn xml_elements<'a>(text: &'a str, name: &str) -> Vec<&'a str> {
    let open = format!("<{name}");
    let close = format!("</{name}>");
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find(&open) {
        let after = &rest[at + open.len()..];
        // `<VersionPrefix` is another element than `<Version`.
        if !after.starts_with(['>', ' ', '\t', '\r', '\n']) {
            rest = after;
            continue;
        }
        let Some(tag_end) = after.find('>') else {
            break;
        };
        let body = &after[tag_end + 1..];
        let Some(end) = body.find(&close) else {
            break;
        };
        found.push(body[..end].trim());
        rest = &body[end + close.len()..];
    }
    found
}

/// The text of the first `<name>` element.
fn xml_element<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    xml_elements(text, name).into_iter().next()
}

#[test]
fn xml_elements_read_attributes_and_skip_longer_names() {
    let project = "<Version Condition=\"'$(Version)' == ''\">1.0.0</Version>\n\
                   <VersionPrefix>2.0.0</VersionPrefix><Version>$(Secs2RVersion)</Version>";
    assert_eq!(
        xml_elements(project, "Version"),
        ["1.0.0", "$(Secs2RVersion)"]
    );
    assert_eq!(xml_elements(project, "VersionPrefix"), ["2.0.0"]);
}

/// ADR 0032: nuget.org ships `secs-dotnet-sys` and the C# library as `Secs2R`,
/// under the published crates' licence and version. The package takes its
/// version from the crate's manifest, which the release gate moves with the
/// API, so the C# project must not pin one of its own.
#[test]
fn dotnet_package_follows_the_public_crate() {
    let root = root();
    let dotnet = root.join("bindings/dotnet");
    let cargo = manifest(&dotnet.join("native/Cargo.toml"));
    let project_path = dotnet.join("Secs2R/Secs2R.csproj");
    let project = fs::read_to_string(&project_path)
        .unwrap_or_else(|error| panic!("{}: {error}", project_path.display()));
    let api = manifest(&root.join("crates/secs-api/Cargo.toml"));
    let api_version = api["package"]["version"].as_str().expect("API version");
    let mut violations = Vec::new();

    if cargo["package"]["license"].as_str() != Some("AGPL-3.0-only") {
        violations
            .push("bindings/dotnet/native/Cargo.toml: license must be AGPL-3.0-only".to_owned());
    }
    if cargo["package"]
        .get("publish")
        .and_then(toml::Value::as_bool)
        != Some(false)
    {
        violations.push("bindings/dotnet/native/Cargo.toml: publish must be false".to_owned());
    }
    if cargo["package"]["version"].as_str() != Some(api_version) {
        violations.push(format!(
            "bindings/dotnet/native/Cargo.toml: version must equal the API crate's {api_version}"
        ));
    }
    let requirement = cargo["dependencies"]["secs"]["version"].as_str();
    if requirement != Some(format!("={api_version}").as_str()) {
        violations.push(format!(
            "bindings/dotnet/native/Cargo.toml: the API requirement must be ={api_version}, found {requirement:?}"
        ));
    }
    let root_license = fs::read(root.join("LICENSE-AGPL")).expect("root LICENSE-AGPL");
    if fs::read(dotnet.join("LICENSE")).ok().as_deref() != Some(root_license.as_slice()) {
        violations.push("bindings/dotnet/LICENSE must equal the root LICENSE-AGPL".to_owned());
    }

    // nuget.org's trusted-publishing policy names the package Secs2R.
    if xml_element(&project, "PackageId") != Some("Secs2R") {
        violations.push("Secs2R.csproj: PackageId must be Secs2R".to_owned());
    }
    if xml_element(&project, "PackageLicenseExpression") != Some("AGPL-3.0-only") {
        violations.push("Secs2R.csproj: PackageLicenseExpression must be AGPL-3.0-only".to_owned());
    }
    // A Unity developer selling a game must read the licence terms first.
    let warning = "Programs that use this package must be distributed under terms compatible with the GNU AGPL-3.0.";
    if !xml_element(&project, "Description").is_some_and(|text| text.starts_with(warning)) {
        violations.push(format!(
            "Secs2R.csproj: Description must start with {warning:?}"
        ));
    }
    for element in ["Version", "VersionPrefix", "PackageVersion"] {
        if xml_elements(&project, element)
            .iter()
            .any(|text| text.starts_with(|c: char| c.is_ascii_digit()))
        {
            violations.push(format!(
                "Secs2R.csproj: <{element}> pins a version; it must come from native/Cargo.toml"
            ));
        }
    }
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

/// ADR 0023: the app and the unpublished crates keep the workspace licence
/// (GPL-3.0-only); only the published crates are AGPL-3.0-only.
#[test]
fn unpublished_packages_keep_the_workspace_gpl() {
    let workspace = manifest(&root().join("Cargo.toml"));
    assert_eq!(
        workspace["workspace"]["package"]["license"].as_str(),
        Some("GPL-3.0-only")
    );
    let violations: Vec<_> = packages()
        .into_iter()
        .filter(|(_, (_, value))| !publish_allowed(value))
        // The two binding crates package the AGPL API through PyPI and NuGet.
        .filter(|(name, _)| !["secs-py", "secs-dotnet-sys"].contains(&name.as_str()))
        .filter(|(_, (_, value))| {
            let license = &value["package"]["license"];
            license.get("workspace").and_then(toml::Value::as_bool) != Some(true)
        })
        .map(|(name, _)| format!("{name}: license must be license.workspace = true"))
        .collect();
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

#[test]
fn published_versions_and_dependencies_are_closed() {
    let packages = packages();
    let published: BTreeSet<_> = PUBLISHED.into_iter().collect();
    let workspace_manifest = manifest(&root().join("Cargo.toml"));
    let workspace = workspace_manifest["workspace"]["dependencies"]
        .as_table()
        .expect("workspace dependencies");
    let mut version = None;
    let mut violations = Vec::new();

    for name in PUBLISHED {
        let (_, value) = &packages[name];
        let literal = value["package"]["version"]
            .as_str()
            .unwrap_or_else(|| panic!("{name}: package.version must be literal"));
        if let Some(expected) = version {
            if literal != expected {
                violations.push(format!("{name}: version {literal}, expected {expected}"));
            }
        } else {
            version = Some(literal);
        }
        let exact = format!("={literal}");
        for (section, dependencies) in dependency_tables(value) {
            for (alias, specification) in dependencies {
                let package = dependency_package(alias, specification, workspace);
                if published.contains(package.as_str()) {
                    let version = dependency_version(alias, specification, workspace);
                    // A path-only dev-dependency (no version) is left out of the
                    // published package, which is how a test-only edge back to a
                    // crate that depends on this one avoids a publish cycle.
                    let stripped = section == "dev-dependencies" && version.is_none();
                    if !stripped && version != Some(exact.as_str()) {
                        violations.push(format!(
                            "{name} [{section}] {alias}: published dependency {package} must use {exact}"
                        ));
                    }
                } else if section != "dev-dependencies" && packages.contains_key(&package) {
                    violations.push(format!(
                        "{name} [{section}] {alias}: unpublished workspace dependency {package}"
                    ));
                }
            }
        }
    }
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

/// Tests, examples and benches stay out of a package, except a file that its
/// sources name (`named`): tests/gates.rs demands that one.
fn forbidden_include(item: &str, named: &BTreeSet<String>) -> bool {
    !named.contains(item)
        && item
            .to_ascii_lowercase()
            .split('/')
            .any(|part| ["tests", "examples", "benches"].contains(&part))
}

#[test]
fn only_a_named_file_of_tests_or_examples_may_be_packaged() {
    let named = BTreeSet::from(["examples/support/case.rs".to_owned()]);
    for (item, forbidden) in [
        ("src/**", false),
        ("examples/support/case.rs", false),
        ("examples/other.rs", true),
        ("tests/calibration.rs", true),
        ("examples/**", true),
        ("Tests/data/**", true),
    ] {
        assert_eq!(forbidden_include(item, &named), forbidden, "{item}");
    }
}

#[test]
fn published_packages_carry_required_metadata_and_files() {
    let root = root();
    // ADR 0023: the published crates are AGPL-3.0-only; the app and the
    // unpublished crates stay GPL-3.0-only under the root LICENSE.
    let root_license = fs::read(root.join("LICENSE-AGPL")).expect("root LICENSE-AGPL");
    let packages = packages();
    let mut violations = Vec::new();

    for name in PUBLISHED {
        let (dir, value) = &packages[name];
        let package = value["package"].as_table().expect("package table");
        for key in ["description", "readme", "keywords", "categories", "include"] {
            if !package.contains_key(key) {
                violations.push(format!("{name}: missing package.{key}"));
            }
        }
        if package.get("readme").and_then(toml::Value::as_str) != Some("README.md") {
            violations.push(format!("{name}: readme must be README.md"));
        }
        if !dir.join("README.md").is_file() {
            violations.push(format!("{name}: README.md is missing"));
        }
        if package.get("license").and_then(toml::Value::as_str) != Some("AGPL-3.0-only") {
            violations.push(format!("{name}: license must be AGPL-3.0-only (ADR 0023)"));
        }
        match fs::read(dir.join("LICENSE")) {
            Ok(license) if license == root_license => {}
            Ok(_) => violations.push(format!("{name}: LICENSE differs from root LICENSE-AGPL")),
            Err(error) => violations.push(format!("{name}: LICENSE: {error}")),
        }
        let includes = package
            .get("include")
            .and_then(toml::Value::as_array)
            .cloned()
            .unwrap_or_default();
        for required in ["Cargo.toml", "README.md", "LICENSE", "src/**"] {
            if !includes.iter().any(|item| item.as_str() == Some(required)) {
                violations.push(format!("{name}: include is missing {required}"));
            }
        }
        // The headers of ported files send the reader to this file, and its
        // licences ask to travel with the source.
        let notices = "THIRD_PARTY_LICENSES.txt";
        if dir.join(notices).is_file()
            && !includes.iter().any(|item| item.as_str() == Some(notices))
        {
            violations.push(format!("{name}: include is missing {notices}"));
        }
        let named: BTreeSet<_> = common::named_files(dir)
            .into_iter()
            .filter_map(|(_, file)| file.ok().flatten())
            .collect();
        for item in includes.iter().filter_map(toml::Value::as_str) {
            if forbidden_include(item, &named) {
                violations.push(format!("{name}: forbidden package include {item}"));
            }
        }
    }
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

#[test]
fn packaged_upstream_copies_are_exact() {
    let root = root();
    for (copy, source) in [
        ("crates/secs-service/UPSTREAM.toml", "UPSTREAM.toml"),
        (
            "crates/secs-mdat/data/template_1.mdat",
            "src/secs/rew_mdat/template_1.mdat",
        ),
    ] {
        assert_eq!(
            fs::read(root.join(copy)).unwrap_or_else(|error| panic!("{copy}: {error}")),
            fs::read(root.join(source)).unwrap_or_else(|error| panic!("{source}: {error}")),
            "{copy} differs from {source}"
        );
    }
}

/// `#[deprecated]` items of `source` that outlived their notice: a published
/// item is marked for one library minor and removed in the next, so one that
/// is two or more minors old was forgotten (audit #266 TD-219).
fn overdue_deprecations(source: &str, current: (u64, u64)) -> Vec<String> {
    source
        .split("#[deprecated")
        .skip(1)
        .filter_map(|rest| {
            let attribute = rest
                .split_once(")]")
                .map_or(rest, |(attribute, _)| attribute);
            let since = attribute
                .split_once("since = \"")
                .and_then(|(_, rest)| rest.split_once('"'))
                .map_or("", |(since, _)| since);
            let mut parts = since.split('.').map(|part| part.parse::<u64>().ok());
            let (Some(Some(major)), Some(Some(minor))) = (parts.next(), parts.next()) else {
                return Some(format!("no library version in since = {since:?}"));
            };
            let overdue = major != current.0 || current.1.saturating_sub(minor) >= 2;
            overdue.then(|| format!("deprecated since {since}"))
        })
        .collect()
}

#[test]
fn overdue_deprecation_cases() {
    let marked = |since: &str| {
        format!("#[deprecated(\n    since = \"{since}\",\n    note = \"x\"\n)]\npub fn old() {{}}")
    };
    for (since, current, overdue) in [
        ("0.29.0", (0, 29), false),
        ("0.29.0", (0, 30), false),
        ("0.29.0", (0, 31), true),
        ("0.29.0", (1, 0), true),
        ("next", (0, 29), true),
    ] {
        assert_eq!(
            !overdue_deprecations(&marked(since), current).is_empty(),
            overdue,
            "{since} at {current:?}"
        );
    }
    assert!(overdue_deprecations("#[allow(deprecated)]\nfn new() {}", (9, 9)).is_empty());
}

#[test]
fn deprecated_items_leave_with_the_minor_they_were_announced_for() {
    fn sources(dir: &Path, files: &mut Vec<PathBuf>) {
        for entry in fs::read_dir(dir).unwrap_or_else(|error| panic!("{}: {error}", dir.display()))
        {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sources(&path, files);
            } else if path.extension().is_some_and(|extension| extension == "rs") {
                files.push(path);
            }
        }
    }

    let packages = packages();
    let version = packages[PUBLISHED[0]].1["package"]["version"]
        .as_str()
        .expect("the public crate has its own version");
    let mut parts = version.split('.').map(|part| part.parse().unwrap());
    let current = (parts.next().unwrap(), parts.next().unwrap());
    let mut violations = Vec::new();
    for name in PUBLISHED {
        let mut files = Vec::new();
        sources(&packages[name].0.join("src"), &mut files);
        for file in files {
            let source = fs::read_to_string(&file)
                .unwrap_or_else(|error| panic!("{}: {error}", file.display()));
            for overdue in overdue_deprecations(&source, current) {
                violations.push(format!("{}: {overdue}", file.display()));
            }
        }
    }
    violations.sort();
    assert!(
        violations.is_empty(),
        "remove these at library version {version}:\n{}",
        violations.join("\n")
    );
}
