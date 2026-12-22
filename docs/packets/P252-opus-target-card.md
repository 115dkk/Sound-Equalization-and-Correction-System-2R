# P252 (Opus 5.5): 타겟 곡선 카드 (#253)

이슈 #253의 화면 작업입니다. 저장소는 `/home/user/Sound-Equalization-and-Correction-System-2R`이고, 고칠 수 있는 곳은 `apps/secs2r/ui/`(아래에서 뺀 파일 제외)와 `docs/DESIGN.md`뿐입니다. 커밋과 푸시는 하지 마십시오. Claude가 디프를 검토하고 검사를 다시 돌린 뒤 커밋합니다.

먼저 `docs/adr/0065-target-card.md`(이 작업의 결정), `docs/adr/0063-calibrate-settings-layout.md`, `docs/DESIGN.md`, `docs/UI-TERMS.md`, `CLAUDE.md`의 화면 규칙을 읽으십시오.

## 왜 하는가

하만 타겟은 전부터 있었지만, 제보자는 없는 줄 알고 Equalizer APO에 저음 부스트를 손으로 넣고 있었습니다. 타겟을 고르는 곳이 SPL 그래프 위의 작은 버튼(`calibrate.target.menu`) 하나였고, '보정 설정'에는 타겟이라는 말이 없었습니다. 새 프로젝트에서는 그 버튼마저 '타겟: 사용자 지정'이라고 표시됐습니다.

이 작업이 끝나면 '보정 설정'을 훑어보는 사용자가 하만, 플랫, 시네마 가운데 고를 수 있다는 것과, 저음의 양을 직접 바꿀 수 있다는 것을 도움말을 열지 않고도 알아야 합니다.

## 할 일

1. `screens/calibrate/Settings.tsx`에 `TargetSection`을 추가하고 '보정 설정'의 첫 카드로 두십시오. 카드 id는 `target`(`calibrate.settings.target`), 제목은 '타겟 곡선'입니다. 이웃 카드(`ModeSection`)와 같은 부품(`SettingsCard`, `Segmented`, `Button`)을 쓰십시오.
2. 카드 본문은 다음 순서로 두십시오.
   - 프리셋 선택 `calibrate.target.choice`(`Segmented`). 순서는 `view.target.presets`의 순서(기본, 플랫, 하만, 시네마)를 따르고, 지금 타겟이 프리셋이 아니면 '사용자 지정'을 끝에 추가해 고른 상태로 표시하십시오. 사용자 지정은 고르는 값이 아니라 상태이므로, 다른 프리셋을 고른 동안에는 표시하지 않습니다. 누르면 `actions.applyTargetPreset(name)`을 부릅니다.
   - 고른 타겟을 한 줄로 설명하는 힌트. 프리셋마다 성격과 저음·고음의 양을 숫자로 알려야 합니다. 숫자는 카탈로그에 적지 말고 `view.target`의 점에서 읽어 넣으십시오(가장 낮은 점과 가장 높은 점의 dB). 사용자 지정이면 점의 수와 저음·고음의 양을 표시하십시오.
   - 저음과 고음의 양을 직접 바꾸는 방법. SPL 그래프의 타겟 점을 끌면 바뀐다는 안내 한 줄이면 됩니다. SPL 탭이 아니면 그 탭을 여는 동작(`actions.selectTab("spl")`)을 붙이는 것도 좋습니다.
   - '타겟 저장…', '타겟 불러오기…' 버튼(`quiet`). 동작은 그래프 메뉴와 같은 `actions.saveTarget`, `actions.loadTarget`입니다.
   - 프리셋 곡선의 모양을 작은 그림으로 보여 줄지는 직접 그려 보고 정하십시오. 넣는다면 선택 버튼의 이름을 대신하지 말고 힌트 옆에 두고, 색은 `--plot-target`과 `--plot-dash-target` 토큰을 쓰십시오. 세 스킨(기본, Rack, Matrix)에서 모두 맞아야 합니다.
3. 그래프의 타겟 메뉴(`calibrate.target.menu`와 우클릭 메뉴)는 그대로 두되, 프리셋 이름과 순서가 카드와 같은 함수에서 나오게 하십시오. 버튼은 지금 `quiet`라 눈에 띄지 않으니 `secondary`로 바꿔 보고, 도구 줄의 다른 버튼과 어울리는지 확인하십시오.
4. 서비스의 프리셋 목록에 `default`('기본')가 새로 들어옵니다. `view.target.presets`의 첫 항목이고, 새 프로젝트의 `view.target.preset`이 `"default"`입니다. 화면 이름 키 `calibrate.target.preset.default`를 추가하십시오. `screens/calibrate/fixtures.ts`의 `sampleTarget.presets`에도 같은 점(25 Hz +2, 80 Hz +2, 200 Hz 0, 1000 Hz 0, 16000 Hz −2)으로 첫 항목을 추가하십시오. `src/ipc/mock.ts`에 프리셋이 직접 정의되어 있으면 서비스 녹음에서 읽게 바꾸십시오.
5. 문구는 `ko.json`과 `en.json`을 함께 고치십시오. 하십시오체이고, 상태와 라벨은 명사구입니다. em-dash는 쓰지 마십시오. '하만', '플랫', '시네마', '타겟'의 표기는 `docs/UI-TERMS.md`를 따르십시오.
6. 도움말(`help.calibrate.*`)과 튜토리얼에서 타겟을 고르는 곳을 말하는 문장이 있으면 새 카드를 가리키게 하십시오. 튜토리얼의 퀘스트를 새로 만들 필요는 없습니다.
7. 갤러리 견본(`specimens.tsx`)에 카드를 추가하십시오. 기본, 하만, 사용자 지정, 좁은 폭, 세 스킨, 밝게와 어둡게, 한국어와 영어가 있어야 합니다.
8. `docs/DESIGN.md`의 `data-ui` 목록에 새 id를 추가하십시오.

## 지킬 것

- 이미 있는 `data-ui` id의 이름을 바꾸지 마십시오.
- `src/ipc/bindings/`와 `src/ipc/recorded/`는 생성 파일이므로 고치지 마십시오. 서비스 쪽 변경은 Claude가 하고 있습니다. 녹음이 아직 갱신되지 않아 실패하는 시험이 있으면 이름을 보고에 적으십시오.
- 러스트 파일, `screens/connect/`, `features.toml`, `docs/adr/`는 고치지 마십시오.
- UI 글자는 14 px 이상, 채운 기본 동작(primary)은 화면마다 하나입니다. 이 카드에는 primary를 두지 마십시오.
- 시험은 동작을 검사해야 합니다. 새 프로젝트에서 '기본'이 고른 상태인지, '하만'을 누르면 `applyTargetPreset("harman")`이 불리는지, 사용자 지정일 때만 그 항목이 나오는지, 카드가 '보정 설정'의 첫 카드인지 확인하십시오.

## 검사

Node 24를 쓰십시오.

```sh
export PATH=/tmp/claude-0/s/208580066401/scratchpad/node24/node_modules/.bin:$PATH
cd /home/user/Sound-Equalization-and-Correction-System-2R/apps/secs2r/ui
npm run typecheck && npm test
npm run build:gallery && npm run gallery:shots   # 인자와 산출 위치는 scripts/gallery-shots.mjs의 머리말 참고
```

기본 스킨과 Rack, Matrix에서 카드 사진을 찍어 직접 보고, 겹침이나 잘림이 있으면 고친 뒤 보고하십시오. 다른 작업이 같은 컴퓨터에서 cargo를 돌리고 있으니 갤러리는 이 카드의 견본만 골라 찍으십시오. 골라 찍을 수 없으면 그렇게 보고하십시오.

## 보고

바꾼 파일, 정한 것(그림을 넣었는지, 메뉴 버튼을 어떻게 했는지)과 그 까닭, 돌린 검사와 결과(통과와 실패의 수), 사진의 절대 경로, 남은 일을 적으십시오.
