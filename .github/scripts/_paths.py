"""Shared path checks for trusted CI scripts."""
from __future__ import annotations

from pathlib import Path, PurePosixPath, PureWindowsPath


def relative_name(name: str, *, allow_backslash: bool) -> PurePosixPath:
    """Return a portable relative name after validating only its syntax."""
    if not isinstance(name, str) or not name:
        raise ValueError("name must be a nonempty relative path")
    if not allow_backslash and "\\" in name:
        raise ValueError("backslash is not allowed in a relative path")
    normalized = name.replace("\\", "/") if allow_backslash else name
    posix = PurePosixPath(normalized)
    windows = PureWindowsPath(name)
    if posix.is_absolute() or windows.is_absolute() or windows.drive:
        raise ValueError("name must be a relative path")
    if ".." in posix.parts:
        raise ValueError("relative path must not contain ..")
    return posix


def inside(root: Path, path: Path) -> Path:
    """Resolve root and path, following symlinks, and require a child of root."""
    resolved_root = Path(root).resolve()
    resolved = Path(path).resolve()
    if resolved == resolved_root or not resolved.is_relative_to(resolved_root):
        raise ValueError("path must stay inside root")
    return resolved
