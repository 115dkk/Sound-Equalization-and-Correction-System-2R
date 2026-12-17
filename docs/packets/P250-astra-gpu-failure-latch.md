# P250: 실행 중 GPU 실패를 프로세스가 끝날 때까지 기억하기

워커: ASTRA. 범위: `crates/secs-service`. 화면 파일과 `secs-gpu`, `secs-types`의 공개 타입은 바꾸지 않습니다.

## 배경

MIMO 계산을 GPU로 돌리다 장치가 실패하면 그 계산은 CPU로 끝나고 `ComputeReport.fallbacks`가 0보다 커집니다. 그런데 서비스는 이 실패를 기억하지 않습니다. `Service::acceleration()`은 부를 때마다 `secs_gpu::select()`로 장치를 다시 고르므로, 선호가 `auto`면 다음 계산도 CUDA로 가서 다시 실패합니다. PR #252의 화면은 실패를 화면 상태로만 기억해 '계산에 CPU 사용 예정'이라고 표시하는데, 서비스의 실제 동작과 어긋납니다.

유지보수자의 결정: GPU에서 CPU로 되돌아간 뒤에는 GPU를 아예 쓰지 못하게 막습니다. 다시 시도해도 쓸 수 없기 때문입니다.

## 설계

1. `Service`에 실행 중 GPU 실패를 기억하는 값 하나를 둡니다(`AtomicBool` 또는 기존 상태 구조에 맞는 것). 프로세스가 끝날 때까지 유지하고, 프로젝트를 바꾸거나 닫아도 지우지 않으며, 저장하지 않습니다.
2. 켜는 조건: 끝난 계산의 `ComputeReport`가 `fallbacks > 0`이고 `reason == Some(ComputeReason::DeviceFailure)`일 때. `InsufficientMemory`처럼 문제 크기에 따라 달라지는 사유와 `small_problem`, `iir_reference`는 켜지 않습니다. 보고가 만들어지는 곳을 모두 찾아(`calibration.rs`의 MIMO 경로, MIMO만 계산하는 경로) 같은 함수 하나를 거치게 하십시오. 캐시에서 읽은 옛 보고나 프로젝트 파일에서 읽은 보고로는 켜지 않습니다.
3. `Service::acceleration()`은 값이 켜져 있으면 장치 선택 결과를 다음처럼 바꿔 돌려줍니다.
   - `status.selected = ComputeBackend::Cpu`, `status.reason = ComputeReason::DeviceFailure`, `status.gpu_available = false`, `backend = None`.
   - `status.preference`, `status.device`, `status.devices`는 그대로 둡니다(화면이 장치 이름을 계속 보여 줄 수 있게).
   - 선호가 `Cpu`면 아무것도 바꾸지 않습니다(`UserCpu` 그대로).
4. 그 결과 `require_acceleration()`은 선호가 `Gpu`일 때 기존 코드 그대로 `ErrorCode::ComputeUnavailable`과 `reason: "device_failure"`를 돌려주고, 장치 상태를 묻는 IPC도 같은 값을 돌려줍니다. 두 경로가 모두 `acceleration()`을 거치는지 확인하고, 거치지 않는 곳이 있으면 거치게 하십시오.
5. 테스트에서 주입하는 `deps.acceleration`과 `deps.compute_override`는 그대로 동작해야 합니다. 값이 켜진 뒤의 바꿔치기는 주입된 선택 결과에도 똑같이 적용합니다.

## 테스트 (`secs-service`)

- `auto`에서 `DeviceFailure` 폴백이 있는 계산이 끝나면, 다음 `acceleration()`이 CPU와 `DeviceFailure`, `gpu_available == false`, `backend.is_none()`을 돌려준다.
- 같은 상태에서 선호를 `Gpu`로 두면 `require_acceleration()`이 `ComputeUnavailable`과 `reason == "device_failure"`를 돌려준다.
- `InsufficientMemory` 폴백, 폴백 없는 계산, 캐시에서 읽은 보고로는 켜지지 않는다.
- 프로젝트를 닫고 다른 프로젝트를 열어도 켜진 채다.
- 선호가 `Cpu`면 상태가 `UserCpu` 그대로다.

기존 테스트 이름과 골든은 바꾸지 않습니다. `features.toml`에 `ipc.` 항목을 새로 만들 일은 없습니다(IPC 메서드와 타입이 그대로입니다). 기존 계산 장치 기능 항목이 있으면 `tests`에 새 테스트를 추가하십시오.

## 문서

- `docs/adr/0008`로 시작하는 ADR 끝에 '보완(2026-12-17)' 문단을 추가해 위 결정을 세 문장 안팎으로 적으십시오.
- `CHANGELOG.md`의 `0.64.0` 절 '바뀐 것'에 한 항목: GPU 계산이 장치 문제로 실패하면 앱을 다시 실행할 때까지 CPU로 계산한다는 것.

## 검사 (포그라운드로 실행, 환경 변수 필수)

`CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_TARGET_DIR=D:/cargo-target/low-limit`

```sh
cargo fmt --all -- --check
cargo clippy -p secs-service --all-targets --locked -- -D warnings
cargo test -p secs-service --locked
python .github/scripts/check_feature_tests.py
```

## 보고

바꾼 파일, 값을 켜는 곳과 읽는 곳(`파일:줄`), `acceleration()`을 거치지 않던 경로가 있었는지, 검사 결과(통과한 테스트 수), 설계와 다르게 한 것과 그 이유. 커밋과 푸시는 하지 않습니다.
