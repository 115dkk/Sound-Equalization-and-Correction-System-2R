#![cfg(feature = "client")]
#![forbid(unsafe_code)]
//! The client against an app that is not of its own version, answers late or
//! refuses. The running-app tests are in `public_api.rs`.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use sound_equalization_and_correction_system_rust_api::{
    Client, Error, ErrorCode, Event, JobId, Request, Secs, WireError, call_and_wait,
};

/// An HTTP status with its body, or `None` to never answer.
type Answer = Option<(u16, Value)>;

/// A loopback app that answers what `answer` says to a path and a request. It
/// upgrades every event socket and first sends it `greeting`.
fn app(
    greeting: impl IntoIterator<Item = String> + Clone + Send + 'static,
    answer: impl Fn(&str, Value) -> Answer + Send + Sync + 'static,
) -> Client {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let answer = Arc::new(answer);
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let (answer, greeting) = (answer.clone(), greeting.clone());
            std::thread::spawn(move || serve(stream, greeting, answer.as_ref()));
        }
    });
    Client::new(port, "token")
}

fn serve(
    mut stream: TcpStream,
    greeting: impl IntoIterator<Item = String>,
    answer: &(dyn Fn(&str, Value) -> Answer + Sync),
) {
    let mut line = [0; 14];
    while stream.peek(&mut line).unwrap_or(line.len()) < line.len() {
        std::thread::yield_now();
    }
    if &line == b"GET /v1/events" {
        let mut socket = tungstenite::accept(stream).unwrap();
        for event in greeting {
            if socket.send(event.into()).is_err() {
                return;
            }
        }
        while socket.read().is_ok() {}
        return;
    }
    let mut request = Vec::new();
    let mut byte = [0];
    while !request.ends_with(b"\r\n\r\n") {
        if stream.read(&mut byte).unwrap_or(0) == 0 {
            return;
        }
        request.push(byte[0]);
    }
    let head = String::from_utf8(request).unwrap();
    let length = head
        .lines()
        .find_map(|line| {
            line.to_ascii_lowercase()
                .strip_prefix("content-length: ")?
                .parse()
                .ok()
        })
        .unwrap_or(0);
    let mut body = vec![0; length];
    stream.read_exact(&mut body).unwrap();
    let path = head.split(' ').nth(1).unwrap();
    let request = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let Some((status, body)) = answer(path, request) else {
        // Keep the connection open and silent until the client gives up.
        let _ = stream.read(&mut byte);
        return;
    };
    let body = body.to_string();
    let _ = write!(
        stream,
        "HTTP/1.1 {status} Test\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

fn status(jobs: Value) -> Value {
    json!({
        "api": 1, "app_name": "SECS 2R", "app_version": "9.9.0", "library_version": "9.8.7",
        "project": null, "jobs": jobs, "last_export": null,
        // A note and a mode no released crate knows, and no `mimo_export`.
        "results": {"calibration": {"mode": "psychic", "notes": [{"code": "from_the_future"}]}},
    })
}

fn running(job: u64) -> Value {
    json!({"job": job, "kind": "export", "status": "running",
           "cancellable": true, "progress": null, "error": null})
}

const WAIT: Duration = Duration::from_secs(5);

#[test]
fn untyped_calls_get_the_answer_of_another_app_version_unchanged_td271() {
    let answer = json!({
        "method": "results",
        "data": {"new_field": {"nested": [1, 2.5]}, "mimo": null,
                 "calibration": {"notes": [{"code": "from_the_future", "hz": 41.5}]}},
    });
    let sent = answer.clone();
    let client = app(Vec::new(), move |path, _| {
        Some(match path {
            "/v1/status" => (200, status(json!([]))),
            _ => (200, json!({"ok": true, "data": sent})),
        })
    });

    let received = client.call_json(json!({"method": "results"})).unwrap();
    assert_eq!(received, answer);
    // This crate's types cannot hold the answer.
    names_both_versions(&client.call(Request::Results).unwrap_err());
}

#[test]
fn an_error_code_of_another_app_version_arrives_as_sent_td271() {
    let client = app(Vec::new(), |_, error| {
        Some((200, json!({"ok": false, "error": error})))
    });
    // A code this crate knows is typed, whatever else the app sent with it.
    for (code, known) in [("job_busy", true), ("quota_exceeded", false)] {
        let sent = json!({
            "code": code, "detail": "too many\nrooms", "retryable": true, "retry_after_ms": 500,
            "params": {"limit": "3", "jobs": [7, 8]},
        });
        let error = client.call_json(sent.clone()).unwrap_err();
        assert_eq!(
            serde_json::to_value(WireError::from(&error)).unwrap(),
            json!({"code": code, "message": format!("{code}: too many rooms"),
                   "detail": "too many\nrooms", "params": {"limit": "3", "jobs": "[7,8]"},
                   "retryable": true, "raw": sent})
        );
        assert_eq!(
            matches!(&error, Error::Api(error) if error.code == ErrorCode::JobBusy),
            known,
            "{error:?}"
        );
    }
}

fn names_both_versions(error: &Error) {
    assert!(matches!(error, Error::Protocol(_)), "{error}");
    for version in ["9.8.7", env!("CARGO_PKG_VERSION")] {
        assert!(error.to_string().contains(version), "{error}");
    }
}

#[test]
fn wait_job_reads_only_its_own_job_from_the_status_td271() {
    let other = json!({"job": 1, "kind": "telepathy", "status": "pondering"});
    let finished = json!({"event": "finished", "job": 7, "status": "succeeded", "took_ms": 5,
                          "result": {"kind": "hologram", "data": {}}, "error": null});
    let client = app(
        vec![json!({"kind": "job", "event": finished}).to_string()],
        move |path, _| {
            assert_eq!(path, "/v1/status");
            Some((200, status(json!([other, running(7)]))))
        },
    );
    let waited = client.wait_job_json(JobId(7), WAIT, &|| true);
    assert_eq!(waited, Ok(Some(finished)));
    names_both_versions(&client.wait_job(JobId(7), Duration::MAX).unwrap_err());
    names_both_versions(&client.status().unwrap_err());
    assert_eq!(client.library_version().unwrap(), "9.8.7");
    assert_eq!(
        client.status_json().unwrap()["results"]["calibration"]["mode"],
        "psychic"
    );
}

/// Its event is gone, so nothing would ever end the wait.
#[test]
fn wait_job_takes_an_unknown_status_for_the_end_of_the_job_td271() {
    let ended = json!({"job": 7, "kind": "export", "status": "timed_out", "error": {"code": "x"}});
    let client = app(Vec::new(), move |_, _| Some((200, status(json!([ended])))));
    assert_eq!(
        client.wait_job_json(JobId(7), Duration::from_secs(1), &|| true),
        Ok(Some(
            json!({"event": "finished", "job": 7, "status": "timed_out",
                   "result": null, "error": {"code": "x"}})
        ))
    );
}

#[test]
fn events_of_another_app_version_arrive_and_do_not_end_the_subscription_td271() {
    let sent = [
        json!({"kind": "job", "event": {"event": "paused", "job": 7}}),
        json!({"kind": "weather", "sky": "clear"}),
        json!([1]),
        json!({"kind": "changed", "method": "project_open", "by": "screen"}),
    ];
    let read = [
        json!({"kind": "job", "event": {"event": "paused", "job": 7}}),
        json!({"kind": "weather", "event": {"sky": "clear"}}),
        json!({"kind": "unrecognized", "event": {"raw": [1]}}),
        json!({"kind": "changed", "event": {"method": "project_open", "by": "screen"}}),
    ];
    let client = app(sent.map(|event| event.to_string()).to_vec(), |_, _| None);

    let subscription = client.subscribe().unwrap();
    for event in &read {
        assert_eq!(
            &subscription.receiver.recv_json_timeout(WAIT).unwrap(),
            event
        );
    }

    let subscription = client.subscribe().unwrap();
    let typed = |raw: &Value| Event::Unrecognized { raw: raw.clone() };
    for event in [
        typed(&read[0]),
        typed(&read[1]),
        typed(&json!([1])),
        Event::Changed {
            method: "project_open".into(),
        },
    ] {
        assert_eq!(subscription.receiver.recv_timeout(WAIT).unwrap(), event);
    }
}

#[test]
fn a_refusal_that_is_not_an_envelope_is_a_transport_error_td279() {
    let client = app(Vec::new(), |_, _| Some((502, json!("bad gateway"))));
    assert_eq!(
        client.status_json(),
        Err(Error::Transport("HTTP status 502".into()))
    );
}

/// The WebSocket library hands over only the part of the body that came with
/// the head of the answer.
#[test]
fn a_refused_subscription_waits_for_the_rest_of_its_reason_td279() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = stream.read(&mut [0; 4096]).unwrap();
        let body = json!({"ok": false, "error": {
            "code": "invalid_request", "detail": "why", "params": {}, "retryable": false,
        }})
        .to_string();
        write!(
            stream,
            "HTTP/1.1 401 Test\r\nContent-Length: {}\r\n\r\n",
            body.len()
        )
        .unwrap();
        for part in body.as_bytes().chunks(40) {
            std::thread::sleep(Duration::from_millis(30));
            stream.write_all(part).unwrap();
        }
        stream
    });
    let Err(Error::Api(error)) = Client::new(port, "token").subscribe() else {
        panic!("a refusal of the app is an API error")
    };
    assert_eq!(
        (error.detail.as_str(), &*error.params["http_status"]),
        ("why", "401")
    );
    server.join().unwrap();
}

/// An app that holds its session, while it opens a large project for example,
/// answers no status until it is done.
#[test]
fn wait_job_keeps_its_timeout_while_the_app_does_not_answer_td280() {
    let client = app(Vec::new(), |_, _| None);
    let started = Instant::now();
    assert_eq!(
        client.wait_job(JobId(7), Duration::from_millis(200)),
        Err(Error::Timeout { job: JobId(7) })
    );
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "{:?}",
        started.elapsed()
    );

    // Nor may an app that never upgrades the event socket hold the caller.
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = Client::new(silent.local_addr().unwrap().port(), "token");
    let started = Instant::now();
    assert_eq!(
        client.wait_job(JobId(7), Duration::from_millis(200)),
        Err(Error::Timeout { job: JobId(7) })
    );
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "{:?}",
        started.elapsed()
    );
}

#[test]
fn a_short_wait_job_tells_a_closed_app_from_a_slow_job_td280() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let client = Client::new(listener.local_addr().unwrap().port(), "token");
    drop(listener);
    let waited = client.wait_job(JobId(7), Duration::from_millis(200));
    assert!(matches!(waited, Err(Error::Transport(_))), "{waited:?}");
}

#[test]
fn status_gives_up_on_an_app_that_does_not_answer_td280() {
    let client = app(Vec::new(), |_, _| None);
    let (sender, answered) = mpsc::channel();
    std::thread::spawn(move || sender.send(client.status_json()));
    let status = answered
        .recv_timeout(Duration::from_secs(20))
        .expect("status must have a time limit of its own");
    assert!(matches!(status, Err(Error::Transport(_))), "{status:?}");
}

/// The caller is asked while the app does not answer, and while the events of a
/// busy job arrive without a pause.
#[test]
fn a_wait_ends_when_its_caller_says_so_td278() {
    let progress = json!({"kind": "job", "event":
        {"event": "progress", "job": 7, "stage": "x", "done": 1, "total": 2}});
    let silent = app(Vec::new(), |_, _| None);
    let busy = app(std::iter::repeat(progress.to_string()), |_, _| {
        Some((200, status(json!([running(7)]))))
    });
    for client in [silent, busy] {
        let started = Instant::now();
        assert_eq!(client.wait_job_json(JobId(7), WAIT, &|| false), Ok(None));
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "{:?}",
            started.elapsed()
        );
    }
}

#[test]
fn call_and_wait_reports_an_unreadable_result_instead_of_dropping_it_td277() {
    let finished = json!({"event": "finished", "job": 7, "status": "succeeded",
                          "result": {"kind": "hologram", "data": {}}, "error": null});
    let client = app(
        vec![json!({"kind": "job", "event": finished}).to_string()],
        |path, _| {
            Some(match path {
                "/v1/status" => (200, status(json!([running(7)]))),
                _ => (
                    200,
                    json!({"ok": true, "data": {"method": "mimo", "data": running(7)}}),
                ),
            })
        },
    );
    let request = Request::Mimo(Default::default());
    names_both_versions(&call_and_wait(&client, request, WAIT).unwrap_err());
}

#[test]
fn call_and_wait_does_not_guess_the_side_job_of_an_older_app_td324() {
    let project = json!({"path": "room.secs", "name": "room", "preset": "2.0", "sub_count": 0,
                         "positions": [], "dirty": false, "tutorial": false,
                         "migration_warnings": []});
    let finished = json!({"event": "finished", "job": 7, "status": "failed",
                          "result": null, "error": null});
    let client = app(
        vec![json!({"kind": "job", "event": finished}).to_string()],
        move |_, _| {
            Some((
                200,
                json!({"ok": true, "data": {"method": "project_save", "data": project}}),
            ))
        },
    );
    let saved = call_and_wait(&client, Request::ProjectSave(Default::default()), WAIT).unwrap();
    assert!(saved.finished.is_none(), "{:?}", saved.finished);
}

#[test]
fn call_and_wait_keeps_its_timeout_while_a_job_is_busy() {
    let progress = json!({"kind": "job", "event":
        {"event": "progress", "job": 7, "stage": "x", "done": 1, "total": 2}});
    let client = app(std::iter::repeat(progress.to_string()), |path, _| {
        Some(match path {
            "/v1/status" => (200, status(json!([running(7)]))),
            _ => (
                200,
                json!({"ok": true, "data": {"method": "mimo", "data": running(7)}}),
            ),
        })
    });
    let started = Instant::now();
    let request = Request::Mimo(Default::default());
    assert_eq!(
        call_and_wait(&client, request, Duration::from_millis(200)).unwrap_err(),
        Error::Timeout { job: JobId(7) }
    );
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "{:?}",
        started.elapsed()
    );
}
