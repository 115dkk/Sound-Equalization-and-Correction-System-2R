# SECS 2R 화면 설계

이 문서가 화면의 토큰과 규칙의 정본입니다. 값은 [`apps/secs2r/ui/src/styles/tokens.css`](../apps/secs2r/ui/src/styles/tokens.css)에 있고, 이 문서는 그 값이 무엇을 위한 것인지와 지켜야 할 규칙을 적습니다. 근거는 [ADR 0003](adr/0003-stack-and-ipc.md)의 화면 규칙과 make-interfaces-feel-better이고, 화면 지도는 [`M5.md`](M5.md)에 있습니다. 토큰을 바꾸면 이 문서와 `tokens.test.ts`를 함께 고칩니다.

## 1. 원칙

SECS 2R의 사용자는 그래프와 숫자를 읽는 애호가와 설치 기사입니다. 화면은 차분하고 정밀한 계측기처럼 보여야 합니다.

- **데이터가 있는 곳만 촘촘하게.** 그래프, 표, 배치도는 밀도를 높이고, 나머지는 여백과 중립색으로 조용히 둡니다.
- **화면마다 채운 기본 동작 하나.** 단계 머리의 주 동작만 강조색으로 채웁니다. 나머지 단추는 보조(secondary)이거나 조용한(quiet) 단추입니다. 예외는 `go` 단추 하나입니다. 결과 바로 옆에서 그 결과를 다시 만드는 주 동작과 함께, 다음 단계로 넘어가는 동작에만 씁니다(보정 결과의 '내보내기'). 강조색이 아니라 끝난 단계의 색(`--success`)으로 채워서, 주 동작과 색으로 구별됩니다(`ui/Button.tsx`, `ui/ui.css`, 감사 #92 TD-103).
- **강조색 하나.** 강조색은 '누를 수 있음'과 '지금 고른 것'을 뜻합니다. 정적인 글자에는 쓰지 않습니다.
- **글자는 14px 아래로 내리지 않습니다.** 캡션(축 눈금, 단위, 단축키 힌트, 메타데이터)만 13px입니다.
- **단추는 그것이 가리키는 글 바로 옆에 둡니다.** 이름이나 문장은 왼쪽에 있는데 단추가 넓은 카드의 오른쪽 끝에 있으면, 사용자는 줄마다 눈을 화면 끝에서 끝까지 굴려야 합니다. 여러 줄의 단추는 가장 긴 이름 바로 뒤의 한 열에 세우고(내보내기의 subgrid), 알림의 동작은 문장 바로 뒤에 둡니다. 결과를 만드는 동작은 단계 머리가 아니라 그 결과 바로 옆에 둡니다(보정 결과 카드의 '보정 계산', 결과 뒤의 '다시 측정하기'·'다시 보정하기', 내보내기에서 고른 탭의 제목 바로 뒤에 있는 주 동작). 그 동작이 꺼진 이유와 끝난 결과도 단추 바로 아래에 둡니다. 동작이 있는 알림은 문장과 동작만큼만 넓어져 동작이 아이콘과 같은 안쪽 여백으로 상자를 닫고, 동작은 상자 높이의 가운데에 섭니다. 넓은 상자 안에 떠 있거나 첫 줄에 붙은 단추는 대칭이 어긋나 보입니다. 줄의 남는 너비는 스킨의 장식이 씁니다. EqualizerAPO-XT v2.42.0의 판례(27인치 화면 제보, '내용은 왼쪽에 있는데 버튼은 오른쪽에 있어 눈을 많이 굴린다')를 따릅니다.
- **바뀌는 숫자는 `tabular-nums`.** 진행, 경과 시간, 레벨, 표의 숫자 칸이 해당합니다.
- **긴 계산은 화면을 막지 않습니다.** 잡은 작업 트레이 한 곳에 보이고, 취소하면 실제로 멈춥니다(U8).
- **문장은 하십시오체, 상태와 라벨은 명사구.** 서술은 -ㅂ니다, 지시는 -십시오로 씁니다(유지보수자 결정 2026-10-30, -세요를 쓰지 않습니다). 오류는 원인과 다음 행동을 적고, 원문은 '자세히'에 둡니다.
- **설정은 설명 없이 읽힙니다.** 라벨·선택지·단위·현재값으로 선택할 수 있게 씁니다. 정적 보충 설명은 항목이나 묶음의 도움말로 열고, 필요한 경우에만 효과·선택 기준·손익을 1–2문장으로 설명합니다. 현재 상태와 추천값, 오류, 사용 불가 사유와 복구 행동은 화면에 유지합니다.

## 2. 색

### 2.1 역할 토큰

색은 역할 이름으로만 씁니다. 구성 요소의 CSS에는 색 값이 없습니다(`tokens.test.ts`가 확인). 값은 모두 OKLCH이고, 중립색은 강조색과 같은 색상 255–258의 차가운 기운 하나로 맞춥니다. 아래 표는 기본 스킨(Instrument)의 값이고, 스킨(2.5절)은 같은 이름을 덮어씁니다.

| 토큰 | 쓰임 | 밝게 | 어둡게 |
|---|---|---|---|
| `--bg` | 앱 바탕 | `oklch(0.968 0.004 255)` | `oklch(0.185 0.008 258)` |
| `--surface` | 카드, 그래프 바탕, 작업 트레이 | `oklch(0.993 0.002 255)` | `oklch(0.225 0.009 258)` |
| `--surface-sunken` | 표 묶음 줄, 미터 바탕, 분할 단추 바탕 | `oklch(0.952 0.005 255)` | `oklch(0.2 0.008 258)` |
| `--surface-raised` | 팝오버, 메뉴, 대화상자, 토스트 | `oklch(0.995 0.002 255)` | `oklch(0.26 0.01 258)` |
| `--surface-hover`, `--surface-pressed` | 줄과 조용한 단추의 hover, 눌림·비활성 바탕 | 0.935, 0.915 | 0.275, 0.3 |
| `--rail-bg` | 단계 레일 | `oklch(0.948 0.006 255)` | `oklch(0.2 0.008 258)` |
| `--image-outline` | 자기 타일이 있는 그림(로고)의 안쪽 1px 선 | `oklch(0 0 0 / 0.1)` | `oklch(1 0 0 / 0.1)` |
| `--text` | 본문 | `oklch(0.25 0.015 255)` | `oklch(0.93 0.006 258)` |
| `--text-muted` | 설명, 캡션, 축 글자 | `oklch(0.47 0.014 255)` | `oklch(0.75 0.012 258)` |
| `--text-faint` | 비활성, 힌트 | `oklch(0.62 0.01 255)` | `oklch(0.56 0.01 258)` |
| `--border` / `--border-subtle` | 구조 경계, 표의 가는 줄 | 0.88 / 0.92 | 0.33 / 0.29 |
| `--border-control` | 입력칸 테두리(3:1) | `oklch(0.62 0.01 255)` | `oklch(0.54 0.012 258)` |
| `--accent`, `--accent-hover`, `--accent-soft`, `--on-accent` | 주 동작, 고른 것, 초점 고리 | L 0.49 / 0.44 / 0.945 | L 0.76 / 0.81 / 0.31 |
| `--success`, `--warning`, `--danger`, `--info` (+ `-soft`, `--on-success`, `--on-danger`) | 상태 | 2.3절 | 2.3절 |

강조색은 `oklch(var(--accent-l) calc(var(--accent-chroma) * var(--theme-chroma)) var(--accent-hue))`로 조립합니다. 밝기는 테마가, 색상과 채도는 강조색 종류가 정합니다.

- 기본 강조색은 색상 258(파랑), 채도 0.115입니다(밝게 `#3460a1`, 어둡게 `#8cb3ed`). 2026-10-22의 색 감사([`skins/default.md`](skins/default.md))에서 업스트림의 청록(195)을 대신해 골랐습니다. 파랑은 모든 데스크톱에서 '누를 수 있음'의 색이라 배우지 않아도 읽히고, 상태색과 15° 이상 떨어집니다(info는 그래서 232입니다).
- 튜토리얼은 `data-accent="tutorial"`로 색상 345(자홍), 채도 0.165로 바꿉니다. 강조색만 바뀌고 나머지 토큰은 그대로입니다(업스트림 튜토리얼의 분홍 테마에 해당). Rack과 Matrix 스킨은 튜토리얼에서도 자기 강조색을 유지합니다.
- 어두운 테마는 채도를 0.82배로 낮춥니다. 어두운 바탕에서 같은 채도는 번져 보이기 때문입니다.

### 2.2 테마 전환

- 기본값은 운영체제를 따릅니다(`prefers-color-scheme`).
- `data-theme="light"|"dark"`를 `<html>`이나 어느 하위 요소에 걸어도 그 아래가 그 테마로 바뀝니다. 앱은 `<html>`에 걸고(`PrefsScope root`), 갤러리는 견본마다 걸 수 있습니다.
- 어두운 값은 두 벌(시스템 선호, 명시 속성)이 같아야 합니다. CSS에 혼합 문법이 없어 두 번 적고, `tokens.test.ts`가 두 벌을 비교합니다.
- 그래프는 테마·강조색·스킨이 바뀌면 토큰을 다시 읽어 인스턴스를 새로 만듭니다(새로 고침 없음, 6절). 그 감시는 그래프를 만드는 레이아웃 효과 안에서 붙이므로, 앱 틀이 같은 커밋의 효과에서 `<html>`에 속성을 걸어도 놓치지 않습니다.
- 스킨(`data-skin`)은 테마와 독립인 세 번째 축입니다(2.5절).

### 2.3 상태색의 뜻

상태색은 정해진 뜻으로만 씁니다. 색만으로 뜻을 전하지 않고 언제나 글자나 아이콘을 함께 둡니다.

| 색 | 뜻 | 예 |
|---|---|---|
| success | 끝남, 적정 | 완료한 단계, 측정한 위치, 레벨 적정, 연결됨 |
| warning | 확인이 필요함 | 다시 계산 필요, 레벨 높음, 막힌 단계의 이유, 낮은 S/N |
| danger | 실패, 데이터를 잃는 동작 | 잡 실패, 클리핑, 측정 지우기 |
| info | 진행 중 | 진행 막대, 진행 중 알약과 회전 표시 |

### 2.4 측정한 대비

WCAG 대비는 추정하지 않고 계산합니다. `styles/contrast.test.ts`가 토큰 파일을 읽어 OKLCH→sRGB(감마 매핑 포함)로 바꾸고 상대 휘도로 대비를 구하며, 글자 4.5:1, 입력칸 테두리·초점 고리·상태 글리프 3:1 아래면 실패합니다. 아래 표는 그 테스트가 출력한 값입니다(`CONTRAST_TABLE=1 npx vitest run src/styles/contrast.test.ts --reporter=verbose`). 스킨의 표는 같은 명령이 함께 출력합니다.

| 쌍 | default light | default dark | default light tutorial | default dark tutorial |
|---|---|---|---|---|
| `--text` / `--bg` | 14.58 | 15.17 | 14.58 | 15.17 |
| `--text` / `--surface` | 15.67 | 13.92 | 15.67 | 13.92 |
| `--text` / `--surface-sunken` | 13.91 | 14.73 | 13.91 | 14.73 |
| `--text` / `--surface-raised` | 15.77 | 12.64 | 15.77 | 12.64 |
| `--text` / `--rail-bg` | 13.74 | 14.73 | 13.74 | 14.73 |
| `--text-muted` / `--bg` | 6.22 | 8.38 | 6.22 | 8.38 |
| `--text-muted` / `--surface` | 6.68 | 7.69 | 6.68 | 7.69 |
| `--text-muted` / `--surface-sunken` | 5.93 | 8.14 | 5.93 | 8.14 |
| `--text-muted` / `--surface-raised` | 6.72 | 6.98 | 6.72 | 6.98 |
| `--text-muted` / `--rail-bg` | 5.86 | 8.14 | 5.86 | 8.14 |
| `--text-faint` / `--surface` | 3.57 | 3.68 | 3.57 | 3.68 |
| `--border-control` / `--surface` | 3.57 | 3.38 | 3.57 | 3.38 |
| `--border-control` / `--surface-sunken` | 3.16 | 3.58 | 3.16 | 3.58 |
| `--accent` / `--surface` | 6.19 | 7.96 | 6.74 | 7.48 |
| `--accent` / `--bg` | 5.75 | 8.68 | 6.27 | 8.15 |
| `--on-accent` / `--accent` | 6.13 | 8.75 | 6.69 | 8.23 |
| `--on-accent` / `--accent-hover` | 7.62 | 10.41 | 8.29 | 9.81 |
| `--success` / `--surface` | 5.56 | 8.35 | 5.56 | 8.35 |
| `--warning` / `--surface` | 5.57 | 9.06 | 5.57 | 9.06 |
| `--danger` / `--surface` | 5.89 | 6.49 | 5.89 | 6.49 |
| `--info` / `--surface` | 5.75 | 7.83 | 5.75 | 7.83 |
| `--success` / `--success-soft` | 5.04 | 6.77 | 5.04 | 6.77 |
| `--warning` / `--warning-soft` | 4.97 | 7.52 | 4.97 | 7.52 |
| `--danger` / `--danger-soft` | 5.23 | 5.62 | 5.23 | 5.62 |
| `--info` / `--info-soft` | 5.17 | 6.41 | 5.17 | 6.41 |
| `--on-danger` / `--danger` | 5.83 | 7.14 | 5.83 | 7.14 |
| `--on-success` / `--success` | 5.52 | 9.18 | 5.52 | 9.18 |
| `--plot-text` / `--plot-bg` | 6.68 | 7.69 | 6.68 | 7.69 |
| `--map-ink` / `--map-bg` | 10.64 | 10.82 | 10.64 | 10.82 |
| `--meter-fill` / `--meter-track` | 5.93 | 8.14 | 5.93 | 8.14 |

### 2.5 스킨

스킨은 `data-skin="rack|matrix"`로 고르는 세 번째 축입니다([ADR 0010](adr/0010-skin-sets.md)). 기본 스킨은 속성이 없는 상태(Instrument)이고, 각 스킨은 `styles/skins/<id>.css` 한 파일에서 위 토큰의 일부를 덮어쓴 뒤 구성 요소의 모양(모서리, 깊이, 질감, 상태 표현)을 바꿉니다. 철학과 구성 요소별 답은 [`skins/`](skins/README.md)의 헌법에 있고, 두 스킨이 팔레트만 다르면 실패라는 차별화 게이트가 그 문서에 있습니다. 앱은 고른 스킨을 `AppSettings.skin`에 저장하고(설정 팝오버의 '스킨'), 갤러리는 `skin=` 인자와 툴바로 고릅니다.

## 3. 그래프

### 3.1 채널 색

곡선 색은 채널을 따르고 순위를 따르지 않습니다. 프로젝트의 역할 순서대로 메인에 `--ch-1`…`--ch-16`, 서브에 `--sub-1`…`--sub-8`을 줍니다(`colorTokens`). 칩을 꺼도 남은 곡선의 색은 바뀌지 않습니다.

- **메인 16색.** 인접한 두 색이 색약 모의(Machado 2009)에서도 구별되도록 색상과 밝기를 번갈아 배치했습니다. dataviz 검증기 결과는 밝게: 인접 CVD ΔE 최소 14.1, 정상 시각 최소 26.2, 바탕 대비 모두 3:1 이상입니다. 어둡게: 11.8, 24.8, 모두 3:1 이상입니다.
- **서브 8색.** 메인보다 한 단계 진한(밝은 테마) 또는 밝은(어두운 테마) 별도 층이고, 선도 더 굵습니다. 그래서 검증기의 밝기 범위 밖에 일부러 둡니다. 서브끼리의 인접 CVD ΔE는 밝게 6.1, 어둡게 7.6으로 '보조 표시가 있어야 하는' 구간입니다. 범례 칩의 이름과 BA 표의 이름으로 보조합니다. 서브가 여덟 대인 구성은 드뭅니다.

### 3.2 선 규칙

| 곡선 | 굵기 | 불투명도 | 토큰 |
|---|---|---|---|
| 위치 1(청취 위치), 메인 | 2.25px | 1 | `--plot-w-pos1` |
| 다른 위치, 메인 | 1px | 0.38 | `--plot-w-other`, `--plot-alpha-other` |
| 서브 | 3px(다른 위치 1.5px) | 1(0.38) | `--plot-w-sub` |
| 칩에 커서를 댄 채널·위치 | +0.5px | 1 | |
| 그 밖의 곡선(강조 중) | 1px | 0.12 | `--plot-alpha-dim` |
| 타겟 | 2px, 점선 6 4 | 1 | `--plot-w-target`, `--plot-dash-target`, `--plot-target` |
| 보정 전 | 점선 2 3 | | `--plot-dash-before` |
| 낡은 결과 | | ×0.45 | |

스킨이 그래프를 스코프 유리로 그리면 `--plot-glow`(실선 곡선에 더하는 헤일로 폭), `--plot-glow-alpha`, `--plot-afterglow-alpha`(가리킨 곡선의 잔광), `--plot-zero-alpha`(해시 눈금을 단 0 축)를 정합니다. 기본값 0은 위 선만 그립니다. 지금은 Hardware Rack만 씁니다([skins/rack.md](skins/rack.md)). 빛은 uPlot이 곡선을 긋기 직전의 `drawAxes` 훅에서 같은 점으로 넓은 선을 먼저 그어 곡선 밑에 깔고, 낡은 결과에는 그리지 않습니다.

### 3.3 축과 상호작용

- **주파수 축**은 로그이고 눈금은 5, 10, 20, 50, 100, 200, 500, 1k, 2k, 5k, 10k, 20k로 고정입니다(업스트림 `plot.py`). 기본 범위는 5–22000 Hz입니다.
- **축 범위 팝오버**는 주파수와 레벨의 하한·상한, 자동, 적용을 둡니다. 하한이 상한보다 낮지 않으면 "주파수 하한은 상한보다 낮아야 합니다."를 보이고 닫히지 않습니다. 숫자가 아니거나 범위 밖인 칸이 있으면 적용하지 않고, 팝오버를 연 채 그런 칸 가운데 첫 칸으로 초점을 옮깁니다. 이유는 그 칸의 메시지가 말합니다(`NumberField`의 `onDraftValidity`, 감사 #92 TD-70). Enter는 적용입니다. 직접 정한 범위가 있으면 단추에 강조색 점이 붙습니다. `Graph`는 고른 범위를 스스로 쥐고, 화면이 실행 동안 남겨야 하면 `range`와 `onRangeChange`로 쥡니다(측정 그래프).
- **타겟 점**은 10–24000 Hz, ±30 dB 안에 있고 언제나 두 개 이상입니다. 끌기로 옮기고(이웃 점을 넘지 않음), 빈 곳을 두 번 누르면 더하고, 점에서 오른쪽 클릭하거나 Delete를 누르면 뺍니다. 점을 두 번 누르면 그 점에 머물고 점을 더하지 않습니다. 초점이 있는 점은 ←/→로 1/24옥타브(Shift 1/3옥타브), ↑/↓로 0.5 dB(Shift 3 dB) 움직입니다.
- **XO 선**은 40–200 Hz 안에서 5 Hz 단위로 끕니다. 손잡이는 `role="slider"`이고 화살표, PageUp/PageDown, Home/End가 움직입니다.
- **한 동작에 한 번 저장.** 타겟 점과 XO 선은 움직이는 동안 `onChange`로 값을 알리고(화면이 그 값을 쥐고 다시 넘김), 동작이 끝날 때 `onCommit`을 한 번 부릅니다: 끌고 놓았을 때, 키를 누르다 놓았을 때(누르고 있으면 반복), 초점이 떠날 때. 점 빼기는 그 자체로 한 동작이라 바로 저장합니다. 화면은 `onCommit`에서 저장합니다. 저장이 실패하면 보정 그래프는 저장된 값으로 돌아가고, 그래프 위 줄에 '타겟 저장 실패'(XO 탭은 '크로스오버 저장 실패')와 마지막 초안을 다시 보내는 '다시 저장'이 섭니다. 원인은 세션의 오류 알림이 말하므로 그래프는 상태만 둡니다. 저장이 150 ms보다 오래 걸리면 그 자리에 '저장 중'이 보입니다(감사 #92 TD-67).
- **RC 대역**은 범위 밖을 `--plot-shade`로 칠하고 경계에 점선과 'RC 하한 20 Hz' 같은 라벨을 둡니다. 자동 상한을 아직 모르면(계산 전) 하한 아래만 칠하고 하한 선만 둡니다(`band.hi` 없음). 추가 구간(ADR 0024)이 있으면 기본 구간과 추가 구간의 합집합 밖을 칠하고, 구간마다 경계에 점선을 둡니다. 추가 구간의 라벨('추가 구간 15000~20000 Hz')은 다른 라벨과 겹치지 않을 때만 두고, 겹치면 라벨만 빼고 음영과 점선은 남깁니다.
- **커서 값**은 그래프 위 왼쪽에 "1.25k Hz · −3.2 dB"처럼 보입니다.
- **그래프 위 줄**(단위, 커서 값, 축 범위 단추)은 작은 컨트롤 높이에 8px을 더한 띠(40px)이고, 단추는 캔버스에서 8px 떨어집니다. 스킨이 단추를 돌출 캡으로 그려도 유리의 베젤에 닿지 않게 하기 위한 것입니다.
- **축 숫자**는 캡션 크기(13px)이고 굵기는 `--plot-weight`(기본 400)를 따릅니다. 스킨이 어두운 유리 안에 숫자를 두면 이 토큰으로 굵게 합니다(Rack은 700).
- 끌 수 있는 것(타겟 점, XO 선)만 강조색입니다.

### 3.4 구현 메모

- uPlot 1.6.32(MIT)를 씁니다. 곡선 구조나 테마·강조색·스킨이 바뀔 때 인스턴스를 새로 만들고(축 글꼴까지 토큰에서 다시 읽음), 값은 `setData`, 강조·낡음은 선 굵기와 색 함수를 바꾼 뒤 `redraw`로 다시 칠합니다.
- 캔버스 색은 토큰을 읽어 `rgba()`로 바꿉니다. 빌드가 `oklch()`를 `lab()`으로 바꿔 쓰므로, hex·rgb·oklch는 직접 읽고 그 밖의 값은 1픽셀 캔버스에 칠해 sRGB로 읽습니다(`color.ts`).
- 곡선 57개 × 3000점(갤러리 `plot.dense`)에서 첫 그림 약 150 ms, 칩 강조와 켜고 끄기의 다시 그리기는 한 프레임 안이었습니다(헤드리스 Chromium, 소프트웨어 렌더링).
- uPlot의 로그 축 필터는 고정 눈금 일부를 지우므로 끕니다. `setScale`에 값을 직접 주면 스케일의 range 함수를 건너뛰므로, 레벨 범위는 계산한 값을 넘깁니다.

## 4. 글자

- **글꼴**: 앱이 싣습니다. `apps/secs2r/ui/src/fonts/`의 woff2를 `fonts.css`의 `@font-face`가 선언하고, 출처·버전·라이선스는 그 폴더의 `README.md`와 `manifest.json`에 있습니다. 네트워크에서 받는 글꼴은 없으므로 오프라인과 CSP(`font-src 'self'`)는 그대로입니다. `--font-ui` = "Pretendard"(Pretendard Variable 1.3.9, 한글 11,172자) 뒤에 시스템 대체 글꼴. `--font-mono`는 기본 스킨과 Rack에서 플랫폼의 모노(ui-monospace, Cascadia Mono, Consolas…) 뒤에 Pretendard이고, Matrix에서는 한글까지 고정폭인 Sarasa Mono K입니다. Matrix의 띠 활자는 Orbit(`--skin-band-font`, 굵기 하나)입니다. 글꼴을 바꾸면 `scripts/build-fonts.py`로 다시 만들고, `fonts/fonts.test.ts`가 파일과 매니페스트의 일치, 스타일시트의 참조, 크기 상한, 카탈로그 글자의 커버리지를 검사합니다. '웹 글꼴은 받지 않는다'던 예전 원칙은 2026-10-22에 폐기했습니다. 글꼴을 싣지 않으면 스킨이 자기 활자를 가질 수 없고, 한 줄 안에서 라틴·숫자와 한글이 다른 글꼴로 섞이며, 갤러리 스크린샷이 실행 환경마다 다르게 나옵니다.
- **크기**

| 토큰 | 크기 | 쓰임 |
|---|---|---|
| `--text-caption` | 13px | 축 눈금, 단위, 단축키 힌트, 시각, 레일의 막힌 이유, 상태 요약의 항목 이름 |
| `--text-ui` | 14px | 라벨, 단추, 메뉴, 표, 설명, 오류, 툴팁(기본 글자) |
| `--text-body` | 16px | 도움말 같은 긴 글 |
| `--text-title-s` | 16px | 카드·대화상자 제목 |
| `--text-title` | 20px | 단계 제목 |
| `--text-display` | 24px | 카드마다 큰 숫자 하나까지. 자릿수만 크고 단위는 `--text-title-s`로 옆에 둡니다(보정 결과의 ±1 dB 안 비율) |

- 모든 `font-size`는 이 토큰을 거칩니다. 14px(캡션 13px) 아래는 `tokens.test.ts`가 막습니다. 글자가 넘치면 줄이지 않고 문장을 줄이거나 자리를 넓힙니다.
- 굵기는 400, 500, 600, 700만 씁니다. 18px 아래에서 400보다 가늘게 쓰지 않습니다.
- 줄바꿈은 `word-break: keep-all`(한국어 어절 단위)과 `overflow-wrap: anywhere`(긴 경로)입니다. 제목은 `text-wrap: balance`, 문단은 `pretty`입니다.
- macOS 글자 번짐을 줄이려고 `<html>`에 `-webkit-font-smoothing: antialiased`를 겁니다.

## 5. 간격, 모양, 깊이

- **간격**은 4px 격자입니다: `--space-1`(4) … `--space-12`(48). 사이 값 `--space-0-5`(2), `--space-1-5`(6), `--space-2-5`(10)를 둡니다.
- **크기**: 입력칸과 단추 36px(`--control-h`), 작은 단추와 칩 32px(`--control-h-sm`). 누르는 영역은 40px 이상이고, 32px 아이콘 단추는 의사 요소로 40px까지 넓힙니다. 레일 폭 252px, 툴팁 최대 폭 420px.
- **반지름**: 4(칩, 미터), 6(단추, 입력칸), 10(카드, 팝오버), 14(대화상자). 24px보다 가깝게 겹친 면은 바깥 = 안쪽 + 간격입니다. 메뉴(10)와 항목(6)의 간격은 4px이고, 분할 단추(8)와 조각(6)의 간격은 2px입니다.
- **깊이**는 그림자, **구조**는 선입니다. 카드와 보조 단추는 투명 그림자 고리(`--shadow-card`, `--shadow-control`), 팝오버·대화상자는 `--shadow-raised`, `--shadow-dialog`입니다. 표의 줄, 레일 경계, 입력칸 테두리는 선입니다. 어두운 테마의 그림자는 흰 1px 고리 하나로 줄입니다.
- **초점**은 키보드 초점에서 늘 보입니다: 강조색 2px 외곽선, 2px 띄움. 입력칸은 칸 전체에 고리를 겁니다.

## 6. 움직임

- 시간은 `--dur-fast` 100 ms(hover 색), `--dur-base` 150 ms(토글, 펼침), `--dur-slow` 220 ms(대화상자, 토스트 등장)이고 곡선은 `--ease-out`(cubic-bezier(0.2, 0, 0, 1))입니다.
- 상호작용 상태는 CSS 전환으로 바꿔 중간에 끊을 수 있습니다. 키프레임은 회전 표시, 불확정 진행 막대, 한 번의 등장에만 씁니다.
- 누르면 `scale: 0.96`(`--press-scale`)입니다. 빠르게 거듭 누르는 단추는 `static`으로 끕니다.
- `transition: all`은 쓰지 않습니다(테스트가 확인).
- `prefers-reduced-motion`이면 시간이 0이 되고 누름 크기 변화도 없습니다. 회전 표시는 멈추고 불확정 막대는 정지한 띠가 되며, 옆의 글자("진행 중")가 상태를 전합니다. 움직임만으로 상태를 전하지 않습니다.

## 7. 앱 틀

```text
┌ 레일 252px ───────────┬ 단계 ─────────────────────────────────────────┐
│ [L] SECS 2R 1.0.0      │ 단계 제목  [상태 알약]          [주 동작]     │
│ [프로젝트 ▾ 파일 이름] │ 막힌 이유와 다음 행동                         │
│ ① 시스템          ✓   ├───────────────────────────────────────────────┤
│ ② 연결·점검       ✓   │                                               │
│ ③ 측정·가져오기   ●   │ 단계 화면(P30–P32)                             │
│ ⓛ 보정  측정 필요      │                                               │
│ ⓛ 내보내기 결과 필요   │                                               │
│ 프로젝트 상태           ├───────────────────────────────────────────────┤
│  구성 · 측정 위치 ·    │ 작업 트레이: 진행 중인 잡, 기록                 │
│  보정 · 측정 경로 · 파일│                                               │
│ 설정 · 도움말 F1       │                                               │
└───────────────────────┴───────────────────────────────────────────────┘
```

- **시작**: 앱 설정을 읽기 전에는 틀이 없습니다. 읽는 동안은 빈 창이고, 읽지 못하면 창 바탕 가운데에 대화상자 면 하나(`app/SettingsFailed.tsx`)가 섭니다. 제목 '앱 설정을 읽지 못함', 서비스가 준 원인의 알림(원문은 '자세히'), 채운 '다시 시도' 하나입니다. 다시 읽는 동안 면은 그대로이고 단추만 진행 중이 되며, 읽고 나면 그 설정의 언어·테마·스킨으로 틀이 열립니다. 설정을 모르므로 면은 기본 스킨, 시스템 테마, 시스템 언어로 그립니다(감사 #92 TD-29).
- **로고**(그림의 [L]): 레일 맨 위, 이름과 판 줄 왼쪽의 36px 마크입니다. 업스트림 사이드바처럼 로고 자신의 짙은 타일이 두 테마 모두에서 색을 지니고, `--image-outline` 1px 선이 어두운 레일에서 타일 가장자리를 남깁니다. 설정에서 고른 로고를 따릅니다(편차 U12). '전문가 모드'는 업스트림 트리의 SVG를 그대로 읽고, '킹반인 모드'는 `apps/secs2r/icons/logo/civilian.svg`입니다(`app/logo.ts`). 킹반인 판은 같은 짙은 청록 타일에 측정 응답(분홍)과 목표선 위의 보정 응답(청록), PEQ 손잡이를 그리고, 위쪽 광원·아래쪽 비네트·선 그림자로 깊이를 줍니다. Qt SVG로도 똑같이 그려지도록 필터 없이 그라디언트와 투명도만 씁니다. 32px 이하로 그릴 때는 두 로고 모두 작은 크기용 단순판을 씁니다.
- **레일**: 다섯 단계와 상태(완료 ✓, 지금 단계, 막힘(자물쇠 아이콘, 그림의 ⓛ)과 짧은 이유, 건너뜀). 막힌 단계도 열어서 무엇이 필요한지 볼 수 있습니다. 건너뛴 단계(mdat 가져오기 경로의 연결·점검)는 열리지 않습니다. 막힌 이유의 전체 문장은 툴팁과 단계 머리에 있습니다.
- **단계 머리**: 제목, 해당 단계의 도움말, 주 동작 하나. 목적 설명은 제목 옆 도움말로 엽니다. 막혔으면 이유와 갈 곳을 화면에 적고 주 동작을 끕니다(`aria-describedby`로 이유를 잇습니다). 화면이 주 동작을 끌 수도 있습니다(`PrimaryAction.disabled`, 같은 화면의 다른 잡이 돌 때). 이때는 제목 옆 상태 알약이 이유이고 `aria-describedby`가 알약을 가리킵니다. 진행 중(`busy`)은 주 동작 자신의 잡에만 씁니다.
- **곁 패널 자리**(`AppFrame aside`): 단계 머리와 작업 트레이 사이의 상자(`.app-body`)가 패널의 기준 상자입니다. 도움말 패널은 그 오른쪽에 놓여 주 동작과 트레이의 취소를 가리지 않고, 트레이 기록을 펴면 함께 줄어듭니다.
- **프로젝트 상태**: 구성("7.1.4 · 서브 2 · 출력 13"), 측정 위치(k/N), 보정(결과 없음, 계산 중, 완료, 다시 계산 필요, 실패), 측정 경로(REW·자체 측정·모의 측정과 연결 상태), 파일(이름 또는 저장 전, 미저장 변경 사항). 그 아래에 프로젝트를 읽으며 생긴 경고(`ProjectInfo.migration_warnings`, 편차 F5)를 경고 상자 하나로 둡니다. 코드마다 문장 하나(`project.warning.<code>`, 키가 없는 코드는 '알 수 없는 경고'와 '자세히'의 원문), 그 아래 위치마다 한 줄과 그 위치에서 빠진 역할 코드, 다시 측정하면 풀리는 경고에는 그 위치를 고른 채 측정·가져오기를 여는 '다시 측정'(측정 파일 가져오기 경로에서는 '다시 가져오기')이 섭니다. 닫기는 지금 보이는 경고만 숨기고, 같은 프로젝트에서 새로 생긴 경고와 다음에 연 프로젝트의 경고는 다시 보입니다(`app/ProjectStatus.tsx`, 감사 #92 TD-65).
- **프로젝트 메뉴**: 새로 만들기, 열기…, 저장, 다른 이름으로 저장…. **설정**: 언어, 테마(시스템·밝게·어둡게), 스킨(기본·하드웨어 랙·시그널 매트릭스), 로고, 로컬 API, 업데이트. 세부 항목은 해당 기능에서 펼치며 전역 숙련도 설정은 두지 않습니다(P58).
- **업데이트 표시**(ADR 0020, `app/update/`): 레일 아래 칸의 '설정'과 '도움말' 위에 두 줄짜리 상태가 섭니다. 받기 전의 새 판(알림만), 받는 중, 받은 판, 포터블 판의 새 판에서만 보이고, 실패와 설치 중은 사용자가 '지금 확인', '받아서 설치', '지금 다시 시작'을 누른 결과일 때만 보입니다. 첫 줄은 상태의 점과 명사구('다음 실행 때 1.2.0 적용')이고, 둘째 줄은 작은 단추 높이의 막대 또는 보조 단추 하나('받아서 설치', '지금 다시 시작', deb에서는 '지금 설치', '릴리스 페이지', '다시 확인')입니다. 나타나면 아래 칸이 위로 자라고 가운데의 스크롤 영역만 그만큼 줄어, 단계와 단계 머리, 내용은 움직이지 않습니다. '지금 다시 시작'은 닫기 흐름의 저장 확인을 거치지 않으므로, 저장하지 않은 변경 사항이 있거나 작업이 돌고 있으면 확인 대화상자 하나로 먼저 알립니다.
- **업데이트 알림**: 새 판을 처음 실행할 때 한 번 열리는 대화상자입니다. 제목은 '1.2.0 업데이트 완료'이고, 본문은 그 판의 CHANGELOG 절(`###` 제목, `-` 항목과 이어지는 줄, 문단, 코드, 굵게, 링크는 글자만)입니다. 건너뛴 판이 있으면 '릴리스 페이지 열기'가 붙습니다. '닫기', Esc, 닫기 단추가 `update_notice_dismiss`를 부르고 창은 곧바로 닫힙니다. 시작할 때 함께 열리는 '새 프로젝트' 같은 대화상자 위에 쌓이고(`Dialog`의 `above`) 초점을 지키지만, 확인 대화상자(`ConfirmDialog`)가 열려 있으면 그것이 닫힐 때까지 기다립니다.
- **설정의 업데이트**: 설정 팝오버의 로컬 API 아래에 정책('자동 설치', '알림만', '확인 안 함', 각각의 효과는 라벨 옆 도움말), 상태와 '지금 확인', 상태가 요구하는 동작('받아서 설치', 포터블 판의 설명과 '릴리스 페이지', 실패 원인은 '자세히'. 실패 상태는 확인, 받기, 설치 가운데 어디서 났는지를 말합니다), 현재 판과 마지막 확인 시각이 있습니다. 릴리스 페이지는 어디서든 `update_open_release`로 시스템 브라우저에서 엽니다.
- **단축키**는 `app/shortcuts.ts` 한 곳에 있고 메뉴의 힌트도 여기서 읽습니다. macOS에서는 Ctrl 대신 ⌘입니다. macOS의 글자 입력칸에서 ⌥+←/→는 글자를 단어 단위로 옮기는 키이므로 단계를 바꾸지 않습니다. 한글 자판에서도 물리 키(`code`)로 맞춥니다.

| 키 | 동작 |
|---|---|
| Alt+← / Alt+→ | 이전·다음 단계(건너뛴 단계는 지나침) |
| Ctrl+1…5 | 해당 단계 |
| Ctrl+S / Ctrl+Shift+S | 저장 / 다른 이름으로 저장 |
| Ctrl+O | 열기 |
| F1 | 도움말 |

- **작업 트레이**(U8, `app/jobs/`): 업스트림의 작업 패널, 로딩 카드, 물방울을 하나로 모읍니다. 잡마다 이름, 단계, 진행, 경과, 속도를 알게 된 뒤의 남은 시간, 실제로 멈추는 취소가 있습니다. 진행 막대는 서비스가 잰 값(완료/전체)으로만 움직입니다. 값은 단계의 단위를 따릅니다. 대부분은 개수이고, 파일 저장(`export.write`)은 바이트라 크기로 표시합니다(예: 50.0 / 125.5 MB). 서비스가 전체량을 보고하지 않은 잡과, 전체량을 미리 알 수 없어 이름만 알리는 단계(서브 정렬, mdat의 보정 응답 계산)에는 막대가 없고 회전 표시와 경과 시간만 있습니다. 시간에 따라 움직이는 막대는 진행에 관해 알려 주는 것이 없어 두지 않습니다(판례: 2026-11-11 사용자 판정, 표시줄의 막대는 실제 진행도여야 한다. U20). 기록에는 `Log` 알림, 완료, 취소, 오류(원인과 다음 행동, '자세히'의 원문)가 쌓입니다. 서비스가 밀어 보내는 `JobEvent`(Started, Progress, Log, Finished)와 처음 한 번의 `jobs` 응답으로 그리고, 화면이 시작한 작업은 폴링하지 않습니다. 화면 밖에서 시작한 작업(로컬 API)이 도는 동안만 `jobs`를 1초마다 다시 읽습니다(ADR 0003의 폴링 예외 표). 남은 시간은 지금 단계의 진행 속도로만 셉니다. 보조 기술에는 돌고 있는 작업의 이름과 단계, 그리고 도는 작업이 없다는 것만 알립니다(`role="status"`). 1초마다 바뀌는 시간과 개수는 그 영역 밖에 둡니다.

## 8. 구성 요소

`src/ui/`에 있고 `src/ui/index.ts`로 가져옵니다. 모든 대화형 요소에는 튜토리얼과 도달표가 가리킬 `id` 또는 `data-ui`가 있습니다.

| 구성 요소 | 상태 | 접근성 |
|---|---|---|
| `Button`, `IconButton` | primary, secondary, quiet, danger; md, sm; 아이콘; 진행 중(회전 표시, 라벨 유지); 비활성 | 기본 `type="button"`, 진행 중 `aria-busy`, 아이콘 단추는 `aria-label` |
| `Card`, `Section`, `Advanced` | 제목·도움말·현재 상태·동작; 낡음(왼쪽 경고색 띠); 촘촘함; '고급' 접힘·펼침(접힌 항목 수) | `section` + 제목, 펼침 단추 `aria-expanded`, 접힌 내용은 없앰 |
| `StatusPill` | neutral, success, warning, danger, info, busy | 채운 점 + 명사구 |
| `NumberField` | 단위, 범위, 단계, 잘못된 값(범위를 문장으로), 비활성, 범위 표시 | `role="spinbutton"`, `aria-valuemin/max/now`, `aria-invalid`, 오류를 `aria-describedby`로 연결. ↑/↓ 단계(Shift ×10), Enter 확정, Esc 되돌림 |
| `Select` | 보통, 오류, 비활성; 라벨 왼쪽(`inline`, 그래프 막대 같은 좁은 줄) | 기본 `select`, 라벨 연결 |
| `CellSelect` | 보통, 오류, 비활성; 닫힌 상태에 굵은 코드와 흐린 이름 같은 풍부한 표시 | 표 칸용, 열 머리가 보이는 라벨이고 `aria-label`로 이름을 줌, 오류 설명을 `aria-describedby`로 연결. 상자는 32px, 누름 영역은 40px |
| `Stepper` | 하한·상한에서 단추 끔 | `role="spinbutton"` 탭 하나, ↑/↓/Home/End |
| `Toggle` | 켬, 끔, 비활성, 설명 | `role="switch"`, 라벨은 켠 상태를 말함 |
| `Segmented` | 고름, 비활성, 작음 | `radiogroup`, 탭 하나, 화살표로 이동하며 고름 |
| `DataTable` | 묶음 머리줄, 숫자 칸, 고른 줄, 빈 표 | `caption`, `scope`, 줄 고르기는 `select` 칸의 단추(Enter·Space, `aria-current`)이고 줄 전체는 마우스로도 누름. 칸마다 자기 컨트롤이 있는 출력 패치는 단추를 두지 않고, 키보드로는 방 배치도에서 고름 |
| `LevelMeter` | 측정 전, 낮음, 적정(−30…−15 띠), 높음, 클리핑; 최고값 표시 | `role="meter"`, 값과 상태를 `aria-valuetext`로 |
| `ProgressBar` | 확정, 불확정 | `role="progressbar"` |
| `ToastProvider`, `useToast` | neutral, success, warning, danger; 동작 하나(되돌리기) | `aria-live="polite"`, 커서·초점이 있는 동안 멈춤 |
| `Dialog`, `ConfirmDialog`, `useConfirmAndUndo` | 확인, 위험 동작; `above`(다른 대화상자 위에 쌓임), `useConfirmOpen`(열린 확인 대화상자가 있는지) | `role="dialog"`, 초점 가둠, Esc와 닫기 단추, 연 단추로 초점 복귀 |
| `Tooltip`, `HelpTip` | hover 400 ms 뒤 열림, 키보드 초점은 즉시, 도움말 클릭·터치로 고정/해제, 폭 420px 및 창 안으로 제한 | `role="tooltip"`, `aria-describedby`, 도움말 단추는 항목 이름과 연결, 설명 위 hover 유지, Esc는 도움말부터 닫음 |
| `Popover`, `Menu` | 열림, 닫힘; 메뉴 항목의 고름(`checked`, 강조색 확인 표시), 상태만 알리는 고름(`checked` + `disabled`, 글자색 유지), 구분선(`separator`) | `dialog` / `menu`, 고름은 `menuitemradio` + `aria-checked`, 화살표·Home·End(끈 항목은 건너뜀), Esc와 바깥 클릭으로 닫힘 |
| `EmptyState`, `ErrorNotice` | 빈 곳(이름, 채우는 법, 동작 하나); 오류·경고(원인, 다음 행동, 자세히) | 오류는 `role="alert"` |
| `LogPlot`, `Graph`, `Legend`, `AxisRangeButton`, `TargetHandles`, `XoLine` | 3절 | 그래프는 `figure` + 요약 문장, 칩은 `aria-pressed`, 타겟 점과 XO 손잡이는 키보드로 움직임 |
| `RoomMap`, `ArrangementMap`, `ArrangementThumb` | 9절 | `listbox` 탭 하나 + `aria-activedescendant` |

**지우기 확인과 되돌리기(U5).** 측정을 지우는 동작은 `useConfirmAndUndo`를 씁니다. 제목은 동작의 이름("위치 3 측정 지우기"), 본문은 결과 한 줄, 단추는 동작을 되풀이합니다("측정 지우기" / "취소"). 지운 뒤 토스트가 "되돌리기"를 주고, 서비스의 `position_clear`가 돌려준 되돌리기 토큰을 `undo`에 넘깁니다.

## 9. 배치도

- 손으로 그린 SVG이고 라이브러리를 쓰지 않습니다. 좌표와 모양은 업스트림 `layout_map.py`와 `model.py`에서 옮긴 고정값(`ui/maps/geometry.ts`)이고, 서비스가 배치를 보내게 되면(P26 `layout_get`) props로 받습니다.
- **방 배치도**(420px): 스크린, 청취 위치, 스피커 표식(메인 채운 원, 탑·하이트 점선 원, 서브 사각형)과 코드·출력. 방 안 자리가 없는 역할은 아래 '역할 미지정' 줄에 단추로 둡니다. 표식은 보이지 않는 지름 40px 원(`map-speaker__hit`)으로 누르고, 40px보다 가까운 두 스피커(C와 SW5)는 겹친 곳을 중간선에서 잘라(`clipPath`) 가까운 스피커가 받습니다. 고른 표식의 헤일로는 누름을 받지 않습니다.
- **측정 배치도**(360 × 300px): 스크린, 의자 또는 소파(13곳부터), 머리, 지름 1 m 원, 30 cm 축척, 번호 표식. 위치 1은 크고, ±20 cm 높이는 반만 채우며, 완료는 success, 지금 위치는 강조색입니다. ←/↑는 이전, →/↓는 다음, 고른 위치가 없으면 → 는 1, ←는 마지막입니다(업스트림과 같음). Home/End도 됩니다.
- **스크린**은 지도 위쪽의 둥근 띠(`map__screen`)와 캡션(`map__caption--screen`)입니다. 같은 뜻의 글 없는 기호 `map__front`(스크린을 가리키는 화살표: `map__front-shaft`와 `map__front-head`)도 함께 그려 두고 기본 스킨은 숨깁니다. Rack·Matrix는 캡션과 좌석 라벨(`map__caption--seat`)을 숨기고 기호를 보입니다. 축척 라벨(`map__caption--scale`)은 어느 스킨에서도 남습니다.
- **작은 배치도**는 배치 카드의 장식이고 `aria-hidden`입니다.
- 배치도는 제 크기로 그립니다. 좁은 곳에서는 줄이지 않고 스크롤합니다. 줄이면 SVG 글자가 13px 아래로 내려가기 때문입니다. 범례는 SVG 밖의 HTML 글자입니다.

## 10. 문구

- 화면의 모든 글자는 `src/i18n/ko.json`·`en.json`의 키를 거칩니다. 두 파일의 키 집합과 자리표시자가 같아야 하고(`i18n.test.ts`), 한국어가 원문입니다. P34에서 ASTRA가 다듬습니다.
- 키는 도달표(`docs/M5-reach.md`)가 인용할 안정된 id입니다: `frame.*`(틀), `jobs.*`(작업 트레이), `error.<code>`·`error.<code>.next`(오류 코드의 원인과 다음 행동), `ui.*`(구성 요소), `plot.*`, `map.*`, `shortcut.*`.
- 서비스의 코드는 타입 있는 표로 키에 잇습니다: `JOB_NAME`, `JOB_STATUS`, `ERROR_TEXT`(`ErrorCode` 17개 모두), 단계 `jobs.stage.<stage>`, 알림 `jobs.log.<code>`. 모르는 알림 코드는 "알 수 없는 알림"과 '자세히'의 원문으로 보입니다.
- `gallery.sample.*`는 갤러리 견본에만 쓰는 문구입니다. 앱은 쓰지 않지만 갤러리가 쓰므로 '쓰이지 않는 키 없음' 검사(`i18n.test.ts`)는 이 키들을 쓰인 것으로 셉니다. 화면 용어는 [`UI-TERMS.md`](UI-TERMS.md)를 따릅니다.
- 문장은 하십시오체이고 지시는 -십시오입니다. -세요 지시, 해요체 문장, 느낌표가 없음을 `i18n.test.ts`가 확인합니다. 상태와 라벨은 명사구("다시 계산 필요", "미저장 변경 사항")입니다.

## 11. 안정 id

튜토리얼(P32)과 도달표는 화면 요소를 `data-ui`(또는 같은 값의 `id`)로 가리킵니다.

| 자리 | id |
|---|---|
| 시작 | `app.settings_failed`, `app.settings_failed.error`, `app.settings_failed.retry` |
| 틀 | `frame`, `frame.logo`, `frame.rail`, `frame.rail.<step>`, `frame.header`, `frame.header.blocked`, `frame.content`, `frame.status`, `frame.status.<config\|positions\|calibration\|path\|file>`, `frame.status.warnings`, `frame.status.warnings.close`, `frame.status.warnings.position.<n>`, `frame.status.warnings.position.<n>.fix` |
| 메뉴·설정 | `frame.project`, `frame.project.<new\|open\|save\|save_as>`, `frame.settings`, `frame.settings.<language\|theme\|skin\|logo>`, `frame.help` |
| 주 동작 | 화면이 정합니다(예: `measure.position.start`). 갤러리는 `<step>.primary` |
| 작업 트레이 | `jobs.tray`, `jobs.job.<kind>`, `jobs.cancel.<kind>`, `jobs.history`, `jobs.history.toggle`, `jobs.history.clear` |
| 그래프 | `<id>`, `<id>.axes`, `<id>.legend.role.<role>`, `<id>.legend.position.<n>`, `<id>.point.<n>` |
| 배치도 | `<id>.speaker.<role>`, `<id>.unassigned.<n>`, `<id>.position.<n>` |
| 내보내기 적용 방식(P121, P122) | `export.apply.<target>.panel`, `export.apply.<target>.level`, `export.apply.<target>.level.files`, `export.apply.<target>.level.apply` (`<target>`은 `camilla` 또는 `eqapo`) |
| 내보낼 곳 탭 | `export.tabs`, `export.tab.<tab>`(`data-state`: `idle`·`busy`·`done`·`failed`·`blocked`), `export.panel`(`data-tab`). `<tab>`은 `camilla_dsp`, `equalizer_apo`, `convolution`, `filter_text`, `rew`이고, 고른 탭의 내보내기(`export.kind.<kind>`)만 문서에 있습니다 |
| 탭의 주 동작 | `export.run.<kind>`(채운 단추, 단계별 mdat은 보조 단추), 내보낼 폴더의 출처는 `export.folder.help` |
| 적용 동작·입력 오류 | `export.apply.camilla`, `export.apply.eqapo`('적용'·'관리'에서 탭의 채운 주 동작), `export.run.<kind>`(그 옆의 보조 동작), `export.status.problem`(단계 머리의 알약, 지금 탭의 문제만) |
| CamillaDSP 주소·장치 안내 | `export.apply.camilla.address.field`, `export.apply.camilla.address`, `export.apply.camilla.address.problem`, `export.apply.camilla.address.remote`, `export.apply.camilla.devices_note` |
| 적용 상태·설계 | `export.apply.<target>.state`, `export.apply.<target>.refresh`, `export.apply.<target>.reason`, `export.apply.<target>.design`, `export.apply.camilla.design.title`, `export.apply.camilla.clipped` |
| Equalizer APO 설정·빼기 | `export.apply.eqapo.folder`, `export.apply.eqapo.line`, `export.apply.eqapo.line_note`, `export.apply.eqapo.revert`, `export.apply.eqapo.revert.confirm`, `export.apply.eqapo.revert.confirm.cancel`, `export.apply.eqapo.revert.confirm.confirm` |
| '관리'에서 벗어날 때의 확인 | `export.apply.<target>.level.confirm`, `export.apply.<target>.level.confirm.cancel`, `export.apply.<target>.level.confirm.confirm` |
| 적용 결과 | `export.apply.<target>.outcome`, `export.apply.<target>.outcome.open`, `export.apply.<target>.outcome.path`, `export.apply.camilla.outcome.camilla_error` |
| 내보낼 DSP의 출력 레이트(P116, ADR 0017) | `system.dsp.output_rate` |
| 필터 형식별 출력 레이트(P116) | `export.kind.<kind>.rate` |
| 컨볼루션 IR의 추가 레이트(P116) | `export.extra_rates`, `export.extra_rates.summary`, `export.extra_rates.list`, `export.extra_rates.<rate>` |
| 내보낸 출력 레이트와 자동 선택 실패(P116) | `export.outcome.<kind>.rate`, `export.outcome.<kind>.rate_fallback`, `export.outcome.<kind>.go_system` |
| 타겟 곡선 카드(P252, ADR 0065) | `calibrate.settings.target`, `calibrate.target.choice`, `calibrate.target.choice.<preset>`(`<preset>`은 `default`, `flat`, `harman`, `cinema`. 점을 고치거나 파일을 불러온 동안에만 `custom`이 끝에 붙습니다), `calibrate.target.effect`, `calibrate.target.levels`, `calibrate.target.adjust`, `calibrate.target.adjust.open`(SPL 탭을 열고 그래프로 스크롤), `calibrate.settings.target.save`, `calibrate.settings.target.load`. 그래프의 타겟 메뉴는 `calibrate.target.menu`, `calibrate.target.preset.<preset>`, `calibrate.target.custom`, `calibrate.target.save`, `calibrate.target.load` |
| 채널 FIR 한도 초과(P116) | `calibrate.mode.fir_over` |
| 예상 FIR 탭 사용량과 FIR 예산 | `calibrate.mode.fir_total` |
| 업데이트 표시(ADR 0020) | `update.badge`(`data-state`, `data-version`), `update.badge.download`, `update.restart`, `update.restart.confirm`, `update.restart.confirm.cancel`, `update.restart.confirm.confirm`, `update.portable`, `update.badge.retry` |
| 업데이트 알림 | `update.notice`, `update.notice.notes`, `update.notice.release`, `update.notice.dismiss` |
| 업데이트 설정 | `settings.updates`(정책 묶음), `settings.updates.auto`, `settings.updates.notify`, `settings.updates.off`, `settings.updates.help`, `settings.updates.state`(`data-state`), `update.check`, `update.download`, `settings.updates.release`, `settings.updates.reason`, `settings.updates.meta` |

단계 id는 `system`, `connect`, `measure`, `calibrate`, `export`입니다.

## 12. 갤러리와 모의 서비스

- `gallery.html`은 두 번째 Vite 입구입니다. `vite build`는 앱과 갤러리를 함께 짓고, `npm run build`(Tauri가 부름)는 `--mode app`으로 앱만 지어 갤러리와 고정값이 설치본에 들어가지 않습니다. 갤러리만 지으려면 `npm run build:gallery`입니다.
- 주소 인자: `gallery.html?theme=light|dark&lang=ko|en&accent=default|tutorial&skin=default|rack|matrix&only=<id 접두어,…>`. 견본마다 `data-gallery-id`가 있어 CI가 하나씩 찍을 수 있습니다. 상자 크기와 시각·진행 값이 고정이라 찍을 때마다 같습니다. 예외는 불확정 진행 막대의 움직이는 띠(CI는 `prefers-reduced-motion: reduce`로 찍으면 멈춥니다), `frame.live`, `plot.dense`의 시간 표시입니다.
- 견본: `frame.empty`, `frame.normal`, `frame.busy`, `frame.stale`, `frame.error`, `frame.warnings`, `frame.blocked`, `frame.tutorial`, `frame.skipped`, `frame.aside`(곁 패널 자리의 도움말, 트레이 기록 펼침), `frame.settings-failed`(앱 설정을 읽지 못한 시작 화면), `frame.live`(모의 서비스에서 실제로 돌고 취소됨), `jobs.idle`, `jobs.running`, `jobs.history`, `frame.project-menu`, `frame.settings`, `ui.button`, `ui.card`, `ui.pill`, `ui.number`, `ui.choice`, `ui.table`, `ui.table.empty`, `ui.meter`, `ui.toast`, `ui.dialog`, `ui.tooltip`, `ui.states`, `plot.measure`, `plot.highlight`, `plot.target`, `plot.xo`, `plot.axes`, `plot.stale`, `plot.dense`, `map.room`, `map.room.unassigned`, `map.arrangement.9`, `map.arrangement.17`, `map.arrangement.13`, `map.thumbs`.
- 내보내기 적용 견본(P121, P122)은 21개입니다. CamillaDSP는 `screen.export.apply.camilla.files`, `screen.export.apply.camilla.placeholders`, `screen.export.apply.camilla.checking`, `screen.export.apply.camilla.unreachable`, `screen.export.apply.camilla.this`, `screen.export.apply.camilla.other`, `screen.export.apply.camilla.applying`, `screen.export.apply.camilla.applied`, `screen.export.apply.camilla.rolled-back`, `screen.export.apply.camilla.address`, `screen.export.apply.camilla.remote`입니다. 파일만, 파일 자리표시 안내, 상태 확인 중, 연결 실패, 이 설계, 다른 설계와 클리핑, 적용 중, 완료, 이전 설정 복구, 주소 오류, 다른 컴퓨터의 주소를 보여 줍니다.
- Equalizer APO는 `screen.export.apply.eqapo.not-windows`, `screen.export.apply.eqapo.missing`, `screen.export.apply.eqapo.absent`, `screen.export.apply.eqapo.present`, `screen.export.apply.eqapo.other`, `screen.export.apply.eqapo.official`, `screen.export.apply.eqapo.damaged`, `screen.export.apply.eqapo.denied`, `screen.export.apply.eqapo.reverted`, `screen.export.apply.eqapo.revert-confirm`입니다. Windows가 아닌 환경, 미설치, XT의 config.txt 줄 없음, 이 설계, 다른 설계, 공식판의 설계 비교 불가, 줄 손상, 쓰기 권한 없음, 줄 제거 완료와 제거 확인을 보여 줍니다. 설계 비교 견본은 `ApplyStatus.current_design_id`를 쓰며, 이 세션에서 적용한 기록이 없어도 비교합니다. 현재 설계 ID가 없을 때만 세션 기록이나 CamillaDSP의 '이 설계' 상태를 씁니다.
- 업데이트 견본(P134, ADR 0020)은 21개입니다. 표시는 `update.badge.available`, `update.badge.downloading`, `update.badge.downloading-unknown`, `update.badge.ready-on-exit`, `update.badge.ready-on-request`, `update.badge.installing`, `update.badge.portable`, `update.badge.failed`, 틀은 `update.frame.ready`(1280×800), `update.frame.min`(1024×700), 알림은 `update.notice`, `update.notice.skipped`, 설정은 `update.settings.auto`, `update.settings.notify`, `update.settings.off`, `update.settings.idle`, `update.settings.checking`, `update.settings.downloading`, `update.settings.ready`, `update.settings.portable`, `update.settings.failed`입니다. 상태는 모의 서비스의 `updateStatus`로 고르고, 알림 견본은 Markdown으로 쓴 CHANGELOG 절 견본을 씁니다.
- 찍기: `npm run build:gallery && npm run gallery:shots`가 `gallery-shots/`에 견본마다 PNG를 남깁니다(밝게·어둡게 × 한국어·영어, 튜토리얼 강조색, 그리고 Rack·Matrix 스킨의 밝게·어둡게 한국어: 9개 변형). 이 컨테이너처럼 Chromium이 이미 있으면 `CHROMIUM_PATH`로 가리키고, 없으면 `npx playwright install chromium`으로 받습니다(`playwright`는 개발 의존성으로 고정).
- **화면 투어**: `gallery.html?tour=<장면 id>&theme=light|dark&lang=ko|en`은 견본 대신 실제 `App`을 모의 서비스 위에 창 전체로 띄우고, 장면 표(`gallery/tour/`)의 준비(`setup`, 마운트 전 모의 서비스 조작)와 조작(`ops`, 마운트 뒤 키·누르기·페이지 안 함수)으로 정한 상태에서 멈춥니다. 모의 서비스는 자동 틱 없이(`tickMs: 0`) 돌아 찍을 때마다 같은 그림이 납니다. `node scripts/screen-tour.mjs`가 장면마다 1280×800 창(`tauri.conf.json`의 기본 창)을 밝게·어둡게, 한국어·영어로, 그리고 Rack·Matrix 스킨의 어두운 한국어로 찍어(6개 변형) `screen-shots/`에 PNG와 `manifest.json`을 남깁니다. 실장비 없이는 닿지 않는 상태(측정·계산 중, 실패, 결과, 내보내기 완료)도 실제 화면 코드로 그립니다. 화면을 바꿔 장면의 조작이 맞지 않게 되면 그 PR에서 장면 표를 고칩니다.
- **리뷰 이슈**: `ui-gallery.yml`이 화면 PR(`apps/secs2r/ui/**`)과 수동 실행에서 투어와 견본을 찍어 `ui-gallery` 브랜치에 올리고, PR마다 리뷰 이슈 하나(`화면 갤러리 리뷰: PR #N`, 라벨 `ui-gallery`)를 열거나 댓글로 갱신합니다. 이슈 글은 `.github/scripts/gallery_issue.py`가 짓습니다(본문은 투어, 댓글은 한국어·밝게 견본). 브랜치에는 장면 전부와 한국어·밝게 견본만 올리고(나머지 견본 변형은 실행 아티팩트), 최근 4번의 실행만 남기도록 매번 다시 쓰므로 저장소를 복제해도 스크린숏이 쌓이지 않고, 더 오래된 이슈는 이미지를 잃습니다. 이슈는 머지를 막지 않고, PR이 머지되거나 닫히면 `ui-gallery-close.yml`이 닫습니다(`.github/scripts/gallery_close.py`).
- Playwright에는 `locale`을 주어야 합니다. 브라우저 언어 태그가 잘못되면(`en-US@posix`처럼) uPlot이 `Intl.NumberFormat`에서 멈춥니다.
- **측정 그래프 기준과 저역 하한 견본**(P145, ADR 0064): `screen.measure.reference-mid`(2.1, 기준 L 위치 1의 200~2000 Hz), `screen.measure.reference-sub`(서브만 있는 프로젝트, 기준 SW1 위치 1의 40~120 Hz), `screen.calibrate.low-protect-off`, `screen.calibrate.low-protect-on`, `screen.calibrate.low-limit-manual`(수동 25 Hz), `screen.calibrate.low-limit-manual.narrow`(좁은 폭 500 px), `screen.calibrate.low-protect-result`(막지 못한 서브 묶음 경고와 채널별 메모), `screen.calibrate.low-protect-lines`(네 경우의 안내 문장). 화면 id는 `measure.plot.reference`, `calibrate.range.low_limit`, `calibrate.verdict.low_protect`입니다.
- **타겟 곡선 카드 견본**(P252, ADR 0065): `screen.calibrate.target`(새 프로젝트의 보정 설정, 첫 카드가 '기본'), `screen.calibrate.target.min`(최소 창 1024×700, 사용자 지정), `screen.calibrate.target-card.default`·`flat`·`harman`·`cinema`·`custom`(720 px), `screen.calibrate.target-card.harman.narrow`·`custom.narrow`(500 px). 고른 타겟의 모양은 힌트 옆의 작은 그림으로 그립니다. 배경은 `--plot-bg`, 0 dB 선은 `--plot-axis`, 곡선은 `--plot-target`·`--plot-w-target`·`--plot-dash-target`이라 세 스킨에서 그래프의 타겟 선과 같게 보입니다. 세로 눈금은 ±8 dB로 같고, 그보다 큰 점이 있으면 넓어집니다. 그림은 `aria-hidden`이며 저음과 고음의 dB는 옆의 글자가 알립니다.
- **측정 곡선 불러오기 견본**(감사 #186 TD-237): `screen.measure.curves-loading`(처음 읽는 동안 빈 상태 자리에 표시하는 '측정 곡선 불러오는 중'), `screen.measure.curves-refreshing`(다시 읽는 동안 가진 곡선을 그대로 두고 카드 머리글에 표시하는 '곡선 다시 불러오는 중'). 화면 id는 `measure.graph.loading`, `measure.graph.refreshing`입니다. 곡선은 측정·가져오기 단계가 보일 때만 읽으므로 이 두 상태가 생겼습니다.
- **보정 범위 추가 구간 견본**(P148, ADR 0024): `screen.calibrate.range-extra-none`(추가 단추만), `screen.calibrate.range-extra-two`(추가 구간 둘), `screen.calibrate.range-extra-refused`(거부 이유가 붙은 상한), `screen.calibrate.range-extra-four`(넷, 추가 단추 없음), `screen.calibrate.spl-extra-band`, `screen.calibrate.spl-extra-bands`(라벨 하나가 빠진 경우), `screen.calibrate.rc-bands-notes`, `screen.calibrate.rc-bands-lines`.
- **저음 도착과 울림 견본**(P152, ADR 0025): `screen.calibrate.lf-off`(둘 다 꺼짐), `screen.calibrate.lf-on`(선형 모드에서 둘 다 켬), `screen.calibrate.lf-mixed`(혼합 모드의 일부만 맞춘다는 안내), `screen.calibrate.lf-zero`(Zero 모드에서 저음 도착 맞추기를 쓸 수 없는 이유), `screen.calibrate.lf-result`(채널별 계산 메모), `screen.calibrate.lf-lines`(메모 문장의 모든 경우). 화면 id는 `calibrate.settings.lf`, `calibrate.lf_align`, `calibrate.mode_decay`, `calibrate.lf_align.unavailable`, `calibrate.lf_align.partial`, `calibrate.verdict.lf.lines`입니다. 이 카드는 '고급'이나 '실험' 아래가 아니라 MIMO 카드 바로 앞의 보통 카드입니다. ADR 0030의 '고역 위상 맞추기'(`calibrate.hf_phase`, Zero 모드의 이유 `calibrate.hf_phase.unavailable`)가 같은 카드의 두 번째 토글이고, `lf-on`, `lf-zero`, `lf-result`, `lf-lines` 견본이 그것까지 보입니다.
- **사용자 제보 견본**(P155, ADR 0027~0029): `frame.settings`(로그 폴더 행, 자동 갱신 꺼짐), `frame.settings.auto-refresh`(자동 갱신 켬, 도움말 열림), `screen.calibrate.ready-mimo`·`ready-mimo-two`·`ready-mimo.min`(측정 위치 안내가 MIMO 토글 아래 줄), `screen.calibrate.ready-reasons`·`computing-reasons`(두 안내가 함께 있을 때와 계산 중의 높이), `screen.calibrate.xo-rec-manual`·`xo-rec-manual.min`·`xo-rec-manual-card`(XO를 직접 바꿔 'XO 추천 포함'이 꺼졌다는 안내), `screen.calibrate.xo-rec-stale`(지난 추천 경고), `screen.calibrate.no-subs-run`(서브가 없으면 'XO 추천 포함'이 없음). 화면 id는 `app.auto_refresh`, `app.log.open`, `calibrate.run.xo_rec_include`, `calibrate.xo_rec_include`, `calibrate.xo.rec_stale`입니다. 실행 줄의 토글 안내는 토글 아래 줄에 두어 버튼의 조건으로 보이지 않게 합니다.
- **MIMO 성적표 견본**(P110, P111): `screen.calibrate.mimo-scorecard`(보정 전·후·MIMO 후), `screen.calibrate.late-positions`(위치 3곳의 늦은 저음 표를 펼침), `screen.calibrate.mimo-stale-scorecard`(MIMO 재계산 필요, 보정 전후만 비교), `screen.calibrate.one-position`(위치 1곳, 위치별 표 없음), `screen.calibrate.mimo-scorecard.min`(최소 창 1024×700). 화면 id는 비교 범례 `calibrate.scorecard.key`, 늦은 저음 설명 `calibrate.scorecard.late`, 위치별 펼침 `calibrate.scorecard.positions`, 표 `calibrate.scorecard.positions.table`입니다. 모의 서비스와 견본은 같은 기준값을 씁니다.
- **모의 서비스**(`ipc/mock.ts`): `createMockService({ tickMs, project, results })`는 `makeClient`에 넘길 `invoke`와 그 클라이언트, 잡 이벤트 버스를 줍니다. 생성된 바인딩으로 타입을 맞춘 고정값(`ipc/fixtures.ts`)으로 답하고, 잡은 타이머(또는 `tick()`, `drain()`)로 진행·로그·완료 이벤트를 보냅니다. `failNext`, `failAlways`, `failJobs`로 실패시킬 수 있고, 받은 요청은 `calls`에 남습니다. 같은 종류의 잡이 돌면 `job_busy`, 없는 잡을 취소하면 `job_not_found`입니다.

출력 레이트의 견본(P116, P117)은 다음 여덟 개입니다. 자동을 고른 견본도 CamillaDSP 프로파일을 유지합니다.

| 견본 id | 상태 |
|---|---|
| `screen.system.dsp.rate-48k` | CamillaDSP의 출력 레이트 48 kHz, 변경 가능 |
| `screen.system.dsp.rate-auto` | CamillaDSP의 출력 레이트 자동, 장치 조회와 48 kHz 대체 안내 |
| `screen.system.dsp.rate-minidsp` | miniDSP의 출력 레이트 96 kHz 고정, 해당 레이트로 계산한 FIR 길이 |
| `screen.export.rate.96k` | 필터 형식별 출력 레이트 96 kHz, REW mdat은 기존 레이트 유지 |
| `screen.export.rate.extra` | 추가 레이트 목록 펼침, 44.1 kHz와 192 kHz 선택 |
| `screen.export.rate.fallback` | 자동 선택에서 32 kHz를 지원하지 않아 48 kHz로 저장, 시스템으로 이동 |
| `screen.calibrate.mimo-budget-96k` | 96 kHz에서 MIMO FIR 예산 초과 |
| `screen.calibrate.mode-fir-over-96k` | 96 kHz에서 채널당 FIR 한도 초과 |

## 13. 검사

| 검사 | 파일 |
|---|---|
| 14px 하한(캡션 13px), 모든 `font-size`가 토큰, `transition: all` 없음, 어두운 테마 두 벌 일치, 밝게·어둡게 같은 토큰 집합, 줄인 움직임에서 시간 0, 구성 요소 CSS에 색 값 없음(토큰 파일과 스킨 파일만 예외) | `styles/tokens.test.ts` |
| 묶인 글꼴 파일이 `manifest.json`과 바이트까지 일치, `fonts.css`가 그 파일만 참조, 실은 글꼴은 모두 스타일시트가 쓰는 것, 전체 6 MiB 이하, 카탈로그의 모든 글자가 Pretendard·Sarasa Mono K에 있고 모든 한글 음절이 Orbit에 있음 | `fonts/fonts.test.ts` |
| 측정한 대비(글자 4.5:1, 테두리·초점·글리프 3:1), 강조색이 상태색과 15° 이상, 중립색의 한 기운, 순흑·순백 없음, 스킨 파일의 어두운 두 벌 일치와 밝게·어둡게 색 토큰 집합 일치, 모든 스킨 × 테마 | `styles/contrast.test.ts` |
| 카탈로그 키와 자리표시자 일치, -세요 지시와 해요체 문장과 느낌표 없음 | `i18n/i18n.test.ts` |
| 레일 상태와 막힌 이유, 주 동작 끄기(막힘, 화면이 끔), 곁 패널 자리, 단축키, 상태 요약, 영어 | `app/AppFrame.test.tsx` |
| 이벤트로 그리는 잡, `job_cancel`, 기록의 원인·다음 행동·자세히 | `app/jobs/JobTray.test.tsx`, `state/jobLedger.test.ts` |
| 숫자 칸 범위·단계·확정 | `ui/NumberField.test.tsx` |
| 타겟 점 한계(10–24000 Hz, ±30 dB, 두 점 이상) | `ui/plot/targetEdit.test.ts` |
| 타겟 점과 XO 선의 한 동작 한 저장(`onCommit`), 점 두 번 누르기, 하한만 있는 RC 대역, `Graph`의 쥔 범위 | `ui/plot/plot.test.tsx` |
| 메뉴의 고름과 상태만 알리는 고름, 라벨 왼쪽 `Select` | `ui/Popover.test.tsx`, `ui/controls.test.tsx` |
| 선 규칙, 색은 역할을 따름, 고정 눈금 | `ui/plot/series.test.ts` |
| 배치도 키보드 선택, 역할 미지정 | `ui/maps/ArrangementMap.test.tsx` |
| 모의 서비스 계약 | `ipc/mock.test.ts` |
| 업데이트 표시가 그 상태에서만 보임, 사용자가 누른 결과만 실패로 보임, 다시 시작 전 확인, 알림은 한 번만 열리고 확인 대화상자를 기다림, 정책 저장, 릴리스 페이지는 `update_open_release`, 고정 id | `app/update/update.test.tsx` |
| 갤러리의 모든 견본이 Chromium에서 오류 없이 그려지고 13px 미만 글자가 없음, 견본마다 PNG(밝게·어둡게, 한국어·영어, 튜토리얼 강조색, Rack·Matrix 스킨) | `scripts/gallery-shots.mjs`, `ci.yml`의 `gallery` 잡 |
| 화면 투어의 모든 장면이 오류 없이 그려지고 13px 미만 글자가 없음, 장면마다 PNG 여섯 장(밝게·어둡게, 한국어·영어, Rack·Matrix 스킨의 어두운 한국어), 장면 표의 형식 | `scripts/screen-tour.mjs`, `ui-gallery.yml`의 `shots` 잡, `gallery/tour/scenes.test.ts` |
