# 0063. 보정 설정 본문 정리, 고급 격리 및 활성 배지

상태: 제안, 2026-12-15

## 배경

`v0.63.0`([ADR 0062](0062-safe-defaults-and-advanced-isolation.md))에서 신규 프로젝트 기본값을 안전하게 바꾸고(`dip_limit = true`, `mimo_max_supports = 4`), `low_protect`의 룸 딥 오탐과 pre-BA 서브 하이패스 불일치를 고쳤으며, 기본 MIMO 가드에 좌석별 광대역 `+3.0 dB` 소프트 상한을 더했습니다. 그러나 보정 설정 화면 본문에는 여전히 특정 스피커·방 조건에서만 유효하거나 서로 충돌하는 상황적·실험적 토글 여섯 개 이상이 주 경로에 그대로 노출돼 있었습니다.

- **보정 범위 카드 본문:** 상한 기준(`strict`/`lenient`/`agreement`/`manual`), 전이 구간(`×1`/`×2`/`×4`), 추가 보정 구간(`rc_bands`), 부스트 상한(`boost_max_db`), 극저역 보호(`low_protect`, `input_hp_hz`)가 본문에 함께 놓여 있었습니다.
- **독립 카드(`LfSection`, `calibrate.settings.lf`):** `lf_align`, `hf_phase`, `mode_decay` 세 토글이 서브 정렬(BA) 카드와 MIMO 카드 사이에 별도 카드로 자리 잡아 기본 경로의 선택지를 늘렸습니다.
- **MIMO 카드 본문:** 기본 가드에 이미 광대역 좌석 소프트 상한이 들어갔는데도, 협대역 `+1.0 dB` 엄격 가드(`mimo_seat_guard`)가 본문 바로 아래에 남아 있었습니다.

`v0.63.0`(`secs2r-cli 0.63.0`, `dip_limit = true`, `mimo_max_supports = 4`, 수정된 `low_protect`, 기본 광대역 좌석 소프트 가드)으로 저장소의 재현 가능한 오라클 방(`room`, `room_dba`)에서 단일 토글 및 동시 활성화 영향을 다시 측정한 결과는 다음과 같습니다.

### 저장소 오라클 방 재검증 (`secs2r-cli 0.63.0`)

#### `oracle_room` (`room`, 3.2, 4위치, FIR MIMO)

| 조건 | 서포트 수 | `in1_20` (%) | `in1_200` (%) | `pre_db` (dB) | 엔진 늦은 저음 (dB) | 내보내기 20–200 Hz FR (dB) | 내보내기 L/E (dB) | 내보내기 T20 (ms) | 서브 10–40 Hz (dB) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `base_mixed` | 12 | 70.39 | 93.78 | −38.43 | −30.39 | 2.40 | −23.01 | 207.3 | −28.1 |
| `only_low_protect` | 12 | 70.26 | 93.93 | −38.63 | −31.77 | 2.55 | −28.27 | 205.0 | −34.1 |
| `only_input_hp25` | 12 | 63.21 (−7.18%p) | 93.75 | −38.43 | −30.49 | 2.64 | −20.68 (+2.33) | 209.0 | −43.0 |
| `only_lf_align` | 12 | 70.73 | 94.40 | −37.99 | −30.80 | 2.38 | −23.40 | 206.8 | −27.9 |
| `only_hf_phase` | 12 | 70.46 | 93.79 | −38.25 | −30.30 | 2.40 | −23.02 | 207.5 | −28.1 |
| `only_mode_decay` (기준 동일) | 12 | 70.39 | 93.78 | −38.43 | −30.39 | 2.40 | −23.01 | 207.3 | −28.1 |
| `only_seat_guard` | **0** (12→0) | 71.95 | 93.78 | −38.43 | **−26.51 (+3.88)** | 2.46 | −19.41 (+3.60) | 227.6 (+20.3) | −29.7 |
| `only_boost6` (`boost_max_db = 6`) | 12 | 70.05 | 93.77 | −38.44 | −30.62 | 2.39 | −23.36 | 207.8 | −28.5 |
| `all6_mixed` (여섯 토글 동시) | 12 | 70.19 | 94.50 | −38.21 | **−26.63 (+3.76)** | **3.17 (+0.77)** | **−19.09 (+3.92)** | 218.0 (+10.7) | −44.6 |

- `base_linear` → `all6_linear` (`oracle_room`): `in1_20` **71.48% → 65.85% (−5.63%p)**, `pre_db` **−37.30 → −32.42 dB (+4.88 dB)**, 엔진 늦은 저음 **−35.16 → −30.15 dB (+5.01 dB)**, 내보내기 FR 2.45 → 3.24 dB, 내보내기 L/E −26.35 → −21.46 dB.

#### `oracle_room_dba` (`room_dba`, 3.4 DBA, 4위치, FIR MIMO)

| 조건 | 서포트 수 | `in1_20` (%) | `in1_200` (%) | `pre_db` (dB) | 엔진 늦은 저음 (dB) | 내보내기 20–200 Hz FR (dB) | 내보내기 L/E (dB) | 내보내기 T20 (ms) | 서브 10–40 Hz (dB) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| `base_mixed` | 12 | 44.24 | 95.22 | −42.25 | −27.42 | 2.33 | −24.10 | 240.9 | −25.8 |
| `only_low_protect` (기준 동일, DBA 롤오프 미감지) | 12 | 44.24 | 95.22 | −42.25 | −27.42 | 2.33 | −24.10 | 240.9 | −25.8 |
| `only_input_hp25` | 12 | 47.29 | 95.35 | −42.24 | **−22.16 (+5.26)** | 2.59 | **−17.19 (+6.91)** | **285.4 (+44.5)** | −47.0 |
| `only_lf_align` | 12 | 46.68 | 95.71 | −41.92 | **−25.81 (+1.61)** | 2.29 | −22.04 (+2.06) | 263.3 (+22.4) | −11.7 (+14.1) |
| `only_hf_phase` | 12 | 44.04 | 95.83 | −42.83 | −27.24 | 2.32 | −24.06 | 313.4 (+72.5) | −27.9 |
| `only_mode_decay` | 12 | 43.22 | 95.40 | −42.23 | −27.09 | 2.30 | −23.69 | 265.9 (+25.0) | −25.1 |
| `only_seat_guard` | 12 | 50.95 | 95.24 | −42.25 | **−24.11 (+3.31)** | 2.34 | −19.35 (+4.75) | 287.5 (+46.6) | −28.2 |
| `only_boost6` (`boost_max_db = 6`) | 12 | 43.77 | 94.93 | −42.24 | −27.77 | 2.32 | −24.24 | 236.9 | −25.8 |
| `all6_mixed` (여섯 토글 동시) | 12 | 51.69 | 96.26 | −42.54 | **−20.15 (+7.27)** | 2.57 | **−15.11 (+8.99)** | **311.2 (+70.3)** | −47.8 |

- `base_linear` → `all6_linear` (`oracle_room_dba`): `pre_db` −37.06 → −35.34 dB, 엔진 늦은 저음 **−25.61 → −21.07 dB (+4.54 dB)**, 내보내기 FR 2.35 → 2.65 dB, 내보내기 L/E −23.62 → −16.78 dB (+6.84 dB).

`2.2`부터 `7.2.4`까지 9위치 48 kHz 실측 방 여섯 곳의 `v0.63.0` 재검증에서도 여섯 토글을 함께 켜면 `mixed`·`linear` 모두 저역 평탄도·후기 감쇠·T20가 뚜렷이 나빠지고 MIMO 서포트 대다수가 차단됩니다. 단일 방에서 특정 목적으로 만든 옵션을 주 경로에 펼쳐 두면 사용자가 "더 좋겠지" 하고 함께 켜서 오히려 보정 품질을 해치는 일이 반복됩니다.

## 결정

엔진 계산, `.secs` 프로젝트 파일 형식·저장 바이트, CLI(`secs2r-cli`) 및 IPC 계약은 **100% 그대로 유지**하면서, 보정 설정 화면(`apps/secs2r/ui/src/screens/calibrate/Settings.tsx`)의 주 경로를 단순화하고 상황적·실험적 옵션을 `고급`으로 격리하며, 카드 헤더 활성 배지로 접힌 상태의 가시성을 확보합니다.

### 기존 유지보수자 결정 개정 목록

이 ADR은 화면 배치에 관한 아래 일곱 건의 기존 결정을 명시적으로 개정합니다(계산 규칙·저장 키·CLI는 변경 없음).

1. **[ADR 0038](0038-advanced-promotion.md) (2026-11-04):** 당시 `dip_limit` 기본값이 꺼짐이었으므로 `boost_max_db`를 본문으로 승격했고, ADR 0025·0030·0031은 "ART에 가까워지려는 계열은 '고급' 아래에 두지 않는다"는 전제를 따랐습니다. `v0.63.0`([ADR 0062](0062-safe-defaults-and-advanced-isolation.md))에서 `dip_limit = true`가 신규 프로젝트 기본값이 되었으므로 `boost_max_db`는 다시 ADR 0038의 자원·헤드룸 예산 기준에 따라 보정 범위 `고급`으로 내립니다. 아울러 실측 재검증에서 동시 활성화 부작용이 확인된 상황적·실험적 옵션을 `고급`으로 격리하고 카드 헤더 활성 배지로 가시성을 보완합니다.
2. **[ADR 0025](0025-lf-arrival-and-mode-decay.md) (2026-10-31):** `lf_align`과 `mode_decay`를 '고급'이나 '실험' 아래가 아니라 메인 화면 독립 카드(`LfSection`, `calibrate.settings.lf`)에 두기로 한 결정을 개정해, `LfSection` 카드를 폐지하고 두 토글을 '보정 범위' 카드의 `고급` 안 '도착 시간, 위상, 울림' 묶음으로 옮깁니다.
3. **[ADR 0030](0030-hf-phase.md) (2026-11-01):** `hf_phase`를 ADR 0025 독립 카드의 세 번째 토글로 두기로 한 결정을 개정해, `lf_align`·`mode_decay`와 함께 '보정 범위' 카드의 `고급` 안 '도착 시간, 위상, 울림' 묶음으로 옮깁니다.
4. **[ADR 0031](0031-input-high-pass.md) (2026-11-01):** `low_protect`(자동 설정)와 `input_hp_hz`(수동 설정)를 보정 범위 카드 본문에 두기로 한 결정을 개정해, 스피커별 드라이버 진폭 한계에 따른 하드웨어 보호 묶음('극저역 보호')으로 유지하되 '보정 범위' 카드의 `고급`으로 옮깁니다.
5. **[ADR 0034](0034-dip-limit.md) (2026-11-04):** `dip_limit`은 `v0.63.0`에서 신규 프로젝트 기본값이 된 안전 장치이므로 **보정 범위 카드 본문에 그대로 유지**합니다(본문 배치 원칙 계승; 위의 '극저역 보호'가 고급으로 이동하므로 본문의 상한·메모 바로 아래에 배치).
6. **[ADR 0035](0035-pair-phase.md) (2026-11-04):** `pair_phase` 메모 아래 안내 줄(`notice.pair_phase.hint`)이 가리키는 설정 위치를 '보정 범위의 고급'의 '저음 도착 맞추기'로 구체화합니다.
7. **[ADR 0036](0036-mimo-seat-guard.md) (2026-11-04):** `mimo_seat_guard`를 MIMO 카드 본문에 두기로 한 결정을 개정합니다. `v0.63.0` 기본 가드에 이미 광대역 `+3.0 dB` 좌석 소프트 가드가 포함되었으므로, 협대역 `+1.0 dB` 엄격 가드는 서포트를 크게 차단하는(예: `oracle_room` 12→0) 후퇴(fallback) 옵션으로 `MIMO 고급`(`calibrate.mimo.advanced`) 안으로 옮깁니다.

### 카드·설정별 배치 및 근거

| 카드 | 설정 / 요소 (`data-ui`) | 새 배치 | 근거 |
|---|---|---|---|
| **모드** (`calibrate.settings.mode`) | `calibrate.mode` (`zero`/`mixed`/`linear`/`ultra`), `ultra_ms`, `latency`, `spec`, `fir_over`, `fir_total` | **본문 유지** | 통합 4모드 선택을 유지하며 모드를 쪼개지 않습니다. |
| **모드** | `calibrate.mode.main_delay_off` (ADR 0061) | **`고급` 유지 + 헤더 활성 배지** | 드문 외부 지연 보정 환경용이므로 `고급`에 두고, 켜졌을 때 헤더 배지(`calibrate.mode.active_badge`)로 노출합니다. |
| **보정 범위** (`calibrate.settings.range`) | `calibrate.range.lower` (`rc_lo`) | **본문 유지** | 기본 보정 대역의 핵심 입력입니다. |
| **보정 범위** | `calibrate.range.upper_mode` (`자동` / `직접 입력`) | **본문 추가 (단순화)** | 4개 세부 기준 대신 `자동`(`rc_hi === null`)과 `직접 입력`(`rc_hi !== null`) 두 의미만 본문에 남겨 주 경로를 단순화합니다. |
| **보정 범위** | `<UpperPanel>` 안 `calibrate.range.volume` (`room_volume_m3`), `<RoomDims />` (`calibrate.range.dims.{w,d,h}`), `calibrate.range.upper` (`rc_hi`) | **본문 유지** | 방 부피·치수는 물리적 방 사실이므로 절대 `고급`이나 활성 배지에 넣지 않습니다. `<UpperPanel>` 높이 고정 구조로 자동·직접 입력 전환 시 아래 내용이 밀리지 않으며(오류·위치 부족 경고 발생 시에만 해당 입력 아래에 경고 줄 표시), 범위 `고급`이 펼쳐진 상태에서도 자동 상한 세부 설정 묶음을 숨기지 않고 비활성 상태로 유지해 수직 이동을 막습니다. |
| **보정 범위** | `calibrate.range.notes`, `calibrate.range.dip_limit` | **본문 유지** | RC 상한 메모는 상한 입력 직하단에 두고, `dip_limit`은 신규 기본값이자 안전 제한이므로 본문에 남깁니다. |
| **보정 범위 `고급`** (`calibrate.range.advanced`) | 1. 자동 상한 세부 설정 (`calibrate.range.basis` `strict`/`lenient`/`agreement` + `calibrate.range.transition` `×1`/`×2`/`×4`) | **본문 → `고급` 이동** (직접 입력 시 비활성 + 이유 표시) | 기본 `strict` ×1에서 바꿀 일이 드문 고급 상한 기준입니다. 직접 입력일 때도 저장된 `rc_hi_basis` 값 그대로 비활성 표시해 `""` 빈 값 우회와 펼침 시 수직 밀림을 함께 막습니다(`count`는 렌더링되는 항목 배열에서 동적 계산, 하드코딩 없음). |
| **보정 범위 `고급`** | 2. 추가 보정 구간 (`ExtraBands`, `rc_bands`, `calibrate.range.extra`) | **본문 → `고급` 이동** | 특정 고역/보조 대역을 추가로 손보는 드문 구성입니다. |
| **보정 범위 `고급`** | 3. 부스트 상한 (`calibrate.range.boost`, `boost_max_db`) | **본문 → `고급` 이동** | `v0.63.0`에서 `dip_limit = true`가 기본이 되면서 다시 자원·헤드룸 예산 성격(ADR 0038)에 해당합니다. |
| **보정 범위 `고급`** | 4. 극저역 보호 (`LowEnd`, `calibrate.range.low_end`: `low_protect` + `input_hp_hz` / `input_hp.hz`) | **본문 → `고급` 이동** | 스피커별 한계에 맞춘 하드웨어 보호이며 서브 확장 손실·BW48 군지연/링잉 트레이드오프(`oracle_room` `in1_20` −7.18%p, `oracle_room_dba` L/E +6.91 dB, T20 +44.5 ms)가 있습니다. |
| **보정 범위 `고급`** | 5. 도착 시간, 위상, 울림 (`lf_align`, `hf_phase`, `mode_decay`) | **독립 `LfSection` 폐지 → `고급` 통합** | 실측상 일괄 활성화 시 저역 평탄도·후기 에너지·T20 악화가 반복됩니다. `LfSection`(`calibrate.settings.lf`)을 폐지하고 범위 `고급`으로 통합하며, `notice.pair_phase.hint`가 '보정 범위의 고급'을 안내합니다(ADR 0035 개정). |
| **보정 범위 `고급`** | 6. 해석적 미분 (`calibrate.analytic`, `peq_analytic_derivatives` / `mimo_iir_analytic_derivatives`) | **`고급` 유지** | 실험 설정(ADR 0012, D43/D44)입니다. |
| **크로스오버** (`calibrate.settings.xo`) | 본문(`group`, `hz`, `xo_rec_include`, `recommend`, `XoRecommendation`) 및 `고급`(`peq`, `peq_lo`, `peq_hi`) | **변경 없음** | 현행 구조를 유지합니다. |
| **서브 정렬 (BA)** (`calibrate.settings.ba`) | 단일 서브 안내(`calibrate.ba.single_notice`) + 고정 필터 + MIMO 지원(ADR 0062), 다중 서브 본문 및 `고급`(`infra*`) | **변경 없음** | 현행 구조를 유지합니다. |
| **MIMO** (`calibrate.settings.mimo`) | `calibrate.mimo.on`, `ComputeControl`, `fsiso`, `compute`, `state`, `notes` | **본문 유지** | MIMO 실행·상한·결과 확인의 주 경로입니다. |
| **MIMO `고급`** (`calibrate.mimo.advanced`) | `calibrate.mimo.seat_guard` (`mimo_seat_guard`) | **본문 → `고급` 이동** | `v0.63.0` 기본 가드에 광대역 `+3.0 dB` 좌석 소프트 가드가 포함됨에 따라 협대역 `+1.0 dB` 엄격 가드는 서포트를 크게 줄이는(`oracle_room` 12→0) 공격적 후퇴 옵션으로 격리합니다. |
| **MIMO `고급`** | `low_auto`, `low`, `max`, `fir`, `early` | **`고급` 유지 + 헤더 활성 배지** | 기존 `고급` 구성을 유지하고 비기본 활성 상태를 헤더 배지로 노출합니다. |

### 카드 헤더 활성 배지 (`Hide != Reset`)

- **대상 및 id:** `calibrate.mode.active_badge`, `calibrate.range.active_badge`, `calibrate.mimo.active_badge`.
- **표시 조건:** 카드 헤더에 1줄짜리 클릭 가능한 알약(pill) 형태로 표시하며, `고급`이 접혀 있을 때도 기본값이 아닌 활성 숨김 옵션이 하나 이상 켜져 있거나 비기본값이면 요약 항목을 보여 줍니다.
- **제외 규칙 (실제 적용되는 숨김 설정만 표시):**
  - `room_volume_m3`와 `room_dims_m`은 물리적 방 사실이자 본문 항목이므로 배지에 넣지 않습니다.
  - Zero 모드에서 비활성화(`disabledWhen: zeroMode`)된 `lf_align`과 `hf_phase`는 실제로 적용되지 않으므로 배지에서 제외합니다.
  - 측정 위치가 3곳 미만이라 실행할 수 없는 `agreement` 기준, 방 부피가 없어 500 Hz로 대체되는 슈뢰더 `transition` 배수(`levels.rs`), MIMO 꺼짐·FIR 사용·측정 위치 3곳 미만으로 적용되지 않는 `mimo_iir_analytic_derivatives`(및 `both` 중 미적용 부분)도 배지에서 제외하거나 실제로 적용되는 범위(예: `PEQ`)만 표시합니다.
- **상호작용 및 불변식:**
  - 배지는 `aria-expanded`와 `aria-controls`(해당 `고급` 패널 id)를 연결하고, 클릭하면 해당 카드의 `고급` 접힘 상태를 열거나 닫습니다.
  - **Hide != Reset:** `고급`을 접고 기본 경로에서 숨기더라도 `.secs` 프로젝트 파일에 저장된 설정값은 절대 초기화되거나 무시되지 않습니다. 기존 프로젝트를 열었을 때 비기본 숨김 옵션이 켜져 있으면 헤더 배지가 즉시 드러나 사용자가 현재 적용 중인 옵션을 놓치지 않습니다.

## 확인

- **UI 단위·통합 시험:** `apps/secs2r/ui`에서 Vitest(`CalibrateScreen.test.tsx`, `useCalibrateScreen.test.tsx`, `settingsView.test.ts`, `settingRows.test.ts`, `text.test.ts`), `i18n.test.ts`, `tokens.test.ts`, `contrast.test.ts`(배지 기본·hover·active 색 쌍 4.5:1 검증 포함)로 제어 배치, 동적 `count`, `Hide != Reset` 불변식, 배지 토글, 다국어 키·문구를 검증합니다.
- **시각 검증:** `gallery-shots.mjs`로 보정 설정 화면 전후 스크린샷 갤러리(각 카드 고급 접힘/펼침, 활성 배지, 서브 0·1·2대, 초고지연, 한·영, 밝게/어둡게/스킨)를 촬영해 레이아웃·접힘·배지 렌더링을 확인합니다. `screen-tour.mjs`는 CI(`ubuntu-24.04`)에서 최종 확인합니다.
- **저장소 정합성 게이트:** `python3 .github/scripts/upstream.py check-tree`, `python3 -m unittest discover -s .github/scripts -p "test_*.py"`, `.github/scripts/check_feature_tests.py` 통과를 확인합니다.

## 결과

- 신규 및 일반 사용자의 주 경로는 모드·상한 방식(자동/직접 입력)·딥 보정 제한·XO·BA·MIMO 켜기/상한으로 단순화돼 유해한 옵션 조합 유인을 줄입니다.
- 기존 프로젝트나 특수 환경에서 활성화된 고급 옵션은 카드 헤더 활성 배지를 통해 접힌 상태에서도 바로 확인할 수 있고, 클릭 한 번으로 해당 `고급` 섹션에 닿습니다.
- 엔진 계산, `.secs` 저장 포맷, CLI 및 오라클 테스트는 변경되지 않습니다.
