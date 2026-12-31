# SECS 2R Rust API

`sound-equalization-and-correction-system-rust-api` is the supported Rust API for SECS 2R. SECS 2R designs room correction from loudspeaker measurements and is a Rust and Tauri port of SECS 2.

## Features

- `engine` is enabled by default. It embeds the file-based project, calibration, MIMO, result, and export service without the desktop app.
- `client` talks to a running SECS 2R desktop app through its authenticated loopback HTTP and WebSocket API. Use `--no-default-features --features client` for a client-only build.

The public API does not include SECS 2R's native operating-system audio adapters or GPU acceleration. An `engine` user may inject an implementation of `secs_audio::AudioBackend`; like every builder method that takes an internal crate's type, this is unstable and can change in any release.

Both take the same requests. [`Request`](https://docs.rs/sound-equalization-and-correction-system-rust-api/latest/sound_equalization_and_correction_system_rust_api/enum.Request.html) lists every method. The entries for projects, measuring, calculation, and export also say what the request needs, which job it starts, and which error codes to expect.

## Install

```sh
cargo add sound-equalization-and-correction-system-rust-api --rename secs
```

Enable only the running-app client with:

```sh
cargo add sound-equalization-and-correction-system-rust-api --rename secs --no-default-features --features client
```

## Embed the engine

```rust,no_run
use std::time::Duration;
use secs::types::ipc::{CalibrateParams, JobEvent, ProjectPathParams};
use secs::{Engine, Request, Response, Secs};

fn main() -> secs::Result<()> {
    let engine = Engine::new();
    engine.call(Request::ProjectOpen(ProjectPathParams {
        path: "room.secs".into(),
    }))?;

    let Response::Calibrate(started) =
        engine.call(Request::Calibrate(CalibrateParams::default()))?
    else {
        unreachable!()
    };
    let JobEvent::Finished { .. } =
        engine.wait_job(started.job, Duration::from_secs(120))?
    else {
        unreachable!()
    };

    let Response::Results(results) = engine.call(Request::Results)? else {
        unreachable!()
    };
    println!("{results:#?}");
    Ok(())
}
```

Calibration results can then be exported by calling `Request::Export` with `ExportKind::CamillaDsp` and waiting for the returned job in the same way.

`Secs::call_json` accepts an untyped JSON request on either adapter and returns the answer's `{"method", "data"}` object as JSON. `call_and_wait(&secs, request, timeout)` combines a request with its finite-job wait and returns `Completed { response, finished }`. Non-job requests return `finished: None`; project saves also wait for their side mdat write. Continuous level monitors and status watches are not waited on. Failed or cancelled jobs remain terminal events in `finished`, while a wait timeout is an error and does not cancel the job. Prefer `call_and_wait` to a `call` followed by `Client::wait_job`: the running app keeps no results, so the event of a job that ended before `wait_job` was called has `result: None`.

`CalibrationSummary::notes` and `MimoSummary::notes` contain `secs::types::notes::Note`. Match its `code`-tagged enum variants and read typed fields such as `DipLimit { role, dips }`; no collection is packed into a delimiter-separated string. Notices made by service adapters remain in each summary's `notices: Vec<Notice>` field.

## Control the running app

```rust,no_run
use secs::types::local_api::DEFAULT_PORT;
use secs::{Client, Secs};

fn main() -> secs::Result<()> {
    let client = Client::from_token_file(DEFAULT_PORT, Client::default_token_path())?;
    println!("{:#?}", client.status()?);
    let subscription = client.subscribe()?;
    for event in &subscription.receiver {
        println!("{event:#?}");
    }
    Ok(())
}
```

Both adapters expose a public subscription queue with capacity 1024. Full queues drop new non-terminal events and increment `Subscription::dropped`. Terminal job events, `Lagged`, and `Closed` evict the oldest non-terminal event instead, also counting that eviction as dropped. Only a queue containing nothing but terminal events can exceed 1024. Producers never wait for a reader to make room. Closing emits `Closed`; the receiver drains its queue and then reports disconnection. `Subscription::closer.close()` interrupts an idle receiver on either adapter. The local API server uses a separate 256-event queue. A client that falls behind it receives `Event::Lagged { missed }`, followed by `Event::Closed`; the server uses WebSocket close code 1013.

The app updates itself, so a program built with a fixed version of this crate meets newer apps. The JSON functions work with an app of any version: `call_json`, `wait_job_json`, `Client::status_json`, and `EventReceiver::recv_json_timeout` give every field, code, and event kind as the app sent it. The typed functions need an answer to fit this crate's types. When it does not, they return `Error::Protocol` with both versions in the message, although the app has already handled the request; an event that does not fit arrives as `Event::Unrecognized { raw }` and the subscription goes on. An error keeps the app's whole error object in `raw`, of `ApiError` for a code this crate knows and of `WireError` for any other (`Error::UnknownApi`).

An app that is not running is `Error::Transport`. A request the app refuses before handling it is `Error::Api` with the HTTP status in `params["http_status"]`; `401` means that the token file must be read again.

## Version policy

This public crate follows its own 0.x release line. A minor release in the 0.x line may contain incompatible public API changes. The internal `secs-*` crates are pinned to exactly the same library version and carry no compatibility promise; depend on this crate instead.

Version 0.32 changes these types of `secs::types::ipc`:

- `VerdictSummary::position_spread_db` is an `Option<f64>`, `null` in JSON when the spread was not calculated. `Some(0.0)` is a measured zero.
- `Request` has the variant `ForProject`, which carries the optional top-level `project_generation` of a request. A `match` without a wildcard arm needs one more arm.
- `ProjectInfo::generation`, `ApplyResult::notes`, `AppSettings::rew_executable`, and `MeasureConfigResult::rew_executable_local` are new public fields. A struct literal has to set them.

## Licence and repository

This crate is licensed under AGPL-3.0-only (GNU Affero General Public License v3), as are the internal `secs-*` crates it depends on. Programs that link it form a combined work and must use AGPL-3.0-only-compatible terms when conveyed to others, and a modified version that users interact with over a network must offer those users its source code (AGPL section 13). The SECS 2R desktop app itself remains GPL-3.0-only.

Repository: <https://github.com/115dkk/Sound-Equalization-and-Correction-System-2R>

## 한국어

SECS 2R은 스피커 측정값으로 방 보정 필터를 설계합니다. SECS 2를 Rust와 Tauri로 옮긴 프로그램입니다. 기본 `engine` 기능은 앱 없이 프로젝트를 열고 보정과 내보내기를 실행하며, `client` 기능은 실행 중인 앱의 로컬 API를 호출합니다. 보정과 MIMO의 계산 메모는 `Note` enum으로 반환됩니다.

```sh
cargo add sound-equalization-and-correction-system-rust-api --rename secs
```

```rust,no_run
use secs::{Engine, Request, Response, Secs};

fn main() -> secs::Result<()> {
    let engine = Engine::new();
    let Response::Bootstrap(info) = engine.call(Request::Bootstrap)? else {
        unreachable!()
    };
    println!("SECS 2R {}", info.version);
    Ok(())
}
```

이 공개 크레이트는 별도의 0.x 판을 따릅니다. 내부 `secs-*` 크레이트의 호환성은 보장하지 않습니다. 라이선스는 AGPL-3.0-only(GNU Affero GPL v3)이며, 네트워크로 사용자에게 서비스하는 수정판은 그 사용자에게 소스 코드를 제공해야 합니다. SECS 2R 데스크톱 앱은 지금처럼 GPL-3.0-only입니다. 저장소는 <https://github.com/115dkk/Sound-Equalization-and-Correction-System-2R>입니다.

### 도움 주신 분들

SECS는 한국 오디오 커뮤니티 스피커 갤러리의 Sound Equalization and Correction System 프로젝트에서 시작했습니다. 그 뒤를 이은 [SECS 2](https://github.com/Kim-O-O/Sound-Equalization-and-Correction-System-2)가 소스를 GPL v3로 공개한 덕분에 SECS 2R과 이 크레이트가 있습니다. 보정 계산은 SECS 2의 방법을 그대로 따릅니다. SECS와 SECS 2를 만든 스피커 갤러리 여러분과 업스트림 저작자께 감사드립니다. SECS 2의 저작자 KIM-O-O(스피커 갤러리 김ㅇㅇ)님은 이 크레이트와 이 크레이트가 쓰는 `secs-*` 크레이트를 AGPL-3.0-only로 내도록 허락해 주셨습니다(저장소의 `docs/licensing/SECS2-AGPL-PERMISSION.md`).
