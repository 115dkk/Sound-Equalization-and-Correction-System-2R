# 0054. 공개 API 하나가 세 바인딩의 이벤트, 대기, 오류 모양을 가진다

상태: 채택, 2026-11-08. 두 가지가 남았습니다. 하나는 `ProjectSave` 응답에 곁 mdat 작업의 번호를 싣는 일입니다(보충, 감사 #266 TD-324). 다른 하나는 내부 타입을 받는 `EngineBuilder` 메서드 여덟(`process`, `memory`, `apply`, `managed_host`, `clock`, `uuid`, `acceleration`, `observer`)의 rustdoc에 Unstable을 표시하고 아래 '호환 약속의 문장'을 ADR 0016에 맞추는 일입니다(TD-168). 호환 약속의 범위는 ADR 0016이 정합니다. 아래 문장은 setter를 모두 약속에 넣고 있어 ADR 0016과 다릅니다.

근거: 감사 이슈 #186, 아키텍처 리뷰 A13. 해결하는 기술 부채 발견은 TD-160(오류 모양 셋), TD-161(1013 닫힘이 보통의 끝으로 보임), TD-205(C ABI의 `RESULTS` 상한 없음과 해제 지연 미기록), TD-206(엔진을 버려도 잡이 계속 돎), TD-209(`wait_job` 시한 초과의 뜻과 README 공백)이고, TD-150(파이썬 이벤트를 멈출 수 없음)과 TD-168(`Engine::service()`의 호환 약속)도 여기서 정합니다.

## 배경

ADR 0016은 공개 크레이트 `sound-equalization-and-correction-system-rust-api`(`crates/secs-api`)가 `Engine`과 `Client` 두 adapter를 같은 interface로 준다고 정했습니다. 2026-11-06의 코드에서 다시 센 결과, 두 adapter가 같은 것은 `Secs::call` 하나뿐입니다(`lib.rs:150-153`).

- 이벤트: `Engine`은 `Observer`(`:184-246`)가 유한 큐(1024)와 버림 횟수, 종료 이벤트 32개 보존을 가집니다. `Client::events`(`:626`, `:713-791`)는 막히는 iterator만 주고 큐도 버림 횟수도 없습니다.
- 잡 대기: `wait_job`(`:421-448`)은 `Engine`에만 있고, 시한 초과를 `Error::Protocol`로 보고합니다.
- .NET 바인딩(`bindings/dotnet/native/src/core.rs:22-63, 254-336`)이 `Client`를 위해 pump 스레드와 `SubscriptionReceiver::{Engine, Client}`, `Dropped::{Engine, Client}`를 다시 구현했고, `:272-290`은 `Observer::send`의 `try_send`/`Full`/`Disconnected` 분기를 그대로 되풀이합니다.
- 파이썬 바인딩은 다시 구현하지 않았습니다. `EngineEvents`(`bindings/python/src/lib.rs:72-99`)는 버림 횟수가 있고 `ClientEvents`(`:154-172`)는 막히는 iterator라 같은 패키지 안에서 `Engine`과 `Client`의 이벤트 의미가 다릅니다. 둘 다 GIL을 놓은 채 시한 없이 막혀 `KeyboardInterrupt`가 닿지 않고 `close()`가 없습니다(TD-150).
- 오류 변환이 세 벌입니다. `crates/secs-api/src/lib.rs:156-161, 806-816`, `bindings/python/src/lib.rs:189-214`(필드 셋), `bindings/dotnet/native/src/core.rs:381-417`(필드 다섯). `ErrorCode`를 문자열로 바꾸는 네 줄이 두 바인딩에 똑같이 있고, ADR 0032는 셋이 같은 모양이라고 했지만 실제로는 다릅니다(TD-160).
- 로컬 API 서버는 느린 구독을 코드 1013 `missed N events`로 끝내는데(`crates/secs-local-api/src/lib.rs:481-487`) `Events::next`가 모든 종료를 `None`으로 바꾸므로 소비자는 누락을 모릅니다(TD-161).
- CLI(`apps/secs2r-cli/src/main.rs:417-455, 632`)는 `secs-api`를 쓰지 않고 `Service`를 직접 만들어 자기 `Condvar` 대기를 가집니다. `EngineBuilder`(`crates/secs-api/src/lib.rs:297-331`)에 `process`·`memory`·`apply`·`managed_host`·`eqapo_install`·`clock` setter가 없어 올라탈 수 없기 때문입니다.

deletion test로 보면 .NET의 pump와 enum 둘을 지웠을 때 다른 바인딩에서 다시 나타납니다(conda-forge의 파이썬은 같은 코드이니 네 번째 언어까지). `secs-api`가 소유하면 어디에도 다시 나타나지 않습니다.

## 결정

### `Secs` trait가 세 함수를 가진다

```rust
pub trait Secs {
    fn call(&self, request: Request) -> Result<Response>;
    fn wait_job(&self, job: JobId, timeout: Duration) -> Result<JobEvent>;
    fn subscribe(&self) -> Result<Subscription>;
}
```

- `Subscription { receiver: mpsc::Receiver<Event>, dropped: DroppedEventCount, closer: SubscriptionCloser }`. `Event`는 `Job(JobEvent)`, `Changed { method }`, `Lagged { missed }`, `Closed { reason }`의 enum입니다. 큐 상한은 두 adapter 모두 1024이고, 가득 차면 새 이벤트를 버리고 `dropped`를 올립니다. 종료 이벤트와 `Lagged`·`Closed`는 버리지 않고 자리가 날 때까지 기다립니다. `closer.close()`는 다른 스레드에서 구독을 끝냅니다.
- `Engine` adapter는 지금의 `Observer`입니다. `Client` adapter는 .NET이 가지고 있던 pump 스레드를 `secs-api`로 옮긴 것입니다. 1013 종료는 `Lagged { missed }` 뒤에 `Closed`로 끝납니다.
- `wait_job`: `Engine`은 지금처럼 보존된 종료 이벤트를 봅니다. `Client`는 구독한 뒤 `/v1/status`의 작업 목록에서 잡을 찾습니다. 도는 잡이면 그 종료 이벤트를 기다리고, 끝난 상태로 목록에 남아 있는 잡이면 그 상태로 만든 종료 이벤트를 돌려줍니다. 목록은 결과를 보관하지 않으므로(ADR 0009) 이 이벤트의 `result`는 비어 있습니다. 목록에 없는 잡만 `Error::JobNotFound { job }`로 답합니다. 시한 초과는 새 variant `Error::Timeout { job }`입니다(TD-209). 상대가 프로토콜을 어긴 것이 아니므로 `Protocol`을 쓰지 않습니다.
- `Drop for Engine`은 `service.shutdown(Duration::from_secs(3))`을 부릅니다(TD-206). 드롭 뒤의 종료 이벤트는 사라지며 rustdoc에 그렇게 기록합니다.

### 서버는 누락을 이벤트로 알린다

`secs_types::local_api::ServerEvent`에 `Lagged { missed: u64 }`를 추가하고, `secs-local-api`는 1013으로 끝내기 전에 그 프레임을 보냅니다. 큐 크기(`EVENT_CAPACITY` 256)와 1013 규칙을 ADR 0016의 로컬 API 절에 기록합니다.

### 오류 모양은 `WireError` 하나

```rust
pub struct WireError { pub code: String, pub message: String, pub detail: String,
                       pub params: BTreeMap<String, String>, pub retryable: bool }
impl From<&Error> for WireError { … }
```

- `code`는 snake_case입니다(`IpcError`의 serde 표기, `transport_error`, `protocol_error`, `timeout`, `job_not_found`). `Error`의 `Display`도 같은 code를 출력합니다. 지금의 `SECS API error ProjectNotOpen: …`처럼 Debug 표기를 출력하지 않습니다.
- 두 바인딩은 `WireError`를 직렬화만 합니다. C ABI 봉투의 `error`는 이 다섯 필드이고(지금 모양과 같음), 파이썬 `SecsError`는 `params`와 `retryable` 속성을 추가하며, C# `SecsException`은 `Params`(`IReadOnlyDictionary<string, string>`)와 `Retryable`을 추가합니다. ADR 0032의 '같은 모양'이 참이 됩니다.

### `EngineBuilder`가 빠진 seam을 받는다

`process`, `memory`, `apply`, `managed_host`, `eqapo_install`, `clock`(`clock_offset_seconds`와 함께), `unix_ms`, `uuid`, `acceleration`, `log_dir` setter를 추가합니다. CLI는 `secs_api::Engine`을 쓰고 자기 `Events`와 `Condvar` 대기를 지웁니다. 이벤트 출력은 `observer`로 합니다. ADR 0053의 `native_deps`가 만든 `Deps`를 builder에 넣는 `EngineBuilder::from_deps(deps)`를 두어 두 조립이 겹치지 않게 합니다.

### 파이썬과 C ABI

- 파이썬은 `_Events` 하나가 `Subscription`을 사용합니다. `__next__`는 `recv_timeout(100 ms)`를 돌며 사이마다 `py.check_signals()`를 불러 `KeyboardInterrupt`가 닿게 하고, `close()`는 `closer.close()`이며, `events(timeout=None)`의 시한이 다하면 `None`이 아니라 `TimeoutError`를 냅니다(TD-150). `dropped_events()`는 두 adapter에 같이 있습니다. README와 `.pyi`에 큐 1024, 막힘, 닫기, `Lagged`를 기록합니다.
- C ABI의 `RESULTS` 표는 1024개를 상한으로 하고, 넘으면 가장 오래된 결과를 버려 그 핸들은 `invalid_handle`이 됩니다. `secs_events_free`가 구독 뮤텍스 때문에 호출자의 `timeout_ms`까지 늦을 수 있다는 것과 함께 `ffi.rs`의 문서와 `docs/UNSAFE_BOUNDARIES.md`에 기록합니다(TD-205). `secs_events_next`의 두 arm은 `Subscription` 하나를 읽는 arm 하나가 됩니다.

### 호환 약속의 문장

ADR 0016의 결정 첫 항목에 한 문장을 추가합니다. '판 호환을 약속하는 표면은 `Secs` trait의 함수, `Subscription`과 `Event`, `WireError`, 그리고 `EngineBuilder`의 setter 가운데 내부 crate의 타입을 받지 않는 것(`app_settings_path`, `compute_preference`, `unix_ms`, `log_dir`, `eqapo_install`)입니다. `Engine::service()`, `from_deps`, 내부 crate의 타입을 받는 나머지 setter는 불안정한 탈출구이며 rustdoc에 그렇게 표시합니다'(TD-168, ADR 0016). 0.x에서 minor는 호환이 깨질 수 있으므로 이 ADR의 변경(`Error` variant 추가, `Display` 변경)은 다음 minor에 들어갑니다.

## 시험

- `crates/secs-api/tests/public_api.rs`: 같은 사례 목록을 `Engine`과 로컬 API 서버에 연결한 `Client`에 돌립니다. `call` 오류가 `WireError`로 같은 다섯 필드가 되는지, `subscribe`가 잡 이벤트를 순서대로 주고 느린 소비자가 `dropped`를 올리는지(엔진)와 `Lagged`를 받는지(클라이언트), `wait_job`이 끝난 잡과 모르는 잡과 시한 초과를 각각 어떻게 답하는지, `closer.close()`가 막힌 `recv`를 끝내는지, `Engine`을 드롭하면 잡 스레드가 3초 안에 끝나는지.
- `WireError`의 직렬화를 문자열 골든으로 고정합니다(`code`가 snake_case, 필드 순서).
- `crates/secs-local-api/tests/local_api.rs`: 느린 구독이 `Lagged { missed }` 프레임 뒤에 1013으로 끝나는 사례(TD-161).
- 파이썬 `bindings/python/tests/test_secs2r.py`: `events(timeout=0.2)`가 유휴 엔진에서 돌아오는지, 다른 스레드의 `close()`가 막힌 `next()`를 끝내는지, 모의 방 흐름(`project_new sample`, `measure_configure mock`, `measure_position`, `calibrate`, `export`)이 휠에서 도는지(TD-159). TD-127의 검사(`dropped_events()`가 막힌 수신자를 잠그지 않음)도 여기로 옮깁니다(TD-158).
- .NET `PackageTests.cs`: `SecsException.Params`가 거절의 `field`를 담는지, `EventStream`이 `Lagged`를 그대로 전달하는지.
- CLI: `recommend-xo`·`calibrate`의 종료 대기가 `Engine::wait_job`으로 같은 결과를 내는지 기존 CLI 시험으로 확인합니다.

## 이행

1. `WireError`와 `Error::{Timeout, JobNotFound}`, `Display` 변경, 두 바인딩의 직렬화(TD-160, TD-209).
2. `ServerEvent::Lagged`와 서버의 프레임, `Client` 구독 pump의 이동, `Secs::subscribe`·`wait_job`, .NET의 enum 둘 삭제(TD-161).
3. 파이썬 `_Events` 통합과 시험 이동(TD-150, TD-158, TD-159).
4. `Drop for Engine`, `RESULTS` 상한과 문서(TD-205, TD-206).
5. `EngineBuilder` setter와 CLI 이동. ADR 0016의 문장(TD-168).

## 결과

- 바인딩 셋이 같은 세 함수와 같은 오류 모양을 받습니다. 큐 상한, 버림 집계, 닫기, 누락 알림이 `secs-api` 한 곳에 있습니다(#155 TD-127이 다룬 자리).
- `Error`에 variant가 둘 늘고 `Display`가 바뀌므로 라이브러리 판의 minor가 오릅니다. 파이썬과 C#의 오류 객체는 속성이 늘 뿐 기존 속성은 그대로입니다.
- .NET의 200 ms 폴링(ADR 0032)은 그대로이고 폴링이 읽는 큐의 소유자만 바뀝니다.
- CLI가 모든 명령에서 공개 API를 쓰므로 CI가 공개 API를 매일 시험합니다.
- 계산과 내보낸 파일은 바뀌지 않습니다. 편차 항목은 없습니다.

## 보충: 구독 큐는 넣을 때 막히지 않습니다(2026-12-10)

2026-12 아키텍처 리뷰 A38을 처리하며 위 결정의 '종료 이벤트와 `Lagged`·`Closed`는 버리지 않고 자리가 날 때까지 기다립니다'를 바꿨습니다. 기다리는 쪽이 `Observer::send`였고 그 함수는 `state` 잠금을 쥐고 있었습니다. 구독만 하고 읽지 않는 큐가 가득 차면 작업 스레드가 잠금을 쥔 채 멈추고, 같은 잠금을 기다리는 `wait_job`과 `subscribe`도 멈췄습니다. 재현 시험 `a_subscriber_that_never_reads_blocks_neither_the_job_nor_wait_job_a38`이 수정 전에 실패했습니다.

- 구독 큐는 `crates/secs-api/src/queue.rs` 하나이고 두 adapter가 같이 씁니다. 용량은 1024입니다.
- 넣기는 막히지 않습니다. 가득 차면 진행 이벤트는 버리고 `dropped`를 올립니다. 종료 이벤트(`Job(Finished)`, `Lagged`, `Closed`)는 가장 오래된 진행 이벤트를 밀어내고 들어가며, 밀려난 것도 `dropped`에 셉니다. 큐에 종료 이벤트만 남은 경우에만 1024를 넘습니다.
- `Subscription.receiver`는 `mpsc::Receiver` 대신 같은 메서드 이름(`recv`, `recv_timeout`, `try_recv`, `try_iter`)과 같은 오류 타입의 `EventReceiver`입니다. 공개 크레이트의 호환이 깨지는 변경이며 0.x의 다음 판에 들어갑니다.
- `closer.close()`는 두 adapter 모두 마지막에 `Closed { reason: "subscription closed" }`를 넣고, 쌓인 이벤트를 다 읽은 뒤 끊김을 알립니다. 전에는 `Engine` 쪽이 `Closed` 없이 끊겼습니다.
- `Secs`에 `call_json`이 들어가 네 함수가 됩니다. 두 adapter 모두 `Result<Response>`를 돌려주고(아래 2026-12-22 보충에서 JSON으로 바꿨습니다), 바인딩은 오류를 `WireError` 한 길로 바꿉니다.
- '요청을 보내고 시작된 작업이 끝날 때까지 기다리기'는 `secs_api::call_and_wait`가 맡습니다. 어떤 응답이 끝나는 작업을 시작했는지는 `Response::finite_job`이 모든 variant를 나열해 답하므로, 작업을 시작하는 응답이 새로 생기면 컴파일 오류가 납니다. CLI는 이 함수를 부릅니다.
- 파이썬 `Client.wait_job`, C ABI `secs_client_wait_job`, C# `Client.WaitJob`을 추가해 세 바인딩의 client 쪽에도 대기가 있습니다(ADR 0032의 함수 목록과 CI의 선언 수 검사를 16으로 고쳤습니다).
- 여기서 남겨 둔 일(`ProjectSave` 답에 곁 mdat 작업의 번호가 없음)은 아래 2026-12-22 보충에서 끝냈습니다.

## 보충: 판이 다르거나 답하지 않는 앱을 부를 때(2026-12-22)

감사 이슈 #266을 처리하며 위 결정의 일부를 바꿨습니다. 앱은 스스로 갱신되지만(ADR 0020) 설치된 파이썬, .NET, 러스트 클라이언트는 그대로 남으므로, 둘의 판이 다른 것이 보통입니다(TD-271).

- JSON을 주고받는 호출자는 앱의 판과 상관없이 동작합니다. 파이썬, .NET, HTTP 호출자에게 가는 답, 상태, 종료 이벤트, 구독 이벤트는 이 크레이트의 닫힌 타입을 거치지 않으므로 모르는 필드와 코드, 이벤트 종류가 앱이 보낸 그대로 도착합니다. 그래서 `Secs::call_json`은 `Result<Response>`가 아니라 `Result<serde_json::Value>`를 돌려주고, `Secs::wait_job_json`, `Client::status_json`, `EventReceiver::recv_json_timeout`이 있습니다. 두 바인딩은 이 네 함수만 씁니다.
- 이벤트의 공개 모양 `{"kind", "event"}`는 그대로입니다. 모르는 종류도 같은 규칙으로 담습니다.
- 이 크레이트가 모르는 오류 코드는 `Error::UnknownApi(WireError)`로 전달합니다. 아는 코드는 다른 필드가 어떻든 `Error::Api`입니다.
- 오류도 앱이 보낸 그대로 도착합니다. 위에서 정한 다섯 필드에는 모르는 필드와 문자열이 아닌 `params` 값을 담을 수 없으므로, `WireError`에 여섯째 필드 `raw`가 있습니다. 서비스가 보낸 오류 객체 전체이고, `params["http_status"]`처럼 클라이언트가 더한 값은 들어 있지 않습니다. `params`에는 문자열이 아닌 값을 JSON 글로 적습니다. 파이썬은 `SecsError.raw`, C#은 `SecsException.Raw`로 읽습니다. 시한 초과나 연결 실패처럼 이쪽에서 만든 오류에는 `raw`가 없습니다. `Error::Api`는 `IpcError` 대신 같은 네 필드와 `raw`를 가진 `ApiError`를 담습니다.
- 타입이 있는 러스트 함수는 답이 타입에 맞지 않으면 실패합니다. 앱의 `library_version`과 이 크레이트의 판을 함께 적은 `Error::Protocol`입니다. 구독에서 맞지 않는 이벤트는 `Event::Unrecognized { raw }`로 오고 구독은 이어집니다.
- `API_VERSION`은 이미 있는 wire 필드를 없애거나 타입이나 뜻을 바꿀 때만 올립니다. 필드, 메서드, 이벤트 종류, 코드를 더하는 변경에는 올리지 않습니다.
- 작업 목록에서 모르는 상태는 끝난 상태로 봅니다. 끝난 작업의 이벤트는 다시 오지 않으므로, 도는 작업으로 보면 `wait_job`이 시한까지, 시한이 없으면 끝없이 기다립니다. 그래서 `JobStatus`에는 끝난 상태만 더할 수 있습니다. 새 진행 상태가 필요하면 `status`는 `running`으로 두고 다른 필드로 알립니다.
- 앱이 요청을 처리하기 전에 거절한 답(401, 403, 404, 408, 413)은 `Error::Api`이고 `params["http_status"]`에 HTTP 상태를 담습니다(TD-279). 이 답들의 코드는 모두 `invalid_request`이므로, 틀린 토큰과 잘못된 요청은 이 값으로 구별합니다. `Error::Transport`는 연결 실패와 앱이 보낸 것이 아닌 답에만 씁니다.
- 클라이언트의 대기에는 끝이 있습니다(TD-280). 연결은 5초, 상태 조회는 10초를 넘기면 `Error::Transport`이고, `wait_job`은 구독과 상태 조회까지 자기 시한 안에서 합니다. 시한이 아주 짧아도 끝난 잡과 모르는 잡은 구별해 답하도록 이 두 단계에는 적어도 0.5초를 씁니다. 연결 자체가 실패하면 시한이 지났더라도 `Error::Timeout`이 아니라 `Error::Transport`입니다. Windows는 닫힌 루프백 포트에도 약 2초 동안 다시 연결해 보므로, 그러지 않으면 짧은 시한으로 기다리는 호출자가 꺼진 앱을 느린 잡으로 압니다. `/v1/call`에는 시한이 없습니다. `mdat_scan`과 `project_open`은 일을 마쳐야 답하기 때문입니다. `wait_job`에 `Duration::MAX`를 주면 제한 없이 기다립니다(TD-323).
- `Secs::wait_job_json`은 약 100 ms마다 호출자에게 계속 기다릴지 묻습니다(TD-278). 파이썬 바인딩은 이때 `check_signals`를 불러 `wait_job` 중의 Ctrl-C를 받습니다. 바인딩에서 시한을 잘라 여러 번 부르지 않는 까닭은 `Client`가 조각마다 웹소켓을 새로 열게 되기 때문입니다. 클라이언트의 상태 조회는 앱이 세션을 쥔 동안 막히므로 다른 스레드에서 하고, 그동안에도 묻습니다.
- `call_and_wait`는 상태를 바꾸는 요청이면 보내기 전에 구독합니다(TD-277). 짧은 작업은 번호를 받기 전에 끝날 수 있고, 앱의 작업 목록에는 결과가 없어(ADR 0009) 그 작업의 이벤트에만 결과가 있기 때문입니다. 구독이 도중에 끊기거나 시한이 다하면 `wait_job`으로 상태를 확인합니다. 이미 끝난 작업에 부른 `Client::wait_job`의 답에는 `result`가 없습니다.
- `Secs::library_version`은 요청을 처리하는 쪽의 라이브러리 판입니다.
- `ProjectSave`의 답은 곁 mdat을 쓰는 작업의 번호를 `side_mdat_job`에 담습니다(TD-324). 이미 도는 작업에 합류한 저장이면 그 작업의 번호입니다. 작업은 번호를 알려 주기 전에 작업 목록에 올라가므로, 답을 받은 쪽은 언제나 그 번호로 기다릴 수 있습니다. 프로젝트 필드는 제자리에 있어 옛 클라이언트에는 영향이 없습니다. `call_and_wait`는 이 번호의 끝만 저장의 끝으로 봅니다. 필드가 없는 옛 앱이면 짐작하지 않고 `finished: None`을 돌려줍니다.
