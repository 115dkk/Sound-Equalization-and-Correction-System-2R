use super::*;
use secs_project::{MeasurementResult, MeasurementStore, Project, store_calibration};
use secs_types::chain::{MimoFilter, MimoPath, MimoPaths, SignalChain};
use secs_types::compute::{ComputeBackend, ComputePreference, ComputeReason, ComputeStatus};
use secs_types::ipc::{CalibrationSummary, MimoSummary, VerdictSummary};

fn project(positions: usize, mimo_on: bool) -> Project {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let root = std::env::temp_dir().join(format!(
        "secs-result-book-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let mut store = MeasurementStore::new(root.with_extension("secs"), Project::default());
    for pos in 1..=positions {
        store
            .record(
                MeasurementResult {
                    role: "L".into(),
                    pos: pos as i64,
                    ir: vec![1.0],
                    sample_rate: 48_000,
                    t0_s: 0.0,
                    spl_db: None,
                    spl_offset_db: None,
                    snr_db: None,
                    uuid: Some(format!("uuid-{positions}-{pos}")),
                    source: None,
                    source_info: None,
                },
                None,
            )
            .unwrap();
    }
    let mut project = store.project().clone();
    let mut settings = calibration_from_project(&project);
    settings.mimo_on = mimo_on;
    store_calibration(&mut project, &settings);
    let _ = std::fs::remove_dir_all(root.with_extension("irs"));
    project
}

fn calibration_summary() -> CalibrationSummary {
    CalibrationSummary {
        cached: false,
        stale: false,
        stale_reason: None,
        mode: secs_types::calibration::Mode::Mixed,
        ultra_ms: 100.0,
        verdict: VerdictSummary {
            within_1db_before_pct: 0.0,
            within_1db_after_pct: 0.0,
            low_band_time_spread_before_ms: 0.0,
            low_band_time_spread_after_ms: 0.0,
            added_delay_ms: 0.0,
            position_spread_db: None,
        },
        scorecard: vec![],
        late_energy: vec![],
        latency_ms: 0.0,
        notes: vec![],
        notices: vec![],
        main_roles: vec!["L".into()],
        sub_roles: vec![],
    }
}

fn mimo_summary(supports: usize) -> MimoSummary {
    MimoSummary {
        compute: Default::default(),
        stale: false,
        kind: "iir".into(),
        fsiso: 120.0,
        support_count: supports,
        fir_taps_total: 0,
        fir_taps_by_rate: vec![],
        notes: vec![],
        notices: vec![],
        input_count: usize::from(supports > 0),
        scorecard: vec![],
        late_energy: vec![],
    }
}

fn paths(supports: usize) -> MimoPaths {
    MimoPaths {
        fsiso: 120.0,
        paths: (0..supports)
            .map(|index| MimoPath {
                input: "L".into(),
                support: format!("SW{index}"),
                filter: MimoFilter::Iir {
                    gain_db: 0.0,
                    delay_ms: 0.0,
                    polarity: 1,
                    peq: vec![],
                    allpass: vec![],
                },
                low_hz: 20.0,
                delay_ms: 0.0,
            })
            .collect(),
    }
}

fn cache(project: &Project, supports: usize, compute: ComputeIdentity) -> CachedResults {
    let settings = calibration_from_project(project);
    let keys = ProjectKeys::of(project);
    let run = keys.run(&settings);
    let ProjectKeys {
        config,
        signature,
        target,
    } = keys;
    CachedResults {
        calibration: calibration_summary(),
        calibration_chain: SignalChain {
            sample_rate: 48_000,
            mains: vec![],
            subs: vec![],
            sub_bus_peq: vec![],
            main_extra_ms: 0.0,
            lift_ms: 0.0,
            latency_ms: 0.0,
        },
        mimo: Some(mimo_summary(supports)),
        measurement_signature: signature,
        target_key: target,
        engine_key: settings.engine_key(),
        run_key: Some(run.clone()),
        config_key: Some(config),
        mimo_key: Some(settings.mimo_key()),
        mimo_calibration_key: Some(run),
        labels: crate::cache::CachedRunLabels {
            mode: "mixed".into(),
            sample_rate_policy: Default::default(),
            ultra_ms: 100.0,
            latency_ms: 0.0,
            rc_hi_hz: 500.0,
            rc_bands: Vec::new(),
            lf_align: false,
            mode_decay: false,
            hf_phase: false,
            mimo_max_supports: 0,
        },
        mimo_paths: Some(paths(supports)),
        mimo_compute_key: compute,
    }
}

fn live_book(project: &Project, supports: usize, compute: ComputeIdentity) -> ResultBook {
    live_book_with_settings(
        project,
        calibration_from_project(project),
        measured_positions(project).len(),
        supports,
        compute,
    )
}

fn live_book_with_settings(
    project: &Project,
    settings: secs_types::calibration::CalibrationSettings,
    positions: usize,
    supports: usize,
    compute: ComputeIdentity,
) -> ResultBook {
    let keys = ProjectKeys::of(project);
    let run = keys.run(&settings);
    let ProjectKeys {
        config,
        signature,
        target,
    } = keys;
    let mut book = ResultBook::default();
    book.commit_calibration(
        CalibrationRun::metadata_only(
            calibration_summary(),
            settings.clone(),
            signature,
            target,
            config,
            run.clone(),
            positions,
        ),
        false,
    );
    book.commit_mimo(MimoResult {
        summary: mimo_summary(supports),
        settings_key: settings.mimo_key(),
        compute_key: compute,
        calibration_key: run,
        run: secs_engine::MimoRun {
            key: secs_engine::MimoKey::from_settings(&settings),
            ideal: Default::default(),
            paths: paths(supports),
            final_resp: vec![],
            applied: vec![],
            scorecard: vec![],
            late_energy: vec![],
            spl_mimo: vec![],
            notes: vec![],
            fir: false,
            compute: Default::default(),
        },
    });
    book
}

type CacheMutation = fn(&mut CachedResults);

fn gpu_compute() -> ComputeIdentity {
    ComputeIdentity::from(&ComputeStatus {
        preference: ComputePreference::Gpu,
        selected: ComputeBackend::Cuda,
        reason: ComputeReason::UserGpu,
        device: Some(secs_types::compute::GpuDeviceInfo {
            id: 1,
            name: "test".into(),
            compute_major: 8,
            compute_minor: 0,
            multiprocessors: 1,
            memory_bytes: 1,
            integrated: false,
            supported: true,
            recommended: true,
            reason: ComputeReason::Recommended,
        }),
        ..Default::default()
    })
}

#[test]
fn cached_result_book_centralizes_staleness_reasons_and_mimo_export_decisions() {
    let current = project(3, true);
    let cpu = ComputeIdentity::default();
    let fresh = cache(&current, 1, cpu.clone());
    let cases = [
        (
            "included",
            current.clone(),
            fresh.clone(),
            cpu.clone(),
            None,
            MimoExportDecision::Included,
        ),
        (
            "no supports",
            current.clone(),
            cache(&current, 0, cpu.clone()),
            cpu.clone(),
            None,
            MimoExportDecision::NoSupports,
        ),
        (
            "compute",
            current.clone(),
            fresh.clone(),
            gpu_compute(),
            None,
            MimoExportDecision::Stale,
        ),
        (
            "off",
            project(3, false),
            fresh.clone(),
            cpu.clone(),
            None,
            MimoExportDecision::Off,
        ),
        (
            "positions",
            project(2, true),
            cache(&project(2, true), 1, cpu.clone()),
            cpu.clone(),
            None,
            MimoExportDecision::TooFewPositions,
        ),
    ];
    for (name, project, cache, compute, stale_reason, decision) in cases {
        let summary = ResultBook::from_cache(Some(cache)).summary(&project, &compute);
        assert_eq!(
            summary.calibration.unwrap().stale_reason.as_deref(),
            stale_reason,
            "{name}"
        );
        assert_eq!(summary.mimo_export, decision, "{name}");
    }

    let stale_cases: [(&str, CacheMutation); 4] = [
        ("measurements", |cache| {
            cache.measurement_signature = "old".into()
        }),
        ("config", |cache| cache.config_key = Some("old".into())),
        ("settings", |cache| cache.engine_key = "old".into()),
        ("target", |cache| cache.target_key = "old".into()),
    ];
    for (reason, mutate) in stale_cases {
        let mut stale = fresh.clone();
        mutate(&mut stale);
        let summary = ResultBook::from_cache(Some(stale)).summary(&current, &cpu);
        assert_eq!(
            summary.calibration.unwrap().stale_reason.as_deref(),
            Some(reason)
        );
        assert_eq!(summary.mimo_export, MimoExportDecision::Stale);
    }

    let summary = ResultBook::from_cache(None).summary(&current, &cpu);
    assert_eq!(summary.mimo_export, MimoExportDecision::None);

    // A cache older than run keys cannot show which calibration its MIMO
    // came from: the calibration stays current, the MIMO does not.
    let mut keyless = fresh.clone();
    keyless.run_key = None;
    keyless.mimo_calibration_key = None;
    let summary = ResultBook::from_cache(Some(keyless)).summary(&current, &cpu);
    assert_eq!(summary.calibration.unwrap().stale_reason, None);
    assert!(summary.mimo.unwrap().stale);
    assert_eq!(summary.mimo_export, MimoExportDecision::Stale);

    let summary = ResultBook::from_cache(None).summary(&project(2, true), &cpu);
    assert_eq!(summary.mimo_export, MimoExportDecision::TooFewPositions);

    let summary = live_book(&current, 1, cpu.clone()).summary(&current, &cpu);
    assert_eq!(summary.calibration.unwrap().stale_reason, None);
    assert_eq!(summary.mimo_export, MimoExportDecision::Included);

    // A live run counts the positions its engine used, as upstream does.
    let calibration = calibration_from_project(&current);
    let summary =
        live_book_with_settings(&current, calibration, 2, 1, cpu.clone()).summary(&current, &cpu);
    assert_eq!(summary.calibration.unwrap().stale_reason, None);
    assert_eq!(summary.mimo_export, MimoExportDecision::TooFewPositions);

    let mut stale_settings = calibration_from_project(&current);
    stale_settings.low_limit = secs_types::calibration::LowLimit::Manual {
        hz: stale_settings.low_limit.rc_start_hz() + 1.0,
    };
    let summary = live_book_with_settings(&current, stale_settings, 3, 1, cpu.clone())
        .summary(&current, &cpu);
    assert_eq!(
        summary.calibration.unwrap().stale_reason.as_deref(),
        Some("settings")
    );
    assert_eq!(summary.mimo_export, MimoExportDecision::Stale);

    let live = live_book(&current, 1, cpu.clone());
    let mut changed_mimo = current.clone();
    let mut changed_settings = calibration_from_project(&changed_mimo);
    changed_settings.fsiso -= 1.0;
    store_calibration(&mut changed_mimo, &changed_settings);
    let summary = live.summary(&changed_mimo, &cpu);
    assert_eq!(summary.calibration.unwrap().stale_reason, None);
    assert_eq!(summary.mimo_export, MimoExportDecision::Stale);

    let changed = project(4, true);
    let live = live_book(&current, 1, cpu.clone());
    let summary = live.summary(&changed, &cpu);
    assert_eq!(
        summary.calibration.unwrap().stale_reason.as_deref(),
        Some("measurements")
    );
    assert_eq!(summary.mimo_export, MimoExportDecision::Stale);
}

#[test]
fn graphs_draw_mimo_without_supports_but_exports_need_them() {
    let current = project(3, true);
    let cpu = ComputeIdentity::default();
    let empty = live_book(&current, 0, cpu.clone());
    let verdict = empty.mimo(&current, &cpu);
    assert_eq!(verdict.decision, MimoExportDecision::NoSupports);
    assert!(matches!(verdict.shown(), Some(MimoView::Live(_))));
    assert!(verdict.exported().is_none());

    let full = live_book(&current, 1, cpu.clone());
    let verdict = full.mimo(&current, &cpu);
    assert!(matches!(verdict.shown(), Some(MimoView::Live(_))));
    assert!(matches!(verdict.exported(), Some(MimoView::Live(_))));

    let stale = full.mimo(&current, &gpu_compute());
    assert!(stale.shown().is_none());
    assert!(stale.exported().is_none());
}

#[test]
fn a_live_calibration_hides_the_cached_mimo_until_mimo_runs_again() {
    let current = project(3, true);
    let cpu = ComputeIdentity::default();
    let mut book = ResultBook::from_cache(Some(cache(&current, 1, cpu.clone())));
    let live = live_book(&current, 1, cpu.clone());
    let keys = ProjectKeys::of(&current);
    book.commit_calibration(
        CalibrationRun::metadata_only(
            calibration_summary(),
            calibration_from_project(&current),
            keys.signature,
            keys.target,
            keys.config,
            live.live_calibration().unwrap().run_key.clone(),
            3,
        ),
        false,
    );
    let summary = book.summary(&current, &cpu);
    assert!(summary.mimo.is_none());
    assert_eq!(summary.mimo_export, MimoExportDecision::None);
}

/// The book keeps the ID between requests, so a result that takes another's
/// place has to take its ID away too.
#[test]
fn the_design_id_follows_every_replaced_result_and_the_mimo_switch_td407() {
    let mut current = project(3, true);
    let cpu = ComputeIdentity::default();
    let expected = |supports| {
        let mimo = (supports > 0).then(|| paths(supports));
        Some(crate::design_export::design_id(&empty_chain(), mimo.as_ref()).unwrap())
    };

    let mut book = ResultBook::default();
    assert_eq!(book.design_id(&current, &cpu).unwrap(), None);
    for supports in [1, 2] {
        let mut cached = cache(&current, supports, cpu.clone());
        cached.calibration_chain = empty_chain();
        book.replace_cache(cached);
        assert_eq!(book.design_id(&current, &cpu).unwrap(), expected(supports));
    }

    let mut book = live_book(&current, 1, cpu.clone());
    assert_eq!(book.design_id(&current, &cpu).unwrap(), expected(1));
    let other = live_book(&current, 2, cpu.clone()).mimo.unwrap();
    book.commit_mimo(other);
    assert_eq!(book.design_id(&current, &cpu).unwrap(), expected(2));

    let mut settings = calibration_from_project(&current);
    settings.mimo_on = false;
    store_calibration(&mut current, &settings);
    assert_eq!(book.design_id(&current, &cpu).unwrap(), expected(0));
}

#[test]
fn calibration_signature_keeps_old_caches_without_curves() {
    let mut current = project(1, false);
    let identities = match &current.measurements {
        secs_project::PyJson::Array(entries) => entries
            .iter()
            .map(|entry| match entry {
                secs_project::PyJson::Object(fields) => fields
                    .iter()
                    .find(|(key, _)| key == "uuid")
                    .map(|(_, value)| value),
                _ => None,
            })
            .collect::<Vec<_>>(),
        _ => vec![],
    };
    let old_signature = format!(
        "{:?}:{identities:?}",
        secs_project::measurement_signature(&current)
    );
    assert_eq!(ProjectKeys::of(&current).signature, old_signature);

    let cached = cache(&current, 0, ComputeIdentity::default());
    assert_eq!(cached_stale_reason(&cached, &current), None);
    current
        .measurement_calibration
        .insert((1, "L".into()), 0x0123_4567_89ab_cdef);
    assert_ne!(ProjectKeys::of(&current).signature, old_signature);
    assert_eq!(cached_stale_reason(&cached, &current), Some("measurements"));
}

#[test]
fn only_legacy_runs_with_a_missing_crossover_sub_require_recalculation() {
    let cpu = ComputeIdentity::default();
    let mut current = Project::from_preset("2.1").unwrap();
    for (reference, other, affected) in [
        (r#""L":"l","SW1":"s""#, r#""L":"l""#, true),
        (r#""L":"l","SW1":"s""#, r#""L":"l","SW1":"s""#, false),
        (r#""L":"l""#, r#""L":"l","SW1":"s""#, false),
        (r#""L":"l","SW1":"s""#, r#""R":"r""#, false),
    ] {
        current.measurements = secs_project::loads(&format!(
            r#"[{{"pos":10,"ir":{{{other}}}}},{{"pos":2,"ir":{{{reference}}}}}]"#
        ))
        .unwrap();
        let mut saved = cache(&current, 1, cpu.clone());
        let fresh = ResultBook::from_cache(Some(saved.clone()));
        assert!(!fresh.calibration(&current).unwrap().stale());
        // The previous algorithm used just the measurement and UUID signature.
        saved.measurement_signature = format!("{:?}:[None, None]", measurement_signature(&current));
        let mut old_keys = ProjectKeys::of(&current);
        old_keys.signature.clone_from(&saved.measurement_signature);
        saved.run_key = Some(old_keys.run(&calibration_from_project(&current)));
        saved.mimo_calibration_key.clone_from(&saved.run_key);
        let old = ResultBook::from_cache(Some(saved));
        assert_eq!(old.calibration(&current).unwrap().stale(), affected);
        assert_eq!(old.summary(&current, &cpu).mimo.unwrap().stale, affected);
        for kind in [ExportKind::BeforeAfterMdat, ExportKind::StagedMdat] {
            assert_eq!(fresh.export_block(&current, &cpu, kind), None);
            assert_eq!(
                old.export_block(&current, &cpu, kind),
                affected.then_some(ExportBlock::StaleCache)
            );
        }
    }
}

#[test]
fn legacy_user_cpu_only_ignores_device_changes_for_iir_paths() {
    let current = project(3, true);
    let mut saved = cache(&current, 2, ComputeIdentity::default());
    let report = &mut saved.mimo.as_mut().unwrap().compute;
    report.requested = ComputePreference::Cpu;
    report.reason = Some(ComputeReason::UserCpu);
    let switched = |saved| ResultBook::from_cache(Some(saved)).summary(&current, &gpu_compute());
    let summary = switched(saved.clone());
    assert!(!summary.mimo.unwrap().stale);
    assert_eq!(summary.mimo_export, MimoExportDecision::Included);
    // Changing a setting still invalidates this IIR run.
    let mut edited = saved.clone();
    edited.mimo_key = None;
    assert!(switched(edited).mimo.unwrap().stale);
    // A stale summary label cannot turn a FIR path into an IIR one.
    saved.mimo_paths.as_mut().unwrap().paths[1].filter = MimoFilter::Fir {
        taps_48k: vec![1.0],
    };
    assert!(switched(saved).mimo.unwrap().stale);
}

#[test]
fn stale_reasons_prioritize_measurements_then_config_settings_and_target() {
    let project = Project::default();
    let keys = ProjectKeys::of(&project);
    let signature = keys.signature;
    let engine = calibration_from_project(&project).engine_key();
    let target = keys.target;
    let config = keys.config;
    assert_eq!(
        stale_reason("changed", "changed", "changed", Some("changed"), &project),
        Some("measurements")
    );
    assert_eq!(
        stale_reason(&signature, "changed", "changed", Some("changed"), &project),
        Some("config")
    );
    assert_eq!(
        stale_reason(&signature, "changed", "changed", Some(&config), &project),
        Some("settings")
    );
    assert_eq!(
        stale_reason(&signature, &engine, "changed", Some(&config), &project),
        Some("target")
    );
    assert_eq!(
        stale_reason(&signature, &engine, &target, Some(&config), &project),
        None
    );
    // audit #155 TD-10 (Q1): unknown config identity is not current.
    assert_eq!(
        stale_reason(&signature, &engine, &target, None, &project),
        Some("config")
    );
}

#[test]
fn xo_recommendation_staleness_ignores_xo_and_clears_after_recommendation() {
    let mut project = Project::from_preset("2.1").unwrap();
    let mut settings = calibration_from_project(&project);
    settings.xo_rec = vec![("프론트".into(), 80.0)];
    store_calibration(&mut project, &settings);
    let book = ResultBook::default();
    assert!(
        !book
            .summary(&project, &ComputeIdentity::default())
            .xo_rec_stale
    );

    settings.xo_rec_key = xo_rec_key(&project, &settings);
    store_calibration(&mut project, &settings);
    assert!(
        !book
            .summary(&project, &ComputeIdentity::default())
            .xo_rec_stale
    );

    settings.xo = vec![("프론트".into(), 100.0)];
    store_calibration(&mut project, &settings);
    assert!(
        !book
            .summary(&project, &ComputeIdentity::default())
            .xo_rec_stale
    );

    settings.boost_max_db = 6.0;
    store_calibration(&mut project, &settings);
    assert!(
        book.summary(&project, &ComputeIdentity::default())
            .xo_rec_stale
    );

    settings.xo_rec_key = xo_rec_key(&project, &settings);
    store_calibration(&mut project, &settings);
    assert!(
        !book
            .summary(&project, &ComputeIdentity::default())
            .xo_rec_stale
    );
}

#[test]
fn project_keys_strings_are_pinned() {
    let sample = Project::from_preset("2.1").unwrap();
    assert_eq!(
        ProjectKeys::of(&sample),
        ProjectKeys {
            config: "SpeakerConfig { speakers: [Speaker { role: \"L\", size: \"small\", bands: [Band { band: \"FULL\", out: 1, pol: \"+\" }] }, Speaker { role: \"R\", size: \"small\", bands: [Band { band: \"FULL\", out: 2, pol: \"+\" }] }, Speaker { role: \"SW1\", size: \"sub\", bands: [Band { band: \"SUB\", out: 3, pol: \"+\" }] }], device: \"\", preset: \"2.1\", biamp_default: false }:[]".into(),
            signature: "[]:[]".into(),
            target: "[(FloatKey(25.0), FloatKey(2.0)), (FloatKey(80.0), FloatKey(2.0)), (FloatKey(200.0), FloatKey(0.0)), (FloatKey(1000.0), FloatKey(0.0)), (FloatKey(16000.0), FloatKey(-2.0))]".into(),
        }
    );
}

#[test]
fn inputs_unchanged_since_is_false_after_a_config_settings_or_target_change() {
    let sample = Project::from_preset("2.1").unwrap();
    let settings = calibration_from_project(&sample);
    let book = live_book(&sample, 0, ComputeIdentity::default());
    assert!(book.inputs_unchanged_since(&ProjectKeys::of(&sample), &settings));

    let mut changed = sample.clone();
    changed.config.device = "changed".into();
    assert!(!book.inputs_unchanged_since(&ProjectKeys::of(&changed), &settings));

    let mut changed_settings = settings.clone();
    changed_settings.boost_max_db += 1.0;
    assert!(!book.inputs_unchanged_since(&ProjectKeys::of(&sample), &changed_settings));

    let mut changed = sample.clone();
    changed.target.points[0].1 += 1.0;
    assert!(!book.inputs_unchanged_since(&ProjectKeys::of(&changed), &settings));
}

pub(super) fn empty_chain() -> SignalChain {
    SignalChain {
        sample_rate: 48_000,
        mains: vec![],
        subs: vec![],
        sub_bus_peq: vec![],
        main_extra_ms: 0.0,
        lift_ms: 0.0,
        latency_ms: 0.0,
    }
}

fn sub_channel() -> secs_types::chain::SubChannel {
    secs_types::chain::SubChannel {
        role: "SW1".into(),
        gain_db: 0.0,
        delay_ms: 0.0,
        polarity: 1,
        allpass: vec![],
        hp_hz: 0.0,
        hp_type: secs_types::chain::BandType::Lr24,
        lp_hz: 0.0,
        lp_type: secs_types::chain::BandType::Lr24,
        peq: vec![],
        mode: "auto".into(),
    }
}

#[test]
fn export_decisions_and_recorded_states() {
    use MimoExportDecision::*;
    let mut records = Vec::new();
    for has_subs in [false, true] {
        for cached in [false, true] {
            for calibration_stale in [false, true] {
                for requested in [Included, Off, None, Stale, TooFewPositions, NoSupports] {
                    let project = project(
                        if requested == TooFewPositions { 2 } else { 3 },
                        requested != Off,
                    );
                    let compute = ComputeIdentity::default();
                    let mut book = if cached {
                        ResultBook::from_cache(Some(cache(
                            &project,
                            usize::from(requested != NoSupports),
                            compute.clone(),
                        )))
                    } else {
                        live_book(
                            &project,
                            usize::from(requested != NoSupports),
                            compute.clone(),
                        )
                    };
                    if cached {
                        let cache = book.cached.as_mut().unwrap();
                        if has_subs {
                            cache.calibration_chain.subs.push(sub_channel());
                        }
                        if requested == None {
                            cache.mimo = Option::None;
                        }
                        if requested == Stale {
                            cache.mimo_key = Some("changed".into());
                        }
                        if calibration_stale {
                            cache.engine_key.push_str("changed");
                        }
                    } else {
                        let run = book.calibration.as_mut().unwrap();
                        if has_subs {
                            let CalibrationDesign::MetadataOnly(chain) = &mut run.design else {
                                unreachable!()
                            };
                            chain.subs.push(sub_channel());
                        }
                        if calibration_stale {
                            run.signature.push_str("changed");
                        }
                        if requested == None {
                            book.mimo = Option::None;
                        }
                        if requested == Stale {
                            book.mimo.as_mut().unwrap().settings_key.push_str("changed");
                        }
                    }
                    let summary = book.summary(&project, &compute);
                    let decision =
                        if calibration_stale && matches!(requested, Included | NoSupports) {
                            Stale
                        } else {
                            requested
                        };
                    assert_eq!(summary.mimo_export, decision);
                    assert_eq!(
                        summary.mimo_shown,
                        matches!(decision, Included | NoSupports)
                    );
                    let kinds = [
                        ExportKind::CamillaDsp,
                        ExportKind::StagedMdat,
                        ExportKind::BeforeAfterMdat,
                        ExportKind::FilterText,
                        ExportKind::EqualizerApo,
                        ExportKind::Convolution,
                    ];
                    assert_eq!(
                        summary
                            .exports
                            .iter()
                            .map(|entry| entry.kind)
                            .collect::<Vec<_>>(),
                        kinds
                    );
                    for entry in &summary.exports {
                        let expected = if cached
                            && calibration_stale
                            && matches!(
                                entry.kind,
                                ExportKind::StagedMdat | ExportKind::BeforeAfterMdat
                            ) {
                            Some(ExportBlock::StaleCache)
                        } else if entry.kind == ExportKind::FilterText && has_subs {
                            Some(ExportBlock::Subs)
                        } else if entry.kind == ExportKind::FilterText && decision == Included {
                            Some(ExportBlock::Mimo)
                        } else {
                            Option::None
                        };
                        assert_eq!(entry.block, expected);
                        assert_eq!(
                            entry.block,
                            book.export_block(&project, &compute, entry.kind)
                        );
                        assert_eq!(
                            entry.warning,
                            (expected.is_none() && decision == NoSupports)
                                .then_some(ExportWarning::MimoWithoutSupports)
                        );
                    }
                    let entry = serde_json::json!({
                        "params": { "has_subs": has_subs, "stale_cache": cached && calibration_stale, "mimo_export": decision },
                        "data": { "mimo_shown": summary.mimo_shown, "exports": summary.exports }
                    });
                    if !records.contains(&entry) {
                        records.push(entry);
                    }
                }
            }
        }
    }
    crate::recorded_answers::check("export_states", &serde_json::json!(records));
}

/// The place of MIMO in an export for every state it is decided from, so the
/// screen's mock looks the order of these checks up instead of keeping its own
/// (ADR 0052, audit #266 TD-282). Without a result there is nothing to be
/// stale or without supports, so both are recorded as false.
#[test]
fn mimo_decisions_are_recorded_for_every_state() {
    let compute = ComputeIdentity::default();
    let mut records = Vec::new();
    for mimo_on in [false, true] {
        for enough_positions in [false, true] {
            for (has_result, stale, has_supports) in [
                (false, false, false),
                (true, false, false),
                (true, false, true),
                (true, true, false),
                (true, true, true),
            ] {
                let positions = secs_types::rules::MIMO_MIN_POSITIONS;
                let project = project(positions - usize::from(!enough_positions), mimo_on);
                let mut book = live_book(&project, usize::from(has_supports), compute.clone());
                if !has_result {
                    book.mimo = None;
                } else if stale {
                    book.mimo.as_mut().unwrap().settings_key.push_str("changed");
                }
                let summary = book.summary(&project, &compute);
                assert_eq!(
                    summary.mimo.map(|mimo| mimo.stale),
                    has_result.then_some(stale)
                );
                records.push(serde_json::json!({
                    "params": { "mimo_on": mimo_on, "enough_positions": enough_positions, "has_result": has_result, "stale": stale, "has_supports": has_supports },
                    "data": summary.mimo_export,
                }));
            }
        }
    }
    crate::recorded_answers::check("mimo_decisions", &serde_json::json!(records));
}

#[test]
fn fir_rate_totals_round_each_path_and_restore_legacy_caches() {
    let project = project(3, true);
    let compute = ComputeIdentity::default();
    let mut cached = cache(&project, 2, compute.clone());
    let support_paths = cached.mimo_paths.as_mut().unwrap();
    for path in &mut support_paths.paths {
        path.filter = MimoFilter::Fir {
            taps_48k: vec![1.0; 3],
        };
    }
    let summary = cached.mimo.as_mut().unwrap();
    summary.kind = "fir".into();
    summary.fir_taps_by_rate.clear();
    let expected = secs_types::rules::OUTPUT_RATES
        .into_iter()
        .map(|rate| RateTaps {
            rate,
            taps: support_paths
                .paths
                .iter()
                .map(|path| secs_dsp::rate::taps_at(path.filter.fir_len_48k(), rate))
                .sum(),
        })
        .collect::<Vec<_>>();
    let mut live = live_book(&project, 2, compute.clone());
    live.mimo.as_mut().unwrap().run.paths = support_paths.clone();
    live.mimo.as_mut().unwrap().run.fir = true;
    assert_eq!(
        live.summary(&project, &compute)
            .mimo
            .unwrap()
            .fir_taps_by_rate,
        expected
    );
    let restored = ResultBook::from_cache(Some(cached)).summary(&project, &compute);
    assert_eq!(restored.mimo.unwrap().fir_taps_by_rate, expected);
    assert_eq!(expected[2].taps, 12);
    assert_eq!(secs_dsp::rate::taps_at(6, 88_200), 11);
    assert!(mimo_taps_by_rate(&paths(2), false).is_empty());
}

#[test]
fn mdat_names_use_the_export_run_settings_not_edited_live_settings() {
    let mut project = project(3, true);
    let compute = ComputeIdentity::default();
    let book = live_book(&project, 0, compute.clone());
    let old = calibration_from_project(&project);
    let mut edited = old.clone();
    edited.mode = secs_types::calibration::Mode::Ultra;
    edited.ultra_ms = 75.0;
    store_calibration(&mut project, &edited);
    for entry in book.summary(&project, &compute).mdat_file_names {
        assert_eq!(
            entry.name,
            secs_export::rew_mdat_filename(entry.scope, &old.label())
        );
    }
    // Cached mdat is replayed with the current project settings.
    let cached = ResultBook::from_cache(Some(cache(&project, 0, compute.clone())));
    for entry in cached.summary(&project, &compute).mdat_file_names {
        assert_eq!(
            entry.name,
            secs_export::rew_mdat_filename(entry.scope, &edited.label())
        );
    }
}

/// Small synthetic FIR paths used only by the UI's mock and gallery.
#[test]
fn recorded_fir_fixture_taps() {
    let entries: Vec<_> = [0, 3, 1536, 2048, 8000, 8192].into_iter().map(|taps| {
        let mut support_paths = paths(1);
        support_paths.paths[0].filter = MimoFilter::Fir { taps_48k: vec![0.0; taps] };
        serde_json::json!({ "params": { "taps": taps }, "data": mimo_taps_by_rate(&support_paths, true) })
    }).collect();
    crate::recorded_answers::check("fir_fixture_taps", &serde_json::json!(entries));
}

#[test]
fn the_export_note_names_the_mimo_runs_own_support_cap() {
    let mut project = project(3, true);
    let mut settings = calibration_from_project(&project);
    settings.mimo_max_supports = 2;
    store_calibration(&mut project, &settings);
    let compute = ComputeIdentity::default();
    let mut cached = cache(&project, 1, compute.clone());
    cached.labels.mimo_max_supports = 4;
    let book = ResultBook::from_cache(Some(cached));
    let now = crate::LocalTime {
        year: 2024,
        month: 1,
        day: 2,
        hour: 3,
        minute: 4,
        second: 5,
    };
    let note = crate::export_run::describe(&book, &project, &compute, now)
        .unwrap()
        .camilla()
        .note;
    assert!(note.contains("max 2 per input"), "{note}");
}

#[test]
fn cached_rc_pieces_use_the_basis_recorded_at_calibration() {
    use secs_types::calibration::RcHiBasis;
    let project = project(3, false);
    let compute = ComputeIdentity::default();
    let pieces = |basis, hz| {
        let mut cached = cache(&project, 0, compute.clone());
        cached.calibration.notes = vec![secs_types::notes::Note::RcLimit {
            hz,
            auto: true,
            schroeder_hz: Some(280.),
            basis,
            factor: 2,
            band_hz: Some(310.),
            band_t60_s: Some(0.8),
            positions: Some(3),
        }];
        let book = ResultBook::from_cache(Some(cached));
        let now = crate::LocalTime {
            year: 2024,
            month: 1,
            day: 2,
            hour: 3,
            minute: 4,
            second: 5,
        };
        crate::export_run::describe(&book, &project, &compute, now)
            .unwrap()
            .filters()
            .rc_pieces
            .join(" ")
    };
    let agreement = pieces(RcHiBasis::Agreement, 210.);
    assert!(
        agreement.contains("3곳") && !agreement.contains("룸 볼륨"),
        "{agreement}"
    );
    let lenient = pieces(RcHiBasis::Lenient, 500.);
    assert!(lenient.contains("대역 310 Hz × 2"), "{lenient}");
}
