#!/usr/bin/env python3
"""Workspace members and the crates that publish to crates.io."""
from __future__ import annotations

import tomllib
from pathlib import Path


# These packages carry the crates.io API version but publish through PyPI and
# NuGet instead. release_gate imports this name so its existing BINDINGS
# contract remains available to tests and callers.
BINDINGS = (
    (Path("bindings/python/Cargo.toml"), "bindings/python"),
    (Path("bindings/dotnet/native/Cargo.toml"), "bindings/dotnet"),
)

_MISSING = object()
_GLOB_CHARACTERS = "*?[]"


def _load(path: Path) -> dict:
    with path.open("rb") as handle:
        return tomllib.load(handle)


def members(root: Path) -> list[Path]:
    """Return the manifests declared by the root workspace, in path order.

    A member ending in ``/*`` expands to immediate child directories that
    contain ``Cargo.toml``. Cargo glob syntax beyond that one suffix is not
    part of the release policy and is rejected.
    """
    root = Path(root)
    cargo_toml = root / "Cargo.toml"
    document = _load(cargo_toml)
    workspace = document.get("workspace")
    if not isinstance(workspace, dict) or not isinstance(workspace.get("members"), list):
        raise ValueError(f"{cargo_toml}: [workspace].members must be an array")

    manifests: set[Path] = set()
    for entry in workspace["members"]:
        if not isinstance(entry, str):
            raise ValueError(f"{cargo_toml}: workspace member must be a string: {entry!r}")
        if entry.endswith("/*"):
            parent_text = entry[:-2]
            if any(character in parent_text for character in _GLOB_CHARACTERS):
                raise ValueError(f"unsupported workspace member pattern: {entry}")
            parent = root / parent_text
            try:
                children = sorted(parent.iterdir())
            except OSError as error:
                raise ValueError(f"{parent}: {error}") from error
            manifests.update(
                child / "Cargo.toml"
                for child in children
                if child.is_dir() and (child / "Cargo.toml").is_file()
            )
            continue
        if any(character in entry for character in _GLOB_CHARACTERS):
            raise ValueError(f"unsupported workspace member pattern: {entry}")
        manifest = root / entry / "Cargo.toml"
        if not manifest.is_file():
            raise ValueError(f"workspace member has no Cargo.toml: {entry}")
        manifests.add(manifest)

    return sorted(manifests)


def _publish_value(value: object, location: str) -> bool:
    if value is _MISSING:
        return True
    if isinstance(value, bool):
        return value
    if isinstance(value, list):
        if not all(isinstance(registry, str) for registry in value):
            raise ValueError(f"{location} must contain registry names")
        return "crates-io" in value
    raise ValueError(f"{location} has an unsupported value: {value!r}")


def publishes(manifest: dict, workspace: dict) -> bool:
    """Whether one member publishes to crates.io.

    ``workspace`` is the parsed root ``[workspace]`` table. A missing or true
    package ``publish`` value publishes, as does a registry list containing
    ``"crates-io"``. ``publish.workspace = true`` applies the same rule to
    ``[workspace.package].publish``.
    """
    package = manifest.get("package")
    if not isinstance(package, dict):
        raise ValueError("manifest has no [package] table")
    value = package.get("publish", _MISSING)
    if isinstance(value, dict):
        if value != {"workspace": True}:
            raise ValueError(f"package.publish has an unsupported value: {value!r}")
        workspace_package = workspace.get("package", _MISSING)
        if workspace_package is _MISSING:
            inherited = _MISSING
        elif isinstance(workspace_package, dict):
            inherited = workspace_package.get("publish", _MISSING)
        else:
            raise ValueError("[workspace].package must be a table")
        return _publish_value(inherited, "workspace.package.publish")
    return _publish_value(value, "package.publish")


def _named_manifests(paths: list[Path], workspace: dict) -> dict[str, Path]:
    found: dict[str, Path] = {}
    for path in paths:
        manifest = _load(path)
        if not publishes(manifest, workspace):
            continue
        package = manifest.get("package")
        name = package.get("name") if isinstance(package, dict) else None
        if not isinstance(name, str):
            raise ValueError(f"{path}: [package].name must be a string")
        if name in found:
            raise ValueError(f"duplicate workspace package name {name!r}: {found[name]} and {path}")
        found[name] = path
    return found


def publish_set(root: Path) -> dict[str, Path]:
    """Map crates.io package names to their workspace manifest paths."""
    root = Path(root)
    document = _load(root / "Cargo.toml")
    workspace = document.get("workspace")
    if not isinstance(workspace, dict):
        raise ValueError(f"{root / 'Cargo.toml'}: missing [workspace] table")
    return _named_manifests(members(root), workspace)


def version_set(root: Path) -> dict[str, Path]:
    """Return the publish set plus binding manifests that share its version."""
    root = Path(root)
    found = publish_set(root)
    for relative, _ in BINDINGS:
        path = root / relative
        if not path.is_file():
            continue
        manifest = _load(path)
        package = manifest.get("package")
        name = package.get("name") if isinstance(package, dict) else None
        if not isinstance(name, str):
            raise ValueError(f"{path}: [package].name must be a string")
        existing = found.get(name)
        if existing is not None and existing != path:
            raise ValueError(f"duplicate versioned package name {name!r}: {existing} and {path}")
        found[name] = path
    return found
