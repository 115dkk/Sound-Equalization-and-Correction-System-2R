#!/usr/bin/env python3
"""Every test an implemented feature names must be one Cargo compiles and runs.

secs-policy checks only that a reference reads `crate-name::test_fn`. This
check asks Cargo for the real test list of each crate
(`cargo test -p <crate> --all-targets -- --list`) and fails when a referenced
test is not in it; a file that no module includes is never compiled. Run by
ci.yml after the tests are built, on each OS with ``--emit-listing``; its
feature-registry job judges the three listings together with ``--union``.

Without an option it judges this machine alone, for the check before a commit.
A test that a platform condition (``cfg(windows)`` and the like) leaves out
here is named and left to CI. Every other test Cargo does not list fails.
The pure functions are unit-tested in ``test_check_feature_tests.py``.
"""
from __future__ import annotations

import re
import subprocess
import sys
import tomllib
import argparse
import json
from collections import defaultdict
from pathlib import Path


def referenced_tests(registry: dict) -> dict[str, set[str]]:
    """crate -> test function names, for features marked implemented."""
    wanted: dict[str, set[str]] = defaultdict(set)
    for feature in registry.get("feature", []):
        if feature.get("status") != "implemented":
            continue
        for reference in feature.get("tests", []):
            crate, _, name = reference.partition("::")
            if crate and name:
                wanted[crate].add(name)
    return dict(wanted)


def listed_tests(terse_list: str) -> set[str]:
    """Function names from `--list --format terse` lines (`path::name: test`)."""
    names = set()
    for line in terse_list.splitlines():
        if line.endswith(": test"):
            path = line[: -len(": test")]
            names.add(path.rsplit("::", 1)[-1])
    return names


# These ignored tests run in the named CI job with ``--ignored``.
IGNORED_CI_TESTS = {
    "secs-filters::exported_configs_play_as_designed": "eqapo-playback",
    "secs-filters::reaper_plays_convolution_bundles_as_written": "reaper-playback",
    "secs-camilla::camilla_exports_play_as_designed": "camilla-playback",
    "secs-filters::generation_entry_plays_from_unrelated_working_directory_across_two_applies": "eqapo-playback",
    "secs-camilla::one_running_pipeline_switches_generation_firs_by_unique_paths": "camilla-playback",
}


# Features the workspace build turns on for a crate through another member
# (resolver 3 unifies them), which a lone ``cargo test -p`` would leave off:
# the public API crate's ``client`` feature comes from the Python binding,
# so its client tests run in CI's workspace run and must be listed with it.
CRATE_FEATURES = {
    "sound-equalization-and-correction-system-rust-api": ["--all-features"],
}


def list_command(crate: str, ignored_only: bool) -> list[str]:
    """The ``cargo test -- --list`` invocation for one crate."""
    command = ["cargo", "test", "--locked", "-q", "-p", crate, "--all-targets",
               *CRATE_FEATURES.get(crate, []),
               "--", "--list", "--format", "terse"]
    if ignored_only:
        command.append("--ignored")
    return command


def missing(wanted: dict[str, set[str]], listed: dict[str, set[str]],
            ignored: dict[str, set[str]]) -> list[str]:
    return sorted(
        f"{crate}::{name}"
        for crate, names in wanted.items()
        for name in names
        if name not in listed.get(crate, set())
        or (name in ignored.get(crate, set())
            and f"{crate}::{name}" not in IGNORED_CI_TESTS)
    )


# Comments and string literals are single tokens, so what they hold is never
# taken for code.
RUST_TOKEN = re.compile(
    r"""//[^\n]*|/\*.*?\*/"""
    r"""|b?r(?P<hashes>\#*)".*?"(?P=hashes)|"(?:\\.|[^"\\])*\""""
    r"""|'(?:\\.[^']*|[^\\'])'|\w+|[^\w\s]""", re.DOTALL)


def rust_tokens(text: str) -> list[str]:
    tokens = (match.group() for match in RUST_TOKEN.finditer(text))
    return [token for token in tokens if not token.startswith(("//", "/*"))]


def closing(tokens: list[str], start: int) -> int:
    """Index of the bracket that closes the one at ``start``."""
    depth = 0
    for index in range(start, len(tokens)):
        depth += (tokens[index] in "([{") - (tokens[index] in ")]}")
        if depth == 0:
            return index
    raise ValueError(f"unclosed {tokens[start]}")


def holds(predicate: list[str], host: set[str]) -> bool | None:
    """A cfg predicate on this host (the lines of ``rustc --print cfg``), or
    None when it turns on something other than the platform, such as a
    feature."""
    name, rest = predicate[0], predicate[1:]
    if rest[:1] == ["("]:
        parts, start = [], 1
        while start < len(rest) - 1:
            end = start
            while end < len(rest) - 1 and rest[end] != ",":
                end = closing(rest, end) + 1 if rest[end] == "(" else end + 1
            parts.append(holds(rest[start:end], host))
            start = end + 1
        if name == "not":
            return None if parts[0] is None else not parts[0]
        decisive = name == "any"
        if decisive in parts:
            return decisive
        return None if None in parts else not decisive
    if name in ("windows", "unix"):
        return name in host
    if name.startswith("target_"):
        return "".join(predicate) in host
    return None


def left_out_tests(root: Path, host: set[str]) -> set[str]:
    """The ``#[test]`` functions a platform condition keeps out of this host's
    build of the target whose root file is ``root``.

    The condition may stand on the function, on a module around it, on the
    ``mod`` line that includes its file or at the top of that file, so the
    module tree is followed from the root as rustc does. A file no module
    includes is never reached, and its tests are not excused.
    """
    def excluded(attribute: list[str]) -> bool:
        return attribute[:2] == ["cfg", "("] and holds(attribute[2:-1], host) is False

    names: set[str] = set()
    # (file, folder of its child modules, whether it is left out)
    files = [(root, root.parent, False)]
    while files:
        file, folder, out = files.pop()
        tokens = rust_tokens(file.read_text(encoding="utf-8"))
        scopes = [(folder, out)]
        attributes: list[list[str]] = []
        inline = None
        index = 0
        while index < len(tokens):
            token = tokens[index]
            folder, out = scopes[-1]
            if token == "#" and tokens[index + 1:index + 2] in (["["], ["!"]):
                inner = tokens[index + 1] == "!"
                end = closing(tokens, index + 1 + inner)
                attribute = tokens[index + 2 + inner:end]
                if inner:
                    scopes[-1] = (folder, out or excluded(attribute))
                else:
                    attributes.append(attribute)
                index = end + 1
                continue
            out = out or any(map(excluded, attributes))
            if token == "fn" and out and ["test"] in attributes:
                names.add(tokens[index + 1])
            elif token == "mod" and tokens[index + 2:index + 3] == ["{"]:
                inline = folder / tokens[index + 1]
            elif token == "mod" and tokens[index + 2:index + 3] == [";"]:
                name = tokens[index + 1]
                paths = [file.parent / a[2].strip('"') for a in attributes if a[:2] == ["path", "="]]
                for child in paths or [folder / f"{name}.rs", folder / name / "mod.rs"]:
                    if child.is_file():
                        own = child.parent if paths or child.name == "mod.rs" else folder / name
                        files.append((child, own, out))
            elif token == "{":
                scopes.append((inline or folder, out))
                inline = None
            elif token == "}" and len(scopes) > 1:
                scopes.pop()
            if token in ("{", "}", ";"):
                attributes = []
            index += 1
    return names


def other_os_tests(crates: set[str]) -> set[str]:
    """``crate::test`` for the tests of these crates that only another OS compiles."""
    def output(*command: str) -> str:
        return subprocess.run(command, check=True, capture_output=True, text=True,
                              encoding="utf-8").stdout

    host = set(output("rustc", "--print", "cfg").splitlines())
    metadata = json.loads(output("cargo", "metadata", "--format-version", "1", "--no-deps", "--locked"))
    return {
        f"{package['name']}::{name}"
        for package in metadata["packages"] if package["name"] in crates
        for target in package["targets"]
        for name in left_out_tests(Path(target["src_path"]), host)
    }


def cargo_listings(wanted: dict[str, set[str]]) -> tuple[dict[str, set[str]], dict[str, set[str]]] | None:
    """Ask Cargo on this machine which referenced tests it lists, and which of those are ignored."""
    listed: dict[str, set[str]] = {}
    ignored: dict[str, set[str]] = {}
    for crate in sorted(wanted):
        for ignored_only, destination in ((False, listed), (True, ignored)):
            command = list_command(crate, ignored_only)
            result = subprocess.run(command, capture_output=True, text=True, encoding="utf-8")
            if result.returncode != 0:
                print(result.stderr)
                suffix = " --ignored" if ignored_only else ""
                print(f"::error::cargo test --list{suffix} failed for {crate}")
                return None
            destination[crate] = listed_tests(result.stdout)
    return listed, ignored


def union_listings(legs: list[dict]) -> tuple[dict[str, set[str]], dict[str, set[str]]]:
    """Merge the listings of several OS legs (TD-239).

    A test counts as listed when any leg lists it, and as ignored only when
    every leg that lists it ignores it, so a `cfg(windows)` test needs only
    the Windows leg and a test ignored on one platform alone is not held
    against the registry.
    """
    listed: dict[str, set[str]] = defaultdict(set)
    ignored: dict[str, set[str]] = {}
    for leg in legs:
        for crate, names in leg.get("listed", {}).items():
            listed[crate].update(names)
    for crate, names in listed.items():
        ignored[crate] = {
            name for name in names
            if all(name in set(leg.get("ignored", {}).get(crate, []))
                   for leg in legs if name in set(leg.get("listed", {}).get(crate, [])))
        }
    return dict(listed), ignored


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--emit-listing", metavar="PATH",
                        help="write this machine's Cargo listing as JSON and exit without judging")
    parser.add_argument("--union", nargs="+", metavar="PATH",
                        help="judge the registry against the merged listings of these JSON files")
    args = parser.parse_args(argv)
    with open("features.toml", "rb") as fh:
        wanted = referenced_tests(tomllib.load(fh))
    if args.union:
        legs = []
        for path in args.union:
            with open(path, encoding="utf-8") as fh:
                legs.append(json.load(fh))
        listed, ignored = union_listings(legs)
    else:
        listings = cargo_listings(wanted)
        if listings is None:
            return 1
        listed, ignored = listings
        if args.emit_listing:
            with open(args.emit_listing, "w", encoding="utf-8") as fh:
                json.dump({"listed": {crate: sorted(names) for crate, names in listed.items()},
                           "ignored": {crate: sorted(names) for crate, names in ignored.items()}},
                          fh, indent=1, sort_keys=True)
            print(f"wrote the listing of {sum(len(n) for n in listed.values())} tests to {args.emit_listing}")
            return 0
    gone = missing(wanted, listed, ignored)
    elsewhere: list[str] = []
    if gone and not args.union:
        # An ignored test is compiled here, so no other OS can excuse it.
        unlisted = [f"{crate}::{name}" for crate, names in wanted.items()
                    for name in names - listed.get(crate, set())]
        left_out = other_os_tests({reference.partition("::")[0] for reference in unlisted})
        elsewhere = sorted(left_out.intersection(unlisted))
        gone = [reference for reference in gone if reference not in elsewhere]
    if elsewhere:
        print("not compiled on this OS; CI's feature registry job judges them:\n" + "\n".join(elsewhere))
    if gone:
        print("::error::features.toml names tests that Cargo does not run:\n" + "\n".join(gone))
        return 1
    total = sum(len(names) for names in wanted.values())
    print(f"{total - len(elsewhere)} of {total} referenced tests are compiled and listed by Cargo")
    return 0


if __name__ == "__main__":
    sys.exit(main())
