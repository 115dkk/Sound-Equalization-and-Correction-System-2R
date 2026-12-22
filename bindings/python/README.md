# secs2r

`secs2r` exposes the SECS 2R room-correction engine and its authenticated local API client to Python. It accepts and returns the same JSON-shaped dictionaries as the desktop application. Native audio-device measurement and GPU acceleration are not included.

## Install

```console
python -m pip install secs2r
```

Python 3.9 or newer is required.

The package is also on conda-forge, built for Python 3.11 or newer:

```console
conda install -c conda-forge secs2r
```

## Embedded engine

```python
from secs2r import Engine

engine = Engine()
info = engine.call({"method": "bootstrap"})
print(info["data"]["version"])
```

A request is `{"method": ..., "params": {...}}`. The [list of methods](https://docs.rs/sound-equalization-and-correction-system-rust-api/latest/sound_equalization_and_correction_system_rust_api/enum.Request.html) is in the documentation of the Rust crate that this package is built on: a method is the variant's name in snake_case, and `params` holds the fields of its parameter type. The entries for projects, measuring, calculation, and export also say what the request needs, which job it starts, and which error codes to expect.

Long-running requests return a job identifier. Use `wait_job` for its terminal event or iterate over `events()` to receive every later job event. `wait_job` checks Python signals every 100 ms, so Ctrl-C ends the wait; the job itself goes on until you cancel it with `job_cancel` or drop the engine. Dropping an engine waits up to three seconds for a measurement to leave its device and for a save to write its mdat file; other Python threads keep running meanwhile.

## Typed calculation notes

`results.data.calibration.notes` and `results.data.mimo.notes` contain typed records. The `code` field selects the shape; collection values are JSON arrays rather than strings that need splitting. Notices made by the service itself remain in the adjacent `notices` array.

```python
results = engine.call({"method": "results"})["data"]
for note in results["calibration"]["notes"]:
    if note["code"] == "dip_limit":
        print(note["role"], note["dips"][0]["hz"])
```

## Running application

Enable the local API in the SECS 2R application, then read its status with the default token file:

```python
from secs2r import Client

client = Client()
status = client.status()
print(status["app_name"], status["app_version"])
```

You may pass `token` directly or use `token_path` for another token file. Like `Engine`, `Client` provides `wait_job(job_id, timeout)` with the timeout in seconds. It returns the terminal job event or raises `SecsError` with code `timeout` or `job_not_found`; a timeout does not cancel the job.

The application keeps no results of finished jobs. When a job ended before `Client.wait_job` was called, `result` is `None` in the returned event, and a short export or crossover recommendation can end that soon. For the result, open `events()` before sending the request and read until the job's `finished` event. `Engine.wait_job` returns the result either way.

The application updates itself and this package does not, so the two are often of different versions. `call`, `status`, `wait_job`, and `events` return the application's JSON unchanged, including fields, codes, and event kinds that are newer than this package. Skip the ones your program does not know.

## Errors

Failures raise `SecsError` with `code`, `message`, `detail`, `params`, `retryable`, and `raw`. Use `code` for program logic; `params` names details such as the rejected `field`, with every value as text. `raw` is the error object as the engine or the application sent it, including fields newer than this package; it is `None` when the error comes from the package itself, such as `timeout` or `transport_error`. `transport_error` means that the application is not running or did not answer. A request that the local API refuses before handling it has the code `invalid_request` and the HTTP status in `params["http_status"]`; `"401"` is a wrong token, so read the token file again.

## Stopping event iteration

Both `Engine.events(timeout=None)` and `Client.events(timeout=None)` return iterators with `close()` and a `closed` property. Call `close()` from another thread to end a blocked `next()`. A finite, nonnegative timeout raises `TimeoutError` after that many seconds without an event; `None` waits indefinitely. Waiting checks Python signals every 100 ms, so `KeyboardInterrupt` can interrupt an idle iterator. Close a client iterator when finished to release its socket and reader thread.

Every event has a `kind` and an `event`:

```json
{"kind": "job", "event": {"event": "finished", "job": 7, "status": "succeeded", "result": null, "error": null}}
{"kind": "changed", "event": {"method": "project_open"}}
{"kind": "lagged", "event": {"missed": 12}}
{"kind": "closed", "event": {"reason": "subscription closed"}}
```

`changed` and `lagged` come only from `Client`: a request through the local API changed the application's state, or events were lost on the way. `closed` is the last event.

Each public iterator has a queue with capacity 1024. When full, it drops new non-terminal events. Terminal job events, `lagged`, and `closed` evict the oldest non-terminal event instead; `dropped_events()` counts both kinds of loss. Only a queue containing nothing but terminal events can exceed 1024. Producers never wait for the iterator to make room. The local API server has a separate 256-event queue. If a client falls behind that server queue, it receives a `lagged` event with the missed count, followed by a close whose WebSocket code is 1013.

## Licence

`secs2r` is licensed under AGPL-3.0-only (GNU Affero General Public License v3), like the Rust crates it is built from. If you modify it and offer it to users over a network, you must offer those users the corresponding source. The SECS 2R desktop application remains GPL-3.0-only. Repository: <https://github.com/115dkk/Sound-Equalization-and-Correction-System-2R>.

## 한국어

`secs2r`는 SECS 2R의 방 보정 엔진과 실행 중인 앱의 로컬 API 클라이언트를 Python에서 부르는 패키지입니다. 데스크톱 앱과 같은 JSON 모양의 `dict`를 주고받으며, 장치 측정과 GPU 가속은 들어 있지 않습니다. Python 3.9 이상이 필요합니다.

```python
from secs2r import Engine

engine = Engine()
info = engine.call({"method": "bootstrap"})
print(info["data"]["version"])
```

판은 crates.io의 공개 Rust 크레이트와 같습니다. 라이선스는 AGPL-3.0-only(GNU Affero GPL v3)이며, 네트워크로 사용자에게 서비스하는 수정판은 그 사용자에게 소스 코드를 제공해야 합니다. SECS 2R 데스크톱 앱은 지금처럼 GPL-3.0-only입니다.

### 도움 주신 분들

SECS는 한국 오디오 커뮤니티 스피커 갤러리의 Sound Equalization and Correction System 프로젝트에서 시작했습니다. 그 뒤를 이은 [SECS 2](https://github.com/Kim-O-O/Sound-Equalization-and-Correction-System-2)가 소스를 GPL v3로 공개한 덕분에 SECS 2R과 이 패키지가 있습니다. 보정 계산은 SECS 2의 방법을 그대로 따릅니다. SECS와 SECS 2를 만든 스피커 갤러리 여러분과 업스트림 저작자께 감사드립니다. SECS 2의 저작자 KIM-O-O(스피커 갤러리 김ㅇㅇ)님은 이 패키지와 이 패키지가 쓰는 Rust 크레이트를 AGPL-3.0-only로 내도록 허락해 주셨습니다(저장소의 `docs/licensing/SECS2-AGPL-PERMISSION.md`).
