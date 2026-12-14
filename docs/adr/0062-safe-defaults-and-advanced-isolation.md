# 0062. 안전한 기본값, 실험 옵션의 고급 격리, pre-BA 극저역 보호 및 광대역 좌석 소프트 가드

상태: 제안, 2026-12-15

## 배경

`v0.60~v0.62`에서 추가된 보정 옵션(ADR 0021~0038, 0061)은 개별 문제를 풀기 위해 도입되었으나, 실제 다중 방 코퍼스(9자리 48 kHz 실측 방 6곳: `2.2`×2, `4.2`×2, `5.2`×1, `7.2.4`×1 + 파생 `2.0`/`2.1`/`4.0`/`4.1` 6구성, 평탄 및 하만 `+4/+6 dB` 타깃, 3석/5석 3분할 18세트 홀드아웃 CV, CamillaDSP 4.1.3 5입력 `L,R,Ls,Rs,LFE` 리플레이)에서 조합별 내보내기 응답을 감사한 결과 네 가지 구조적 문제가 확인되었습니다.

1. **본문 실험 토글 일괄 활성화 시 8/8 전 구성 악화:** 본문에 노출된 신규 토글 6종(`low_protect`, `lf_align`, `mode_decay`, `hf_phase`, `dip_limit`, `mimo_seat_guard`)을 함께 켠 구성은 8/8 전 구성에서 저역 FR 오차(`+0.57~+3.17 dB`), `T20(+3.7~+74.4 ms)` 악화와 MIMO 서포트 대량 차단(6방 중앙값 잔존율 `4.5%`, 25채널 차단)을 일으킵니다.
2. **`low_protect` 후행 비대칭 서브 HPF·성적표 누락·룸 딥 오탐:** `sub_stage`에서 `ba_stage`·`rc_stage` 뒤에 개별 `rolloff / √2` `LR24` HPF를 사후 주입하면 BA 정렬 위상과 어긋나고(`ours_4.2` 실측 `dFR30 +2.20 dB`, `dLateR +2.76 dB`), `score_stage`가 `sub_stage` 이전의 `main.after`를 채점해 성적표에 드러나지 않으며, CamillaDSP 5입력 리플레이에서 한 서브의 LFE만 감쇠되고 다른 서브 LFE는 `0 dB` 무보호로 통과합니다. 또한 `low_protect::rolloff`가 첫 `-10 dB` 교차에서 즉시 반환해 하단에서 재상승하는 좁은 룸 딥을 스피커 롤오프로 오탐합니다.
3. **무제한 MIMO의 다채널 좌석 폭발 vs `mimo_seat_guard`의 과잉 차단:** `mimo_max_supports = 0`(무제한)은 `7.2.4`(132경로)에서 최악 좌석 `+9.53 dB` 폭발과 3석/5석 홀드아웃 과적합(`+0.92`/`+0.67 dB`)을 유발하는 반면, 현행 `mimo_seat_guard`(협대역 `±1.5 Hz` / 1/3옥타브 `+1 dB` 위치별 컷)는 6방 28개 메인 채널 중 19개를 `OFF`, 8개를 `-12 dB`, 1개를 `-6 dB`로 과잉 차단합니다.
4. **단일 서브(`2.1`/`4.1`) 보호 경로 차단:** `Settings.tsx`의 `BaSection`이 `subs.length < 2`일 때 `SubEditor` 전체를 숨겨, 엔진이 지원하는 단일 서브 고정 보호 HPF/PEQ 설정에 UI로 진입할 수 없습니다.

## 결정

### 1. 신규 프로젝트 기본값 안전화 (기존 `.secs`·오라클 골든 100% 보존)

- **`dip_limit` 신규 프로젝트 기본 ON:** `CalibrationSettings::default().dip_limit = true`. `Session::create`(`ProjectNew`)가 새 프로젝트를 만들 때 `CalibrationSettings::default()`를 `.secs`에 기록하므로 GUI·CLI·서비스의 모든 새 프로젝트는 `dip_limit: true`로 시작·유지됩니다. 반면 `calibration_from_project`는 `"calibration"`이 없거나 `null`·비객체·`{}`이거나 `dip_limit` 키가 생략된 기존 `.secs` 파일을 모두 `false`(`CalibrationSettings::legacy_default()`)로 읽어, 기존 프로젝트와 오라클 JSON(`#[serde(default)]`)의 결과·캐시·왕복 바이트를 100% 보존합니다(`dip_limit`은 `true`일 때만 `true_only`로 저장).
  - **골든 방 성적표 트레이드오프 (투명 고지):** 생산 피터 기준 `room`, `room_filters`, `dolby` 17채널에서 `dip_limit OFF → ON` 비교 결과, 앞울림(`pre_db`)은 17/17 전 채널 개선(`dolby R -7.58 dB`), 구동·피크 부스트 감소 및 9좌석·18분할 홀드아웃 CV(`14/18`) 개선을 얻는 대신, ADR 0034에 명시된 대로 깊은 협대역 딥을 제한하므로 기준 위치 단일점 `200~2000 Hz ±1 dB` 비율은 `dolby` 평균 `52.52% → 48.21%`(최악 `Ls -14.22%p`), `20~200 Hz ±1 dB`은 `93.55% → 93.00%`로 낮아집니다. `room`(`71.82% → 71.95%`)과 `room_filters`(`68.22% → 68.22%`)의 동등·소폭 개선은 저역 `20~200 Hz ±1 dB` 평균 기준이며, `±2 dB`·중역·군지연 등 세부 지표에는 작은 혼재 변화가 있습니다. 따라서 ADR 0004의 "단일점 성적표 전 지표 무악화" 예외로, 기존 프로젝트 호환성을 지키며 ADR 0034의 의도된 구동·앞울림·다좌석 안정성 트레이드오프를 신규 프로젝트 기본값으로 채택할지 리뷰어 결정이 필요합니다.
- **`mimo_max_supports` 신규 프로젝트 기본 상한 `4`:** `CalibrationSettings::default().mimo_max_supports = 4`(`0`은 기존대로 제한 없음). `Session::create`(`ProjectNew`)가 새 프로젝트에 `4`를 기록하며, `"calibration"`이 없거나 `null`·비객체·`{}`이거나 키가 생략된 기존 `.secs` 파일은 `0`으로 읽고 `MimoRequest::default()`는 `None`을 유지해 기존 오라클 MIMO 골든 회귀를 그대로 유지합니다. 3석 최소 MIMO 홀드아웃 CV에서 `cap = 4`는 6/6 전 방 일반화(중앙값 `-2.47 dB`)를 달성하고 `7.2.4` 9석 최악 좌석 폭발을 `+9.53 → +3.53 dB`로 완화합니다.

### 2. 기본 MIMO 가드에 광대역(`20–fsiso`) 좌석 `+3.0 dB` 소프트 가드 추가 (FIR·IIR)

- `mimo_seat_guard == false`(기본 가드)에서도 기존 위치 합산 협대역(`≤ +1.0 dB`)·`T60Guard`에 더해, 각 측정 위치별 `[20 Hz, fsiso)` 광대역 늦은 에너지(온셋 + 60 ms 이후) 증가 최댓값이 **`+3.0 dB`**를 넘으면 가드 불합격으로 판정해 기존 감쇠·제거 루프를 실행하고 `GuardCause`에 `(20.0, fsiso)`와 위반 위치를 기록합니다(IIR에서는 광대역 위반으로 제거된 경로 원인을 후속 협대역 감쇠 단계와 분리해 보존).
- 모든 좌석의 광대역 변화가 `≤ +3.0 dB`인 일반 방과 기존 오라클 MIMO 골든에서는 광대역 가드가 발동하지 않아 기존 `mimo_whole_path_goldens`·`mimo_seat_guard_off_keeps_goldens_bit_identical` 회귀를 유지합니다. `mimo_seat_guard == true`(ADR 0036)는 기존 협대역 위치별 `+1.0 dB` 가드로 그대로 보존합니다.

### 3. `low_protect` 단조 롤오프 탐지기 및 pre-BA 대칭 서브 HPF + 성적표 일치

- **단조 롤오프 탐지기 (`low_protect::rolloff`):** `-10 dB` 문턱 교차 이후 아래 대역(`[20 Hz, 교차점)`)에서 `threshold + 3.0 dB` 이상 재상승하면 좁은 룸 딥으로 기각하고, 끝까지 회복하지 않는 마지막 진짜 롤오프 교차점만 반환합니다.
- **pre-BA 대칭 서브 HPF (`ba::align_with`):** `low_protect`가 켜져 있을 때 자동 서브 보호 HPF(`rolloff / √2`, `LR24`) 계산을 `sub_stage` 사후 주입에서 `ba::align_with`의 `layout_stage` 직후(pre-BA)로 옮깁니다.
  - 사용자 `hp_hz > 0` 서브는 사용자 설정을 그대로 보존합니다.
  - 인프라 서브(`hp_hz == 0 && lp_hz > 0`)는 자기 롤오프만 독립 적용해 two-way 정렬을 유지합니다.
  - 일반 서브(`hp_hz == 0 && lp_hz == 0`)는 감지된 `rolloff / √2` 중 최댓값을 그룹 내 모든 일반 서브에 대칭 적용하고 `h`·`out.h_subs`·`out.sub_filters`에 반영합니다.
  - 이로써 BA 정렬, `sub_sum_by_pos`, RC 설계, **`score_stage` 성적표**, `design.spectra.used`, CamillaDSP(메인+LFE+MIMO)·EqAPO·Convolution 내보내기가 모두 동일한 서브 HPF를 봅니다.

### 4. 비파괴적 보정 화면 단순화 (ADR 0038 보완)

- **숨김 ≠ 초기화:** 본문의 실험·상호충돌 토글(`ultra` 모드, 상한 자동 세부 기준/배수, `rc_bands`, `boost_max_db`, `low_protect`, `input_hp_hz`, `lf_align`, `hf_phase`, `mode_decay`, `mimo_seat_guard`)을 각 카드의 `고급`으로 격리하고 독립 `도착 시간, 위상, 울림` 본문 카드를 폐지하되, 저장된 `.secs` 값은 절대 초기화하지 않습니다.
- **1줄 활성 배지:** 모드·보정 범위·MIMO 카드의 `고급` 안에 비기본/활성 옵션이 하나라도 있으면 카드 헤더에 1줄 배지를 상시 표시하고, 클릭 시 해당 `고급` 섹션을 즉시 펼칩니다.
- **1-서브 고정 보호 필터 개방:** `BaSection`에서 `subs.length === 1`일 때 다중 서브 정렬 UI는 숨기고 단일 서브의 고정 보호 필터(`HP/LP/PEQ`)와 MIMO 지원 토글을 노출합니다(`subs.length === 0`은 기존 안내 유지).
- **보호 기능 보존:** `input_hp_hz`(BW48), `low_protect`, `mimo_seat_guard`, `sample_rate_policy`(`reject`)는 삭제하지 않습니다(CamillaDSP 4.1.3 5입력 LFE 검증에서 `LR24 25 Hz`는 `BW48` 대비 `10–20 Hz` `+9.34 dB`, `12.5 Hz` `+23.70 dB` 보호 약화 확인).
- **ADR 0035 안내 문구 완화:** `notice.pair_phase.hint`에서 `lf_align`이 확정적으로 위상을 개선한다는 표현을 실험 안내 문구로 완화합니다.

## 확인

- **로컬 확인 (macOS arm64):**
  - `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --document-private-items --locked`, `cargo test --workspace --all-targets --locked` 통과 (`dip_limit_off_and_golden_rooms_are_bit_identical`, `mimo_whole_path_goldens`, `mimo_seat_guard_off_keeps_goldens_bit_identical`, `low_protect_room_bass_survives`, `calibration_parse_store_and_saved_bytes_match_oracle` 유지 + 신규 회귀 테스트 7건 포함).
  - UI `npm run typecheck`, `npm test`(본문 정리·Hide!=Reset·활성 배지·방 부피 배지·1-서브 필터·ADR 0035 문구·`recorded.test.ts`·투어·갤러리), `npm run build`, `npm run build:gallery` 통과.
  - `upstream.py check-tree` 및 `.github/scripts` unittest 통과. `check_feature_tests.py`는 macOS 로컬 단독 실행 시 `#[cfg(windows)]` 8건이 미컴파일로 보고되며(비-Windows 등록 테스트 및 본 PR 신규 7건은 전부 일치), OS별 목록 합산 통과는 CI에서 확인합니다.
  - 실측 6개 물리 방 및 CamillaDSP 4.1.3 5입력(`L,R,Ls,Rs,LFE`) 리플레이로 `7.2.4` 3석 홀드아웃 개선과 `low_protect` LFE 대칭 감쇠 확인.
- **GitHub Actions CI 확인 예정 (Windows/Linux/macOS):**
  - Windows 전용 `recorded` 플랫폼 픽스처(`results.json`, `result_lines.json`, `recommend_xo.json`)는 GitHub Actions `windows-latest` 러너(`SECS_RECORD=1`)로 갱신해 반영했으며, 최종 커밋의 Windows `clippy`·`recorded` 비교·`cfg(windows)` 테스트·`gallery-shots`·`Screen tour`·`integrity`·CamillaDSP/EqAPO CI 재생 검증은 PR 워크플로에서 최종 확인합니다.
