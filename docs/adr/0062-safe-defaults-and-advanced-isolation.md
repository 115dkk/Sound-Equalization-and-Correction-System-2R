# 0062. 안전한 신규 프로젝트 기본값, 단일 서브 편집, pre-BA 극저역 보호 및 광대역 좌석 소프트 가드

상태: 채택, 2026-12-15 (유지보수자 ADR 0004 예외 승인; 보정 화면 UI 정리는 후속 PR로 분리)

## 배경

`v0.60~v0.62`에서 추가된 보정 옵션(ADR 0021~0038, 0061)을 다중 방 실측 코퍼스(`2.2`부터 `7.2.4`까지 9위치 48 kHz 실측 방 여섯 곳과 파생 구성, 평탄·하만 타깃, 홀드아웃 교차검증, CamillaDSP LFE 포함 다중 입력 리플레이)에서 조합별 내보내기 응답으로 감사한 결과 네 가지 구조적 문제가 확인되었습니다.

1. **기본값 안전 여유 부족:** 새 프로젝트가 `dip_limit: false`와 `mimo_max_supports: 0`(무제한)으로 시작하면서, 한 스피커가 깊은 상쇄 딥을 과도하게 메우거나 후보 경로가 많은 다채널 방에서 특정 좌석의 늦은 에너지 급증과 홀드아웃 좌석 과적합이 발생했습니다.
2. **`low_protect` 후행 비대칭 서브 HPF·성적표 누락·룸 딥 오탐:** `sub_stage`에서 `ba_stage`·`rc_stage` 뒤에 개별 `rolloff / √2` `LR24` HPF를 사후 주입하면 BA 정렬 위상과 어긋나 서브 합과 늦은 감쇠가 악화되고, `score_stage`가 `sub_stage` 이전의 `main.after`를 채점해 성적표에 드러나지 않으며, 다중 서브 LFE 재생에서 한 서브만 감쇠되고 다른 서브는 무보호로 통과합니다. 또한 `low_protect::rolloff`가 첫 `-10 dB` 교차에서 즉시 반환해 하단에서 재상승하는 좁은 룸 딥을 스피커 롤오프로 오탐합니다.
3. **무제한 MIMO의 다채널 좌석 폭발 vs `mimo_seat_guard`의 과잉 차단:** 현행 `mimo_seat_guard`(협대역 `±1.5 Hz` / 1/3옥타브 `+1 dB` 위치별 컷)는 실측 방의 상당수 메인 채널에서 서포트를 크게 감쇠하거나 끄는 반면, 기본 가드(`mimo_seat_guard == false`)는 위치 합산만 확인해 단일 좌석의 광대역 늦은 에너지 급증을 막지 못합니다.
4. **단일 서브(`2.1`/`4.1`) 보호 경로 차단:** `Settings.tsx`의 `BaSection`이 `subs.length < 2`일 때 `SubEditor` 전체를 숨겨, 엔진이 지원하는 단일 서브 고정 보호 HPF/LPF/PEQ와 MIMO 지원 설정에 UI로 진입할 수 없습니다.

(보정 화면의 실험 옵션 고급 격리·활성 배지 등 UI 구조 정리는 2026-12-15 유지보수자 리뷰 결정에 따라 본 ADR 범위에서 분리해 별도 후속 PR로 진행합니다.)

## 결정

### 1. 신규 프로젝트 기본값 안전화 (단일 `Default` 유지 · `new_project()` 분리)

- **단일 `Default` 유지 + `CalibrationSettings::new_project()` 분리:** `CalibrationSettings::default()`는 기존과 동일하게 `dip_limit: false`, `mimo_max_supports: 0`을 유지하므로 `secs-types`의 `#[serde(default)]`, `secs-project`의 기존 `.secs` 로드(`calibration` 없음·`null`·`{}`·키 생략), 오라클 테스트가 별도 레거시 분기 없이 100% 기존 바이트와 동작을 보존합니다.
- 새 프로젝트를 생성하는 유일한 진입점인 `secs-service`의 `Session::create`(`ProjectNew`)만 `CalibrationSettings::new_project()`(`dip_limit: true`, `mimo_max_supports: 4`)를 `.secs`에 기록합니다. 신규 기본값 상수 `NEW_PROJECT_DIP_LIMIT = true`, `NEW_PROJECT_MIMO_MAX_SUPPORTS = 4`는 `secs-types/src/rules.rs`에서 `ipc/bindings/rules.ts`로 내보내 UI가 단일 원본으로 공유합니다(ADR 0055).
- **업스트림 SECS 2 호환성:** 새 프로젝트는 생성 시점부터 `.secs`에 `calibration` 블록(`dip_limit: true`, `mimo_max_supports: 4`)을 포함합니다. 업스트림 SECS 2는 `dip_limit` 키를 무시하지만 `mimo_max_supports: 4`는 그대로 읽어 적용합니다(D56, D63에 명시).
- **`dip_limit` 골든 방 성적표 트레이드오프 (ADR 0004 예외 채택, 2026-12-15):** 생산 피터 기준 `room`, `room_filters`, `dolby` 17채널에서 `dip_limit OFF → ON` 비교 결과, 앞울림(`pre_db`)은 17/17 전 채널 개선(`dolby R -7.58 dB`), 구동·피크 부스트 감소 및 다중 위치 홀드아웃 일반화 개선을 얻는 대신, ADR 0034에 명시된 대로 깊은 협대역 딥을 제한하므로 기준 위치 단일점 `200~2000 Hz ±1 dB` 비율은 `dolby` 평균 `52.52% → 48.21%`(최악 `Ls -14.22%p`), `20~200 Hz ±1 dB`은 `93.55% → 93.00%`로 낮아집니다. `room`(`71.82% → 71.95%`)과 `room_filters`(`68.22% → 68.22%`)의 동등·소폭 개선은 저역 `20~200 Hz ±1 dB` 평균 기준이며, `±2 dB`·중역·군지연 등 세부 지표에는 작은 혼재 변화가 있습니다. 유지보수자 리뷰(2026-12-15)에서 ADR 0004의 예외로 신규 프로젝트 기본값 채택을 승인했습니다.
- **`mimo_max_supports` `0 → 4` 골든 방 및 내장 샘플 성적표·후기 에너지 비교 (`dip_limit = false`, `secs-engine` 릴리스 실측):**

| 방 / 모드 | 서포트 수 (`0 → 4`) | 20–200 Hz ±1 dB (%) | 20–200 Hz ±2 dB (%) | 200–2,000 Hz ±1 dB (%) | GD 20–100 Hz (ms) | 앞울림 `pre_db` (dB) | 늦은 저음 평균 (dB) | 늦은 저음 최악 (dB) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| `room` (3.2, 후보 ≤4) FIR | 12 → 12 | 70.80 → 70.80 | 84.01 → 84.01 | 94.04 → 94.04 | 30.50 → 30.50 | −38.42 → −38.42 | −30.93 → −30.93 | −29.64 → −29.64 |
| `room` (3.2, 후보 ≤4) IIR | 8 → 8 | 71.88 → 71.88 | 84.42 → 84.42 | 94.04 → 94.04 | 33.84 → 33.84 | −38.42 → −38.42 | −27.70 → −27.70 | −25.57 → −25.57 |
| `room_filters` (3.2, 후보 ≤4) FIR | 12 → 12 | 65.85 → 65.85 | 79.54 → 79.54 | 94.99 → 94.99 | 44.06 → 44.06 | −38.78 → −38.78 | −28.95 → −28.95 | −26.73 → −26.73 |
| `room_filters` (3.2, 후보 ≤4) IIR | 12 → 12 | 68.09 → 68.09 | 80.62 → 80.62 | 94.95 → 94.95 | 49.69 → 49.69 | −38.78 → −38.78 | −26.33 → −26.33 | −21.56 → −21.56 |
| `room_dba` (3.4, 후보 6) FIR | 18 → 12 | 43.77 → 43.97 | 66.33 → 65.79 | 95.04 → 95.08 | 31.82 → 32.28 | −42.23 → −42.23 | −29.21 → −27.42 | −25.66 → −25.07 |
| `room_dba` (3.4, 후보 6) IIR | 16 → 11 | 56.57 → 55.83 | 75.54 → 75.14 | 95.24 → 95.31 | 46.09 → 45.43 | −42.23 → −42.23 | −21.13 → −23.54 | −17.57 → −18.32 |
| `dolby` (1위치) | N/A | — | — | — | — | — | — | — |
| `sample` 7.1.4.3 (9위치, 후보 13) FIR | 143 → 44 | 73.85 → 75.31 | 89.78 → 90.23 | 43.66 → 44.27 | 31.51 → 32.63 | −26.14 → −26.14 | −22.94 → −18.89 | −20.21 → −16.77 |
| `sample` 7.1.4.3 (9위치, 후보 13) IIR | 140 → 43 | 79.27 → 77.75 | 91.80 → 92.00 | 42.18 → 43.54 | 38.05 → 41.34 | −26.14 → −26.14 | −19.26 → −16.86 | −16.23 → −15.02 |

후보가 4개 이하인 일반 방(`room`, `room_filters`)은 100% 동일하고, `room_dba` IIR에서는 오히려 늦은 저음 평균이 `-2.41 dB` 개선됩니다. 후보가 많은 방(`sample` 7.1.4.3 FIR 143→44경로)에서는 설계 좌석 기준 늦은 저음 평균이 소폭 줄어드는 대신, 다중 방 홀드아웃 검증에서 소수 좌석 과적합과 다채널 방의 최악 좌석 에너지 급증을 함께 완화합니다. `MimoRequest::default()`는 `None`을 유지합니다.

### 2. 기본 MIMO 가드에 광대역(`20–fsiso`) 좌석 `+3.0 dB` 소프트 가드 추가 (FIR·IIR)

- `mimo_seat_guard == false`(기본 가드)에서도 기존 위치 합산 협대역(`≤ +1.0 dB`)·`T60Guard`에 더해, 각 측정 위치별 `[20 Hz, fsiso)` 광대역 늦은 에너지(온셋 + 60 ms 이후) 증가 최댓값이 **`+3.0 dB`**를 넘으면 가드 불합격으로 판정해 기존 감쇠·제거 루프를 실행하고 `GuardCause`에 `(20.0, fsiso)`와 위반 위치를 기록합니다.
- **가드 감쇠 소진(`-12 dB`) 시 동작:**
  - **FIR (`mimo/design.rs`):** `0, -3, -6, -9, -12 dB` 다섯 단계가 모두 `+3.0 dB` 광대역 한도를 넘으면 `scale = 0.0`으로 해당 입력의 모든 MIMO 서포트를 끄고(`supports.is_empty()`), `MimoNote::GuardDisabled { role, support: None, cause }` (`rejected_db = -12.0`, `band_position`, `band = (20.0, fsiso)`)를 기록합니다.
  - **IIR (`mimo/iir.rs`):** 광대역 위반 시 최악 단일 서포트 경로를 먼저 제거해 `MimoNote::GuardDisabled { role, support: Some(removed_role), cause }`로 별도 기록(`role`은 단일 입력 역할 이름 유지)하고, 남은 경로를 `-3 ~ -12 dB` 감쇠해도 여전히 `+3.0 dB`를 넘으면 모든 서포트를 끄고(`supports.is_empty()`) `MimoNote::GuardDisabled { role, support: None, cause }` (`rejected_db = -12.0`)를 남깁니다.
- **가드 창 정의 일관성:** 외부 분석에서 더 좁은 후기 구간이나 더 넓은 대역으로 집계한 최악 좌석 변화는 엔진의 `BandGuard` 창(`[온셋 + 60 ms, 끝]`, `[20, fsiso)`)과 다른 구간을 측정하므로 수치가 다를 수 있습니다. 엔진 기본 가드는 기존 ADR 0036의 `[온셋 + 60 ms, 끝]`, `[20, fsiso)` 정의와 일관되게 유지합니다.
- 모든 좌석의 광대역 변화가 `≤ +3.0 dB`인 일반 방과 기존 오라클 MIMO 골든에서는 광대역 가드가 발동하지 않아 `mimo_whole_path_goldens`·`mimo_seat_guard_off_keeps_goldens_bit_identical` 회귀를 유지합니다. `mimo_seat_guard == true`(ADR 0036)는 기존 협대역 위치별 `+1.0 dB` 가드로 그대로 보존합니다.

### 3. `low_protect` 회복 창 제한 단조 롤오프 탐지기 및 그룹 한정 pre-BA 대칭 서브 HPF

- **회복 옥타브 창을 둔 단조 롤오프 탐지기 (`low_protect::rolloff`):** `-10 dB` 문턱 교차 이후 아래 대역에서 `threshold + 3.0 dB` 이상 재상승하면 좁은 룸 딥으로 기각하되, **교차점 아래 `0.5` 옥타브(`ratio = √2 ≈ 1.4142`)** 안에서 회복하지 못하면 해당 교차점을 진짜 롤오프로 확정(`locked`)합니다. 실측 방에서 관측된 오탐 룸 딥의 회복 폭은 모두 반 옥타브보다 좁아 정확히 걸러지고, 실제 스피커 롤오프 아래의 초저역 노이즈·룸 게인 재상승이 롤오프를 취소하는 문제는 차단됩니다.
- **개별(IND) vs 그룹 대칭(SYM) pre-BA HPF 선택 이유:** 다중 방 실측(`2.2`부터 `7.2.4`까지 여섯 곳, 9위치)에서 서브마다 감지된 코너(`rolloff / √2`)를 따로 걸어 비교한 결과, 두 서브의 롤오프 주파수가 다르거나 한 서브만 롤오프가 감지된 경우 서로 다른 `LR24` 위상 회전이 BA 정렬 뒤에도 남아 일부 방에서 서브 합·후기 감쇠와 LFE 균형이 나빠지고 무보호 서브가 과구동됐습니다. 반면 같은 정렬 그룹의 일반 서브가 그룹 내 가장 높은 코너를 함께 쓰면 BA 정렬 위상과 LFE 균형이 유지되면서 초저역 구동도 함께 줄어듭니다.
- **그룹 한정 pre-BA 대칭 서브 HPF (`ba::align_with`):** 자동 서브 보호 HPF(`rolloff / √2`, `LR24`) 계산을 `sub_stage` 사후 주입에서 `ba::align_with`의 `layout_stage` 직후(pre-BA)로 옮기고, 공유 범위를 **같은 정렬 그룹(`Auto`, `Bundle("A")`, `Bundle("B")`) 안으로 엄격히 제한**합니다.
  - 사용자 `hp_hz > 0` 서브, `Fixed` 모드 서브, 인프라 서브(`lp_hz > 0`)는 모두 개별(`Individual`) 처리해 사용자 설정·two-way 정렬·이종 묶음을 건드리지 않습니다.
  - 같은 정렬 그룹의 일반 서브(`hp_hz == 0 && lp_hz == 0`)만 그룹 내 감지된 최댓값 `rolloff / √2`를 공유합니다.
  - `Note::LowProtect`에 `rolloff_hz: Option<f64>`와 `hp_from: Option<String>`을 두어, 자체 롤오프가 없는 평탄 서브가 그룹 기준을 상속할 때(`rolloff_hz: None, hp_from: Some(donor)`)와 자체 롤오프보다 높은 그룹 기준을 상속할 때(`rolloff_hz: Some(own), hp_from: Some(donor)`)를 메모에 투명하게 구분합니다.
  - 이로써 BA 정렬, `sub_sum_by_pos`, RC 설계, **`score_stage` 성적표**, `design.spectra.used`, CamillaDSP(메인+LFE+MIMO)·EqAPO·Convolution 내보내기가 모두 동일한 서브 HPF를 봅니다.

### 4. 단일 서브(`2.1`/`4.1`) 고정 보호 필터 UI 개방

- `Settings.tsx`의 `BaSection`에서 `subs.length === 1`일 때 다중 서브 정렬 UI(`SubMode`, `서브만 계산`, `계산값 가져오기`, 정렬 값, 인프라 등)는 숨기고, 단일 서브 안내(`calibrate.ba.single_notice`), `subWarnings`, 고정 보호 필터(`HP/LP/PEQ`)와 MIMO 지원 토글을 노출합니다(`subs.length === 0`은 기존 `calibrate.ba.none` 유지).
- 서비스의 `share_filters()`는 활성 `config.speakers`의 서브에만 필터를 전파하므로, 이전에 2서브 묶음이었다가 1서브로 줄인 프로젝트에서 비활성 서브 설정이 의도치 않게 덮어쓰이지 않습니다.

## 확인

- **로컬 확인 (macOS arm64):**
  - `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --document-private-items --locked`, `cargo test --workspace --all-targets --locked` 통과 (`dip_limit_off_and_golden_rooms_are_bit_identical`, `mimo_whole_path_goldens`, `mimo_seat_guard_off_keeps_goldens_bit_identical`, `low_protect_room_bass_survives`, `calibration_parse_store_and_saved_bytes_match_oracle`, `responses_match_the_recorded_copies` 유지 + 신규 회귀 테스트 포함).
  - UI `npm run typecheck`, `npm test`(`recorded.test.ts`·1-서브 필터·`LowProtect`/`GuardDisabled` 메모 다국어·신규 기본값 `rules.ts` 공유), `npm run build`, `npm run build:gallery` 통과.
  - `upstream.py check-tree` 및 `.github/scripts` unittest 통과. `check_feature_tests.py`는 macOS 로컬 단독 실행 시 `#[cfg(windows)]` 8건만 미컴파일로 보고되며(비-Windows 등록 테스트 및 본 PR 신규 기능 3건·테스트 전부 일치), OS별 목록 합산 통과는 CI에서 확인합니다.
- **GitHub Actions CI 확인 (Windows/Linux/macOS):**
  - Windows 전용 `recorded` 플랫폼 픽스처(`results.json`, `result_lines.json`, `recommend_xo.json`)는 GitHub Actions `windows-latest` 러너(`SECS_RECORD=1`)로 갱신해 반영했으며, 최종 커밋의 Windows `clippy`·`recorded` 비교·`cfg(windows)` 테스트·`gallery-shots`·`Screen tour`·`integrity`·CamillaDSP/EqAPO CI 재생 검증은 PR 워크플로에서 최종 확인합니다.

## 보충 (2026-12-22)

2절은 `mimo_seat_guard == true`를 협대역 위치별 가드로 그대로 보존한다고 정했습니다. 감사 #266 TD-343에 따라 이 문장을 바꿉니다. 위치별 가드도 2절의 광대역 `+3.0 dB` 검사를 함께 합니다(FIR과 IIR). 협대역 대역이 `fsiso`보다 아래에서 끝나, 기본 가드가 거부하는 서포트를 더 엄격한 설정이 받아들일 수 있었기 때문입니다. 기본 가드는 바뀌지 않습니다. 자세한 내용은 [ADR 0036](0036-mimo-seat-guard.md)의 보충에 있습니다.

## 보충 (2026-12-25)

4절은 서브가 1대일 때 정렬 UI를 모두 숨긴다고 정했습니다. 다만 엔진은 업스트림처럼 서브가 1대여도 고정·묶음으로 저장된 정렬 값을 계산에 씁니다. 그래서 그 서브의 방식이 자동이 아니면(예: 서브 여러 대에서 1대로 줄인 프로젝트) 안내 문장을 바꾸고 방식, 정렬 값, 메인 추가 딜레이를 보여 줍니다. 자동이면 4절 그대로입니다.
