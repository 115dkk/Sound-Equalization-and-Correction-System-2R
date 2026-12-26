#![forbid(unsafe_code)]
// Protocol parity with tests/test_rewapi_real.py (GPL-3.0-only); replies are
// recorded protocol data, not a second implementation of the client.
mod common;
use common::{StableCallbacks, callback};
use secs_rew::*;
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
fn data(key: &str) -> Value {
    serde_json::from_str::<Value>(include_str!("data/recorded.json")).unwrap()[key].clone()
}
fn get(path: &str, reply: Value, seconds: u64) -> RecordedExchange {
    RecordedExchange::new(
        Request::new("GET", path, None, Duration::from_secs(seconds)),
        reply,
    )
}
fn post(path: &str, body: Value) -> RecordedExchange {
    RecordedExchange::new(
        Request::new("POST", path, Some(body), READ_TIMEOUT),
        data("ok"),
    )
}
fn client(script: Vec<RecordedExchange>) -> (RewClient<StableCallbacks>, RecordedTransport) {
    let t = RecordedTransport::new(script);
    (RewClient::new(StableCallbacks::new(t.clone())), t)
}
fn test_plan(roles: &[&str], positions: &[u32]) -> MeasurementPlan {
    let mut plan = fake_plan(roles, positions);
    plan.output_device.clear();
    plan.input_device.clear();
    plan
}
fn configure(reps: u32, timing: &str, current: Value) -> Vec<RecordedExchange> {
    let mut script = vec![
        post("/application/blocking", json!(true)),
        post("/audio/samplerate", json!({"value":48000.0,"unit":"Hz"})),
        post(
            "/measure/sweep/configuration",
            json!({"startFrequency":20,"endFrequency":20000,"length":"256k"}),
        ),
        post("/measure/level", json!({"value":-20.0,"unit":"dBFS"})),
    ];
    if reps > 1 {
        script.push(post("/measure/timing/reference", json!(timing)));
    }
    script.push(get("/measure/sweep/repetitions", current.clone(), 5));
    if current != json!(reps) {
        script.push(post("/measure/sweep/repetitions", json!(reps)));
    }
    if reps <= 1 {
        script.push(post("/measure/timing/reference", json!(timing)));
    }
    script
}
#[test]
fn test_is_running_and_version() {
    let (mut c, t) = client(vec![
        get("/version", data("version"), 2),
        get("/version", data("version"), 2),
    ]);
    assert!(c.is_running());
    assert_eq!(c.version().unwrap(), "5.40 Beta 124 API 0.9.4");
    t.assert_finished();
}
#[test]
fn test_configure_sends_documented_payloads() {
    let (mut c, t) = client(configure(1, "Acoustic", data("ok")));
    c.configure(&test_plan(&["L", "R"], &[1])).unwrap();
    t.assert_finished();
}
#[test]
fn test_configure_repetitions_before_acoustic_and_timing_before_multiple() {
    for (reps, timing, current) in [
        (1, "Acoustic", json!(1)),
        (1, "Acoustic", json!(3)),
        (3, "Loopback", json!(1)),
    ] {
        let (mut c, t) = client(configure(reps, timing, current));
        let mut plan = test_plan(&["L"], &[1]);
        plan.repetitions = reps;
        plan.timing_reference = timing.into();
        c.configure(&plan).unwrap();
        t.assert_finished();
    }
}
#[test]
fn test_sweep_length_is_mapped_to_a_rew_name() {
    for (a, b) in [
        ("256k", "256k"),
        ("1m", "1M"),
        ("262144", "256k"),
        ("300000", "256k"),
    ] {
        assert_eq!(sweep_length_name(a).unwrap(), b);
    }
    assert!(sweep_length_name("nonsense").is_err());
}
#[test]
fn test_driver_uses_list_cache() {
    let (mut c, t) = client(vec![
        get("/audio/driver", data("asio_driver"), 5),
        get("/audio/asio/outputs", data("asio_outputs"), 5),
    ]);
    assert_eq!(c.driver(), "ASIO");
    assert_eq!(c.output_channel_names().len(), 4);
    assert_eq!(c.driver(), "ASIO");
    assert_eq!(c.output_channel_names().len(), 4);
    t.assert_finished();
}
#[test]
fn test_set_driver_posts_and_drops_list_cache() {
    let mut change = post("/audio/driver", json!({"driver":"Java"}));
    change.request.timeout = Duration::from_secs(30);
    let (mut c, t) = client(vec![
        get("/audio/driver", data("asio_driver"), 5),
        get("/audio/asio/outputs", data("asio_outputs"), 5),
        change,
        get("/audio/driver", data("java_driver"), 5),
        get("/audio/java/output-channels", json!(["L", "L+R", "R"]), 5),
    ]);
    assert_eq!(c.output_channel_names().len(), 4);
    c.set_driver("Java").unwrap();
    assert_eq!(c.driver(), "Java");
    assert_eq!(c.output_channel_names(), vec!["L", "R"]);
    t.assert_finished();
}
#[test]
fn test_output_channel_uses_rew_channel_names() {
    let (mut c, t) = client(vec![
        get("/audio/driver", data("java_driver"), 5),
        get(
            "/audio/java/output-channels",
            json!(["L", "R", "C", "SW"]),
            5,
        ),
        post("/audio/java/output-channel", json!({"channel":"C"})),
    ]);
    c.set_output_channel(3).unwrap();
    t.assert_finished();
}
#[test]
fn test_output_channel_matches_asio_number_prefix() {
    let (mut c, t) = client(vec![
        get("/audio/driver", data("asio_driver"), 5),
        get("/audio/asio/outputs", data("asio_outputs"), 5),
        post("/audio/asio/output", json!({"output":"3: Line Out 3"})),
    ]);
    c.set_output_channel(3).unwrap();
    assert_eq!(
        channel_name_for(&["17: Optical".into()], 17),
        Some("17: Optical".into())
    );
    t.assert_finished();
}
#[test]
fn test_output_channel_falls_back_to_number() {
    let mut bad = get("/audio/java/output-channels", json!("Bad Request"), 5);
    bad.response.as_mut().unwrap().status = 400;
    let (mut c, t) = client(vec![
        get("/audio/driver", data("java_driver"), 5),
        bad,
        post("/audio/java/output-channel", json!({"channel":"5"})),
    ]);
    c.set_output_channel(5).unwrap();
    t.assert_finished();
}
#[test]
fn test_devices_are_plain_string_lists() {
    let (mut c, t) = client(vec![
        get("/audio/driver", data("asio_driver"), 5),
        get("/audio/asio/devices", data("devices"), 5),
        get("/audio/asio/outputs", data("asio_outputs"), 5),
        get("/audio/asio/devices", data("devices"), 5),
        get("/audio/asio/inputs", data("inputs"), 5),
    ]);
    let d = c.output_devices();
    assert_eq!(d[0].name, "MOTU Gen 5");
    assert_eq!(d[0].channels, 4);
    assert_eq!(c.input_devices()[0].name, "MOTU Gen 5");
    assert_eq!(c.output_devices(), d);
    t.assert_finished();
    let (mut c, t) = client(vec![
        get("/audio/driver", data("java_driver"), 5),
        get("/audio/java/input-devices", data("java_inputs"), 5),
        get("/audio/java/inputs", data("inputs"), 5),
        get("/audio/java/input-device", json!("UMIK-1"), 5),
    ]);
    assert_eq!(c.input_devices()[0].name, "UMIK-1");
    t.assert_finished();
}
#[test]
fn test_java_multichannel_count_uses_output_channels() {
    let (mut c, t) = client(vec![
        get("/audio/driver", data("java_driver"), 5),
        get(
            "/audio/java/output-devices",
            json!(["Open Speakers", "Closed Speakers"]),
            5,
        ),
        get(
            "/audio/java/output-channels",
            json!(["L", "R", "C", "SW", "L+R"]),
            5,
        ),
        get("/audio/java/output-device", json!("Open Speakers"), 5),
    ]);
    let devices = c.output_devices();
    assert_eq!(devices[0].channels, 4);
    assert_eq!(devices[1].channels, 0);
    assert_eq!(devices[1].extra["channels_unknown"], true);
    t.assert_finished();
}
#[test]
fn test_set_device_uses_java_body_timeout_and_drops_cache() {
    let mut change = post(
        "/audio/java/output-device",
        json!({"device":"Other Speakers"}),
    );
    change.request.timeout = Duration::from_secs(30);
    let (mut c, t) = client(vec![
        get("/audio/driver", data("java_driver"), 5),
        get("/audio/java/output-devices", json!(["Open Speakers"]), 5),
        get("/audio/java/output-channels", json!(["L", "R"]), 5),
        get("/audio/java/output-device", json!("Open Speakers"), 5),
        change,
        get("/audio/driver", data("java_driver"), 5),
        get(
            "/audio/java/output-devices",
            json!(["Open Speakers", "Other Speakers"]),
            5,
        ),
        get("/audio/java/output-channels", json!(["L", "R"]), 5),
        get("/audio/java/output-device", json!("Other Speakers"), 5),
    ]);
    assert_eq!(c.output_devices().len(), 1);
    c.set_device("output", "Other Speakers").unwrap();
    assert_eq!(c.output_devices().len(), 2);
    t.assert_finished();
}
#[test]
fn test_open_plan_devices_skips_missing_and_current_java_devices() {
    let mut plan = fake_plan(&["L"], &[1]);
    plan.output_device = "Open Speakers".into();
    plan.input_device = "Missing Mic".into();
    let (mut c, t) = client(vec![
        get("/audio/driver", data("java_driver"), 5),
        get(
            "/audio/java/output-devices",
            json!(["Open Speakers", "Other Speakers"]),
            5,
        ),
        get("/audio/java/output-channels", json!(["L", "R"]), 5),
        get("/audio/java/output-device", json!("Open Speakers"), 5),
        get("/audio/java/output-device", json!("Open Speakers"), 5),
        get("/audio/java/input-devices", json!(["Open Mic"]), 5),
        get("/audio/java/inputs", json!(["Input 1"]), 5),
        get("/audio/java/input-device", json!("Open Mic"), 5),
    ]);
    c.open_plan_devices(&plan).unwrap();
    t.assert_finished();
}
#[test]
fn test_open_plan_devices_keeps_the_output_on_asio() {
    let mut plan = fake_plan(&["L"], &[1]);
    plan.output_device = "Other ASIO".into();
    plan.input_device = "MOTU Gen 5".into();
    let mut change = post("/audio/asio/device", json!({"device":"Other ASIO"}));
    change.request.timeout = Duration::from_secs(30);
    let (mut c, t) = client(vec![
        get("/audio/driver", data("asio_driver"), 5),
        get(
            "/audio/asio/devices",
            json!(["MOTU Gen 5", "Other ASIO"]),
            5,
        ),
        get("/audio/asio/outputs", data("asio_outputs"), 5),
        get("/audio/asio/device", json!("MOTU Gen 5"), 5),
        change,
        get("/audio/driver", data("asio_driver"), 5),
    ]);
    c.open_plan_devices(&plan).unwrap();
    t.assert_finished();
}

#[test]
fn test_open_plan_devices_uses_asio_input_when_output_is_missing() {
    let mut plan = fake_plan(&["L"], &[1]);
    plan.output_device = "Old speakers".into();
    plan.input_device = "MOTU Gen 5".into();
    let mut change = post("/audio/asio/device", json!({"device":"MOTU Gen 5"}));
    change.request.timeout = Duration::from_secs(30);
    let (mut c, t) = client(vec![
        get("/audio/driver", data("asio_driver"), 5),
        get("/audio/asio/devices", json!(["MOTU Gen 5"]), 5),
        get("/audio/asio/outputs", data("asio_outputs"), 5),
        get("/audio/asio/devices", json!(["MOTU Gen 5"]), 5),
        get("/audio/asio/inputs", data("inputs"), 5),
        get("/audio/asio/device", json!("Other ASIO"), 5),
        change,
    ]);
    c.open_plan_devices(&plan).unwrap();
    t.assert_finished();
}

#[test]
fn test_open_plan_devices_sets_asio_device_once() {
    let mut plan = fake_plan(&["L"], &[1]);
    plan.output_device = "Other ASIO".into();
    plan.input_device = "Other ASIO".into();
    let mut change = post("/audio/asio/device", json!({"device":"Other ASIO"}));
    change.request.timeout = Duration::from_secs(30);
    let (mut c, t) = client(vec![
        get("/audio/driver", data("asio_driver"), 5),
        get(
            "/audio/asio/devices",
            json!(["MOTU Gen 5", "Other ASIO"]),
            5,
        ),
        get("/audio/asio/outputs", data("asio_outputs"), 5),
        get("/audio/asio/device", json!("MOTU Gen 5"), 5),
        change,
        get("/audio/driver", data("asio_driver"), 5),
        get("/audio/asio/devices", json!(["Other ASIO"]), 5),
        get("/audio/asio/inputs", data("inputs"), 5),
        get("/audio/asio/device", json!("Other ASIO"), 5),
    ]);
    c.open_plan_devices(&plan).unwrap();
    assert_eq!(
        t.calls()
            .iter()
            .filter(|request| request.method == "POST" && request.path == "/audio/asio/device")
            .count(),
        1
    );
    t.assert_finished();
}
#[test]
fn test_current_audio_reads_java_string_and_object_values() {
    let (mut c, t) = client(vec![
        get("/audio/driver", data("java_driver"), 5),
        get("/audio/java/input-device", json!("CABLE Output"), 5),
        get(
            "/audio/java/output-device",
            json!({"device":"CABLE Input"}),
            5,
        ),
        get("/audio/java/input", json!({"channel":"Input 1"}), 5),
    ]);
    assert_eq!(
        c.current_audio(),
        CurrentAudio {
            input_device: Some("CABLE Output".into()),
            output_device: Some("CABLE Input".into()),
            input: Some("Input 1".into()),
        }
    );
    t.assert_finished();
}

#[test]
fn test_current_audio_reads_asio_device_once_for_both_directions() {
    let (mut c, t) = client(vec![
        get("/audio/driver", data("asio_driver"), 5),
        get("/audio/asio/device", json!({"name":"MOTU Gen 5"}), 5),
        get("/audio/asio/input", json!("3: Mic"), 5),
    ]);
    assert_eq!(
        c.current_audio(),
        CurrentAudio {
            input_device: Some("MOTU Gen 5".into()),
            output_device: Some("MOTU Gen 5".into()),
            input: Some("3: Mic".into()),
        }
    );
    t.assert_finished();
}

#[test]
fn test_current_audio_tolerates_errors_empty_and_unknown_values() {
    let mut failed = get("/audio/java/input-device", json!("bad"), 5);
    failed.response.as_mut().unwrap().status = 400;
    let (mut c, t) = client(vec![
        get("/audio/driver", data("java_driver"), 5),
        failed,
        get("/audio/java/output-device", json!("  "), 5),
        get("/audio/java/input", json!({"unexpected":1}), 5),
    ]);
    assert_eq!(c.current_audio(), CurrentAudio::default());
    t.assert_finished();
}

#[test]
fn test_timing_ref_output_uses_driver_specific_body() {
    for asio in [true, false] {
        let mut script = vec![get(
            "/audio/driver",
            data(if asio { "asio_driver" } else { "java_driver" }),
            5,
        )];
        script.push(get(
            if asio {
                "/audio/asio/outputs"
            } else {
                "/audio/java/ref-output-channels"
            },
            if asio {
                data("asio_outputs")
            } else {
                json!(["L", "R"])
            },
            5,
        ));
        script.push(post(
            if asio {
                "/audio/asio/ref-output"
            } else {
                "/audio/java/ref-output-channel"
            },
            if asio {
                json!({"output":"2: Main Out 2"})
            } else {
                json!({"channel":"R"})
            },
        ));
        let (mut c, t) = client(script);
        c.set_timing_ref_output(2).unwrap();
        t.assert_finished();
    }
}
#[test]
fn test_r1_pro_required_uses_only_status() {
    for (status, path, pro) in [
        (403, "/measure/command", true),
        (401, "/measure/sweep/configuration", true),
        (402, "/measure/command", true),
        (400, "/measure/command", false),
        (403, "/version", true),
        (403, "/measurements", true),
        (500, "/measure/command", false),
    ] {
        let mut e = post(path, json!({"command":"SPL"}));
        e.response = Ok(Response {
            status,
            body: json!("process problem pro"),
        });
        let (mut c, t) = client(vec![e]);
        let error = c.post(path, json!({"command":"SPL"})).unwrap_err();
        assert_eq!(matches!(error, RewError::ProRequired { .. }), pro);
        assert!(matches!(error.code(), "rew.http" | "rew.pro_required"));
        t.assert_finished();
    }
}
#[test]
fn test_http_error_raises_rew_error() {
    let mut e = get("/measurements", json!("server error"), 10);
    e.response.as_mut().unwrap().status = 500;
    let (mut c, t) = client(vec![e]);
    assert!(matches!(
        c.measurements(),
        Err(RewError::Http { status: 500, .. })
    ));
    t.assert_finished();
}
fn ir_exchange(id: &str, body: Value) -> RecordedExchange {
    let mut e = get(&format!("/measurements/{id}/impulse-response"), body, 15);
    e.request.query = vec![("normalised".into(), "false".into())];
    e
}
#[test]
fn test_get_ir_decodes_big_endian_float32() {
    let (mut c, t) = client(vec![ir_exchange("abc", data("ir"))]);
    assert_eq!(c.get_ir("abc").unwrap(), (vec![1.0, -0.25, 0.125], 48000));
    t.assert_finished();
    assert!(b64_be_f32("%%%!").is_err());
    assert!(b64_be_f32("AA==").is_err());
}
#[test]
fn test_impulse_response_reports_start_time_as_t0() {
    let (mut c, t) = client(vec![ir_exchange("abc", data("ir"))]);
    assert_eq!(c.impulse_response("abc").unwrap().t0_s, -0.125);
    t.assert_finished();
}
#[test]
fn test_missing_start_time_falls_back_to_zero() {
    let mut ir = data("ir");
    ir.as_object_mut().unwrap().remove("startTime");
    let (mut c, t) = client(vec![ir_exchange("abc", ir)]);
    assert_eq!(c.impulse_response("abc").unwrap().t0_s, 0.0);
    t.assert_finished();
}
#[test]
fn test_measurements_map_is_keyed_by_position() {
    let map = json!({"10":{"uuid":"aa","title":"later"},"2":{"uuid":"zz","title":"earlier"}});
    let (mut c, t) = client(vec![
        get("/measurements", map.clone(), 10),
        get("/measurements", map.clone(), 10),
        get("/measurements", map, 10),
    ]);
    assert_eq!(
        c.measurement_ids().unwrap(),
        BTreeSet::from(["aa".into(), "zz".into()])
    );
    assert_eq!(c.measurements().unwrap()[0]["title"], "earlier");
    assert_eq!(
        c.wait_for_new_measurement(
            &BTreeSet::new(),
            Duration::from_secs(1),
            &CancelToken::default()
        )
        .unwrap(),
        Some("aa".into())
    );
    t.assert_finished();
}
fn role_script(role: &str, index: usize, pos: u32, first: bool) -> Vec<RecordedExchange> {
    let id = format!("m{index:03}");
    let mut s = vec![];
    if first {
        s.push(get("/audio/driver", data("java_driver"), 5));
        s.push(get(
            "/audio/java/output-channels",
            json!(["L", "R", "SW"]),
            5,
        ));
    }
    s.push(post("/audio/java/output-channel", json!({"channel":role})));
    s.push(post("/measure/naming",json!({"title":format!("{role} P{pos}"),"namingOption":"Use as entered","prefixMeasNameWithOutput":false})));
    s.push(post(
        "/measure/notes",
        json!(format!("SECS {role} P{pos} (acoustic timing)")),
    ));
    s.push(get(
        "/measurements",
        if first {
            json!({})
        } else {
            json!({"1":{"uuid":"m001"}})
        },
        10,
    ));
    let mut start = post("/measure/command", json!({"command":"SPL"}));
    start.request.timeout = MEASURE_TIMEOUT;
    start.response = Ok(Response {
        status: 202,
        body: data("starting"),
    });
    s.push(start);
    s.push(get("/measurements", json!({}), 10));
    s.push(get("/measurements",json!({index.to_string():{"uuid":id,"title":format!("{role} P{pos}"),"sampleRate":48000.0}}),10));
    s.push(ir_exchange(&id, data("ir")));
    s.push(get("/spl-meter/1/levels", data("spl"), 3));
    s.push(get(
        &format!("/measurements/{id}"),
        json!({"signalToNoisedB":12.9,"splOffsetdB":116.12}),
        5,
    ));
    s
}
#[test]
fn test_run_position_sequence_and_ir() {
    position_sequence_and_ir(false);
}

#[test]
fn test_record_role_sequence_and_ir() {
    position_sequence_and_ir(true);
}

fn position_sequence_and_ir(per_role: bool) {
    let (mut c, t) = client(vec![]);
    let url = callback("measure-progress");
    for e in configure(1, "Acoustic", json!(1)) {
        t.push(e);
    }
    for (index, role) in ["L", "R"].into_iter().enumerate() {
        t.push(post(
            "/measure/subscribe",
            json!({"url":url,"parameters":{}}),
        ));
        for e in role_script(role, index + 1, 2, index == 0) {
            t.push(e);
        }
        t.push(post("/measure/unsubscribe", json!({"url":url})));
    }
    c.poll_interval = Duration::ZERO;
    let events = Arc::new(Mutex::new(vec![]));
    let ev = events.clone();
    let current_role = Arc::new(Mutex::new(None));
    let callback_current_role = current_role.clone();
    let progress: ProgressCallback = Arc::new(move |p| {
        if per_role {
            assert_eq!(
                callback_current_role.lock().unwrap().as_ref(),
                Some(&p.role)
            );
        }
        ev.lock().unwrap().push(p);
    });
    let plan = test_plan(&["L", "R"], &[1, 2]);
    let cancel = CancelToken::default();
    let results = if per_role {
        c.configure(&plan).unwrap();
        plan.roles
            .iter()
            .map(|role| {
                let outcome = c.record_role(
                    &plan,
                    role,
                    2,
                    Some(progress.clone()),
                    &current_role,
                    &cancel,
                );
                assert_eq!(outcome.subscribe_error, None);
                assert_eq!(*current_role.lock().unwrap(), None);
                outcome.result.unwrap().unwrap()
            })
            .collect::<Vec<_>>()
    } else {
        c.run_position(&plan, 2, Some(progress), &cancel).unwrap()
    };
    assert_eq!(
        results.iter().map(|r| r.role.as_str()).collect::<Vec<_>>(),
        ["L", "R"]
    );
    for r in &results {
        assert_eq!(r.ir, [1.0, -0.25, 0.125]);
        assert_eq!(r.sample_rate, 48000);
        assert_eq!(r.t0_s, -0.125);
        assert_eq!(r.spl_db, Some(78.5));
        assert_eq!(r.snr_db, Some(12.9));
        assert_eq!(r.spl_offset_db, Some(116.12));
    }
    assert_eq!(
        events
            .lock()
            .unwrap()
            .iter()
            .map(|e| e.phase.as_str())
            .collect::<Vec<_>>(),
        ["sweep", "process", "done", "sweep", "process", "done"]
    );
    t.assert_finished();
}
#[test]
fn test_record_role_keeps_subscription_failure_and_sweep_result() {
    for sweep_fails in [false, true] {
        let (mut c, t) = client(vec![]);
        let url = callback("measure-progress");
        let mut subscribe = post("/measure/subscribe", json!({"url":url,"parameters":{}}));
        subscribe.response = Ok(Response {
            status: 500,
            body: json!("subscribe failed"),
        });
        t.push(subscribe);
        for mut exchange in role_script("L", 1, 2, true) {
            let fail = sweep_fails && exchange.request.path == "/measure/command";
            if fail {
                exchange.response = Ok(Response {
                    status: 500,
                    body: json!("sweep failed"),
                });
            }
            t.push(exchange);
            if fail {
                break;
            }
        }
        c.poll_interval = Duration::ZERO;
        let current_role = Arc::new(Mutex::new(None));
        let outcome = c.record_role(
            &test_plan(&["L"], &[2]),
            "L",
            2,
            Some(Arc::new(|_| {})),
            &current_role,
            &CancelToken::default(),
        );
        assert!(
            outcome
                .subscribe_error
                .unwrap()
                .contains("subscribe failed")
        );
        if sweep_fails {
            assert!(
                matches!(outcome.result, Err(RewError::Http { status: 500, ref path, .. })
                if path == "/measure/command")
            );
        } else {
            let result = outcome.result.unwrap().unwrap();
            assert_eq!(result.role, "L");
            assert_eq!(result.pos, 2);
            assert_eq!(result.ir, [1.0, -0.25, 0.125]);
        }
        assert_eq!(*current_role.lock().unwrap(), None);
        t.assert_finished();
    }
}

#[test]
fn test_record_role_cancelled_before_start_reports_without_requests() {
    let (mut c, t) = client(vec![]);
    let cancel = CancelToken::default();
    cancel.cancel();
    let current_role = Arc::new(Mutex::new(None));
    let events = Arc::new(Mutex::new(vec![]));
    let ev = events.clone();
    let outcome = c.record_role(
        &test_plan(&["L"], &[2]),
        "L",
        2,
        Some(Arc::new(move |p| ev.lock().unwrap().push(p))),
        &current_role,
        &cancel,
    );
    assert_eq!(outcome.result, Ok(None));
    assert_eq!(outcome.subscribe_error, None);
    assert_eq!(outcome.cancel_error, None);
    assert_eq!(*current_role.lock().unwrap(), None);
    assert_eq!(
        *events.lock().unwrap(),
        [progress("L", 2, "cancelled", 0.0, "측정을 취소했습니다")]
    );
    t.assert_finished();
}

fn is_cancel_request(request: &Request) -> bool {
    request.path == "/measure/command"
        && request
            .body
            .as_ref()
            .is_some_and(|body| body["command"] == "Cancel")
}

struct CancelAtRequest {
    recorded: RecordedTransport,
    cancel: CancelToken,
    cancels: Arc<AtomicUsize>,
    trigger: usize,
    wait_for_stop: Option<Mutex<std::sync::mpsc::Receiver<()>>>,
    stop_seen: std::sync::mpsc::Sender<()>,
}

impl Transport for CancelAtRequest {
    fn request(&self, request: &Request) -> Result<Response, RewError> {
        let stopping = is_cancel_request(request);
        if stopping && self.cancels.fetch_add(1, Ordering::Relaxed) > 0 {
            return Ok(Response::ok(data("ok")));
        }
        let response = self.recorded.request(request);
        if stopping {
            self.stop_seen.send(()).unwrap();
        } else if self.recorded.calls().len() == self.trigger {
            self.cancel.cancel();
            if let Some(stop) = &self.wait_for_stop {
                // Release the in-flight response only after a concurrent Cancel.
                stop.lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(5))
                    .expect("Cancel must reach REW before the response is released");
            }
        }
        response
    }
}

#[test]
fn test_record_role_skips_spl_when_cancelled_during_baseline_list() {
    let baseline = role_script("L", 1, 1, true)
        .into_iter()
        .take_while(|exchange| exchange.request.path != "/measure/command")
        .collect::<Vec<_>>();
    let trigger = baseline.len();
    let recorded = RecordedTransport::new(baseline);
    let cancel = CancelToken::default();
    let (stop_seen, _stop) = std::sync::mpsc::channel();
    let mut c = RewClient::new(CancelAtRequest {
        recorded: recorded.clone(),
        cancel: cancel.clone(),
        cancels: Default::default(),
        trigger,
        wait_for_stop: None,
        stop_seen,
    });

    let current = Arc::new(Mutex::new(None));
    let outcome = c.record_role(&test_plan(&["L"], &[1]), "L", 1, None, &current, &cancel);
    assert_eq!(outcome.result, Ok(None));
    assert_eq!(outcome.cancel_error, None);
    assert_eq!(*current.lock().unwrap(), None);
    recorded.assert_finished();
}

#[test]
fn test_record_role_sends_cancel_while_sweep_request_is_in_flight() {
    for cancel_during_poll in [false, true] {
        let mut script = role_script("L", 1, 1, true);
        let start = script
            .iter()
            .position(|exchange| exchange.request.path == "/measure/command")
            .unwrap();
        let trigger = start + 1 + usize::from(cancel_during_poll);
        script.truncate(trigger);
        script.push(post("/measure/command", json!({"command":"Cancel"})));
        script.push(RecordedExchange::new(
            Request::new(
                "POST",
                "/audio/driver",
                Some(json!({"driver":"Java"})),
                Duration::from_secs(30),
            ),
            data("ok"),
        ));
        script.extend(role_script("R", 2, 1, true));

        let recorded = RecordedTransport::new(script);
        let cancel = CancelToken::default();
        let (stop_seen, stop) = std::sync::mpsc::channel();
        let cancels = Arc::new(AtomicUsize::new(0));
        let mut c = RewClient::new(CancelAtRequest {
            recorded: recorded.clone(),
            cancel: cancel.clone(),
            cancels: cancels.clone(),
            trigger,
            wait_for_stop: Some(Mutex::new(stop)),
            stop_seen,
        });
        c.poll_interval = Duration::ZERO;
        let plan = test_plan(&["L", "R"], &[1]);
        let current = Arc::new(Mutex::new(None));
        let cancelled = c.record_role(&plan, "L", 1, None, &current, &cancel);
        assert_eq!(cancelled.result, Ok(None));
        assert_eq!(cancelled.cancel_error, None);
        assert_eq!(*current.lock().unwrap(), None);
        let completed_cancels = cancels.load(Ordering::Relaxed);
        if cancel_during_poll {
            assert_eq!(completed_cancels, 1);
        } else {
            assert!(completed_cancels >= 2);
        }

        // Clear the timed channel cache so the replay does not depend on
        // how long the worker took to receive Cancel.
        c.set_driver("Java").unwrap();
        // The next role must see only its own requests, with no leftover Cancel.
        let next = c.record_role(&plan, "R", 1, None, &current, &CancelToken::default());
        assert_eq!(next.result.unwrap().unwrap().role, "R");
        assert_eq!(next.cancel_error, None);
        assert_eq!(*current.lock().unwrap(), None);
        assert_eq!(cancels.load(Ordering::Relaxed), completed_cancels);
        recorded.assert_finished();
    }
}

#[test]
fn test_record_role_stops_spl_when_rew_processes_cancel_before_start() {
    use std::sync::Condvar;

    struct ReorderedStart {
        recorded: RecordedTransport,
        cancel: CancelToken,
        commands: Arc<(Mutex<Vec<&'static str>>, Condvar)>,
        blocking: bool,
    }

    impl Transport for ReorderedStart {
        fn request(&self, request: &Request) -> Result<Response, RewError> {
            if request.path != "/measure/command" {
                return self.recorded.request(request);
            }
            let (commands, changed) = &*self.commands;
            match request
                .body
                .as_ref()
                .and_then(|body| body["command"].as_str())
            {
                Some("Cancel") => {
                    commands.lock().unwrap().push("Cancel");
                    changed.notify_all();
                }
                Some("SPL") => {
                    // The client has dispatched SPL, but REW processes Cancel first.
                    self.cancel.cancel();
                    let (mut commands, _) = changed
                        .wait_timeout_while(
                            commands.lock().unwrap(),
                            Duration::from_secs(5),
                            |commands| commands.is_empty(),
                        )
                        .unwrap();
                    assert_eq!(commands.first(), Some(&"Cancel"));
                    commands.push("SPL");
                    if self.blocking {
                        // The blocking SPL reply is withheld until REW stops the sweep.
                        let (commands, _) = changed
                            .wait_timeout_while(commands, Duration::from_secs(5), |commands| {
                                commands.last() == Some(&"SPL")
                            })
                            .unwrap();
                        assert_eq!(commands.last(), Some(&"Cancel"));
                    }
                }
                other => panic!("unexpected measurement command {other:?}"),
            }
            Ok(Response::ok(data("ok")))
        }
    }

    for blocking in [false, true] {
        let baseline = role_script("L", 1, 1, true)
            .into_iter()
            .take_while(|exchange| exchange.request.path != "/measure/command");
        let recorded = RecordedTransport::new(baseline);
        let cancel = CancelToken::default();
        let commands = Arc::new((Mutex::new(Vec::new()), Condvar::new()));
        let mut client = RewClient::new(ReorderedStart {
            recorded: recorded.clone(),
            cancel: cancel.clone(),
            commands: commands.clone(),
            blocking,
        });
        let current = Arc::new(Mutex::new(None));
        let outcome = client.record_role(&test_plan(&["L"], &[1]), "L", 1, None, &current, &cancel);
        assert_eq!(outcome.result, Ok(None));
        assert_eq!(outcome.cancel_error, None);
        assert_eq!(*current.lock().unwrap(), None);
        let commands = commands.0.lock().unwrap();
        assert_eq!(commands.first(), Some(&"Cancel"));
        assert_eq!(commands.last(), Some(&"Cancel"), "{commands:?}");
        recorded.assert_finished();
    }
}

#[test]
fn test_run_position_keeps_completed_roles_on_cancel() {
    let (mut c, t) = client(configure(1, "Acoustic", json!(1)));
    let url = callback("measure-progress");
    t.push(post(
        "/measure/subscribe",
        json!({"url":url,"parameters":{}}),
    ));
    for exchange in role_script("L", 1, 1, true) {
        t.push(exchange);
    }
    t.push(post("/measure/unsubscribe", json!({"url":url})));
    c.poll_interval = Duration::ZERO;
    let cancel = CancelToken::default();
    let token = cancel.clone();
    let events = Arc::new(Mutex::new(vec![]));
    let ev = events.clone();
    let results = c
        .run_position(
            &test_plan(&["L", "R"], &[1]),
            1,
            Some(Arc::new(move |p| {
                if p.phase == "done" {
                    token.cancel();
                }
                ev.lock().unwrap().push(p);
            })),
            &cancel,
        )
        .unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].role, "L");
    assert_eq!(
        events.lock().unwrap().last(),
        Some(&progress("R", 1, "cancelled", 0.0, "측정을 취소했습니다"))
    );
    t.assert_finished();
}

#[test]
fn test_record_role_stops_the_sweep_when_polling_fails() {
    for lost_start in [false, true] {
        let (mut c, t) = client(configure(1, "Acoustic", json!(1)));
        let url = callback("measure-progress");
        t.push(post(
            "/measure/subscribe",
            json!({"url":url,"parameters":{}}),
        ));
        let mut started = false;
        let failure = RewError::Connection {
            path: if lost_start {
                "/measure/command"
            } else {
                "/measurements"
            }
            .into(),
            message: "reply lost".into(),
        };
        for mut exchange in role_script("L", 1, 1, true) {
            if started || (lost_start && exchange.request.path == "/measure/command") {
                exchange.response = Err(failure.clone());
                t.push(exchange);
                break;
            }
            started = exchange.request.path == "/measure/command";
            t.push(exchange);
        }
        t.push(post("/measure/command", json!({"command":"Cancel"})));
        t.push(post("/measure/unsubscribe", json!({"url":url})));
        let result = c.run_position(
            &test_plan(&["L"], &[1]),
            1,
            Some(Arc::new(|_| {})),
            &CancelToken::default(),
        );
        assert_eq!(result.unwrap_err(), failure);
        t.assert_finished();
    }
}

#[test]
fn test_record_role_keeps_its_error_when_rew_takes_no_cancel() {
    #[derive(Debug, Default)]
    struct HangingRew {
        sweeping: std::sync::atomic::AtomicBool,
    }
    impl Transport for HangingRew {
        fn request(&self, request: &Request) -> Result<Response, RewError> {
            use std::sync::atomic::Ordering::SeqCst;
            if self.sweeping.load(SeqCst) {
                return Err(RewError::Connection {
                    path: request.path.clone(),
                    message: "no answer".into(),
                });
            }
            self.sweeping
                .store(request.path == "/measure/command", SeqCst);
            Ok(Response::ok(json!({})))
        }
    }
    let outcome = RewClient::new(HangingRew::default()).record_role(
        &test_plan(&["L"], &[1]),
        "L",
        1,
        None,
        &Arc::new(Mutex::new(None)),
        &CancelToken::default(),
    );
    let error = outcome.result.unwrap_err();
    assert!(
        matches!(&error, RewError::Connection { path, .. } if path == "/measurements"),
        "{error:?}"
    );
    assert!(outcome.cancel_error.unwrap().contains("/measure/command"));
}

#[test]
fn test_abort_retries_a_lost_cancel() {
    let cancel = post("/measure/command", json!({"command":"Cancel"}));
    let mut lost = cancel.clone();
    lost.response = Err(RewError::Connection {
        path: "/measure/command".into(),
        message: "lost".into(),
    });
    let (mut c, t) = client(vec![lost, cancel]);
    c.abort().unwrap();
    t.assert_finished();
}

#[test]
fn test_run_position_returns_first_role_error_and_unsubscribes() {
    let (mut c, t) = client(configure(1, "Acoustic", json!(1)));
    let url = callback("measure-progress");
    t.push(post(
        "/measure/subscribe",
        json!({"url":url,"parameters":{}}),
    ));
    for mut exchange in role_script("L", 1, 1, true) {
        let fail = exchange.request.path == "/measure/command";
        if fail {
            exchange.response = Ok(Response {
                status: 403,
                body: json!("Pro required"),
            });
        }
        t.push(exchange);
        if fail {
            break;
        }
    }
    t.push(post("/measure/unsubscribe", json!({"url":url})));
    let result = c.run_position(
        &test_plan(&["L", "R"], &[1]),
        1,
        Some(Arc::new(|_| {})),
        &CancelToken::default(),
    );
    assert!(
        matches!(result, Err(RewError::ProRequired { status: 403, ref path })
        if path == "/measure/command")
    );
    t.assert_finished();
}

#[test]
fn test_run_position_waits_until_the_measurement_appears() {
    let mut script = configure(1, "Acoustic", json!(1));
    script.extend(role_script("L", 1, 1, true));
    let (mut c, t) = client(script);
    c.poll_interval = Duration::ZERO;
    assert!(RewClient::<RecordedTransport>::sweep_wait_s(&test_plan(&["L"], &[1])) > 30.0);
    assert_eq!(
        c.run_position(&test_plan(&["L"], &[1]), 1, None, &CancelToken::default())
            .unwrap()[0]
            .uuid
            .as_deref(),
        Some("m001")
    );
    t.assert_finished();
}
#[test]
fn test_wait_for_new_measurement_stops_on_cancel() {
    let (mut c, t) = client(vec![]);
    let cancel = CancelToken::default();
    cancel.cancel();
    assert_eq!(
        c.wait_for_new_measurement(&BTreeSet::new(), Duration::from_secs(5), &cancel)
            .unwrap(),
        None
    );
    t.assert_finished();
}
#[test]
fn test_run_position_respects_cancel() {
    let (mut c, t) = client(configure(1, "Acoustic", json!(1)));
    let cancel = CancelToken::default();
    cancel.cancel();
    assert!(
        c.run_position(&test_plan(&["L", "R"], &[1]), 1, None, &cancel)
            .unwrap()
            .is_empty()
    );
    t.assert_finished();
}
#[test]
fn test_abort_uses_the_cancel_command() {
    let (mut c, t) = client(vec![post("/measure/command", json!({"command":"Cancel"}))]);
    c.abort().unwrap();
    assert!(MEASURE_COMMANDS.contains(&"Cancel"));
    assert!(MEASURE_COMMANDS.contains(&"Check levels"));
    t.assert_finished();
}
#[test]
fn test_parse_progress_reads_the_real_callback_strings() {
    for (s, p, m) in [
        (
            "0% Capturing noise floor...13%",
            0.0,
            "Capturing noise floor...13%",
        ),
        (
            "41% Remaining sweeps: 1, time: 4 s",
            41.0,
            "Remaining sweeps: 1, time: 4 s",
        ),
        ("100% Measurement complete", 100.0, "Measurement complete"),
    ] {
        assert_eq!(parse_progress(&json!(s)), (Some(p), m.into()));
    }
    assert_eq!(parse_progress(&json!("other")), (None, "other".into()));
    assert_eq!(parse_progress(&Value::Null), (None, String::new()));
}
#[test]
fn test_level_payload_reads_input_levels_arrays() {
    let body = json!({"unit":"dBFS","rms":[-30.0,-12.0],"peak":[-0.5,-6.0],"timeSpanSeconds":0.25});
    assert_eq!(
        level_payload(&body, 0),
        Level {
            input_dbfs: -30.0,
            peak_dbfs: -0.5,
            spl_db: None,
            clip: true
        }
    );
    assert_eq!(
        level_payload(&body, 1),
        Level {
            input_dbfs: -12.0,
            peak_dbfs: -6.0,
            spl_db: None,
            clip: false
        }
    );
    assert_eq!(
        level_payload(&json!({"unit":"SPL","rms":[74.0],"peak":[80.0]}), 0).spl_db,
        Some(74.0)
    );
    assert_eq!(
        level_payload(&json!({"inputs":[{"rmsLevel":-18.0,"peakLevel":-9.0}]}), 0).input_dbfs,
        -18.0
    );
    assert_eq!(level_payload(&json!("bad"), 0).input_dbfs, -120.0);
    assert_eq!(
        level_payload(&json!({"unit":"SPL","rms":[-180.0]}), 0).spl_db,
        None
    );
    assert!(!level_payload(&json!({"peak":-1.0}), 0).clip);
}
#[test]
fn test_play_pink_uses_sine_for_subs() {
    let mut s = vec![
        get("/audio/driver", data("java_driver"), 5),
        get("/audio/java/output-channels", json!(["L", "R", "SW"]), 5),
    ];
    for (output, sub, level) in [("L", false, -20.0), ("SW", true, -24.0)] {
        s.push(post(
            "/audio/java/output-channel",
            json!({"channel":output}),
        ));
        s.push(post(
            "/generator/signal",
            json!({"signal":if sub {"sine"} else {"pinknoise"}}),
        ));
        if sub {
            s.push(post(
                "/generator/signals/sine/configuration",
                json!({"frequency":50.0}),
            ));
        }
        s.push(post(
            "/generator/level",
            json!({"value":level,"unit":"dBFS"}),
        ));
        s.push(post("/generator/command", json!({"command":"Play"})));
    }
    s.push(post("/generator/command", json!({"command":"Stop"})));
    let (mut c, t) = client(s);
    c.play_pink("L", 1, -20.0).unwrap();
    c.play_pink("SW1", 3, -24.0).unwrap();
    c.stop_generator().unwrap();
    t.assert_finished();
}
#[test]
fn test_measure_level_dbfs_reads_the_real_shape() {
    let (mut c, t) = client(vec![get("/measure/level", data("measure_level"), 3)]);
    assert_eq!(c.measure_level_dbfs(), Some(-24.0));
    t.assert_finished();
}
#[test]
fn test_input_calibration_file_empty_loaded_and_per_input() {
    for (path, separate, expected) in [
        ("", false, Some("")),
        ("D:\\cal\\UMIK-1.cal", false, Some("D:\\cal\\UMIK-1.cal")),
        ("", true, None),
    ] {
        let mut d = data("input_cal");
        d["calDataAllInputs"]["calFilePath"] = json!(path);
        d["separateCalFileForEachInput"] = json!(separate);
        let (mut c, t) = client(vec![get("/audio/input-cal", d, 3)]);
        assert_eq!(c.input_calibration_file().as_deref(), expected);
        t.assert_finished();
    }
}
#[test]
fn test_spl_minus_180_is_none_and_missing_snr_is_none() {
    let mut script = role_script("L", 1, 1, true);
    for exchange in &mut script {
        match exchange.request.path.as_str() {
            "/spl-meter/1/levels" => exchange.response = Ok(Response::ok(json!({"spl":-180.0}))),
            "/measurements/m001" => exchange.response = Ok(Response::ok(json!({}))),
            _ => {}
        }
    }
    let (mut c, t) = client(script);
    c.poll_interval = Duration::ZERO;
    let result = c
        .record_role(
            &test_plan(&["L"], &[1]),
            "L",
            1,
            None,
            &Arc::new(Mutex::new(None)),
            &CancelToken::default(),
        )
        .result
        .unwrap()
        .unwrap();
    assert_eq!(result.spl_db, None);
    assert_eq!(result.snr_db, None);
    assert_eq!(result.spl_offset_db, None);
    t.assert_finished();
}
#[test]
#[should_panic(expected = "does not match next recorded request")]
fn test_recorded_transport_rejects_wrong_json() {
    let (mut c, _) = client(vec![post(
        "/measure/level",
        json!({"value":-20.0,"unit":"dBFS"}),
    )]);
    let _ = c.set_level(-24.0);
}
// The transport still validates the complete script; this wrapper only injects
// the real callback strings when REW would send them during the SPL command.
#[derive(Debug)]
struct CallingTransport {
    recorded: StableCallbacks,
    cancels: AtomicUsize,
    subscriber: Mutex<Option<String>>,
    delivered: Mutex<std::sync::mpsc::Receiver<()>>,
}
impl Transport for CallingTransport {
    fn request(&self, request: &Request) -> Result<Response, RewError> {
        if is_cancel_request(request) && self.cancels.fetch_add(1, Ordering::Relaxed) > 0 {
            return Ok(Response::ok(data("ok")));
        }
        let response = self.recorded.request(request)?;
        if request.path == "/measure/subscribe" {
            *self.subscriber.lock().unwrap() = request
                .body
                .as_ref()
                .and_then(|v| v["url"].as_str())
                .map(str::to_owned);
        }
        if request.path == "/measure/command"
            && request.body.as_ref().is_some_and(|v| v["command"] == "SPL")
            && let Some(url) = self.subscriber.lock().unwrap().clone()
        {
            let suffix = url.strip_prefix("http://").unwrap();
            let (host, path) = suffix.split_once('/').unwrap();
            let http = HttpTransport::new(&format!("http://{host}")).unwrap();
            for body in [
                "0% Capturing noise floor...50%",
                "41% Remaining sweeps: 1, time: 4 s",
                "100% Measurement complete",
            ] {
                let response = http
                    .request(&Request::new(
                        "POST",
                        &format!("/{path}"),
                        Some(json!(body)),
                        READ_TIMEOUT,
                    ))
                    .unwrap();
                assert_eq!(response.status, 200);
                self.delivered
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(2))
                    .unwrap();
            }
        }
        Ok(response)
    }
}
#[test]
fn test_rew_progress_strings_reach_the_progress_callback() {
    let recorded = RecordedTransport::new([]);
    let (sent, delivered) = std::sync::mpsc::channel();
    let mut c = RewClient::new(CallingTransport {
        recorded: StableCallbacks::new(recorded.clone()),
        cancels: AtomicUsize::new(0),
        subscriber: Mutex::new(None),
        delivered: Mutex::new(delivered),
    });
    let url = callback("measure-progress");
    for e in configure(1, "Acoustic", json!(1)) {
        recorded.push(e);
    }
    recorded.push(post(
        "/measure/subscribe",
        json!({"url":url,"parameters":{}}),
    ));
    for e in role_script("L", 1, 1, true) {
        recorded.push(e);
    }
    recorded.push(post("/measure/unsubscribe", json!({"url":url})));
    c.poll_interval = Duration::ZERO;
    let events = Arc::new(Mutex::new(vec![]));
    let ev = events.clone();
    let results = c
        .run_position(
            &test_plan(&["L"], &[1]),
            1,
            Some(Arc::new(move |p| {
                let running = p.phase == "running";
                ev.lock().unwrap().push(p);
                if running {
                    sent.send(()).unwrap();
                }
            })),
            &CancelToken::default(),
        )
        .unwrap();
    let events = events.lock().unwrap();
    let running = events
        .iter()
        .filter(|e| e.phase == "running")
        .collect::<Vec<_>>();
    assert_eq!(
        running
            .iter()
            .map(|e| (e.percent * 10.0).round() / 10.0)
            .collect::<Vec<_>>(),
        [0.0, 36.9, 90.0]
    );
    assert_eq!(running[1].message, "Remaining sweeps: 1, time: 4 s");
    assert!(running.iter().all(|e| e.role == "L"));
    assert_eq!(events.last().unwrap().phase, "done");
    assert_eq!(results[0].snr_db, Some(12.9));
    recorded.assert_finished();
}
// REW can deliver a progress notification after the new measurement has
// appeared. This wrapper sends one while the client reads the impulse
// response, after the role reported `process` (Sol review on PR #233).
#[derive(Debug)]
struct LateProgressTransport {
    recorded: StableCallbacks,
    subscriber: Mutex<Option<String>>,
}
impl Transport for LateProgressTransport {
    fn request(&self, request: &Request) -> Result<Response, RewError> {
        let response = self.recorded.request(request)?;
        if request.path == "/measure/subscribe" {
            *self.subscriber.lock().unwrap() = request
                .body
                .as_ref()
                .and_then(|v| v["url"].as_str())
                .map(str::to_owned);
        }
        if request.path.ends_with("/impulse-response")
            && let Some(url) = self.subscriber.lock().unwrap().clone()
        {
            let suffix = url.strip_prefix("http://").unwrap();
            let (host, path) = suffix.split_once('/').unwrap();
            let http = HttpTransport::new(&format!("http://{host}")).unwrap();
            let response = http
                .request(&Request::new(
                    "POST",
                    &format!("/{path}"),
                    Some(json!("41% Remaining sweeps: 1, time: 4 s")),
                    READ_TIMEOUT,
                ))
                .unwrap();
            assert_eq!(response.status, 200);
            // The callback server answers before it runs the handler.
            std::thread::sleep(Duration::from_millis(300));
        }
        Ok(response)
    }
}
#[test]
fn test_record_role_drops_rew_progress_that_arrives_after_the_measurement() {
    let recorded = RecordedTransport::new([]);
    let mut c = RewClient::new(LateProgressTransport {
        recorded: StableCallbacks::new(recorded.clone()),
        subscriber: Mutex::new(None),
    });
    let url = callback("measure-progress");
    for e in configure(1, "Acoustic", json!(1)) {
        recorded.push(e);
    }
    recorded.push(post(
        "/measure/subscribe",
        json!({"url":url,"parameters":{}}),
    ));
    for e in role_script("L", 1, 1, true) {
        recorded.push(e);
    }
    recorded.push(post("/measure/unsubscribe", json!({"url":url})));
    c.poll_interval = Duration::ZERO;
    let events = Arc::new(Mutex::new(vec![]));
    let ev = events.clone();
    let plan = test_plan(&["L"], &[1]);
    c.configure(&plan).unwrap();
    let outcome = c.record_role(
        &plan,
        "L",
        1,
        Some(Arc::new(move |p| ev.lock().unwrap().push(p.phase))),
        &Arc::new(Mutex::new(None)),
        &CancelToken::default(),
    );
    assert!(outcome.result.unwrap().is_some());
    assert_eq!(*events.lock().unwrap(), ["sweep", "process", "done"]);
    recorded.assert_finished();
}
#[test]
fn test_r2_record_role_ignores_and_restores_offline_hold() {
    let mut script = configure(1, "Acoustic", json!(1));
    script.push(RecordedExchange {
        request: Request::new("GET", "/audio/input-cal", None, Duration::from_secs(3)),
        response: Err(RewError::Connection {
            path: "/audio/input-cal".into(),
            message: "timeout".into(),
        }),
    });
    script.extend(role_script("L", 1, 1, true));
    let (mut c, t) = client(script);
    let plan = test_plan(&["L"], &[1]);
    c.configure(&plan).unwrap();
    c.poll_interval = Duration::ZERO;
    assert_eq!(c.input_calibration_file(), None);
    let result = c.record_role(
        &plan,
        "L",
        1,
        None,
        &Arc::new(Mutex::new(None)),
        &CancelToken::default(),
    );
    assert!(result.result.unwrap().is_some());
    assert!(!c.is_running());
    t.assert_finished();
}

#[test]
fn test_r2_full_position_ignores_offline_hold_including_device_lookups() {
    let mut script = vec![RecordedExchange {
        request: Request::new("GET", "/version", None, Duration::from_secs(2)),
        response: Err(RewError::Connection {
            path: "/version".into(),
            message: "refused".into(),
        }),
    }];
    script.extend(configure(1, "Acoustic", json!(1)));
    script.extend(role_script("L", 1, 1, true));
    let (mut c, t) = client(script);
    assert!(!c.is_running());
    c.poll_interval = Duration::ZERO;
    assert_eq!(
        c.run_position(&test_plan(&["L"], &[1]), 1, None, &CancelToken::default())
            .unwrap()
            .len(),
        1
    );
    t.assert_finished();
}
#[test]
fn test_cancel_during_running_aborts_and_keeps_terminal_phase_last() {
    cancel_during_running(false);
}

#[test]
fn test_record_role_cancel_during_running_aborts_and_returns_none() {
    cancel_during_running(true);
}

fn cancel_during_running(per_role: bool) {
    let recorded = RecordedTransport::new([]);
    let (sent, delivered) = std::sync::mpsc::channel();
    let mut c = RewClient::new(CallingTransport {
        recorded: StableCallbacks::new(recorded.clone()),
        cancels: AtomicUsize::new(0),
        subscriber: Mutex::new(None),
        delivered: Mutex::new(delivered),
    });
    let url = callback("measure-progress");
    for e in configure(1, "Acoustic", json!(1)) {
        recorded.push(e);
    }
    recorded.push(post(
        "/measure/subscribe",
        json!({"url":url,"parameters":{}}),
    ));
    for e in role_script("L", 1, 1, true) {
        let start = e.request.path == "/measure/command";
        recorded.push(e);
        if start {
            break;
        }
    }
    recorded.push(post("/measure/command", json!({"command":"Cancel"})));
    recorded.push(post("/measure/unsubscribe", json!({"url":url})));
    let cancel = CancelToken::default();
    let token = cancel.clone();
    let events = Arc::new(Mutex::new(vec![]));
    let ev = events.clone();
    let progress: ProgressCallback = Arc::new(move |p| {
        let running = p.phase == "running";
        ev.lock().unwrap().push(p);
        if running {
            token.cancel();
            sent.send(()).unwrap();
        }
    });
    let plan = test_plan(&["L"], &[1]);
    if per_role {
        c.configure(&plan).unwrap();
        let current_role = Arc::new(Mutex::new(None));
        let outcome = c.record_role(&plan, "L", 1, Some(progress), &current_role, &cancel);
        assert_eq!(outcome.result, Ok(None));
        assert_eq!(outcome.subscribe_error, None);
        assert_eq!(*current_role.lock().unwrap(), None);
    } else {
        let result = c.run_position(&plan, 1, Some(progress), &cancel).unwrap();
        assert!(result.is_empty());
    }
    assert_eq!(events.lock().unwrap().last().unwrap().phase, "cancelled");
    recorded.assert_finished();
}
#[test]
#[should_panic(expected = "does not match next recorded request")]
fn test_recorded_transport_rejects_wrong_order() {
    let (mut c, _) = client(vec![post("/measure/notes", json!("a"))]);
    let _ = c.set_blocking(true);
}

#[test]
fn test_impulse_response_rejects_fractional_sample_rates() {
    for rate in [0.5, 48000.5, 0.0, -1.0, 4_294_967_296.0] {
        let mut ir = data("ir");
        ir["sampleRate"] = json!(rate);
        let (mut c, transport) = client(vec![ir_exchange("abc", ir)]);
        let result = c.impulse_response("abc");
        assert!(
            matches!(&result, Err(RewError::Schema { path, message })
            if path == "/measurements/abc/impulse-response" && message == "invalid sample rate"),
            "sampleRate={rate}: {result:?}"
        );
        transport.assert_finished();
    }
    let (mut c, transport) = client(vec![ir_exchange("abc", data("ir"))]);
    assert_eq!(c.impulse_response("abc").unwrap().sample_rate, 48000);
    transport.assert_finished();
}
