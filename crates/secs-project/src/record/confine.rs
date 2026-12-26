use super::*;

// Even exists() can contact a server. Check the share before resolving links.
fn reject_before_io(project: &Path, candidate: &Path, windows: bool) -> bool {
    if candidate
        .components()
        .any(|component| component == Component::ParentDir)
    {
        return true;
    }
    if !windows {
        return false;
    }
    let path = candidate.to_string_lossy().replace('/', "\\");
    // `\??\` is the kernel's spelling of `\\?\`; no project file needs it.
    if path.starts_with(r"\??\") {
        return true;
    }
    if !path.starts_with(r"\\") {
        return false;
    }
    if let Some(drive) = path.strip_prefix(r"\\?\")
        && matches!(drive.as_bytes(), [letter, b':', b'\\', ..] if letter.is_ascii_alphabetic())
    {
        return false;
    }
    fn share(path: &str) -> Option<(&str, &str)> {
        let mut parts = path.strip_prefix(r"\\")?.split('\\');
        let mut server = parts.next()?;
        if server == "?" && parts.next()?.eq_ignore_ascii_case("UNC") {
            server = parts.next()?;
        }
        let name = parts.next()?;
        (!matches!(server, "" | "." | "?") && !name.is_empty()).then_some((server, name))
    }
    let project = project.to_string_lossy().replace('/', "\\");
    !matches!((share(&project), share(&path)), (Some((a, b)), Some((c, d)))
        if a.eq_ignore_ascii_case(c) && b.eq_ignore_ascii_case(d))
}

impl MeasurementStore {
    /// Whether a path that `project` names must not even be looked up, since
    /// `exists()` and `canonicalize()` can contact a server. Decided from the
    /// text alone: true for a `..` component and, with `windows`, for a device
    /// or a network share other than the one `project` is on.
    pub fn reject_before_io(project: &Path, candidate: &Path, windows: bool) -> bool {
        reject_before_io(project, candidate, windows)
    }
}

pub(super) fn confined_ir_path(project: &Path, candidate: &Path) -> Result<(), ()> {
    if reject_before_io(project, candidate, cfg!(windows)) {
        return Err(());
    }
    let root = ir_directory(project);
    let root_canonical = canonicalize_existing_ancestor(&root)?;
    let candidate_canonical = canonicalize_existing_ancestor(candidate)?;
    if candidate_canonical.starts_with(root_canonical) {
        Ok(())
    } else {
        Err(())
    }
}

pub(super) fn canonicalize_existing_ancestor(path: &Path) -> Result<PathBuf, ()> {
    let mut existing = path;
    let mut missing = Vec::new();
    while !existing.exists() {
        let name = existing.file_name().ok_or(())?;
        missing.push(name.to_owned());
        existing = existing.parent().ok_or(())?;
    }
    let mut canonical = existing.canonicalize().map_err(|_| ())?;
    for name in missing.into_iter().rev() {
        canonical.push(name);
    }
    Ok(canonical)
}

pub(super) fn relative_to_project(project: &Path, path: &Path) -> String {
    path.strip_prefix(project.parent().unwrap_or_else(|| Path::new(".")))
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_on_another_computer_is_refused_by_its_text() {
        let project = Path::new(r"C:\p\room.secs");
        for raw in [
            r"\\server\share\x.wav",
            "//server/share/x.wav",
            r"\\?\UNC\server\share\x",
            r"\\.\pipe\x",
            r"\\?\GLOBALROOT\Device\x",
            r"\??\UNC\server\share\x",
        ] {
            assert!(reject_before_io(project, Path::new(raw), true), "{raw}");
        }
        for raw in [
            "room.irs/L_P1.wav",
            r"C:\p\room.irs\x.wav",
            r"\\?\C:\p\x.wav",
        ] {
            assert!(!reject_before_io(project, Path::new(raw), true), "{raw}");
        }
        let nas = Path::new(r"\\nas\a\room.secs");
        assert!(!reject_before_io(
            nas,
            Path::new(r"\\NAS\A\room.irs\x.wav"),
            true
        ));
        assert!(reject_before_io(
            nas,
            Path::new(r"\\NAS\ab\room.irs\x.wav"),
            true
        ));
    }
}
