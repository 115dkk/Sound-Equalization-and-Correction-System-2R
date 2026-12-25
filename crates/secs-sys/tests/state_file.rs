#![cfg(windows)]
#![forbid(unsafe_code)]
//! What the managed host is told about a file in its state folder.

use std::fs;
use std::os::windows::fs::OpenOptionsExt;

use secs_sys::host::inspect_state_file;

#[test]
fn a_state_file_is_judged_by_its_own_kind_and_owner() {
    let root = std::env::temp_dir().join(format!("secs2r-state-file-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let path = root.join("host.json");
    assert!(inspect_state_file(&path).is_err(), "a missing file");
    assert!(!inspect_state_file(&root).unwrap().is_file);

    fs::write(&path, b"{}").unwrap();
    // Shared with nobody, as whoever planted it can hold it.
    let held = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&path)
        .unwrap();
    let own = inspect_state_file(&path).unwrap();
    drop(held);
    assert!(own.is_file && !own.is_reparse_point);

    if own.owner_is_system_or_administrators {
        // Users: anyone who can sign in.
        let changed = std::process::Command::new("icacls")
            .arg(&path)
            .args(["/setowner", "*S-1-5-32-545"])
            .output()
            .unwrap();
        assert!(changed.status.success(), "{changed:?}");
        let foreign = inspect_state_file(&path).unwrap();
        assert!(foreign.is_file && !foreign.owner_is_system_or_administrators);
    } else {
        eprintln!("Run elevated to check a file that changes its owner");
    }
    fs::remove_dir_all(root).unwrap();
}
