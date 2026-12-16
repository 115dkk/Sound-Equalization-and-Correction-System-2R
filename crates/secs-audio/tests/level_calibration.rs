#![allow(deprecated)]
#![forbid(unsafe_code)]
use secs_audio::level::{analyse_level, level_signal};
use secs_audio::*;
use secs_dsp::fft;

#[test]
fn calibration_files_and_rew_spl_reference() {
    let analog = MicCalibration::parse(include_str!("data/analog.cal")).unwrap();
    let usb = MicCalibration::parse(include_str!("data/usb.cal")).unwrap();
    assert_eq!(analog.spl_reference().unwrap().offset_db, 120.0);
    assert_eq!(usb.usb_sens_factor_db(), Some(-18.25));
    assert!(usb.spl_reference().is_none());
    assert_eq!(usb.points()[2].phase_degrees, Some(-20.0));
    let reference = SplReference::from_usb(&usb, -12.0).unwrap();
    assert_eq!(reference.offset_db, 124.25);
    let samples = level_signal(
        LevelSignal::SubSine { frequency: 1000.0 },
        48_000,
        -26.0,
        1.0,
    )
    .unwrap();
    let report = analyse_level(&samples, 48_000, Some(&analog), None).unwrap();
    assert!((report.spl_db.unwrap() - 94.0).abs() < 1e-9);
    let report = analyse_level(&samples, 48_000, Some(&usb), Some(reference)).unwrap();
    assert!((report.spl_db.unwrap() - 96.25).abs() < 1e-9);
    let no_reference = analyse_level(&samples, 48_000, Some(&usb), None).unwrap();
    assert!(no_reference.spl_db.is_none());
}

#[test]
fn malformed_calibrations_return_errors_without_panics() {
    for text in [
        "",
        "20 0",
        "20 NaN\n1000 0",
        "0 0\n1000 0",
        "1000 0\n20 0",
        "20 0\n20 1",
        "Sens Factor = broken\n20 0\n1000 0",
        "Sensitivity NaN dBFS\n20 0\n1000 0",
        "20 0 nope\n1000 0",
        "20 0 0 0\n1000 0",
        "Sensitivity -20 dBFS\nSensitivity -10 dBFS\n20 0\n1000 0",
    ] {
        assert!(MicCalibration::parse(text).is_err(), "{text}");
    }
    for n in 0..256 {
        let text = format!(
            "20 {}\n1000 {}",
            char::from_u32(n).unwrap(),
            char::from_u32(255 - n).unwrap()
        );
        let parsed = std::panic::catch_unwind(|| MicCalibration::parse(&text))
            .expect("malformed calibration must not panic");
        let error = parsed.unwrap_err();
        assert!(matches!(error, AudioError::UnsupportedFormat(_)));
        assert!(!error.to_string().is_empty());
    }
}

#[test]
fn level_known_signals_and_clipping() {
    let sine = level_signal(LevelSignal::SubSine { frequency: 50.0 }, 48_000, -20.0, 1.0).unwrap();
    let report = analyse_level(&sine, 48_000, None, None).unwrap();
    assert!((report.input_dbfs + 20.0).abs() < 1e-10);
    assert!((report.peak_dbfs - (-20.0 + 10.0 * 2_f64.log10())).abs() < 1e-10);
    assert!(!report.clip);
    assert!(
        analyse_level(&[0.9, -0.9], 48_000, None, None)
            .unwrap()
            .clip
    );
    assert!(
        !analyse_level(&[10_f64.powf(-1.0 / 20.0)], 48_000, None, None)
            .unwrap()
            .clip
    );
    let pink = level_signal(LevelSignal::Pink, 48_000, -20.0, 1.0).unwrap();
    assert_eq!(
        pink,
        level_signal(LevelSignal::Pink, 48_000, -20.0, 1.0).unwrap()
    );
    assert!((analyse_level(&pink, 48_000, None, None).unwrap().input_dbfs + 20.0).abs() < 1e-10);
}

#[test]
fn sub_noise_is_deterministic_band_limited_pink() {
    let burst = || level_signal(LevelSignal::SubNoise, 48_000, -20.0, 2.5).unwrap();
    let samples = burst();
    assert_eq!(samples, burst());
    let report = analyse_level(&samples, 48_000, None, None).unwrap();
    assert!((report.input_dbfs + 20.0).abs() < 1e-10);

    let spectrum = fft::rfft(&samples);
    let total: f64 = spectrum.iter().map(|x| x.norm_sqr()).sum();
    // At 2.5 s the 30 and 80 Hz edges are bins 75 and 200, inclusive.
    let band: f64 = spectrum[75..=200].iter().map(|x| x.norm_sqr()).sum();
    assert!(band / total >= 0.99);
    let reference = spectrum[75].norm_sqr() * 75.0;
    for (i, bin) in spectrum.iter().enumerate().take(201).skip(75) {
        assert!((bin.norm_sqr() * i as f64 / reference - 1.0).abs() < 1e-10);
    }
}

#[test]
fn sub_noise_accepts_every_pink_level() {
    for rate in [44_100, 48_000, 96_000, 192_000] {
        let crest = |signal| {
            let samples = level_signal(signal, rate, -20.0, 2.5).unwrap();
            let report = analyse_level(&samples, rate, None, None).unwrap();
            let db = report.peak_dbfs - report.input_dbfs;
            level_signal(signal, rate, -db - 1e-6, 2.5).unwrap();
            assert!(level_signal(signal, rate, -db + 1e-6, 2.5).is_err());
            db
        };
        // Gain scales the entire burst, so the highest non-clipping RMS is -crest.
        let pink = crest(LevelSignal::Pink);
        let sub = crest(LevelSignal::SubNoise);
        eprintln!("{rate} Hz crest: pink {pink:.6} dB, sub {sub:.6} dB");
        assert!(sub <= pink, "{rate} Hz: {sub} > {pink}");
        level_signal(LevelSignal::SubNoise, rate, -pink, 2.5).unwrap();
    }
}

#[test]
fn sub_noise_resists_a_50_hz_room_null() {
    // Remove only the 50 Hz bin on a 2 Hz grid, center the impulse and
    // match the flat path's broadband (white noise) gain by Parseval's theorem.
    let n = 24_000;
    let mut response = vec![fft::Complex64::from(1.0); n / 2 + 1];
    response[25] = fft::Complex64::default();
    let mut notch = fft::irfft(&response, n);
    notch.rotate_right(n / 2);
    let gain = notch.iter().map(|x| x * x).sum::<f64>().sqrt();
    for x in &mut notch {
        *x /= gain;
    }
    let room = SimRoom::new(
        48_000,
        vec![vec![vec![1.0]], vec![notch]],
        0,
        f64::NEG_INFINITY,
        1,
    )
    .unwrap();
    let input = LevelInput {
        endpoint: room.endpoint(),
        channel: 1,
        calibration: None,
        spl_reference: None,
    };
    let measure = |signal, channel| {
        let output = LevelOutput {
            endpoint: room.endpoint(),
            channel,
            sample_rate: 48_000,
            signal,
            share: SharePreference::Auto,
        };
        level::level_check_cancellable(&room, &output, &input, -20.0, 2.5, &CancelToken::new())
            .unwrap()
            .input_dbfs
    };
    let difference = |signal| measure(signal, 1) - measure(signal, 2);
    let sine = difference(LevelSignal::SubSine { frequency: 50.0 });
    let noise = difference(LevelSignal::SubNoise).abs();
    eprintln!("50 Hz room null: sine {sine:.6} dB, sub noise {noise:.6} dB");
    assert!(sine > 10.0);
    assert!(noise < 2.0);
}

#[test]
fn level_check_uses_simulated_capture_and_calibration() {
    let room = SimRoom::new(48_000, vec![vec![vec![0.5]]], 2317, f64::NEG_INFINITY, 1).unwrap();
    let output = LevelOutput {
        endpoint: room.endpoint(),
        channel: 1,
        sample_rate: 48_000,
        signal: LevelSignal::Pink,
        share: SharePreference::Auto,
    };
    let input = LevelInput {
        endpoint: room.endpoint(),
        channel: 1,
        calibration: Some(MicCalibration::parse(include_str!("data/analog.cal")).unwrap()),
        spl_reference: None,
    };
    let measured = level_check(&room, &output, &input, -20.0, 1.0).unwrap();
    assert!((measured.input_dbfs - (-20.0 + 20.0 * 0.5_f64.log10())).abs() < 1e-6);
    assert!((measured.spl_db.unwrap() - 20.0 * 0.5_f64.log10() - 100.0).abs() < 1e-6);
}
