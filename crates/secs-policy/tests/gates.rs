#![forbid(unsafe_code)]
#![deny(unsafe_op_in_unsafe_fn)]

//! Workspace policy gates. These tests inspect the repository tree directly so
//! build flags and conditional compilation cannot hide policy violations.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

mod common;

use common::{included_paths, read_toml, repo_root, rust_files, workspace_member_dirs};

#[derive(Clone)]
struct FirstPartyCrate {
    name: String,
    dir: PathBuf,
    manifest: PathBuf,
    is_app: bool,
}

#[derive(Deserialize)]
struct Budget {
    budget: BTreeMap<String, usize>,
}

#[derive(Deserialize)]
struct Feature {
    id: String,
    kind: String,
    milestone: String,
    status: String,
    tests: Vec<String>,
}

#[derive(Deserialize)]
struct Registry {
    feature: Vec<Feature>,
}

fn relative_path(path: &Path) -> String {
    path.strip_prefix(repo_root())
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

fn first_party_crates() -> Vec<FirstPartyCrate> {
    let root = repo_root();
    let mut crates = workspace_member_dirs()
        .into_iter()
        .map(|dir| {
            let manifest = dir.join("Cargo.toml");
            let parsed = read_toml(&manifest);
            let name = parsed
                .get("package")
                .and_then(|package| package.get("name"))
                .and_then(toml::Value::as_str)
                .unwrap_or_else(|| panic!("{}: missing [package] name", manifest.display()))
                .to_owned();
            let is_app = dir
                .strip_prefix(&root)
                .ok()
                .and_then(|relative| relative.components().next())
                .is_some_and(|component| component.as_os_str() == "apps");
            FirstPartyCrate {
                name,
                dir,
                manifest,
                is_app,
            }
        })
        .collect::<Vec<_>>();

    crates.sort_by(|left, right| left.name.cmp(&right.name));
    assert!(!crates.is_empty(), "workspace has no first-party crates");
    crates
}

#[test]
fn workspace_members_are_all_covered_by_policy_gates() {
    let declared = workspace_member_dirs()
        .into_iter()
        .map(|directory| directory.join("Cargo.toml"))
        .collect::<BTreeSet<_>>();
    let covered = first_party_crates()
        .into_iter()
        .map(|krate| krate.manifest)
        .collect::<BTreeSet<_>>();

    assert_eq!(
        covered, declared,
        "a workspace member is outside policy gates"
    );
    for (name, dir) in [
        ("secs-py", "bindings/python"),
        ("secs-dotnet-sys", "bindings/dotnet/native"),
    ] {
        assert!(
            first_party_crates().iter().any(|krate| krate.name == name),
            "{dir} must be covered by policy gates"
        );
    }
}

fn direct_rust_files(dir: &Path, roots: &mut Vec<PathBuf>) {
    if !dir.is_dir() {
        return;
    }
    let entries = fs::read_dir(dir).unwrap_or_else(|error| panic!("{}: {error}", dir.display()));
    for entry in entries {
        let entry = entry.unwrap_or_else(|error| {
            panic!("{}: failed to read directory entry: {error}", dir.display())
        });
        let path = entry.path();
        if path.is_file() && path.extension().is_some_and(|extension| extension == "rs") {
            roots.push(path);
        }
    }
}

fn crate_roots(dir: &Path) -> Vec<PathBuf> {
    let mut roots = Vec::new();
    for candidate in ["src/lib.rs", "src/main.rs", "build.rs"] {
        let path = dir.join(candidate);
        if path.is_file() {
            roots.push(path);
        }
    }
    for target_dir in ["src/bin", "tests", "examples", "benches"] {
        let target_dir = dir.join(target_dir);
        direct_rust_files(&target_dir, &mut roots);
        // Cargo also auto-discovers `<dir>/<name>/main.rs` targets.
        if let Ok(entries) = fs::read_dir(&target_dir) {
            for entry in entries.flatten() {
                let main = entry.path().join("main.rs");
                if main.is_file() {
                    roots.push(main);
                }
            }
        }
    }
    roots.sort();
    roots
}

/// True when `attribute` is an inner attribute of the crate itself: it must
/// come before the first `{`, since an inner attribute inside a block
/// (`mod m { #![forbid(unsafe_code)] }`) only covers that module.
fn has_crate_attribute(code: &str, attribute: &str) -> bool {
    let first_block = code.find('{').unwrap_or(code.len());
    code.match_indices(attribute)
        .any(|(index, _)| index < first_block)
}

fn is_test_example_or_bench(crate_dir: &Path, root: &Path) -> bool {
    root.strip_prefix(crate_dir)
        .ok()
        .and_then(|relative| relative.components().next())
        .is_some_and(|first| {
            matches!(
                first.as_os_str().to_str(),
                Some("tests" | "examples" | "benches")
            )
        })
}

fn load_budget() -> Budget {
    let path = repo_root().join("unsafe-budget.toml");
    let text =
        fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    toml::from_str(&text)
        .unwrap_or_else(|error| panic!("{}: failed to parse: {error}", path.display()))
}

fn load_registry() -> Registry {
    let path = repo_root().join("features.toml");
    let text =
        fs::read_to_string(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    toml::from_str(&text)
        .unwrap_or_else(|error| panic!("{}: failed to parse: {error}", path.display()))
}

fn push_blanks(out: &mut String, chars: &[char], start: usize, end: usize) {
    for &character in &chars[start..end] {
        if character == '\n' {
            out.push('\n');
        } else {
            out.push(' ');
        }
    }
}

fn raw_literal_end(chars: &[char], start: usize) -> Option<usize> {
    let mut cursor = if chars.get(start) == Some(&'r') {
        start + 1
    } else if matches!(chars.get(start), Some('b' | 'c')) && chars.get(start + 1) == Some(&'r') {
        start + 2
    } else {
        return None;
    };

    let hash_start = cursor;
    while chars.get(cursor) == Some(&'#') {
        cursor += 1;
    }
    let hashes = cursor - hash_start;
    if chars.get(cursor) != Some(&'"') {
        return None;
    }
    cursor += 1;

    while cursor < chars.len() {
        if chars[cursor] == '"'
            && (0..hashes).all(|offset| chars.get(cursor + 1 + offset) == Some(&'#'))
        {
            return Some(cursor + 1 + hashes);
        }
        cursor += 1;
    }
    Some(chars.len())
}

fn quoted_literal_end(chars: &[char], quote: usize) -> usize {
    let mut cursor = quote + 1;
    while cursor < chars.len() {
        match chars[cursor] {
            '\\' => cursor = (cursor + 2).min(chars.len()),
            '"' => return cursor + 1,
            _ => cursor += 1,
        }
    }
    chars.len()
}

fn char_literal_end(chars: &[char], quote: usize) -> Option<usize> {
    let mut cursor = quote + 1;
    let character = *chars.get(cursor)?;
    if character == '\n' || character == '\r' || character == '\'' {
        return None;
    }

    if character == '\\' {
        cursor += 1;
        match chars.get(cursor).copied()? {
            'u' if chars.get(cursor + 1) == Some(&'{') => {
                cursor += 2;
                while cursor < chars.len() && chars[cursor] != '}' {
                    cursor += 1;
                }
                if chars.get(cursor) != Some(&'}') {
                    return None;
                }
                cursor += 1;
            }
            'x' => {
                cursor += 3;
                if cursor > chars.len() {
                    return None;
                }
            }
            _ => cursor += 1,
        }
    } else {
        cursor += 1;
    }

    (chars.get(cursor) == Some(&'\'')).then_some(cursor + 1)
}

/// Replaces comments and Rust string, byte-string, C-string, and character
/// literals with whitespace while preserving line breaks and all code tokens.
fn strip_comments_and_literals(source: &str) -> String {
    let chars: Vec<char> = source.chars().collect();
    let mut out = String::with_capacity(source.len());
    let mut cursor = 0;

    while cursor < chars.len() {
        if chars[cursor] == '/' && chars.get(cursor + 1) == Some(&'/') {
            let start = cursor;
            cursor += 2;
            while cursor < chars.len() && chars[cursor] != '\n' {
                cursor += 1;
            }
            push_blanks(&mut out, &chars, start, cursor);
            continue;
        }

        if chars[cursor] == '/' && chars.get(cursor + 1) == Some(&'*') {
            let start = cursor;
            cursor += 2;
            let mut depth = 1_usize;
            while cursor < chars.len() && depth > 0 {
                if chars[cursor] == '/' && chars.get(cursor + 1) == Some(&'*') {
                    depth += 1;
                    cursor += 2;
                } else if chars[cursor] == '*' && chars.get(cursor + 1) == Some(&'/') {
                    depth -= 1;
                    cursor += 2;
                } else {
                    cursor += 1;
                }
            }
            push_blanks(&mut out, &chars, start, cursor);
            continue;
        }

        if let Some(end) = raw_literal_end(&chars, cursor) {
            push_blanks(&mut out, &chars, cursor, end);
            cursor = end;
            continue;
        }

        if matches!(chars[cursor], 'b' | 'c') && chars.get(cursor + 1) == Some(&'"') {
            let end = quoted_literal_end(&chars, cursor + 1);
            push_blanks(&mut out, &chars, cursor, end);
            cursor = end;
            continue;
        }

        if chars[cursor] == '"' {
            let end = quoted_literal_end(&chars, cursor);
            push_blanks(&mut out, &chars, cursor, end);
            cursor = end;
            continue;
        }

        if chars[cursor] == 'b'
            && chars.get(cursor + 1) == Some(&'\'')
            && let Some(end) = char_literal_end(&chars, cursor + 1)
        {
            push_blanks(&mut out, &chars, cursor, end);
            cursor = end;
            continue;
        }

        if chars[cursor] == '\''
            && let Some(end) = char_literal_end(&chars, cursor)
        {
            push_blanks(&mut out, &chars, cursor, end);
            cursor = end;
            continue;
        }

        out.push(chars[cursor]);
        cursor += 1;
    }

    out
}

fn is_identifier_character(character: char) -> bool {
    character == '_' || character.is_alphanumeric()
}

fn count_unsafe_tokens(source: &str) -> usize {
    let code = strip_comments_and_literals(source);
    code.match_indices("unsafe")
        .filter(|(index, _)| {
            let before = code[..*index].chars().next_back();
            let after = code[*index + "unsafe".len()..].chars().next();
            before.is_none_or(|character| !is_identifier_character(character))
                && after.is_none_or(|character| !is_identifier_character(character))
        })
        .count()
}

#[test]
fn every_crate_root_forbids_unsafe() {
    let budget = load_budget();
    let mut violations = Vec::new();

    for krate in first_party_crates() {
        let budget_for_crate = budget.budget.get(&krate.name).copied().unwrap_or(0);
        for root in crate_roots(&krate.dir) {
            let source = fs::read_to_string(&root)
                .unwrap_or_else(|error| panic!("{}: {error}", root.display()));
            let code = strip_comments_and_literals(&source);
            let has_forbid = has_crate_attribute(&code, "#![forbid(unsafe_code)]");
            let has_deny = has_crate_attribute(&code, "#![deny(unsafe_code)]");
            // Integration tests, examples and benches are crates of their own
            // that never need the budget, so they forbid unsafe even in a
            // budgeted crate; only the library, binaries and build script may
            // carry `deny` instead.
            let allowed = if is_test_example_or_bench(&krate.dir, &root) {
                0
            } else {
                budget_for_crate
            };

            if allowed == 0 && !has_forbid {
                violations.push(format!(
                    "{} (crate {}): expected #![forbid(unsafe_code)]",
                    relative_path(&root),
                    krate.name
                ));
            } else if allowed > 0 {
                if !has_deny {
                    violations.push(format!(
                        "{} (crate {}): unsafe budget is {allowed}; expected #![deny(unsafe_code)]",
                        relative_path(&root),
                        krate.name
                    ));
                }
                if has_forbid {
                    violations.push(format!(
                        "{} (crate {}): unsafe budget is {allowed}; must not carry #![forbid(unsafe_code)]",
                        relative_path(&root),
                        krate.name
                    ));
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "crate-root unsafe lint violations:\n{}",
        violations.join("\n")
    );
}

fn lint_value<'a>(manifest: &'a toml::Value, group: &str, lint: &str) -> Option<&'a str> {
    manifest.get("lints")?.get(group)?.get(lint)?.as_str()
}

#[test]
fn budgeted_crates_carry_the_unsafe_lint_table() {
    let budget = load_budget();
    let mut violations = Vec::new();

    for krate in first_party_crates() {
        let manifest = read_toml(&krate.manifest);
        let allowed = budget.budget.get(&krate.name).copied().unwrap_or(0);
        let inherits_workspace = manifest
            .get("lints")
            .and_then(|lints| lints.get("workspace"))
            .and_then(toml::Value::as_bool)
            == Some(true);

        if allowed == 0 {
            if !inherits_workspace {
                violations.push(format!(
                    "{} (crate {}): budget is 0; expected [lints] workspace = true",
                    relative_path(&krate.manifest),
                    krate.name
                ));
            }
            continue;
        }

        if inherits_workspace {
            violations.push(format!(
                "{} (crate {}): budget is {allowed}; must not inherit workspace lints",
                relative_path(&krate.manifest),
                krate.name
            ));
        }

        for (group, lint) in [
            ("rust", "unsafe_code"),
            ("rust", "unsafe_op_in_unsafe_fn"),
            ("clippy", "undocumented_unsafe_blocks"),
            ("clippy", "multiple_unsafe_ops_per_block"),
            ("clippy", "missing_safety_doc"),
        ] {
            if lint_value(&manifest, group, lint) != Some("deny") {
                violations.push(format!(
                    "{} (crate {}): budget is {allowed}; expected [lints.{group}] {lint} = \"deny\"",
                    relative_path(&krate.manifest),
                    krate.name
                ));
            }
        }
    }

    assert!(
        violations.is_empty(),
        "unsafe lint-table violations:\n{}",
        violations.join("\n")
    );
}

#[test]
fn no_unsafe_outside_budget() {
    let budget = load_budget();
    let mut violations = Vec::new();

    for krate in first_party_crates() {
        let allowed = budget.budget.get(&krate.name).copied().unwrap_or(0);
        let mut total = 0;
        let mut files_with_unsafe = Vec::new();

        for file in rust_files(&krate.dir) {
            let source = fs::read_to_string(&file)
                .unwrap_or_else(|error| panic!("{}: {error}", file.display()));
            let count = count_unsafe_tokens(&source);
            if count > 0 {
                total += count;
                files_with_unsafe
                    .push(format!("{}: {count} unsafe token(s)", relative_path(&file)));
            }
        }

        if allowed > 0 {
            eprintln!("unsafe budget {}: {total}/{allowed}", krate.name);
        }
        if total > allowed {
            violations.push(format!(
                "crate {}: found {total} unsafe token(s), budget is {allowed}",
                krate.name
            ));
            violations.extend(files_with_unsafe);
        }
    }

    assert!(
        violations.is_empty(),
        "unsafe budget violations:\n{}",
        violations.join("\n")
    );
}

#[test]
fn budget_names_only_existing_crates() {
    let budget = load_budget();
    let crate_names: BTreeSet<String> = first_party_crates()
        .into_iter()
        .map(|krate| krate.name)
        .collect();
    let stale: Vec<String> = budget
        .budget
        .keys()
        .filter(|name| !crate_names.contains(*name))
        .cloned()
        .collect();

    assert!(
        stale.is_empty(),
        "unsafe-budget.toml names crates that do not exist under crates/ or apps/:\n{}",
        stale.join("\n")
    );
}

#[test]
fn unsafe_scanner_ignores_comments_strings_and_chars() {
    let cases = [
        ("line comment", "// unsafe\nfn safe() {}", 0),
        (
            "nested block comments",
            "/* unsafe /* unsafe */ unsafe */ fn safe() {}",
            0,
        ),
        (
            "plain string",
            r#"let value = "unsafe \" still unsafe";"#,
            0,
        ),
        (
            "raw string without hashes",
            r##"let value = r"unsafe";"##,
            0,
        ),
        (
            "raw string with one hash",
            r###"let value = r#"a " and unsafe"#;"###,
            0,
        ),
        (
            "raw string with two hashes",
            r####"let value = r##"a "# and unsafe"##;"####,
            0,
        ),
        ("byte string", r#"let value = b"unsafe";"#, 0),
        (
            "raw byte string",
            r###"let value = br#"a " and unsafe"#;"###,
            0,
        ),
        ("C string", r#"let value = c"unsafe";"#, 0),
        ("double-quote char", r#"let value = '"';"#, 0),
        ("escaped quote char", r"let value = '\'';", 0),
        ("escaped slash char", r"let value = '\\';", 0),
        ("Unicode char", r"let value = '\u{1F600}';", 0),
        (
            "lifetimes and labels",
            "fn f<'a>(value: &'static str) { 'outer: loop { unsafe{} break 'outer; } }",
            1,
        ),
        ("identifier boundaries", "unsafe_code my_unsafe unsafely", 0),
        (
            "unsafe token forms",
            "unsafe{} unsafe fn f() {} (unsafe)",
            3,
        ),
        ("unsafe lint attribute", "#![forbid(unsafe_code)]", 0),
    ];

    for (description, source, expected) in cases {
        assert_eq!(
            count_unsafe_tokens(source),
            expected,
            "scanner failed for {description}: {source}"
        );
    }
}

fn split_test_reference(reference: &str) -> Option<(&str, &str)> {
    let mut parts = reference.split("::");
    let crate_name = parts.next()?;
    let test_name = parts.next()?;
    (!crate_name.is_empty() && !test_name.is_empty() && parts.next().is_none())
        .then_some((crate_name, test_name))
}

/// The milestones of docs/ARCHITECTURE.md, as features.toml's header lists them.
const MILESTONES: [&str; 7] = ["M0", "M1", "M2", "M3", "M4", "M5", "M6"];

/// The format rules features.toml's header promises. Whether a named test
/// exists is .github/scripts/check_feature_tests.py's question, put to Cargo.
fn registry_violations(registry: &Registry) -> Vec<String> {
    let mut violations = Vec::new();
    let mut seen = BTreeSet::new();

    for feature in &registry.feature {
        if feature.id.trim().is_empty() {
            violations.push("features.toml: feature id must not be empty".to_owned());
        } else if !seen.insert(feature.id.as_str()) {
            violations.push(format!(
                "features.toml: feature id '{}' appears more than once",
                feature.id
            ));
        }
        if !MILESTONES.contains(&feature.milestone.as_str()) {
            violations.push(format!(
                "features.toml: feature '{}': milestone '{}' must be one of M0 to M6",
                feature.id, feature.milestone
            ));
        }
        if feature.kind.trim().is_empty() {
            violations.push(format!(
                "features.toml: feature '{}': kind must not be empty",
                feature.id
            ));
        }
        if !matches!(
            feature.status.as_str(),
            "planned" | "partial" | "implemented"
        ) {
            violations.push(format!(
                "features.toml: feature '{}': status '{}' must be planned, partial, or implemented",
                feature.id, feature.status
            ));
        }
        if feature.status == "implemented" {
            if feature.tests.is_empty() {
                violations.push(format!(
                    "features.toml: feature '{}': status is implemented but tests is empty",
                    feature.id
                ));
            }
            for reference in &feature.tests {
                if split_test_reference(reference).is_none() {
                    violations.push(format!(
                        "features.toml: feature '{}': test '{}' must have the form crate-name::test_fn",
                        feature.id, reference
                    ));
                }
            }
        }
    }
    violations
}

#[test]
fn features_registry_is_well_formed() {
    let violations = registry_violations(&load_registry());
    assert!(
        violations.is_empty(),
        "feature registry format violations:\n{}",
        violations.join("\n")
    );
}

#[test]
fn registry_violations_name_a_repeated_id_and_an_unknown_milestone() {
    // audit 2026-12 A54: the header promised both checks before they existed.
    let registry: Registry = toml::from_str(
        r#"
        [[feature]]
        id = "a"
        kind = "app"
        milestone = "M6"
        status = "planned"
        tests = []

        [[feature]]
        id = "a"
        kind = "app"
        milestone = "M7"
        status = "planned"
        tests = []
        "#,
    )
    .unwrap();
    assert_eq!(
        registry_violations(&registry),
        [
            "features.toml: feature id 'a' appears more than once",
            "features.toml: feature 'a': milestone 'M7' must be one of M0 to M6",
        ]
    );
}

/// The `#[test]` functions under a crate's directory, ignored ones included.
fn test_functions(dir: &Path) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for file in rust_files(dir) {
        let source = fs::read_to_string(&file)
            .unwrap_or_else(|error| panic!("{}: {error}", relative_path(&file)));
        let code = strip_comments_and_literals(&source);
        for (index, _) in code.match_indices("#[test]") {
            let Some((_, rest)) = code[index..].split_once("fn ") else {
                continue;
            };
            let name: String = rest
                .chars()
                .take_while(|&character| is_identifier_character(character))
                .collect();
            names.insert(name);
        }
    }
    names
}

/// The statuses docs/DEVIATIONS.md defines above its first table.
const LEDGER_STATUSES: [&str; 5] = ["계획", "적용", "보류", "닫힘", "철회"];

/// A row's evidence is a code span: `crate::test`, `crate::{one,other}` or
/// `crate::module::test`. A span whose last segment is a type names no test.
/// A test named without its crate, or under a crate that does not exist,
/// would leave the check unnoticed, so both are violations.
fn ledger_violations(ledger: &str, tests: &BTreeMap<String, BTreeSet<String>>) -> Vec<String> {
    let mut violations = Vec::new();
    for line in ledger.lines() {
        let mut cells = line.trim().split('|').map(str::trim);
        let Some(id) = cells.nth(1).filter(|id| {
            id.starts_with(|first: char| first.is_ascii_uppercase())
                && id[1..].starts_with(|second: char| second.is_ascii_digit())
        }) else {
            continue;
        };
        let status = cells.nth_back(1).unwrap_or_default();
        if !LEDGER_STATUSES.contains(&status) {
            violations.push(format!("{id}: status '{status}' is not one of the five"));
        }
        for span in line.split('`').skip(1).step_by(2) {
            let Some((name, path)) = span.split_once("::") else {
                if tests.values().any(|known| known.contains(span)) {
                    violations.push(format!("{id}: test {span} is named without its crate"));
                }
                continue;
            };
            let Some(known) = tests.get(name) else {
                if name.starts_with("secs-") || name.starts_with("secs2r") {
                    violations.push(format!("{id}: no crate {name}"));
                }
                continue;
            };
            let group = path
                .strip_prefix('{')
                .and_then(|path| path.strip_suffix('}'));
            let last = path.rsplit("::").next().unwrap_or(path);
            for test in group.unwrap_or(last).split(',').map(str::trim) {
                if !test.starts_with(|first: char| first.is_ascii_uppercase())
                    && !known.contains(test)
                {
                    violations.push(format!("{id}: no test {name}::{test}"));
                }
            }
        }
    }
    violations
}

#[test]
fn deviation_ledger_names_existing_tests_and_defined_statuses() {
    let tests = first_party_crates()
        .into_iter()
        .map(|krate| (krate.name, test_functions(&krate.dir)))
        .collect();
    let ledger = fs::read_to_string(repo_root().join("docs/DEVIATIONS.md")).unwrap();
    let violations = ledger_violations(&ledger, &tests);
    assert!(
        violations.is_empty(),
        "docs/DEVIATIONS.md:\n{}",
        violations.join("\n")
    );
}

#[test]
fn ledger_violations_read_groups_paths_and_statuses() {
    let tests = BTreeMap::from([(
        "secs-x".to_owned(),
        BTreeSet::from(["one".to_owned(), "two".to_owned()]),
    )]);
    let ledger = "\
| 번호 | 업스트림 동작 | 바꾸는 동작 | 출처 | 상태 |
|---|---|---|---|---|
| D1 | `a::b` | `secs-x::{one,gone}` | `a.py:1` | 적용 |
| F2 | | `secs-x::inner::two`, `secs-x::inner::lost` | | 계획 |
| U3 | | `secs-x::inner::Type`, `other::missing` | | 구현(P1) |
| U4 | | `secs-y::one`, `secs2r-y::one`, `two`, `three` | | 적용 |
";
    assert_eq!(
        ledger_violations(ledger, &tests),
        [
            "D1: no test secs-x::gone",
            "F2: no test secs-x::lost",
            "U3: status '구현(P1)' is not one of the five",
            "U4: no crate secs-y",
            "U4: no crate secs2r-y",
            "U4: test two is named without its crate",
        ]
    );
}

fn has_identifier_boundaries(code: &str, start: usize, length: usize) -> bool {
    let bytes = code.as_bytes();
    let before_ok =
        start == 0 || !bytes[start - 1].is_ascii_alphanumeric() && bytes[start - 1] != b'_';
    let end = start + length;
    let after_ok = end == bytes.len() || !bytes[end].is_ascii_alphanumeric() && bytes[end] != b'_';
    before_ok && after_ok
}

fn workspace_dependency_packages() -> BTreeMap<String, String> {
    let manifest = read_toml(&repo_root().join("Cargo.toml"));
    manifest
        .get("workspace")
        .and_then(|workspace| workspace.get("dependencies"))
        .and_then(toml::Value::as_table)
        .into_iter()
        .flatten()
        .map(|(alias, specification)| {
            let package = specification
                .as_table()
                .and_then(|table| table.get("package"))
                .and_then(toml::Value::as_str)
                .unwrap_or(alias)
                .to_owned();
            (alias.clone(), package)
        })
        .collect()
}

fn dependency_package(
    alias: &str,
    specification: &toml::Value,
    workspace_packages: &BTreeMap<String, String>,
) -> String {
    let Some(table) = specification.as_table() else {
        return alias.to_owned();
    };
    if let Some(package) = table.get("package").and_then(toml::Value::as_str) {
        return package.to_owned();
    }
    if table.get("workspace").and_then(toml::Value::as_bool) == Some(true) {
        return workspace_packages
            .get(alias)
            .cloned()
            .unwrap_or_else(|| alias.to_owned());
    }
    alias.to_owned()
}

/// OS-facing packages. Only the isolation crate may name them, so every other
/// crate builds and tests on any OS without audio hardware (docs/adr/0002).
const OS_PACKAGES: [&str; 17] = [
    "windows-registry",
    "windows-service",
    "win-custody",
    "notify",
    "runas",
    "windows",
    "windows-sys",
    "windows-core",
    "wasapi",
    "cpal",
    "libc",
    "nix",
    "sysinfo",
    "keepawake",
    "thread-priority",
    "audio_thread_priority",
    "coreaudio-rs",
];
const ISOLATION_CRATE: &str = "secs-sys";

fn check_dependency_table(
    krate: &FirstPartyCrate,
    section: &str,
    dependencies: &toml::Table,
    workspace_packages: &BTreeMap<String, String>,
    violations: &mut Vec<String>,
) {
    for (alias, specification) in dependencies {
        let package = dependency_package(alias, specification, workspace_packages);
        if ["libloading", "cudarc"].contains(&package.as_str()) && krate.name != "secs-cuda-sys" {
            violations.push(format!(
                "{} (crate {}): GPU native loader package '{}' belongs in secs-cuda-sys (ADR 0008)",
                relative_path(&krate.manifest),
                krate.name,
                package
            ));
        }
        if package == "secs-cuda-sys" && krate.name != "secs-gpu" {
            violations.push(format!(
                "{} (crate {}): only secs-gpu may depend on secs-cuda-sys (ADR 0008)",
                relative_path(&krate.manifest),
                krate.name
            ));
        }
        if OS_PACKAGES.contains(&package.as_str()) && krate.name != ISOLATION_CRATE {
            violations.push(format!(
                "{} (crate {}, [{section}] dependency '{}'): package '{}' may only be used by {ISOLATION_CRATE}",
                relative_path(&krate.manifest),
                krate.name,
                alias,
                package
            ));
        }
        if package == ISOLATION_CRATE && !krate.is_app {
            violations.push(format!(
                "{} (crate {}, [{section}] dependency '{}'): only crates under apps/ may depend on {ISOLATION_CRATE}",
                relative_path(&krate.manifest),
                krate.name,
                alias
            ));
        }
    }
}

/// The workspace crates each crate builds against: `[dependencies]` on every
/// platform and with every feature, without dev and build dependencies.
fn first_party_dependencies() -> BTreeMap<String, BTreeSet<String>> {
    let workspace_packages = workspace_dependency_packages();
    let crates = first_party_crates();
    let names: BTreeSet<_> = crates.iter().map(|krate| krate.name.as_str()).collect();
    crates
        .iter()
        .map(|krate| {
            let manifest = read_toml(&krate.manifest);
            let targets = manifest
                .get("target")
                .and_then(toml::Value::as_table)
                .into_iter()
                .flat_map(toml::Table::values);
            let dependencies = std::iter::once(&manifest)
                .chain(targets)
                .filter_map(|section| section.get("dependencies")?.as_table())
                .flatten()
                .map(|(alias, specification)| {
                    dependency_package(alias, specification, &workspace_packages)
                })
                .filter(|package| names.contains(package.as_str()))
                .collect();
            (krate.name.clone(), dependencies)
        })
        .collect()
}

#[test]
fn architecture_dependency_list_matches_the_manifests() {
    let document = fs::read_to_string(repo_root().join("docs/ARCHITECTURE.md")).unwrap();
    let documented: BTreeMap<String, BTreeSet<String>> = document
        .lines()
        .skip_while(|line| line.trim_end() != "```deps")
        .skip(1)
        .take_while(|line| line.trim_end() != "```")
        .map(|line| {
            let (name, dependencies) = line
                .split_once(':')
                .unwrap_or_else(|| panic!("the deps list needs `crate: dependency, ...`: {line}"));
            let dependencies = dependencies
                .split(',')
                .map(str::trim)
                .filter(|dependency| !dependency.is_empty())
                .map(str::to_owned)
                .collect();
            (name.trim().to_owned(), dependencies)
        })
        .collect();
    let line = |name: &str, dependencies: Option<&BTreeSet<String>>| {
        dependencies.map(|dependencies| {
            let dependencies: Vec<_> = dependencies.iter().map(String::as_str).collect();
            format!("{name}: {}", dependencies.join(", "))
        })
    };
    let actual = first_party_dependencies();
    let mut differences = Vec::new();
    for name in documented
        .keys()
        .chain(actual.keys())
        .collect::<BTreeSet<_>>()
    {
        let (listed, built) = (documented.get(name), actual.get(name));
        if listed != built {
            differences.push(format!(
                "listed   {}\nmanifest {}",
                line(name, listed).unwrap_or_else(|| "nothing".to_owned()),
                line(name, built).unwrap_or_else(|| "nothing".to_owned()),
            ));
        }
    }
    assert!(
        differences.is_empty(),
        "the ```deps list of docs/ARCHITECTURE.md differs from the manifests:\n{}",
        differences.join("\n")
    );
}

#[test]
fn gpu_native_dependencies_stay_in_isolation() {
    let packages = BTreeMap::new();
    for (name, dependency, permitted) in [
        ("secs-cuda-sys", "libloading", true),
        ("secs-gpu", "secs-cuda-sys", true),
        ("secs-engine", "secs-cuda-sys", false),
        ("secs2r", "secs-cuda-sys", false),
        ("secs-gpu", "libloading", false),
        ("secs-engine", "cudarc", false),
    ] {
        let krate = FirstPartyCrate {
            name: name.into(),
            dir: repo_root().join("crates").join(name),
            manifest: repo_root().join("crates").join(name).join("Cargo.toml"),
            is_app: name == "secs2r",
        };
        // A renamed dependency must not evade the package boundary.
        let table: toml::Table = toml::from_str(&format!(
            "renamed = {{ package = \"{dependency}\", version = \"1\" }}"
        ))
        .unwrap();
        let mut violations = Vec::new();
        check_dependency_table(&krate, "dependencies", &table, &packages, &mut violations);
        assert_eq!(violations.is_empty(), permitted, "{name} -> {dependency}");
    }
}

/// Whether the manifest's `include` list packages `path`. The published crates
/// use exact names and `folder/**`; another pattern needs a rule here first.
fn packaged(include: &[String], path: &str) -> bool {
    include.iter().any(|pattern| {
        let folder = pattern.strip_suffix("**");
        assert!(
            !folder.unwrap_or(pattern).contains(['*', '?', '[', '!']),
            "include pattern {pattern:?} is not understood by this gate"
        );
        folder.map_or(pattern == path, |folder| path.starts_with(folder))
    })
}

#[test]
fn included_paths_reads_every_form_and_reports_what_it_cannot() {
    let source = r##"
const A: &str = include_str!("data/a.txt");
const B: &[u8] = include_bytes!(
    "../b.bin",
);
let c = serde_json::from_str(include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../oracle/c.json"
)));
include!(concat!(env!("OUT_DIR"), "/d.rs"));
#[path = "tests/e.rs"]
mod e;
// include_str!("comment.txt")
let f = my_include!("not/the/macro");
let g = include_str!(PATH);
"##;
    let path = |path: &str| Some(path.to_owned());
    assert_eq!(
        included_paths(source),
        [
            (2, path("data/a.txt")),
            (3, path("../b.bin")),
            (6, path("$CARGO_MANIFEST_DIR/../../oracle/c.json")),
            (10, None),
            (11, path("tests/e.rs")),
            (15, None),
        ]
    );
}

#[test]
fn packaged_follows_the_include_list_not_the_crate_folder() {
    let include = ["Cargo.toml", "src/**"].map(str::to_owned);
    assert!(packaged(&include, "Cargo.toml"));
    assert!(packaged(&include, "src/tests/data.bin"));
    assert!(!packaged(&include, "tests/data/minimal.liveproject"));
}

#[test]
fn named_files_follows_a_source_outside_src() {
    // A `#[path]` file travels with the package, so what it reads counts too.
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("named_files");
    for (path, text) in [
        (
            "src/lib.rs",
            "#[path = \"../examples/case.rs\"]\nmod case;\ninclude_str!(PATH);\n",
        ),
        (
            "examples/case.rs",
            "include_str!(\"../data.txt\");\ninclude_str!(\"../../named_files_outside.txt\");\n",
        ),
        ("examples/unnamed.rs", "include_str!(\"missing.txt\");\n"),
        ("data.txt", ""),
        ("../named_files_outside.txt", ""),
    ] {
        let path = dir.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    let found: Vec<_> = common::named_files(&dir)
        .into_iter()
        .map(|(place, file)| (place, file.ok()))
        .collect();
    let inside = |file: &str| Some(Some(file.to_owned()));
    let place = str::to_owned;
    assert_eq!(
        found,
        [
            (
                place("src/lib.rs:1 (../examples/case.rs)"),
                inside("examples/case.rs")
            ),
            (place("src/lib.rs:3"), None),
            (
                place("examples/case.rs:1 (../data.txt)"),
                inside("data.txt")
            ),
            (
                place("examples/case.rs:2 (../../named_files_outside.txt)"),
                Some(None)
            ),
        ]
    );
}

#[test]
fn published_crate_sources_read_nothing_outside_the_crate() {
    let mut violations = Vec::new();
    let workspace = read_toml(&repo_root().join("Cargo.toml"));

    for krate in first_party_crates() {
        let manifest = read_toml(&krate.manifest);
        if !common::publishes(&manifest, &workspace) {
            continue;
        }
        let include: Vec<_> = manifest["package"]["include"]
            .as_array()
            .unwrap_or_else(|| panic!("{}: package.include", krate.name))
            .iter()
            .map(|pattern| pattern.as_str().expect("include pattern").to_owned())
            .collect();

        for (place, file) in common::named_files(&krate.dir) {
            let problem = match file {
                Err(error) => error,
                Ok(Some(inside)) if packaged(&include, &inside) => continue,
                Ok(_) => "not in the package".to_owned(),
            };
            violations.push(format!("{}: {place}: {problem}", krate.name));
        }
    }

    assert!(
        violations.is_empty(),
        "published crate sources may read only files their package holds:\n{}",
        violations.join("\n")
    );
}

#[test]
fn os_code_stays_in_secs_sys() {
    const DEPENDENCY_SECTIONS: [&str; 3] =
        ["dependencies", "dev-dependencies", "build-dependencies"];

    let workspace_packages = workspace_dependency_packages();
    let mut violations = Vec::new();

    for krate in first_party_crates() {
        let manifest = read_toml(&krate.manifest);
        for section in DEPENDENCY_SECTIONS {
            if let Some(dependencies) = manifest.get(section).and_then(toml::Value::as_table) {
                check_dependency_table(
                    &krate,
                    section,
                    dependencies,
                    &workspace_packages,
                    &mut violations,
                );
            }
        }

        if let Some(targets) = manifest.get("target").and_then(toml::Value::as_table) {
            for (target, target_manifest) in targets {
                for section in DEPENDENCY_SECTIONS {
                    if let Some(dependencies) =
                        target_manifest.get(section).and_then(toml::Value::as_table)
                    {
                        check_dependency_table(
                            &krate,
                            &format!("target.'{target}'.{section}"),
                            dependencies,
                            &workspace_packages,
                            &mut violations,
                        );
                    }
                }
            }
        }
    }

    assert!(
        violations.is_empty(),
        "OS dependency policy violations:\n{}",
        violations.join("\n")
    );
}

/// faer's `std` feature brings private-gemm-x86, whose generated assembly
/// kernels leave the upper AVX state dirty (no `vzeroupper`); every later SSE
/// instruction then stalls. Impulcifer measured its PEQ residual 8x slower
/// after one SVD. faer stays without `std` wherever the workspace uses it.
#[test]
fn no_assembly_kernels_that_leave_avx_state_dirty() {
    let lock = fs::read_to_string(repo_root().join("Cargo.lock")).expect("Cargo.lock");
    assert!(
        !lock.contains("name = \"private-gemm-x86\""),
        "private-gemm-x86 is in Cargo.lock; keep faer's `std` feature off"
    );
    let workspace = read_toml(&repo_root().join("Cargo.toml"));
    let Some(faer) = workspace
        .get("workspace")
        .and_then(|workspace| workspace.get("dependencies"))
        .and_then(|dependencies| dependencies.get("faer"))
    else {
        return;
    };
    assert_eq!(
        faer.get("default-features").and_then(toml::Value::as_bool),
        Some(false),
        "faer must be declared with default-features = false"
    );
    let features = faer
        .get("features")
        .and_then(toml::Value::as_array)
        .cloned()
        .unwrap_or_default();
    assert!(
        features
            .iter()
            .all(|feature| feature.as_str() != Some("std")),
        "faer's `std` feature pulls in private-gemm-x86"
    );
}

/// The one file that constructs a process command. Its `hidden_command` keeps
/// a console program from opening a window over the GUI apps, a flag no test
/// can read back from a `Command` (audit #266 TD-296).
const SUBPROCESS_FILE: &str = "crates/secs-sys/src/process.rs";

/// ADR 0018's elevation boundary: it starts the host through `runas::Command`,
/// and nothing else.
const ELEVATION_FILE: &str = "crates/secs-sys/src/host.rs";

fn contains_command_constructor(source: &str) -> bool {
    source.match_indices("Command").any(|(index, _)| {
        let boundary = source[..index]
            .chars()
            .next_back()
            .is_none_or(|character| !is_identifier_character(character));
        let rest = source[index + "Command".len()..].trim_start();
        boundary
            && rest.strip_prefix("::").is_some_and(|rest| {
                rest.trim_start()
                    .strip_prefix("new")
                    .is_some_and(|rest| rest.trim_start().starts_with('('))
            })
    })
}

fn is_command_ident(text: &str) -> bool {
    text.strip_prefix("Command").is_some_and(|after| {
        !after.starts_with(|character: char| is_identifier_character(character))
    })
}

/// `process::Command`, `process::{Command as X, ..}`, `process::{self, Command}`:
/// every way a path names the `Command` type of the `process` module.
fn names_process_command(code: &str) -> bool {
    code.match_indices("process::").any(|(index, _)| {
        let rest = code[index + "process::".len()..].trim_start();
        if let Some(group) = rest.strip_prefix('{') {
            let inner = group.split('}').next().unwrap_or("");
            inner.split(',').any(|item| is_command_ident(item.trim()))
        } else {
            is_command_ident(rest)
        }
    })
}

/// `process as alias` anywhere (`use std::{process as p}` hides both
/// `std::process` and `process::`, so the alias itself is the violation).
fn aliases_process(code: &str) -> bool {
    code.match_indices("process").any(|(index, _)| {
        has_identifier_boundaries(code, index, "process".len())
            && code[index + "process".len()..]
                .trim_start()
                .strip_prefix("as")
                .is_some_and(|rest| rest.starts_with(|character: char| character.is_whitespace()))
    })
}

/// A file spawns processes when it names `process::Command` at all (directly,
/// through `use ... as Alias` or a `type` alias), imports `std::process::*`,
/// or reaches `std::process` and constructs something literally called
/// `Command`. clap's `Command::new("secs2r")` never reaches `std::process`.
fn forbidden_subprocess(relative: &str, source: &str) -> bool {
    if relative == SUBPROCESS_FILE {
        return false;
    }
    let elevated;
    let source = if relative == ELEVATION_FILE {
        elevated = source.replace("runas::Command", "");
        &elevated
    } else {
        source
    };
    let code = strip_comments_and_literals(source);
    if names_process_command(&code) || code.contains("std::process::*") || aliases_process(&code) {
        return true;
    }
    code.contains("std::process")
        && (contains_command_constructor(&code) || contains_command_constructor(source))
}

#[test]
fn no_shell_subprocesses() {
    let mut violations = Vec::new();
    for krate in first_party_crates() {
        for file in rust_files(&krate.dir.join("src")) {
            let relative = relative_path(&file);
            let source = fs::read_to_string(&file)
                .unwrap_or_else(|error| panic!("{}: {error}", file.display()));
            if forbidden_subprocess(&relative, &source) {
                violations.push(relative);
            }
        }
    }
    assert!(
        violations.is_empty(),
        "process spawning outside {SUBPROCESS_FILE}:\n{}",
        violations.join("\n")
    );
}

#[test]
fn subprocess_scanner_checks_code_raw_text_and_exact_allowlist() {
    let service = "crates/secs-service/src/lib.rs";
    for source in [
        "std::process::Command::new(\"cmd.exe\")",
        "use std::process::Command;\nCommand \n :: new \t (\"date\")",
        "use std::process;\nprocess::Command/* split */::new(\"date\")",
        "use std::process::Command;\n// Command::new(\"cmd.exe\")",
        "use std::process::Command as Shell;\nShell::new(\"cmd.exe\")",
        "type Launcher = std::process::Command;\nLauncher::new(\"cmd.exe\")",
        "use std::process::{Command as Sh, Stdio};\nSh::new(\"sh\")",
        "use std::process::*;\nCommand::new(\"date\")",
        "use std::process as p;\np::Command::new(\"uname\")",
        "use std::{process as p};\np::Command::new(\"sh\").spawn()",
        "use std::{fs, process as run};\nrun::Command::new(\"sh\")",
    ] {
        assert!(forbidden_subprocess(service, source), "{source}");
        assert!(!forbidden_subprocess(SUBPROCESS_FILE, source));
        for impostor in [
            ELEVATION_FILE,
            "crates/secs-sys/src/rew.rs",
            "crates/secs-service/src/launch.rs",
            "apps/secs-rew/src/launch.rs",
            "crates/secs-rew/src/nested/launch.rs",
        ] {
            assert!(
                forbidden_subprocess(impostor, source),
                "{impostor}: {source}"
            );
        }
    }
    for source in [
        "std::process::exit(1)",
        "use std::process::Stdio;\ncommand()",
        "use clap::{Arg, Command};\nlet c = Command::new(\"secs2r\");",
    ] {
        assert!(!forbidden_subprocess(service, source), "{source}");
    }
    let elevation = "use std::process::Stdio;\nrunas::Command::new(executable)";
    assert!(!forbidden_subprocess(ELEVATION_FILE, elevation));
    assert!(forbidden_subprocess(service, elevation));
}

/// Every IPC method the screen can call is a registered feature `ipc.<method>`.
#[test]
fn ipc_methods_are_registered() {
    let registry = load_registry();
    let ids: BTreeSet<&str> = registry
        .feature
        .iter()
        .map(|feature| feature.id.as_str())
        .collect();
    let missing: Vec<String> = secs_types::ipc::Request::METHODS
        .iter()
        .map(|method| format!("ipc.{method}"))
        .filter(|id| !ids.contains(id.as_str()))
        .collect();
    assert!(
        missing.is_empty(),
        "IPC methods missing from features.toml:\n{}",
        missing.join("\n")
    );
}

/// The upstream Python tree is the oracle and is never edited in place
/// (docs/adr/0001); the paths below must exist so the CI check has something
/// to compare.
#[test]
fn upstream_tree_is_present() {
    let root = repo_root();
    for path in [
        "src/secs/correction_engine.py",
        "tests",
        "tools",
        "UPSTREAM.toml",
    ] {
        assert!(root.join(path).exists(), "{path} is missing");
    }
    let upstream = read_toml(&root.join("UPSTREAM.toml"));
    let commit = upstream
        .get("upstream")
        .and_then(|table| table.get("commit"))
        .and_then(toml::Value::as_str)
        .unwrap_or_default();
    assert!(
        commit.len() == 40
            && commit
                .chars()
                .all(|character| character.is_ascii_hexdigit()),
        "UPSTREAM.toml: upstream.commit must be a full commit hash, got '{commit}'"
    );
}

#[test]
fn crate_attribute_must_precede_every_block() {
    assert!(has_crate_attribute(
        "#![forbid(unsafe_code)]\nmod m { fn f() {} }",
        "#![forbid(unsafe_code)]"
    ));
    assert!(!has_crate_attribute(
        "mod isolated {\n    #![forbid(unsafe_code)]\n}\nfn f() {}",
        "#![forbid(unsafe_code)]"
    ));
    assert!(!has_crate_attribute("fn f() {}", "#![forbid(unsafe_code)]"));
}

/// Cargo writes every example and binary of the workspace to one directory
/// (`target/<profile>/examples`, `target/<profile>`). Two targets with the
/// same name overwrite each other's outputs; on Windows the MSVC linker then
/// fails with unresolved externals (the 0.7.3 release run broke this way when
/// three crates each had an `examples/perf.rs`).
#[test]
fn example_and_binary_names_are_unique() {
    let mut examples: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut binaries: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for krate in first_party_crates() {
        let manifest = read_toml(&krate.manifest);
        let declared = |key: &str| -> Vec<String> {
            manifest
                .get(key)
                .and_then(toml::Value::as_array)
                .map(|targets| {
                    targets
                        .iter()
                        .filter_map(|t| t.get("name").and_then(toml::Value::as_str))
                        .map(str::to_owned)
                        .collect()
                })
                .unwrap_or_default()
        };
        let mut own_examples: BTreeSet<String> = declared("example").into_iter().collect();
        if let Ok(entries) = fs::read_dir(krate.dir.join("examples")) {
            for entry in entries.flatten() {
                let path = entry.path();
                let name = if path.extension().is_some_and(|e| e == "rs") {
                    path.file_stem()
                } else if path.join("main.rs").is_file() {
                    path.file_name()
                } else {
                    None
                };
                if let Some(name) = name {
                    own_examples.insert(name.to_string_lossy().into_owned());
                }
            }
        }
        for name in own_examples {
            examples.entry(name).or_default().push(krate.name.clone());
        }
        let mut own_binaries: BTreeSet<String> = declared("bin").into_iter().collect();
        if krate.dir.join("src/main.rs").is_file() && own_binaries.is_empty() {
            own_binaries.insert(krate.name.clone());
        }
        if let Ok(entries) = fs::read_dir(krate.dir.join("src/bin")) {
            for entry in entries.flatten() {
                if let Some(stem) = entry.path().file_stem() {
                    own_binaries.insert(stem.to_string_lossy().into_owned());
                }
            }
        }
        for name in own_binaries {
            binaries.entry(name).or_default().push(krate.name.clone());
        }
    }
    let clashes: Vec<String> = [("example", &examples), ("binary", &binaries)]
        .into_iter()
        .flat_map(|(kind, names)| {
            names
                .iter()
                .filter(|(_, owners)| owners.len() > 1)
                .map(move |(name, owners)| format!("{kind} `{name}` in {}", owners.join(", ")))
        })
        .collect();
    assert!(
        clashes.is_empty(),
        "target names must be unique across the workspace: {clashes:#?}"
    );
}
