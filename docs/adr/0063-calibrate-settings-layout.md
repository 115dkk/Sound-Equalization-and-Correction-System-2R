# 0063. 보정 설정 본문 정리, 고급 격리 및 접힌 고급 요약

상태: 채택, 2026-12-17. 카드 순서는 [ADR 0065](0065-target-card.md)에서 바뀌었습니다(맨 앞에 타겟 곡선 카드 추가).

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

보정 설정 화면(`apps/secs2r/ui/src/screens/calibrate/Settings.tsx`)의 주 경로를 정리해 핵심 범위·상한·안전 설정과 MIMO FIR 전환을 본문에 두고 상황적·실험적 옵션을 `고급`으로 격리하며, 접힌 `고급` 줄 인라인 요약으로 숨김 활성 상태의 가시성을 확보합니다. 아울러 [ADR 0064](0064-one-low-limit.md)의 통합 저역 하한(`low_limit`)을 보정 범위 카드 본문 상단의 단일 컨트롤로 배치합니다. 실행 중 GPU 폴백(메모리 부족 포함)이 발생하면 앱 전체 토스트 영역(`ui/Toast.tsx`)에 경고 알림을 띄우고, 장치 오류(`device_failure`)였다면 계산 장치 선호와 무관하게 앱을 다시 실행할 때까지 GPU를 쓸 수 없도록 분리하며, GPU 직접 선택 불가 시에는 FIR 서포트가 켜져 있을 때만(`mimo_fir = true`) `MIMO만 계산` 단추와 MIMO가 함께 계산될 때의 `보정 계산` 단추를 비활성화합니다(IIR에서는 계산 장치 선택을 숨기고 클라이언트와 서비스(`require_acceleration`) 모두 GPU 차단을 걸지 않은 채 CPU로 계산하며, FIR를 다시 켜면 저장된 GPU 선택과 차단이 복원됨).

### 기존 유지보수자 결정 개정 목록

이 ADR은 화면 배치에 관한 아래 여섯 건의 기존 결정을 명시적으로 개정합니다(계산 규칙·저장 키·CLI는 변경 없음; ADR 0031은 [ADR 0064](0064-one-low-limit.md)가 대체).

1. **[ADR 0038](0038-advanced-promotion.md) (2026-11-04):** 당시 `dip_limit` 기본값이 꺼짐이었으므로 `boost_max_db`를 본문으로 승격했고, ADR 0025·0030은 "ART에 가까워지려는 계열은 '고급' 아래에 두지 않는다"는 전제를 따랐습니다. `v0.63.0`([ADR 0062](0062-safe-defaults-and-advanced-isolation.md))에서 `dip_limit = true`가 신규 프로젝트 기본값이 되었으므로 `boost_max_db`는 다시 ADR 0038의 자원·헤드룸 예산 기준에 따라 보정 범위 `고급`으로 내립니다. 아울러 실측 재검증에서 동시 활성화 부작용이 확인된 상황적·실험적 옵션(`rc_hi_transition`, `rc_bands`, `lf_align`/`hf_phase`/`mode_decay`, `mimo_seat_guard`)을 `고급`으로 격리하고 접힌 `고급` 줄 인라인 요약으로 가시성을 보완합니다.
2. **[ADR 0025](0025-lf-arrival-and-mode-decay.md) (2026-10-31):** `lf_align`과 `mode_decay`를 '고급'이나 '실험' 아래가 아니라 메인 화면 독립 카드(`LfSection`, `calibrate.settings.lf`)에 두기로 한 결정을 개정해, `LfSection` 카드를 폐지하고 두 토글을 '보정 범위' 카드의 `고급` 안 '도착 시간, 위상, 울림' 묶음으로 옮깁니다.
3. **[ADR 0030](0030-hf-phase.md) (2026-11-01):** `hf_phase`를 ADR 0025 독립 카드의 세 번째 토글로 두기로 한 결정을 개정해, `lf_align`·`mode_decay`와 함께 '보정 범위' 카드의 `고급` 안 '도착 시간, 위상, 울림' 묶음으로 옮깁니다.
4. **[ADR 0034](0034-dip-limit.md) (2026-11-04):** `dip_limit`은 `v0.63.0`에서 신규 프로젝트 기본값이 된 안전 장치이므로 **보정 범위 카드 본문에 그대로 유지**합니다(본문 배치 원칙 계승; 본문의 상한 영역 바로 아래에 배치).
5. **[ADR 0035](0035-pair-phase.md) (2026-11-04):** `pair_phase` 메모 아래 안내 줄(`notice.pair_phase.hint`)이 가리키는 설정 위치를 '보정 범위의 고급'의 '저음 도착 맞추기'로 구체화합니다.
6. **[ADR 0036](0036-mimo-seat-guard.md) (2026-11-04):** `mimo_seat_guard`를 MIMO 카드 본문에 두기로 한 결정을 개정합니다. `v0.63.0` 기본 가드에 이미 광대역 `+3.0 dB` 좌석 소프트 가드가 포함되었으므로, 협대역 `+1.0 dB` 엄격 가드는 서포트를 크게 차단하는(예: `oracle_room` 12→0) 후퇴(fallback) 옵션으로 `MIMO 고급`(`calibrate.mimo.advanced`) 안으로 옮깁니다.

### 카드·설정별 배치 및 근거

| 카드 | 설정 / 요소 (`data-ui`) | 새 배치 | 근거 |
|---|---|---|---|
| **모드** (`calibrate.settings.mode`) | `calibrate.mode` (`zero`/`mixed`/`linear`/`ultra`), `ultra_ms`, `latency`, `spec`, `fir_over`, `fir_total` | **본문 유지** | 통합 4모드 선택을 유지하며 모드를 쪼개지 않습니다. |
| **모드** | `calibrate.mode.main_delay_off` (ADR 0061) | **`고급` 유지 + 접힌 요약** | 드문 외부 지연 보정 환경용이므로 `고급`에 두고, 접혀 있을 때 `calibrate.mode.advanced.summary`로 노출합니다. |
| **보정 범위** (`calibrate.settings.range`) | `calibrate.range.low_limit` (`꺼짐` / `자동 하한` / `수동`), 조건부 `calibrate.range.low_limit.off_notice`·`auto_hint`·`calibrate.range.lower` | **본문 최상단 통합 (ADR 0064)** | 분리돼 있던 하한·극저역 보호 자동 설정을 본문 상단의 단일 3지선다로 합칩니다(ADR 0064 초안의 스위치+하위 선택 줄 대신 PR #252 2단계 리뷰 확정에 따라 단일 3지선다로 배치). `꺼짐`은 부스트 무제한 안내를, `자동 하한`은 롤오프 보호·서브 하이패스 안내를, `수동`은 20~200 Hz 입력(시작값 25 Hz, 수동 20 Hz ≠ 꺼짐)을 표시합니다. |
| **보정 범위** | `calibrate.range.basis` (`엄격한 슈뢰더` / `너그러운 슈뢰더` / `측정 위치 일치도` / `직접 입력`) | **본문 유지** | 네 가지 상한 기준은 방 특성과 측정 수에 따라 자주 비교하는 핵심 선택이므로 본문에 유지하고, 슈뢰더 전이 배수만 `고급`으로 내립니다. |
| **보정 범위** | `<UpperPanel>` 안 `calibrate.range.volume` (`room_volume_m3`), `<RoomDims />` (`calibrate.range.dims.{w,d,h}`), `calibrate.range.agreement.positions`, `calibrate.range.upper` (`rc_hi`) | **본문 유지 (선택 패널만 렌더링)** | 방 부피·치수는 물리적 방 사실이므로 절대 `고급`이나 요약에 넣지 않습니다. `<UpperPanel>`은 선택된 상한 기준의 패널만 렌더링하고 비활성 패널이나 빈 경고 예약 줄을 두지 않아, 선택하지 않은 기준이나 경고가 불필요한 빈칸을 차지하지 않습니다. |
| **보정 범위** | `RcUpperDisplay` (`calibrate.range.upper_display`) | **본문 전용 반응형 표시** | 현재 적용 중인 RC 상한을 넓은 화면(`>= 680px`)에서는 두 열을 왼쪽 정렬(`minmax(0, max-content) auto`, `justify-content: start`, 간격 `--space-4`)해 입력 묶음 바로 옆에 배치하고(`측정 위치 일치도` 설명은 `max-width: 46ch`), 좁은 화면(`< 680px`)에서는 하단 요약 스트립으로 표시합니다. 높이도 경고 예약 줄 없이 내용 높이에 맞춥니다. Rack 스킨에서는 19인치 랙 전면 패널 규칙(ADR 0010)에 따라 카드에 나사 두 개로 고정한 작은 표시 모듈로 만들고, 그 판 안에 각인 라벨, 숫자만 넣은 어두운 LCD 창 + 형광 숫자, 창 밖의 각인 단위(`Hz`), LED를 둡니다. LED는 정상일 때 초록이고, 방 부피가 없어 대체값을 쓸 때와 '다시 계산 필요'일 때 노랑입니다. 좁은 화면에서는 같은 부품을 가로로 긴 판으로 씁니다. 기본값인지를 알리는 표시는 두지 않습니다(2026-12-18 유지보수자 결정, #259). 중요한 것은 그 값에 이상이 있는지이고, 이상은 경고 상태와 '다시 계산 필요' 문구로 이미 알리기 때문입니다. 슈뢰더 기준에서 방 부피를 입력하지 않았을 때만 경고 상태와 입력 안내를 띄우며, 오래된 결과(stale)에서도 기준·전이 배수가 일치하면 마지막 계산 RC 상한을 '다시 계산 필요'(`calibrate.range.upper_display.stale`) 표시와 함께 유지하고 '직접 입력' 전환 시 시작값으로 씁니다(전이 배수나 기준이 다르면 `—`로 숨김). 세부 근거는 도움말 툴팁으로 제공합니다. |
| **보정 범위** | `calibrate.range.dip_limit` | **본문 유지** | 신규 프로젝트 기본값이자 기본 안전 장치이므로 상한 영역 바로 아래에 남깁니다. |
| **보정 범위 `고급`** (`calibrate.range.advanced`, 5개 묶음) | 1. 전이 구간 (`calibrate.range.transition`, `×1`/`×2`/`×4`) | **본문 → `고급` 이동** (직접 입력·측정 위치 일치도 시 비활성) | 기본 `×1`에서 바꿀 일이 드문 슈뢰더 확장 배수입니다. 비적용 기준에서도 렌더링을 유지해 펼침 시 수직 밀림을 막고, 항목 개수는 배열에서 동적 계산합니다. |
| **보정 범위 `고급`** | 2. 추가 보정 구간 (`ExtraBands`, `rc_bands`, `calibrate.range.extra`) | **본문 → `고급` 이동** | 특정 고역/보조 대역을 추가로 손보는 드문 구성입니다. |
| **보정 범위 `고급`** | 3. 부스트 상한 (`calibrate.range.boost`, `boost_max_db`) | **본문 → `고급` 이동** | `v0.63.0`에서 `dip_limit = true`가 기본이 되면서 다시 자원·헤드룸 예산 성격(ADR 0038)에 해당합니다. |
| **보정 범위 `고급`** | 4. 도착 시간, 위상, 울림 (`lf_align`, `hf_phase`, `mode_decay`, `calibrate.range.lf`) | **독립 `LfSection` 폐지 → `고급` 통합** | 실측상 일괄 활성화 시 저역 평탄도·후기 에너지·T20 악화가 반복됩니다. `LfSection`(`calibrate.settings.lf`)을 폐지하고 범위 `고급`으로 통합하며, `notice.pair_phase.hint`가 '보정 범위의 고급'을 안내합니다(ADR 0035 개정). |
| **보정 범위 `고급`** | 5. 해석적 미분 (`calibrate.analytic`, `peq_analytic_derivatives` / `mimo_iir_analytic_derivatives`) | **`고급` 유지** | 실험 설정(ADR 0012, D43/D44)입니다. |
| **크로스오버** (`calibrate.settings.xo`) | 본문(`group`, `hz`, `xo_rec_include`, `recommend`, `XoRecommendation`) 및 `고급`(`peq`, `peq_lo`, `peq_hi`) | **변경 없음** | 현행 구조를 유지합니다. |
| **서브 정렬 (BA)** (`calibrate.settings.ba`) | 단일 서브 안내(`calibrate.ba.single_notice`) + 고정 필터 + MIMO 지원(ADR 0062), 다중 서브 본문 및 `고급`(`infra*`) | **변경 없음** | 현행 구조를 유지합니다. |
| **MIMO** (`calibrate.settings.mimo`) | `calibrate.mimo.on`, `calibrate.mimo.fir` (+ FIR 켜짐 시 하위 들여 쓴 `ComputeControl`), `fsiso`, `compute`, `state`, `notes` (+ 실행 중 GPU 폴백 시 앱 전체 토스트 `calibrate.compute.fallback_toast`) | **본문 유지 + FIR 승격·계산 장치 하위 종속 + 앱 전체 GPU 폴백 알림** | MIMO 실행·필터 종류·상한·결과 확인의 주 경로입니다. `'서포트를 FIR로 계산'`(`calibrate.mimo.fir`)을 MIMO `고급`에서 본문의 `calibrate.mimo.on` 바로 아래로 올리고, `<ComputeControl>`은 `mimo_fir`가 켜져 있을 때만 왼쪽 세로줄로 들여 써(`.calibrate-mimo-compute`) FIR의 하위 종속 설정임을 드러냅니다. IIR(`mimo_fir = false`)에서는 계산 장치 선택과 안내를 숨기고 클라이언트 GPU 차단(`requestedGpuBlocked`·`sessionGpuBlocked`)과 서비스 GPU 거부(`require_acceleration`)를 모두 적용하지 않고 CPU로 계산하며, FIR를 다시 켜면 저장된 `compute: "gpu"` 선택과 차단이 그대로 복원됩니다. 실행 중 GPU 문제나 메모리 부족으로 CPU 폴백이 발생하면 어느 단계에 있든 앱 전체 토스트 영역(`ui/Toast.tsx`)에 경고 알림을 띄우며(이벤트 id를 소비해 닫힘·단계 이동·재마운트 뒤 재표시하지 않고, 과거 저장 프로젝트의 이력과 구분), 장치 오류(`device_failure`)였다면 계산 장치 선호와 무관하게 앱을 다시 실행할 때까지 GPU를 쓸 수 없습니다. GPU를 직접 선택한 상태에서 사용할 수 없고 FIR 서포트가 켜져 있을 때만 MIMO만 계산 단추와 MIMO가 함께 계산될 때의 보정 계산 단추를 비활성화하고 이유와 해결 안내(`calibrate.compute.gpu_blocked`, `calibrate.compute.unavailable_reason`)를 함께 표시합니다. |
| **MIMO `고급`** (`calibrate.mimo.advanced`, 기본 4개 / 자동 하한 끔 시 5개) | `calibrate.mimo.seat_guard` (`mimo_seat_guard`) | **본문 → `고급` 이동** | `v0.63.0` 기본 가드에 광대역 `+3.0 dB` 좌석 소프트 가드가 포함됨에 따라 협대역 `+1.0 dB` 엄격 가드는 서포트를 크게 줄이는(`oracle_room` 12→0) 공격적 후퇴 옵션으로 격리합니다. |
| **MIMO `고급`** | `low_auto`, `low`, `max`, `early` | **`고급` 유지 + 접힌 요약** | `calibrate.mimo.fir`를 본문으로 올리고 남은 4개(`low_auto` 끔 시 `low` 포함 5개)로 정리합니다. 비기본 활성 상태는 접힌 요약으로 노출하며, 본문으로 이동한 `mimo_fir`/IIR은 요약에서 제외합니다. |

### 접힌 `고급` 줄 인라인 요약 (`Hide != Reset`)

- **대상 및 id:** `calibrate.mode.advanced.summary`, `calibrate.range.advanced.summary`, `calibrate.mimo.advanced.summary`.
- **표시 조건:** 해당 카드의 `고급` 접힘 줄 안에 기본값이 아닌 활성 숨김 옵션이 하나 이상 있을 때 `바뀐 설정 N개` 라벨과 함께 모든 활성 항목을 `+N` 축약 없이 쉼표로 나열합니다. `고급`을 펼치면 요약을 숨기고 실제 컨트롤을 보여 줍니다.
- **제외 규칙 (실제 적용되는 숨김 설정만 표시):**
  - `room_volume_m3`와 `room_dims_m`은 물리적 방 사실이자 본문 항목이므로 요약에 넣지 않습니다.
  - 본문에 있는 통합 `low_limit`(`꺼짐`/`자동 하한`/`수동`), 4종 `basis` 선택, MIMO `'서포트를 FIR로 계산'`(`mimo_fir`)도 요약에 넣지 않습니다.
  - Zero 모드에서 비활성화(`disabledWhen: zeroMode`)된 `lf_align`과 `hf_phase`는 실제로 적용되지 않으므로 요약에서 제외합니다.
  - 방 부피를 입력하지 않아 500 Hz로 대체되는 슈뢰더 `transition` 배수(`levels.rs`), MIMO 꺼짐·FIR 사용·측정 위치 3곳 미만으로 적용되지 않는 `mimo_iir_analytic_derivatives`(및 `both` 중 미적용 부분)도 요약에서 제외하거나 실제로 적용되는 범위(예: `PEQ`)만 표시합니다.
- **상호작용 및 불변식:**
  - `고급` 토글 단추는 펼쳐졌을 때만 `aria-controls`(해당 `고급` 패널 id)를 연결하며, 접고 펼치는 동작은 어떤 설정 편집 요청도 보내지 않습니다.
  - **Hide != Reset:** `고급`을 접고 기본 경로에서 숨기더라도 `.secs` 프로젝트 파일에 저장된 설정값은 절대 초기화되거나 무시되지 않습니다. 기존 프로젝트를 열었을 때 비기본 숨김 옵션이 켜져 있으면 접힌 `고급` 줄 인라인 요약이 즉시 드러나 사용자가 현재 적용 중인 옵션을 놓치지 않습니다.

## 확인

- **UI 단위·통합 시험:** `apps/secs2r/ui`에서 Vitest(`CalibrateScreen.test.tsx`, `useCalibrateScreen.test.tsx`, `ComputeControl.test.tsx`, `flow.test.tsx`, `settingsView.test.ts`, `settingRows.test.ts`, `text.test.ts`), `i18n.test.ts`, `tokens.test.ts`, `contrast.test.ts`(모든 스킨·테마 4.5:1 대비 검증 포함)로 통합 저역 하한, 4종 상한 기준·`RcUpperDisplay`(오래된 결과 유지·직접 입력 시작값 포함), 동적 `count`, `Hide != Reset` 불변식, 접힌 요약, 앱 전체 GPU 장애 폴백 토스트와 GPU 차단 안내, 다국어 키·문구를 검증합니다.
- **시각 검증:** `gallery-shots.mjs`로 보정 설정 화면 견본(각 카드 고급 접힘/펼침, 접힌 요약, 통합 저역 하한 꺼짐/자동/수동, 상한 4종 넓음 1440 px/좁음 500 px, MIMO IIR/FIR 단독 카드, GPU 폴백 토스트, 서브 0·1·2대, 초고지연, 한·영, 밝게/어둡게/스킨)을 촬영해 레이아웃·접힘·반응형·랙 LCD/LED 렌더링을 확인합니다. `screen-tour.mjs`는 CI(`ubuntu-24.04`)에서 최종 확인합니다.
- **저장소 정합성 게이트:** `cargo test -p secs-policy`, `python3 .github/scripts/upstream.py check-tree`, `python3 -m unittest discover -s .github/scripts -p "test_*.py"`, `.github/scripts/check_feature_tests.py` 통과를 확인합니다.

## 결과

- 신규 및 일반 사용자의 주 경로는 모드·통합 저역 하한·상한 기준(4종 + 전용 RC 상한 표시)·딥 보정 제한·XO·BA·MIMO 켜기/상한으로 정리돼 유해한 옵션 조합 유인을 줄입니다.
- 기존 프로젝트나 특수 환경에서 활성화된 고급 옵션은 접힌 `고급` 줄 인라인 요약을 통해 접힌 상태에서도 바로 확인할 수 있고, 클릭 한 번으로 해당 `고급` 섹션에 닿습니다.
- 이 ADR 자체는 엔진 계산, `.secs` 저장 포맷, CLI 및 오라클 테스트를 바꾸지 않습니다(저역 하한 통합의 엔진·저장·CLI 변경은 ADR 0064).
