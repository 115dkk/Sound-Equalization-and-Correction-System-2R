#![forbid(unsafe_code)]

use std::{
    collections::BTreeMap,
    fs,
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    time::{Duration, Instant},
};

use serde_json::Value;

fn root(name: &str) -> PathBuf {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(format!("../../target/cli-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    path.canonicalize().unwrap()
}

fn run(args: &[&str]) -> (Output, Duration) {
    let started = Instant::now();
    let output = Command::new(env!("CARGO_BIN_EXE_secs2r-cli"))
        .args(args)
        .output()
        .unwrap();
    (output, started.elapsed())
}

fn run_in(folder: &Path, args: &[&str]) -> (Output, Duration) {
    let started = Instant::now();
    let output = Command::new(env!("CARGO_BIN_EXE_secs2r-cli"))
        .current_dir(folder)
        .args(args)
        .output()
        .unwrap();
    (output, started.elapsed())
}

fn lines(output: &Output) -> Vec<Value> {
    std::str::from_utf8(&output.stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap_or_else(|error| panic!("{error}: {line}")))
        .collect()
}

fn assert_success(output: &Output) -> Vec<Value> {
    assert!(
        output.status.success(),
        "status={:?}\nstdout={}\nstderr={}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let values = lines(output);
    assert!(!values.is_empty());
    assert!(
        values
            .iter()
            .all(|value| value.get("reply").is_some() || value.get("event").is_some())
    );
    assert!(
        values
            .iter()
            .filter_map(|value| value.get("reply"))
            .all(|reply| reply["ok"] == true)
    );
    values
}

/// The positions a saved project has recordings for, with their roles.
fn recorded(project: &Path) -> Vec<(i64, Vec<String>)> {
    let saved: Value = serde_json::from_slice(&fs::read(project).unwrap()).unwrap();
    saved["measurements"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|entry| {
            let pos = entry["pos"]
                .as_i64()
                .or_else(|| entry["pos"].as_str()?.parse().ok())?;
            let roles: Vec<String> = entry["ir"]
                .as_object()?
                .iter()
                .filter(|(_, path)| path.as_str().is_some_and(|path| !path.is_empty()))
                .map(|(role, _)| role.clone())
                .collect();
            (!roles.is_empty()).then_some((pos, roles))
        })
        .collect()
}

fn files(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fn visit(base: &Path, path: &Path, out: &mut BTreeMap<PathBuf, Vec<u8>>) {
        let mut entries: Vec<_> = fs::read_dir(path).unwrap().map(Result::unwrap).collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            if entry.file_type().unwrap().is_dir() {
                visit(base, &entry.path(), out);
            } else {
                out.insert(
                    entry.path().strip_prefix(base).unwrap().to_owned(),
                    fs::read(entry.path()).unwrap(),
                );
            }
        }
    }
    let mut out = BTreeMap::new();
    visit(root, root, &mut out);
    out
}

#[test]
fn every_scalar_flag_makes_its_edit() {
    let output = run(&["project", "set", "--list-flags"]).0;
    assert!(
        output.status.success(),
        "scalar flag listing failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let flags: Vec<(String, String)> = serde_json::from_slice(&output.stdout).unwrap();
    let cases = [
        (
            "mimo",
            "mimo_on",
            "mimo_on",
            vec![("on", Value::Bool(true)), ("off", Value::Bool(false))],
        ),
        (
            "mimo-supports",
            "mimo_fir",
            "mimo_fir",
            vec![("iir", Value::Bool(false)), ("fir", Value::Bool(true))],
        ),
        (
            "mimo-early",
            "mimo_early",
            "mimo_early_ms",
            vec![("20", serde_json::json!(20.0))],
        ),
        (
            "mimo-seat-guard",
            "mimo_seat_guard",
            "mimo_seat_guard",
            vec![("on", Value::Bool(true)), ("off", Value::Bool(false))],
        ),
        (
            "low-limit",
            "low_limit",
            "low_limit",
            vec![
                ("auto", serde_json::json!({"kind":"auto"})),
                ("off", serde_json::json!({"kind":"off"})),
                ("25", serde_json::json!({"kind":"manual","hz":25.0})),
            ],
        ),
        (
            "lf-align",
            "lf_align",
            "lf_align",
            vec![("on", Value::Bool(true)), ("off", Value::Bool(false))],
        ),
        (
            "mode-decay",
            "mode_decay",
            "mode_decay",
            vec![("on", Value::Bool(true)), ("off", Value::Bool(false))],
        ),
        (
            "hf-phase",
            "hf_phase",
            "hf_phase",
            vec![("on", Value::Bool(true)), ("off", Value::Bool(false))],
        ),
        (
            "dip-limit",
            "dip_limit",
            "dip_limit",
            vec![("on", Value::Bool(true)), ("off", Value::Bool(false))],
        ),
        (
            "main-delay-off",
            "main_delay_off",
            "main_delay_off",
            vec![("on", Value::Bool(true)), ("off", Value::Bool(false))],
        ),
    ];
    assert_eq!(flags.len(), cases.len());
    let unique: std::collections::BTreeSet<_> = flags.iter().map(|(flag, _)| flag).collect();
    assert_eq!(unique.len(), flags.len());
    let root = root("scalar-flags");
    let project = root.join("room.secs");
    let path = project.to_string_lossy();
    assert_success(&run(&["project", "new", &path, "--preset", "2.1"]).0);
    for (flag, kind) in flags {
        let (_, expected_kind, field, values) = cases
            .iter()
            .find(|(name, ..)| *name == flag)
            .expect("every listed flag has a literal expectation");
        assert_eq!(kind, *expected_kind, "{flag}");
        for (value, expected) in values {
            let result =
                assert_success(&run(&["project", "set", &path, &format!("--{flag}"), value]).0);
            let settings = result
                .iter()
                .find(|row| row["reply"]["data"]["method"] == "calibration_settings_get")
                .unwrap();
            assert_eq!(
                &settings["reply"]["data"]["data"][*field], expected,
                "--{flag} {value}"
            );
        }
    }
    let help = run(&["project", "set", "--help"]).0;
    assert!(help.status.success());
    assert!(!String::from_utf8_lossy(&help.stdout).contains("list-flags"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn project_set_persists_low_limit() {
    let root = root("low-limit");
    let project = root.join("room.secs");
    let path = project.to_string_lossy();
    assert_success(&run(&["project", "new", &path, "--preset", "2.1"]).0);
    for (value, tag, hz) in [
        ("auto", Some("auto"), 20.0),
        ("20", Some("manual"), 20.0),
        ("37.5", None, 37.5),
        ("off", None, 20.0),
    ] {
        assert_success(&run(&["project", "set", &path, "--low-limit", value]).0);
        let saved: Value = serde_json::from_slice(&fs::read(&project).unwrap()).unwrap();
        assert_eq!(
            saved["calibration"].get("low_limit"),
            tag.map(Value::from).as_ref()
        );
        assert_eq!(saved["calibration"]["rc_lo"], hz);
        assert!(saved["calibration"].get("low_protect").is_none());
    }
    for value in ["19", "201", "bogus"] {
        assert!(
            !run(&["project", "set", &path, "--low-limit", value])
                .0
                .status
                .success()
        );
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn project_set_persists_lf_align_and_mode_decay_switches() {
    let root = root("lf-align-mode-decay");
    let project = root.join("room.secs");
    let path = project.to_string_lossy();
    assert_success(&run(&["project", "new", &path, "--preset", "2.1"]).0);

    for (value, expected) in [("on", true), ("off", false)] {
        let result = assert_success(
            &run(&[
                "project",
                "set",
                &path,
                "--lf-align",
                value,
                "--mode-decay",
                value,
            ])
            .0,
        );
        let settings = result
            .iter()
            .find(|item| item["reply"]["data"]["method"] == "calibration_settings_get")
            .unwrap();
        assert_eq!(settings["reply"]["data"]["data"]["lf_align"], expected);
        assert_eq!(settings["reply"]["data"]["data"]["mode_decay"], expected);
        let saved: Value = serde_json::from_slice(&fs::read(&project).unwrap()).unwrap();
        assert_eq!(
            saved["calibration"].get("lf_align"),
            expected.then_some(&Value::Bool(true))
        );
        assert_eq!(
            saved["calibration"].get("mode_decay"),
            expected.then_some(&Value::Bool(true))
        );
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn project_set_persists_main_delay_off_switch() {
    let root = root("main-delay-off");
    let project = root.join("room.secs");
    let path = project.to_string_lossy();
    assert_success(&run(&["project", "new", &path, "--preset", "2.1"]).0);
    for (value, expected) in [("on", true), ("off", false)] {
        let result = assert_success(&run(&["project", "set", &path, "--main-delay-off", value]).0);
        let settings = result
            .iter()
            .find(|v| v["reply"]["data"]["method"] == "calibration_settings_get")
            .unwrap();
        assert_eq!(
            settings["reply"]["data"]["data"]["main_delay_off"],
            expected
        );
        let saved: Value = serde_json::from_slice(&fs::read(&project).unwrap()).unwrap();
        assert_eq!(
            saved["calibration"].get("main_delay_off"),
            expected.then_some(&Value::Bool(true))
        );
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn project_set_persists_hf_phase_switch() {
    let root = root("hf-phase");
    let project = root.join("room.secs");
    let path = project.to_string_lossy();
    assert_success(&run(&["project", "new", &path, "--preset", "2.1"]).0);

    for (phase, expected_phase) in [("on", true), ("off", false)] {
        let result = assert_success(&run(&["project", "set", &path, "--hf-phase", phase]).0);
        let settings = result
            .iter()
            .find(|item| item["reply"]["data"]["method"] == "calibration_settings_get")
            .unwrap();
        assert_eq!(
            settings["reply"]["data"]["data"]["hf_phase"],
            expected_phase
        );
        let saved: Value = serde_json::from_slice(&fs::read(&project).unwrap()).unwrap();
        assert_eq!(
            saved["calibration"].get("hf_phase"),
            expected_phase.then_some(&Value::Bool(true))
        );
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn project_set_persists_dip_limit_switch() {
    let root = root("dip-limit");
    let project = root.join("room.secs");
    let path = project.to_string_lossy();
    assert_success(&run(&["project", "new", &path, "--preset", "2.1"]).0);

    for (value, expected) in [("off", false), ("on", true)] {
        let result = assert_success(&run(&["project", "set", &path, "--dip-limit", value]).0);
        let settings = result
            .iter()
            .find(|item| item["reply"]["data"]["method"] == "calibration_settings_get")
            .unwrap();
        assert_eq!(settings["reply"]["data"]["data"]["dip_limit"], expected);
        assert_eq!(settings["reply"]["data"]["data"]["mimo_max_supports"], 4);
        let saved: Value = serde_json::from_slice(&fs::read(&project).unwrap()).unwrap();
        assert_eq!(
            saved["calibration"].get("dip_limit"),
            expected.then_some(&Value::Bool(true))
        );
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn project_set_persists_mimo_seat_guard_switch() {
    let root = root("mimo-seat-guard");
    let project = root.join("room.secs");
    let path = project.to_string_lossy();
    assert_success(&run(&["project", "new", &path, "--preset", "2.1"]).0);

    for (value, expected) in [("on", true), ("off", false)] {
        let result = assert_success(&run(&["project", "set", &path, "--mimo-seat-guard", value]).0);
        let settings = result
            .iter()
            .find(|item| item["reply"]["data"]["method"] == "calibration_settings_get")
            .unwrap();
        assert_eq!(
            settings["reply"]["data"]["data"]["mimo_seat_guard"],
            expected
        );
        let saved: Value = serde_json::from_slice(&fs::read(&project).unwrap()).unwrap();
        assert_eq!(
            saved["calibration"].get("mimo_seat_guard"),
            expected.then_some(&Value::Bool(true))
        );
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn project_set_persists_mimo_early() {
    let root = root("mimo-early");
    let project = root.join("room.secs");
    let path = project.to_string_lossy();
    assert_success(&run(&["project", "new", &path, "--preset", "2.1"]).0);

    let result = assert_success(&run(&["project", "set", &path, "--mimo-early", "20"]).0);
    let settings = result
        .iter()
        .find(|item| item["reply"]["data"]["method"] == "calibration_settings_get")
        .unwrap();
    assert_eq!(settings["reply"]["data"]["data"]["mimo_early_ms"], 20.0);
    let saved: Value = serde_json::from_slice(&fs::read(&project).unwrap()).unwrap();
    assert_eq!(saved["calibration"]["mimo_early_ms"], 20.0);

    assert_success(&run(&["project", "set", &path, "--mimo-early", "60"]).0);
    let saved: Value = serde_json::from_slice(&fs::read(&project).unwrap()).unwrap();
    assert!(saved["calibration"].get("mimo_early_ms").is_none());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn project_set_persists_and_clears_rc_bands() {
    let root = root("rc-bands");
    let project = root.join("room.secs");
    let path = project.to_string_lossy();
    assert_success(&run(&["project", "new", &path, "--preset", "2.1"]).0);

    let result = assert_success(
        &run(&[
            "project",
            "set",
            &path,
            "--rc-bands",
            "15000-20000,1000-2000",
        ])
        .0,
    );
    let settings = result
        .iter()
        .find(|value| value["reply"]["data"]["method"] == "calibration_settings_get")
        .unwrap();
    assert_eq!(
        settings["reply"]["data"]["data"]["rc_bands"],
        serde_json::json!([
            {"lo_hz": 1000.0, "hi_hz": 2000.0},
            {"lo_hz": 15000.0, "hi_hz": 20000.0},
        ])
    );

    let result = assert_success(&run(&["project", "set", &path, "--rc-bands", "none"]).0);
    let settings = result
        .iter()
        .find(|value| value["reply"]["data"]["method"] == "calibration_settings_get")
        .unwrap();
    assert_eq!(
        settings["reply"]["data"]["data"]["rc_bands"],
        serde_json::json!([])
    );
    let saved: Value = serde_json::from_slice(&fs::read(&project).unwrap()).unwrap();
    assert!(saved["calibration"].get("rc_bands").is_none());

    let syntax = run(&["project", "set", &path, "--rc-bands", "broken"]).0;
    assert!(!syntax.status.success());
    assert!(String::from_utf8_lossy(&syntax.stderr).contains("expected LO-HI"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn bootstrap_and_check_are_json_lines() {
    let (bootstrap, bootstrap_time) = run(&["bootstrap"]);
    let bootstrap = assert_success(&bootstrap);
    assert_eq!(bootstrap.len(), 1);
    assert_eq!(bootstrap[0]["reply"]["data"]["method"], "bootstrap");

    let (check, check_time) = run(&["check"]);
    let check = assert_success(&check);
    assert_eq!(check.len(), 1);
    assert_eq!(check[0]["reply"]["data"]["parallel"], "ok");
    eprintln!("bootstrap={bootstrap_time:?} check={check_time:?}");
}

#[test]
fn export_accepts_filter_kinds() {
    for kind in ["filter-text", "equalizer-apo"] {
        let root = root(kind);
        let missing = root.join("missing.secs");
        let output = root.join("export");
        let (result, _) = run(&[
            "export",
            &missing.to_string_lossy(),
            "--kind",
            kind,
            "--out",
            &output.to_string_lossy(),
        ]);
        assert_eq!(result.status.code(), Some(1));
        assert!(!String::from_utf8_lossy(&result.stderr).contains("invalid value"));
        assert_eq!(lines(&result)[0]["reply"]["error"]["code"], "project_io");
        fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn deterministic_run_and_sample_flow() {
    let root = root("deterministic");
    let run_root = root.join("run");
    // Both runs name the output folder relative to their working folder: the service refuses
    // relative export folders (audit #186 TD-211), so the CLI resolves `--out` itself. The
    // side mdat records the project path, so the two runs spell it the same way (a
    // canonicalized root carries Windows' verbatim prefix and an absolute one does not).
    let run_args = [
        "--deterministic-uuids",
        "run",
        "--out",
        "run",
        "--fill",
        "sample",
    ];
    let (first_run, first_time) = run_in(&root, &run_args);
    let first_lines = assert_success(&first_run);
    assert!(first_lines.iter().any(|value| {
        value["reply"]["data"]["skipped"] == "filter-text"
            && value["reply"]["data"]["reason"] == "subs"
    }));
    assert!(!run_root.join("export/filter-text").exists());
    assert!(run_root.join("export/equalizer-apo").exists());
    let expected = files(&run_root);
    fs::remove_dir_all(&run_root).unwrap();
    let (second_run, second_time) = run_in(&root, &run_args);
    assert_success(&second_run);
    assert_eq!(expected, files(&run_root));

    let project = root.join("manual.secs");
    let project_arg = project.to_string_lossy();
    let (created, create_time) = run(&[
        "--deterministic-uuids",
        "project",
        "new",
        &project_arg,
        "--sample",
    ]);
    assert_success(&created);
    let (sampled, sample_time) = run(&["--deterministic-uuids", "sample", &project_arg]);
    let sampled = assert_success(&sampled);
    assert!(sampled.iter().any(|value| value.get("event").is_some()));
    let (calibrated, calibrate_time) = run(&["--deterministic-uuids", "calibrate", &project_arg]);
    let calibrated = assert_success(&calibrated);
    let summaries: Vec<_> = calibrated
        .iter()
        .filter(|line| line["reply"]["data"]["method"] == "results")
        .collect();
    assert_eq!(summaries.len(), 1);
    let summary = &summaries[0]["reply"]["data"]["data"]["calibration"];
    assert!(summary.get("chain").is_none());
    assert!(
        summary["main_roles"]
            .as_array()
            .is_some_and(|roles| !roles.is_empty())
    );
    let completion = calibrated
        .iter()
        .find(|line| {
            line["event"]["event"] == "finished" && line["event"]["result"]["kind"] == "calibration"
        })
        .unwrap();
    assert_eq!(
        completion["event"]["result"],
        serde_json::json!({"kind":"calibration"})
    );
    assert!(project.exists());
    assert!(project.with_extension("mdat").exists());
    eprintln!(
        "run1={first_time:?} run2={second_time:?} create={create_time:?} sample={sample_time:?} calibrate={calibrate_time:?}"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn mimo_calibrates_in_a_fresh_process_before_computing_paths() {
    let root = root("fresh-mimo");
    let project = root.join("fresh-mimo.secs");
    let project_arg = project.to_string_lossy();
    assert_success(
        &run(&[
            "--deterministic-uuids",
            "project",
            "new",
            &project_arg,
            "--sample",
        ])
        .0,
    );
    let mut project_json: Value = serde_json::from_slice(&fs::read(&project).unwrap()).unwrap();
    project_json["calibration"] = serde_json::json!({
        "mimo_on": true,
        "mimo_max_supports": 1,
    });
    fs::write(&project, serde_json::to_vec_pretty(&project_json).unwrap()).unwrap();
    assert_success(
        &run(&[
            "--deterministic-uuids",
            "sample",
            &project_arg,
            "--positions",
            "3",
        ])
        .0,
    );
    assert_success(&run(&["--deterministic-uuids", "calibrate", &project_arg]).0);

    let (mimo, _) = run(&["--deterministic-uuids", "mimo", &project_arg]);
    let mimo = assert_success(&mimo);
    assert!(mimo.iter().any(|line| {
        line["event"]["event"] == "finished" && line["event"]["result"]["kind"] == "calibration"
    }));
    let results = mimo
        .iter()
        .find(|line| line["reply"]["data"]["method"] == "results")
        .expect("mimo command must print results");
    assert!(results["reply"]["data"]["data"]["mimo"].is_object());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn project_set_persists_analytic_derivative_choices() {
    let root = root("project-set-derivatives");
    let project = root.join("derivatives.secs");
    let project_arg = project.to_string_lossy();
    assert_success(&run(&["project", "new", &project_arg, "--sample"]).0);
    let set = assert_success(
        &run(&[
            "project",
            "set",
            &project_arg,
            "--mimo",
            "on",
            "--mimo-supports",
            "iir",
            "--mimo-iir-derivatives",
            "analytic",
            "--peq-derivatives",
            "analytic",
        ])
        .0,
    );
    let settings = set
        .iter()
        .rev()
        .find(|line| line["reply"]["data"]["method"] == "calibration_settings_get")
        .expect("project set must print settings");
    assert_eq!(
        settings["reply"]["data"]["data"]["peq_analytic_derivatives"],
        true
    );
    assert_eq!(
        settings["reply"]["data"]["data"]["mimo_iir_analytic_derivatives"],
        true
    );
    assert_eq!(settings["reply"]["data"]["data"]["mimo_on"], true);
    assert_eq!(settings["reply"]["data"]["data"]["mimo_fir"], false);
    let printed = assert_success(&run(&["project", "set", &project_arg]).0);
    let settings = printed
        .iter()
        .find(|line| line["reply"]["data"]["method"] == "calibration_settings_get")
        .expect("project set without choices must print settings");
    assert_eq!(
        settings["reply"]["data"]["data"]["peq_analytic_derivatives"],
        true
    );
    assert_eq!(
        settings["reply"]["data"]["data"]["mimo_iir_analytic_derivatives"],
        true
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn errors_exit_one_and_quiet_omits_events() {
    let root = root("errors-quiet");
    let missing = root.join("missing.secs");
    let missing_arg = missing.to_string_lossy();
    let (bad, bad_time) = run(&["project", "info", &missing_arg]);
    assert_eq!(bad.status.code(), Some(1));
    let bad = lines(&bad);
    assert_eq!(bad.len(), 1);
    assert_eq!(bad[0]["reply"]["ok"], false);

    let project = root.join("quiet.secs");
    let project_arg = project.to_string_lossy();
    let (created, _) = run(&["project", "new", &project_arg, "--sample"]);
    assert_success(&created);
    let (quiet, quiet_time) = run(&["--quiet", "sample", &project_arg]);
    let quiet = assert_success(&quiet);
    assert!(quiet.iter().all(|value| value.get("event").is_none()));
    assert_eq!(quiet.len(), 3);
    eprintln!("bad={bad_time:?} quiet={quiet_time:?}");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn compute_info_and_process_overrides_are_json_and_missing_gpu_is_typed() {
    let root = root("compute-info");
    let missing_runtime = root.join("missing-cuda-runtime");
    let run_isolated = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_secs2r-cli"))
            .args(args)
            .env("SECS_CUDA_LIBRARY_PATH", &missing_runtime)
            .output()
            .unwrap()
    };
    let default = run_isolated(&["compute-info"]);
    let default = assert_success(&default);
    let info = &default[0]["reply"]["data"]["data"];
    assert_eq!(default[0]["reply"]["data"]["method"], "compute_status");
    assert_eq!(info["preference"], "auto");
    assert_eq!(info["selected"], "cpu");
    assert_eq!(info["gpu_available"], false);
    let cpu = run_isolated(&["compute-info", "--compute", "cpu"]);
    let cpu = assert_success(&cpu);
    assert_eq!(cpu[0]["reply"]["data"]["data"]["preference"], "cpu");
    assert_eq!(cpu[0]["reply"]["data"]["data"]["selected"], "cpu");
    let project = root.join("gpu.secs");
    let project_arg = project.to_string_lossy();
    assert_success(&run_isolated(&["project", "new", &project_arg, "--sample"]));
    assert_success(&run_isolated(&["sample", &project_arg]));
    let gpu = run_isolated(&["--compute", "gpu", "mimo", &project_arg]);
    assert_eq!(gpu.status.code(), Some(1));
    assert!(
        lines(&gpu)
            .iter()
            .any(|line| { line["reply"]["error"]["code"] == "compute_unavailable" })
    );
    let invalid = run_isolated(&["--compute", "other", "compute-info"]);
    assert_eq!(invalid.status.code(), Some(2));
    let reopened = fs::read_to_string(&project).unwrap();
    assert!(!reopened.contains("compute"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn import_mdat_position_applies_to_titles_without_a_position_tag() {
    let root = root("import-mdat-position");
    let project = root.join("room.secs");
    let project_arg = project.to_string_lossy();
    assert_success(
        &run(&[
            "project",
            "new",
            &project_arg,
            "--preset",
            "7.1.4",
            "--subs",
            "1",
        ])
        .0,
    );
    // Titles "L", "Tfl", "SW1": no position tag.
    let mdat = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../oracle/goldens/mdat/build_3_real_48000_bytes.bin");
    assert_success(
        &run(&[
            "import-mdat",
            &project_arg,
            &mdat.to_string_lossy(),
            "--position",
            "3",
        ])
        .0,
    );
    assert_eq!(
        recorded(&project),
        [(3, vec!["L".into(), "Tfl".into(), "SW1".into()])]
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn run_refuses_existing_output_before_filling_or_exporting() {
    let root = root("run-existing");
    let project = root.join("project/sample.secs");
    let cache = project.with_extension("irs").join("secs_run_cache.json");
    fs::create_dir_all(cache.parent().unwrap()).unwrap();
    for (has_project, has_cache) in [(true, false), (true, true), (false, true)] {
        if has_project {
            fs::write(&project, b"user project").unwrap();
        } else {
            fs::remove_file(&project).unwrap();
        }
        if has_cache {
            fs::write(&cache, b"user cache").unwrap();
        }
        let refused = run(&["run", "--out", &root.to_string_lossy()]).0;
        assert_eq!(refused.status.code(), Some(1));
        let replies = lines(&refused);
        assert_eq!(replies.len(), 1);
        assert_eq!(replies[0]["reply"]["error"]["code"], "confirm_required");
        assert_eq!(
            fs::read(&project).ok(),
            has_project.then(|| b"user project".to_vec())
        );
        assert_eq!(
            fs::read(&cache).ok(),
            has_cache.then(|| b"user cache".to_vec())
        );
        assert!(!root.join("export").exists());
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn project_new_keeps_an_existing_project_unless_forced() {
    let root = root("new-existing");
    let project = root.join("room.secs");
    let path = project.to_string_lossy();
    assert_success(&run(&["project", "new", &path, "--preset", "2.1", "--subs", "1"]).0);
    let before = fs::read(&project).unwrap();

    let refused = run(&["project", "new", &path, "--preset", "4.0"]).0;
    assert_eq!(refused.status.code(), Some(1));
    let replies = lines(&refused);
    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0]["reply"]["ok"], false);
    let error = &replies[0]["reply"]["error"];
    assert_eq!(error["code"], "confirm_required");
    assert_eq!(error["params"]["path"], *path);
    assert!(error["detail"].as_str().unwrap().contains("--force"));
    assert_eq!(fs::read(&project).unwrap(), before);

    let forced = run(&["project", "new", &path, "--preset", "4.0", "--force"]).0;
    let forced = assert_success(&forced);
    assert_eq!(forced[0]["reply"]["data"]["data"]["preset"], "4.0");
    assert_ne!(fs::read(&project).unwrap(), before);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn project_new_does_not_discard_an_existing_result_cache() {
    let root = root("new-existing-cache");
    let project = root.join("room.secs");
    let cache = project.with_extension("irs").join("secs_run_cache.json");
    fs::create_dir_all(cache.parent().unwrap()).unwrap();
    fs::write(&cache, b"existing").unwrap();
    let path = project.to_string_lossy();
    let refused = run(&["project", "new", &path, "--preset", "2.1"]).0;
    assert_eq!(refused.status.code(), Some(1));
    assert_eq!(
        lines(&refused)[0]["reply"]["error"]["code"],
        "confirm_required"
    );
    assert_eq!(fs::read(&cache).unwrap(), b"existing");
    assert!(!project.exists());
    fs::remove_dir_all(root).unwrap();
}

/// `sample` prints its progress from the job's thread, where a panic would lose the job's end.
#[test]
fn a_closed_output_pipe_ends_the_command() {
    let root = root("closed-pipe");
    let project = root.join("room.secs");
    let path = project.to_string_lossy();
    assert_success(&run(&["project", "new", &path, "--sample"]).0);
    let mut child = Command::new(env!("CARGO_BIN_EXE_secs2r-cli"))
        .args(["sample", &path, "--positions", "3"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    while !line.contains("\"event\":\"progress\"") {
        line.clear();
        assert_ne!(reader.read_line(&mut line).unwrap(), 0, "no progress event");
    }
    drop(reader);

    let closed = Instant::now();
    let ended = loop {
        if child.try_wait().unwrap().is_some() {
            break true;
        }
        if closed.elapsed() > Duration::from_secs(30) {
            break false;
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    if !ended {
        child.kill().unwrap();
        child.wait().unwrap();
    }
    fs::remove_dir_all(root).unwrap();
    assert!(ended, "the command still runs 30 s after its reader left");
}

#[test]
fn project_new_keeps_the_presets_subwoofers_unless_told() {
    let root = root("preset-subs");
    for (name, args, preset, subs) in [
        ("a", &["--preset", "2.1"][..], "2.1", 1),
        ("b", &["--preset", "4.2"], "4.2", 2),
        ("c", &[], "2.0", 0),
        ("d", &["--preset", "2.1", "--subs", "0"], "custom", 0),
        ("e", &["--preset", "2.1", "--subs", "2"], "custom", 2),
    ] {
        let project = root.join(name).with_extension("secs");
        let path = project.to_string_lossy();
        let created = assert_success(&run(&[&["project", "new", &path], args].concat()).0);
        let info = &created[0]["reply"]["data"]["data"];
        assert_eq!(info["sub_count"], subs, "{args:?}");
        assert_eq!(info["preset"], preset, "{args:?}");
    }
    let unknown = root.join("unknown.secs");
    let refused = run(&[
        "project",
        "new",
        &unknown.to_string_lossy(),
        "--preset",
        "3.3",
    ])
    .0;
    assert_eq!(refused.status.code(), Some(1));
    assert!(!unknown.exists());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn import_mdat_takes_the_rows_the_project_has_and_names_the_rest() {
    let root = root("import-mdat-rest");
    let project = root.join("room.secs");
    let path = project.to_string_lossy();
    assert_success(&run(&["project", "new", &path, "--preset", "2.0"]).0);
    // Titles "L", "Tfl", "SW1": no position tag.
    let mdat = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../oracle/goldens/mdat/build_3_real_48000_bytes.bin");
    let mdat = mdat.to_string_lossy();
    let imported = assert_success(&run(&["--quiet", "import-mdat", &path, &mdat]).0);
    let skipped: Vec<_> = imported
        .iter()
        .map(|line| &line["reply"]["data"])
        .filter(|data| data.get("skipped").is_some())
        .collect();
    assert_eq!(
        skipped,
        [
            &serde_json::json!({"skipped": "Tfl", "role": "Tfl", "position": 1}),
            &serde_json::json!({"skipped": "SW1", "role": "SW1", "position": 1}),
        ]
    );
    assert_eq!(recorded(&project), [(1, vec!["L".into()])]);

    let outside = run(&["import-mdat", &path, &mdat, "--position", "12"]).0;
    assert_eq!(outside.status.code(), Some(1));
    assert_eq!(recorded(&project), [(1, vec!["L".into()])]);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn mimo_names_the_missing_condition_before_calibrating() {
    let root = root("mimo-condition");
    let project = root.join("room.secs");
    let path = project.to_string_lossy();
    assert_success(&run(&["project", "new", &path, "--preset", "2.0"]).0);
    assert_success(&run(&["sample", &path]).0);
    let out = root.join("out");
    let out = out.to_string_lossy();
    for args in [
        &["mimo", &*path][..],
        &["run", "--project", &path, "--mimo", "--out", &out],
    ] {
        let refused = run(args).0;
        assert_eq!(refused.status.code(), Some(1));
        let printed = lines(&refused);
        let error = &printed.last().unwrap()["reply"]["error"];
        assert!(
            error["detail"]
                .as_str()
                .is_some_and(|detail| detail.contains("MIMO is disabled")),
            "{error}"
        );
        assert!(
            printed
                .iter()
                .all(|line| line["event"]["event"] != "started"),
            "{args:?} calibrated before it was refused"
        );
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn export_refuses_camilla_options_that_would_have_no_effect() {
    let root = root("camilla-options");
    let project = root.join("room.secs");
    let path = project.to_string_lossy();
    assert_success(&run(&["project", "new", &path]).0);
    let out = root.join("out");
    let out = out.to_string_lossy();
    for (kind, options) in [
        ("staged-mdat", &["--camilla-playback", "wasapi"][..]),
        ("staged-mdat", &["--camilla-playback", "file"]),
        ("filter-text", &["--camilla-capture", "file"]),
        (
            "camilla-dsp",
            &[
                "--camilla-playback",
                "file",
                "--camilla-playback-device",
                "DAC",
            ],
        ),
        (
            "camilla-dsp",
            &["--camilla-capture", "file", "--camilla-capture-loopback"],
        ),
        (
            "camilla-dsp",
            &[
                "--camilla-playback",
                "asio",
                "--camilla-playback-device",
                "DAC",
                "--camilla-playback-format",
                "s16",
            ],
        ),
    ] {
        let args = [&["export", &path, "--kind", kind, "--out", &out], options].concat();
        let refused = run(&args).0;
        assert_eq!(refused.status.code(), Some(1), "{options:?}");
        let printed = lines(&refused);
        let error = &printed.last().unwrap()["reply"]["error"];
        assert_eq!(error["code"], "invalid_request", "{options:?}: {error}");
        assert_eq!(error["params"]["reason"], "camilla_devices", "{options:?}");
    }
    for (kind, options) in [
        ("staged-mdat", &[][..]),
        ("camilla-dsp", &["--camilla-playback", "file"]),
    ] {
        let args = [&["export", &path, "--kind", kind, "--out", &out], options].concat();
        let result = run(&args).0;
        assert_eq!(result.status.code(), Some(1), "{args:?}");
        let printed = lines(&result);
        let error = &printed.last().unwrap()["reply"]["error"];
        assert_eq!(error["code"], "engine_input", "{args:?}: {error}");
    }
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn a_quiet_save_says_that_a_foreign_mdat_was_kept() {
    let root = root("quiet-foreign-mdat");
    let project = root.join("room.secs");
    let path = project.to_string_lossy();
    assert_success(&run(&["project", "new", &path, "--sample"]).0);
    assert_success(&run(&["--quiet", "sample", &path]).0);
    let mdat = project.with_extension("mdat");
    fs::write(&mdat, b"measured in REW").unwrap();

    let saved = assert_success(&run(&["--quiet", "project", "set", &path, "--lf-align", "on"]).0);
    assert!(saved.iter().all(|line| line.get("event").is_none()));
    let notes: Vec<_> = saved
        .iter()
        .filter_map(|line| line["reply"]["data"]["data"]["notes"].as_array())
        .flatten()
        .map(|note| &note["code"])
        .collect();
    assert_eq!(notes, ["side_mdat_kept"]);
    assert_eq!(fs::read(&mdat).unwrap(), b"measured in REW");
    fs::remove_dir_all(root).unwrap();
}
