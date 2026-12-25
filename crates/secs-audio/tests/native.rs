#![forbid(unsafe_code)]
use secs_audio::estimator::SweepEstimator;
use secs_audio::session::SessionEvent;
use secs_audio::*;
use secs_dsp::fft;

fn impulse(n: usize, at: usize, gain: f64) -> Vec<f64> {
    let mut v = vec![0.0; n];
    v[at] = gain;
    v
}
fn onset(v: &[f32]) -> usize {
    let peak = v.iter().map(|x| x.abs()).fold(0.0_f32, f32::max);
    v.iter().position(|x| x.abs() >= peak * 0.1).unwrap()
}
fn band_error(measured: &MeasuredRole, expected: &[f64], latency: usize) -> f64 {
    let n = (expected.len() + measured.ir.len() + latency + 4096).next_power_of_two();
    let mut a = vec![0.0; n];
    let mut b = vec![0.0; n];
    let start = (measured.t0 * f64::from(measured.sample_rate)).round() as isize;
    for (i, &x) in measured.ir.iter().enumerate() {
        let j = start + i as isize;
        if j >= 0 && (j as usize) < n {
            a[j as usize] = f64::from(x);
        }
    }
    b[latency..latency + expected.len()].copy_from_slice(expected);
    let a = fft::rfft(&a);
    let b = fft::rfft(&b);
    let mut e = 0.0;
    let mut p = 0.0;
    for (i, (a, b)) in a.iter().zip(&b).enumerate() {
        let f = i as f64 * f64::from(measured.sample_rate) / n as f64;
        if (20.0..=20_000.0).contains(&f) {
            e += (a - b).norm_sqr();
            p += b.norm_sqr();
        }
    }
    10.0 * (e / p).log10()
}

#[test]
fn sim_round_trip_rates_lengths_latencies_and_relative_arrivals() {
    for (fs, length, latency) in [
        (44_100, "64k", 0),
        (48_000, "128k", 127),
        (96_000, "64k", 1001),
        (48_000, "256k", 4096),
    ] {
        let mut left = impulse(1000, 137, 0.7);
        left[500] = 0.12;
        let mut right = impulse(1000, 204, 0.4);
        right[700] = -0.07;
        let room = SimRoom::new(
            fs,
            vec![vec![left.clone()], vec![right.clone()]],
            latency,
            f64::NEG_INFINITY,
            3,
        )
        .unwrap();
        let mut plan = MeasurementPlan::new(
            room.endpoint(),
            room.endpoint(),
            vec![
                RoleOutput {
                    role: "L".into(),
                    channel: 1,
                },
                RoleOutput {
                    role: "R".into(),
                    channel: 2,
                },
            ],
        );
        plan.sample_rate = fs;
        plan.sweep_length = length.into();
        let got = measure_position(&room, &plan, 1, &CancelToken::new(), &mut |_| {}).unwrap();
        let arrivals: Vec<_> = got
            .roles
            .iter()
            .map(|r| r.t0 * f64::from(fs) + onset(&r.ir) as f64)
            .collect();
        assert!(
            (arrivals[1] - arrivals[0] - 67.0).abs() <= 1.0,
            "{arrivals:?}"
        );
        for (r, expected) in got.roles.iter().zip([&left, &right]) {
            let error = band_error(r, expected, latency);
            println!(
                "roundtrip fs={fs} length={length} latency={latency} role={} band_error_db={error:.3}",
                r.role
            );
            assert!(error < -60.0, "{error}");
            assert!(r.ir.len() >= 2 * fs as usize);
        }
    }
}

#[test]
fn loopback_recovers_absolute_latency() {
    for latency in [0, 17, 2000] {
        let room = SimRoom::new(
            48_000,
            vec![vec![impulse(600, 181, 0.5), vec![1.0]]],
            latency,
            f64::NEG_INFINITY,
            5,
        )
        .unwrap();
        let mut plan = MeasurementPlan::new(
            room.endpoint(),
            room.endpoint(),
            vec![RoleOutput {
                role: "L".into(),
                channel: 1,
            }],
        );
        plan.sweep_length = "64k".into();
        plan.loopback_input_channel = Some(2);
        let got = measure_position(&room, &plan, 1, &CancelToken::new(), &mut |_| {}).unwrap();
        assert_eq!(got.latency_samples, Some(latency));
        let r = &got.roles[0];
        // Absolute loopback uses the peak, not the engine's 10% onset (a
        // band-limited impulse has real pre-ringing before that peak).
        let peak =
            r.ir.iter()
                .enumerate()
                .max_by(|(_, a), (_, b)| a.abs().total_cmp(&b.abs()))
                .unwrap()
                .0;
        assert!((r.t0 * 48_000.0 + peak as f64 - 181.0).abs() <= 1.0);
    }
}

#[test]
fn cancellation_during_position_returns_no_roles() {
    let room = SimRoom::new(48_000, vec![vec![vec![1.0]]], 0, f64::NEG_INFINITY, 1).unwrap();
    let mut plan = MeasurementPlan::new(
        room.endpoint(),
        room.endpoint(),
        vec![
            RoleOutput {
                role: "L".into(),
                channel: 1,
            },
            RoleOutput {
                role: "R".into(),
                channel: 1,
            },
        ],
    );
    plan.sweep_length = "64k".into();
    let cancel = CancelToken::new();
    let result = measure_position(&room, &plan, 1, &cancel, &mut |event| {
        if matches!(event, SessionEvent::OutputStarted { .. }) {
            cancel.cancel();
        }
    });
    assert!(matches!(result, Err(AudioError::Cancelled)));
    // The backend can be reused after cancellation (both handles were dropped).
    let reused = measure_position(&room, &plan, 1, &CancelToken::new(), &mut |_| {}).unwrap();
    assert_eq!(
        reused
            .roles
            .iter()
            .map(|role| role.role.as_str())
            .collect::<Vec<_>>(),
        ["L", "R"]
    );
}

#[test]
fn measure_position_reports_a_capture_gap_td220() {
    let run = |discontinuous_reads| {
        let room = SimRoom::new(
            48_000,
            vec![vec![impulse(256, 12, 0.7)], vec![impulse(256, 20, 0.5)]],
            31,
            -80.0,
            7,
        )
        .unwrap()
        .with_discontinuous_reads(discontinuous_reads);
        let mut plan = MeasurementPlan::new(
            room.endpoint(),
            room.endpoint(),
            vec![
                RoleOutput {
                    role: "L".into(),
                    channel: 1,
                },
                RoleOutput {
                    role: "R".into(),
                    channel: 2,
                },
            ],
        );
        plan.sweep_length = "64k".into();
        measure_position(&room, &plan, 1, &CancelToken::new(), &mut |_| {})
    };

    assert!(matches!(
        run(true),
        Err(AudioError::Recording {
            issue: RecordingIssue::Gap,
            ..
        })
    ));
    let measured = run(false).unwrap();
    assert_eq!(
        measured
            .roles
            .iter()
            .map(|role| role.role.as_str())
            .collect::<Vec<_>>(),
        ["L", "R"]
    );
    assert!(measured.roles.iter().all(|role| role.snr_db.is_finite()));
}

#[test]
fn dolby_golden_ir_round_trip() {
    let fixture = secs_oracle::Fixture::load("engine_inputs", "dolby");
    let roles = fixture.inputs()["measurements"][0][1].as_array().unwrap();
    let mut paths = Vec::new();
    for role in roles.iter().take(2) {
        let name = role[1]["samples"]["blob"].as_str().unwrap();
        let bytes = std::fs::read(secs_oracle::goldens().join("engine_inputs").join(name)).unwrap();
        let ir = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|x| f64::from(f32::from_le_bytes(*x)))
            .collect::<Vec<_>>();
        paths.push(vec![ir]);
    }
    let room = SimRoom::new(48_000, paths.clone(), 223, f64::NEG_INFINITY, 1).unwrap();
    let mut plan = MeasurementPlan::new(
        room.endpoint(),
        room.endpoint(),
        vec![
            RoleOutput {
                role: "L".into(),
                channel: 1,
            },
            RoleOutput {
                role: "R".into(),
                channel: 2,
            },
        ],
    );
    plan.sweep_length = "128k".into();
    plan.window.pre_roll_seconds = 0.25;
    plan.window.noise_seconds = 0.5;
    plan.window.post_onset_seconds = 4.0;
    let got = measure_position(&room, &plan, 1, &CancelToken::new(), &mut |_| {}).unwrap();
    for (r, path) in got.roles.iter().zip(&paths) {
        let error = band_error(r, &path[0], 223);
        println!("dolby {} band_error_db={error:.3}", r.role);
        assert!(error < -60.0, "{error}");
    }
    let original: Vec<_> = paths
        .iter()
        .map(|p| onset(&p[0].iter().map(|x| *x as f32).collect::<Vec<_>>()) as f64)
        .collect();
    let measured: Vec<_> = got
        .roles
        .iter()
        .map(|r| r.t0 * 48_000.0 + onset(&r.ir) as f64)
        .collect();
    assert!(((measured[1] - measured[0]) - (original[1] - original[0])).abs() <= 1.0);
}

#[test]
fn snr_matches_known_white_noise_within_one_db() {
    let fs = 48_000;
    let estimator = SweepEstimator::new(fs, 20.0, 20_000.0, 65_536, -20.0, 0.005).unwrap();
    // Independent reference: Farina direct response to the emitted sweep.
    let response = estimator.estimate_raw(&estimator.test_signal);
    let center = estimator.test_signal.len() - 1;
    let energy = response[center..center + 480]
        .iter()
        .map(|x| x * x)
        .sum::<f64>()
        / 480.0;
    let noise_gain = estimator.inverse_filter.iter().map(|x| x * x).sum::<f64>();
    for noise_db in [-50.0, -65.0] {
        let room = SimRoom::new(fs, vec![vec![impulse(500, 120, 1.0)]], 15, noise_db, 498).unwrap();
        let mut plan = MeasurementPlan::new(
            room.endpoint(),
            room.endpoint(),
            vec![RoleOutput {
                role: "L".into(),
                channel: 1,
            }],
        );
        plan.sweep_length = "64k".into();
        let got = measure_position(&room, &plan, 1, &CancelToken::new(), &mut |_| {}).unwrap();
        let expected = 10.0 * (energy / (10_f64.powf(noise_db / 10.0) * noise_gain)).log10();
        println!(
            "snr noise={noise_db} expected={expected:.3} measured={:.3}",
            got.roles[0].snr_db
        );
        assert!((got.roles[0].snr_db - expected).abs() < 1.0);
    }
}

/// A room whose devices misbehave: the capture clock runs `ppm` fast, the output
/// loses its first `muted` frames, and `disturb(seconds)` adds to the microphone.
struct Rig {
    room: SimRoom,
    ppm: f64,
    muted: usize,
    disturb: fn(f64) -> f64,
}
struct RigOutput {
    inner: Box<dyn OutputSession>,
    channels: usize,
    ppm: f64,
    muted: usize,
}
struct RigInput {
    inner: Box<dyn InputSession>,
    spec: StreamSpec,
    disturb: fn(f64) -> f64,
    cursor: usize,
}

impl Rig {
    fn new(room: SimRoom, ppm: f64) -> Self {
        Self {
            room,
            ppm,
            muted: 0,
            disturb: |_| 0.0,
        }
    }
}
impl AudioBackend for Rig {
    fn name(&self) -> &'static str {
        "rig"
    }
    fn enumerate(&self) -> Result<Vec<Endpoint>, AudioError> {
        self.room.enumerate()
    }
    fn probe(
        &self,
        endpoint: &Endpoint,
        direction: Direction,
        spec: StreamSpec,
        mode: ShareMode,
    ) -> Result<ProbeResult, AudioError> {
        self.room.probe(endpoint, direction, spec, mode)
    }
    fn open_output(
        &self,
        endpoint: &Endpoint,
        spec: StreamSpec,
        mode: ShareMode,
    ) -> Result<Box<dyn OutputSession>, AudioError> {
        let inner = self.room.open_output(endpoint, spec, mode)?;
        Ok(Box::new(RigOutput {
            inner,
            channels: usize::from(spec.channels),
            ppm: self.ppm,
            muted: self.muted,
        }))
    }
    fn open_input(
        &self,
        endpoint: &Endpoint,
        spec: StreamSpec,
        mode: ShareMode,
    ) -> Result<Box<dyn InputSession>, AudioError> {
        let inner = self.room.open_input(endpoint, spec, mode)?;
        Ok(Box::new(RigInput {
            inner,
            spec,
            disturb: self.disturb,
            cursor: 0,
        }))
    }
}
impl OutputSession for RigOutput {
    fn play_to_completion(
        &mut self,
        interleaved: &[f32],
        cancel: &CancelToken,
    ) -> Result<PlaybackReport, AudioError> {
        let mut played = interleaved.to_vec();
        played[..self.muted * self.channels].fill(0.0);
        if self.ppm != 0.0 {
            played = on_a_fast_clock(&played, self.channels, self.ppm);
        }
        let report = self.inner.play_to_completion(&played, cancel)?;
        let frames = (interleaved.len() / self.channels) as u64;
        Ok(PlaybackReport {
            frames_submitted: frames,
            frames_drained: frames,
            ..report
        })
    }
}
impl InputSession for RigInput {
    fn start(&mut self) -> Result<(), AudioError> {
        self.inner.start()
    }
    fn read_into(
        &mut self,
        dst: &mut [f32],
        cancel: &CancelToken,
    ) -> Result<CaptureRead, AudioError> {
        let read = self.inner.read_into(dst, cancel)?;
        let channels = usize::from(self.spec.channels);
        for frame in dst.chunks_exact_mut(channels).take(read.frames) {
            let time = self.cursor as f64 / f64::from(self.spec.sample_rate);
            frame[0] += (self.disturb)(time) as f32;
            self.cursor += 1;
        }
        Ok(read)
    }
    fn stop(&mut self) -> Result<(), AudioError> {
        self.inner.stop()
    }
}

/// What a clock `ppm` faster than the player's samples: the signal read between
/// its samples by a 64-tap Blackman-windowed sinc.
fn on_a_fast_clock(played: &[f32], channels: usize, ppm: f64) -> Vec<f32> {
    const HALF: isize = 32;
    let ratio = 1.0 + ppm * 1e-6;
    let frames = played.len() / channels;
    let count = (frames as f64 * ratio).ceil() as usize;
    let mut out = vec![0.0; count * channels];
    for (n, frame) in out.chunks_exact_mut(channels).enumerate() {
        let time = n as f64 / ratio;
        let center = time.floor() as isize;
        let from = (center - HALF + 1).max(0) as usize;
        let to = ((center + HALF + 1).max(0) as usize).min(frames);
        if from >= to
            || played[from * channels..to * channels]
                .iter()
                .all(|x| *x == 0.0)
        {
            continue;
        }
        for j in from..to {
            let x = std::f64::consts::PI * (time - j as f64);
            let sinc = if x == 0.0 { 1.0 } else { x.sin() / x };
            let w = x / HALF as f64;
            let weight = sinc * (0.42 + 0.5 * w.cos() + 0.08 * (2.0 * w).cos());
            for (c, sample) in frame.iter_mut().enumerate() {
                *sample += (f64::from(played[j * channels + c]) * weight) as f32;
            }
        }
    }
    out
}

/// Direct sound, one reflection and a diffuse tail that decays by 60 dB in 0.35 s.
fn diffuse_path(rate: u32, seed: u64) -> Vec<f64> {
    let rate = f64::from(rate);
    let mut state = seed;
    let mut random = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (state >> 33) as f64 / f64::from(1_u32 << 30) - 1.0
    };
    let direct = (0.0061 * rate) as usize;
    let mut path = vec![0.0; (0.3 * rate) as usize];
    for (i, x) in path.iter_mut().enumerate().skip(direct + 90) {
        let seconds = (i - direct) as f64 / rate;
        *x = 0.035 * random() * 10_f64.powf(-3.0 * seconds / 0.35);
    }
    path[direct] = 0.5;
    path[direct + (0.0032 * rate) as usize] += -0.17;
    path
}

fn dolby_left() -> Vec<f64> {
    let fixture = secs_oracle::Fixture::load("engine_inputs", "dolby");
    let role = &fixture.inputs()["measurements"][0][1][0];
    let name = role[1]["samples"]["blob"].as_str().unwrap();
    let bytes = std::fs::read(secs_oracle::goldens().join("engine_inputs").join(name)).unwrap();
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|x| f64::from(f32::from_le_bytes(*x)))
        .collect()
}

/// Every channel plays into its own path from the same distance. `rate` 48 kHz
/// unless the path was built for another one.
struct Clocked {
    paths: Vec<Vec<f64>>,
    rate: u32,
    length: &'static str,
    ppm: f64,
    noise: f64,
    disturb: fn(f64) -> f64,
}
impl Clocked {
    fn new(paths: Vec<Vec<f64>>, length: &'static str, ppm: f64, noise: f64) -> Self {
        Self {
            paths,
            rate: 48_000,
            length,
            ppm,
            noise,
            disturb: |_| 0.0,
        }
    }
    fn measure(self) -> PositionMeasurement {
        let count = self.paths.len();
        let paths = self.paths.into_iter().map(|path| vec![path]).collect();
        let room = SimRoom::new(self.rate, paths, 2400, self.noise, 575).unwrap();
        let mut plan = MeasurementPlan::new(
            room.endpoint(),
            room.endpoint(),
            (1..=count as u16)
                .map(|channel| RoleOutput {
                    role: channel.to_string(),
                    channel,
                })
                .collect(),
        );
        plan.sample_rate = self.rate;
        plan.sweep_length = self.length.into();
        let mut rig = Rig::new(room, self.ppm);
        rig.disturb = self.disturb;
        let got = measure_position(&rig, &plan, 1, &CancelToken::new(), &mut |_| {}).unwrap();
        println!(
            "{count}x{} {} Hz {} dBFS {:+} ppm: estimate {:?}, spread {:.2}",
            self.length,
            self.rate,
            self.noise,
            self.ppm,
            got.clock_skew_ppm,
            arrival_spread(&got)
        );
        got
    }
}

fn arrival_spread(got: &PositionMeasurement) -> f64 {
    let arrivals: Vec<_> = got
        .roles
        .iter()
        .map(|r| r.t0 * f64::from(r.sample_rate) + onset(&r.ir) as f64)
        .collect();
    let last = arrivals.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    last - arrivals.iter().copied().fold(f64::INFINITY, f64::min)
}

/// Lag of the last slot that the estimate leaves behind, in samples.
fn lag_error(got: &PositionMeasurement, length: &str, ppm: f64) -> f64 {
    let rate = f64::from(got.roles[0].sample_rate);
    let stride = secs_audio::estimator::sweep_length_samples(length).unwrap() as f64 + 2.52 * rate;
    let estimate = got
        .clock_skew_ppm
        .expect("a clear repeat gives an estimate");
    (estimate - ppm).abs() * 1e-6 * stride * got.roles.len() as f64
}

#[test]
fn arrivals_do_not_drift_when_the_microphone_clock_differs() {
    // -71.3 ppm puts the repeat half a sample between two samples.
    for (count, ppm, noise) in [(4, 50.0, -70.0), (5, -71.3, -57.0)] {
        let paths = vec![impulse(512, 137, 0.7); count];
        let got = Clocked::new(paths, "64k", ppm, noise).measure();
        assert_eq!(got.roles.len(), count);
        assert!(arrival_spread(&got) <= 4.0);
        assert!(lag_error(&got, "64k", ppm) <= 0.5);
    }
}

#[test]
fn clock_drift_is_removed_in_reverberant_and_noisy_rooms() {
    let rooms: Vec<(Vec<f64>, usize, &str, f64, f64)> = vec![
        (diffuse_path(48_000, 11), 5, "128k", 63.9, -60.0),
        (diffuse_path(48_000, 12), 12, "64k", -18.3, -66.0),
        (diffuse_path(48_000, 13), 3, "256k", -104.6, -54.0),
        (diffuse_path(48_000, 14), 8, "64k", 7.7, -70.0),
        (dolby_left(), 6, "128k", 29.3, -62.0),
    ];
    let mut failed = Vec::new();
    for (path, count, length, ppm, noise) in rooms {
        let got = Clocked::new(vec![path; count], length, ppm, noise).measure();
        if !(arrival_spread(&got) <= 4.0 && lag_error(&got, length, ppm) <= 0.5) {
            failed.push(ppm);
        }
    }
    for (rate, count, ppm) in [(44_100, 4, -37.9), (96_000, 3, 88.8)] {
        let mut room = Clocked::new(vec![diffuse_path(rate, 15); count], "64k", ppm, -65.0);
        room.rate = rate;
        let got = room.measure();
        if !(arrival_spread(&got) <= 4.0 && lag_error(&got, "64k", ppm) <= 0.5) {
            failed.push(ppm);
        }
    }
    let mut hum = Clocked::new(vec![diffuse_path(48_000, 16); 4], "64k", 52.1, -65.0);
    hum.disturb = |t| 0.0178 * 2_f64.sqrt() * (std::f64::consts::TAU * 50.0 * t).sin();
    let got = hum.measure();
    if !(arrival_spread(&got) <= 4.0 && lag_error(&got, "64k", 52.1) <= 0.5) {
        failed.push(52.1);
    }
    assert_eq!(failed, Vec::<f64>::new());
}

#[test]
fn an_unreliable_repeat_leaves_the_arrival_times_alone() {
    let path = || diffuse_path(48_000, 21);
    let weak: Vec<f64> = path().iter().map(|x| x * 0.004).collect();
    let nothing = vec![0.0; 100];
    // Too far apart for two crystals, no first channel, a barely audible one.
    for (first, ppm, noise) in [
        (path(), -310.0, -78.0),
        (nothing, 41.0, -60.0),
        (weak, 41.0, -45.0),
    ] {
        let got = Clocked::new(vec![first, path()], "64k", ppm, noise).measure();
        assert_eq!(got.clock_skew_ppm, None, "{ppm}");
        for role in &got.roles {
            let samples = role.t0 * 48_000.0;
            assert!((samples - samples.round()).abs() < 1e-9, "{ppm} {samples}");
        }
    }
}

#[test]
fn a_shared_clock_keeps_the_arrival_times_bit_for_bit() {
    for (count, noise) in [(4, -70.0), (5, -55.0)] {
        let got = Clocked::new(vec![impulse(512, 137, 0.7); count], "64k", 0.0, noise).measure();
        assert_eq!(got.clock_skew_ppm, Some(0.0));
        // The value before the repeated sweep was added.
        for role in &got.roles {
            assert_eq!(role.t0.to_bits(), 0.042_791_666_666_666_665_f64.to_bits());
        }
    }
}

#[test]
fn a_disturbed_or_narrow_repeat_is_corrected_within_a_sample_or_left_alone() {
    // A burst of 0.3 s inside the repeat (slot 4 of 64k sweeps, 3.885 s apart).
    let mut burst = Clocked::new(vec![diffuse_path(48_000, 22); 4], "64k", 38.2, -65.0);
    burst.disturb = |t| {
        if (18.3..18.6).contains(&t) {
            0.056 * (t * 91_000.0).sin() * (t * 7_310.0).cos()
        } else {
            0.0
        }
    };
    // A subwoofer as the reference: two resonances at 32 and 71 Hz.
    let mut sub = vec![0.0; 14_400];
    for (hertz, decay) in [(32.0, 0.09), (71.0, 0.05)] {
        for (i, x) in sub.iter_mut().enumerate().skip(293) {
            let t = (i - 293) as f64 / 48_000.0;
            *x += 0.01 * (std::f64::consts::TAU * hertz * t).sin() * (-t / decay).exp();
        }
    }
    let sub = Clocked::new(vec![sub; 2], "128k", 44.4, -65.0);
    for room in [burst, sub] {
        let (length, ppm) = (room.length, room.ppm);
        let got = room.measure();
        if got.clock_skew_ppm.is_some() {
            assert!(lag_error(&got, length, ppm) <= 1.0, "{ppm}");
        }
    }
}

fn plan_for(room: &SimRoom, count: u16) -> MeasurementPlan {
    let mut plan = MeasurementPlan::new(
        room.endpoint(),
        room.endpoint(),
        (1..=count)
            .map(|channel| RoleOutput {
                role: channel.to_string(),
                channel,
            })
            .collect(),
    );
    plan.sweep_length = "64k".into();
    plan
}

fn issue(result: Result<PositionMeasurement, AudioError>) -> String {
    match result {
        Err(AudioError::Recording { issue, .. }) => issue.to_string(),
        other => format!("{other:.200?}"),
    }
}

#[test]
fn a_late_playback_chain_keeps_its_snr_or_is_refused() {
    let measure = |latency, second| {
        let paths = vec![
            vec![impulse(1000, 137, 0.7)],
            vec![impulse(1000, 204, second)],
        ];
        let room = SimRoom::new(48_000, paths, latency, -70.0, 31).unwrap();
        measure_position(
            &room,
            &plan_for(&room, 2),
            1,
            &CancelToken::new(),
            &mut |_| {},
        )
    };
    let prompt = measure(0, 0.4).unwrap();
    // 0.7 s, for example a Bluetooth output, still fits into the gap.
    let late = measure(33_600, 0.4).unwrap();
    for (a, b) in prompt.roles.iter().zip(&late.roles) {
        println!("snr {:.1} dB, 0.7 s late {:.1} dB", a.snr_db, b.snr_db);
        assert!((a.snr_db - b.snr_db).abs() < 1.0);
    }
    let arrival = |r: &MeasuredRole| r.t0 * 48_000.0 + onset(&r.ir) as f64;
    assert!((arrival(&late.roles[1]) - arrival(&late.roles[0]) - 67.0).abs() <= 1.0);
    // 2.5 s leaves almost nothing of the response, 3 s cuts the sweep itself.
    for latency in [120_000, 144_000] {
        assert_eq!(issue(measure(latency, 0.4)), "late", "{latency}");
    }
    // A channel that only holds noise is a weak one, not a late one.
    assert!(measure(0, 0.0).unwrap().roles[1].snr_db < 0.0);
}

#[test]
fn a_silent_microphone_is_reported_as_silent() {
    // A muted input or a refused macOS permission delivers exact zeros.
    let room = SimRoom::new(48_000, vec![vec![vec![0.0]]], 0, f64::NEG_INFINITY, 1).unwrap();
    let result = measure_position(
        &room,
        &plan_for(&room, 1),
        1,
        &CancelToken::new(),
        &mut |_| {},
    );
    assert_eq!(issue(result), "silent");
}

#[test]
fn the_first_sweep_waits_until_the_device_has_locked() {
    let bass = |muted| {
        let room = SimRoom::new(48_000, vec![vec![impulse(1000, 137, 0.5)]], 0, -80.0, 41).unwrap();
        let plan = plan_for(&room, 1);
        let mut rig = Rig::new(room, 0.0);
        rig.muted = muted;
        let got = measure_position(&rig, &plan, 1, &CancelToken::new(), &mut |_| {}).unwrap();
        let mut ir: Vec<f64> = got.roles[0].ir.iter().map(|x| f64::from(*x)).collect();
        ir.resize(131_072, 0.0);
        // 23 to 110 Hz.
        fft::rfft(&ir)[64..300]
            .iter()
            .map(|x| x.norm_sqr())
            .sum::<f64>()
    };
    // Receivers and converters stay mute while they lock to a new stream.
    let lost = 10.0 * (bass(96_000) / bass(0)).log10();
    assert!(lost.abs() < 0.1, "{lost} dB");
}

#[test]
fn the_lead_in_is_inaudible_dither_on_the_measured_outputs() {
    let room = SimRoom::new(48_000, vec![vec![vec![1.0]]; 3], 0, f64::NEG_INFINITY, 1).unwrap();
    let mut plan = plan_for(&room, 1);
    plan.roles[0].channel = 3;
    let estimator = SweepEstimator::new(48_000, 20.0, 20_000.0, 65_536, -20.0, 0.005).unwrap();
    let sequence = secs_audio::measurement::sweep_sequence(&plan, &estimator).unwrap();
    let start = sequence.sweep_starts[0];
    let played = &sequence.playback.interleaved[..start * 3];
    assert_eq!(start - sequence.baseline_frames, 96_000);
    let frames = played.as_chunks::<3>().0;
    assert!(frames.iter().all(|x| x[0] == 0.0 && x[1] == 0.0));
    let bit = 1.0 / 32_768.0;
    let used = || frames.iter().map(|x| x[2]);
    assert!(used().all(|x| x.abs() <= bit));
    assert!(
        used()
            .skip(sequence.baseline_frames)
            .take(4800)
            .any(|x| x.abs() > bit / 2.0)
    );
    // The baseline stays silent: it measures the room's noise.
    assert!(used().take(sequence.baseline_frames).all(|x| x == 0.0));
}

#[test]
fn the_repeated_sweep_refuses_no_plan_that_fitted_without_it() {
    use secs_audio::measurement::{sequence_fits, sequence_frames};
    let window = MeasurementWindow::default();
    // 9.1.6 at 96 kHz and 256k: 129 million samples of sweeps, 141 with the repeat.
    assert!(sequence_frames(96_000, window, 262_144, 16).unwrap() * 16 > 134_217_728);
    let room = SimRoom::new(96_000, vec![vec![vec![1.0]]; 16], 0, f64::NEG_INFINITY, 1).unwrap();
    let mut plan = plan_for(&room, 16);
    plan.sample_rate = 96_000;
    let estimator = SweepEstimator::new(96_000, 20.0, 20_000.0, 262_144, -20.0, 0.005).unwrap();
    let sequence = secs_audio::measurement::sweep_sequence(&plan, &estimator).unwrap();
    assert_eq!(sequence.sweep_starts.len(), 17);
    assert!(sequence_fits(96_000, window, 262_144, 16, 16));
    assert!(!sequence_fits(96_000, window, 524_288, 16, 16));
}
