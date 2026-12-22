//! The recorded answers (ADR 0014, ADR 0052) that need the crate's own state
//! to produce; `tests/recorded.rs` records the ones a request alone gives.

/// Compares one recorded file with what the service answers now, or writes
/// it with `SECS_RECORD=1`.
pub(crate) fn check(name: &str, actual: &serde_json::Value) {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../apps/secs2r/ui/src/ipc/recorded/{name}.json"));
    if std::env::var("SECS_RECORD").as_deref() == Ok("1") {
        std::fs::write(path, serde_json::to_string_pretty(actual).unwrap() + "\n").unwrap();
        return;
    }
    let expected = std::fs::read(&path)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
    assert_eq!(
        expected.as_ref(),
        Some(actual),
        "{} differs from what the service answers; run `SECS_RECORD=1 cargo test -p secs-service --lib` and commit the result",
        path.display()
    );
}
