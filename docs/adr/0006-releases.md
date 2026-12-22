# 0006. main에 push할 때마다 릴리스하고, 0.x는 사전 출시, 정식 출시는 1.0.0부터

상태: 채택, 2026-10-13. 2026-12-22에 유지보수자의 결정으로 1.0.0을 출시했고, 그 뒤의 규칙을 '1.0.0 뒤'에 추가했습니다.

## 배경

릴리스를 손으로 내면 받아 볼 빌드가 늦고, 잊으면 확인할 빌드가 없습니다. 반면 등가와 화면이 끝나기 전의 빌드가 '정식'으로 보여서는 안 됩니다. 업스트림은 Windows용 폴더째 실행하는 zip만 냅니다.

## 결정

- 버전은 꼬리표 없는 `v<major>.<minor>.<patch>`입니다. major가 0인 동안의 모든 릴리스는 GitHub 사전 출시(prerelease)이고 'latest'를 차지하지 않습니다. 정식 출시는 1.0.0부터이고, 1.0.0은 손으로 올립니다.
- `release.yml`은 main에 push할 때마다 돕니다. 게이트(`.github/scripts/release_gate.py`)는 다음처럼 정합니다.
  - 워크스페이스 버전에 태그가 없으면 그 버전 그대로 릴리스합니다(첫 릴리스, 또는 손으로 올린 버전).
  - 태그가 있고 그 뒤로 출하 파일이 바뀌었으면 버전을 올립니다. 출하 파일을 건드린 커밋 중에 `feat` 제목이나 `BREAKING CHANGE`가 있으면 minor, 아니면 patch입니다. 호환을 깨는 변경도 minor로 올립니다. major는 1.0 앞에서도 뒤에서도 손으로만 올리고, 게이트는 minor와 patch만 고릅니다.
  - 출하 파일이 바뀌지 않았으면 릴리스하지 않습니다.
- 출하 파일은 `crates/`, `apps/`, `bindings/`, `Cargo.toml`, `Cargo.lock`, `rust-toolchain.toml`, `LICENSE`, `UPSTREAM.toml`에서 앱과 패키지에 들어가지 않는 것을 뺀 것입니다. 테스트, 벤치, 예제, 퍼즈, 문서, 화면 단위 테스트, 화면 갤러리와 그 견본·견본 데이터·모의 서비스, `secs-policy`, `secs-oracle`, `secs-engine-testkit`이 빠집니다. 정확한 목록은 `release_gate.py`의 `NOT_SHIPPED`에 있습니다. 업스트림 파이썬 트리는 출하하지 않습니다.
- 버전을 올릴 때 게이트가 `Cargo.toml`과 `Cargo.lock`의 워크스페이스 버전을 고쳐 `chore(release): v<버전>`으로 main에 커밋합니다. 이 push는 저장소 비밀 `RELEASE_DEPLOY_KEY`에 든 쓰기 배포 키로 합니다. main에는 PR이 통과해야 할 검사를 정한 'Required checks' 룰셋이 있고(모든 잡이 필수는 아닙니다. Windows GUI 종단 검사 둘과 `art-reference`를 뺀 이유는 `ci.yml` 머리말에 있습니다), 검사 결과가 없는 bump 커밋은 배포 키 우회로만 들어갈 수 있습니다(GitHub은 개인 저장소 룰셋에 GitHub Actions를 우회 주체로 받지 않습니다). 배포 키 push는 워크플로를 시작하므로 커밋 본문에 `[skip ci]`를 넣어 이 커밋이 release.yml과 ci.yml을 다시 부르지 않게 합니다. 앱의 버전은 `tauri.conf.json`이 아니라 크레이트 버전을 따릅니다. 같은 커밋이 `fuzz/Cargo.lock`에 적힌 이 저장소 크레이트의 판도 맞추고, 라이브러리 판을 올릴 때는 그 크레이트들의 매니페스트도 고칩니다(ADR 0016).
- 릴리스 자산의 이름은 인터페이스이므로 고정합니다(`collect_bundles.py`).
  - Windows: `SECS2R-<버전>-windows-x64-setup.exe`(NSIS, 사용자 단위 설치), `SECS2R-<버전>-windows-x64-portable.zip`(설치 없이 폴더째 실행)
  - macOS: `SECS2R-<버전>-macos-universal.dmg`
  - Linux: `SECS2R-<버전>-linux-x86_64.AppImage`, `SECS2R-<버전>-linux-amd64.deb`(오래된 glibc와 맞도록 Ubuntu 22.04에서 빌드)
  - CLI: `SECS2R-<버전>-windows-x64-cli.zip`, `SECS2R-<버전>-macos-universal-cli.tar.gz`, `SECS2R-<버전>-linux-x86_64-cli.tar.gz`
  - 업데이터: `SECS2R-<버전>-macos-universal.app.tar.gz`와 해당 파일의 `.sig`, Windows `setup.exe`와 Linux `AppImage`·`deb`의 `.sig`, `latest.json`(ADR 0020)
  - 모든 자산의 `SHA256SUMS.txt`
- Windows 릴리스 exe는 GUI 서브시스템이어야 합니다(콘솔 창 없음). 빌드 잡이 PE 헤더로 확인합니다.
- 빌드 잡은 패키징 전에 release 모드로 전체 테스트를 돌립니다. 릴리스 잡은 캐시를 사용하지 않습니다(CodeQL actions/cache-poisoning). 수동 실행의 `pypi_only`와 `nuget_only`는 main의 현재 라이브러리 판에 해당하는 `api-v` 태그에서 PyPI나 NuGet 패키지만 다시 빌드해 게시합니다. main에서만 실행하며 릴리스 게이트는 건너뛰고, 다른 브랜치의 코드는 사용하지 않습니다. 전체 릴리스가 실패하면 그 실행의 실패한 잡을 다시 돌립니다. 그 사이 새 커밋이 같은 버전을 냈으면 `publish_guard.py`가 설치본과 크레이트의 게시를 모두 막습니다. 막지 않으면 옛 빌드가 새 자산을 덮어쓰고, 한번 올리면 바꿀 수 없는 crates.io 판에 옛 소스가 섞입니다. 더 높은 버전이 이미 나왔으면 크레이트의 게시만 막습니다. 남은 크레이트는 그 새 릴리스의 실행이 올립니다.
- 릴리스 본문은 `CHANGELOG.md`의 해당 버전 절이고, 절이 없으면 커밋 제목을 씁니다.
- 자동 업데이트와 업데이트 묶음의 서명은 ADR 0020을 따릅니다. macOS 앱의 코드 서명은 ADR 0041의 자체 서명 인증서를 사용합니다.

### 1.0.0 뒤

- 1.0.0부터는 모든 릴리스가 정식 판입니다. GitHub의 'latest'가 되고, 설치된 앱은 `releases/latest`에서 새 판을 받습니다(ADR 0020). 머지한 변경이 곧바로 정식 사용자에게 가므로, 다듬는 중인 기능은 머지하지 않습니다.
- 2.0.0은 1.0.0처럼 `Cargo.toml`의 판을 손으로 고쳐 올립니다. 기존 `.secs` 프로젝트를 열 수 없게 되거나, 이미 내보낸 설정을 앱이 더는 관리하지 못하게 되는 변경이 그 대상입니다.
- 1.0.0이나 2.0.0처럼 major를 손으로 올리는 PR은 판의 단계를 말하는 문장도 함께 고쳐야 합니다. README의 첫 절과 영어 절, `docs/ARCHITECTURE.md`의 마일스톤 표, `docs/DESIGN.md` 7절의 틀 그림, 고정 `updater` 릴리스의 설명입니다. 사전 출시 여부, 앱에 보이는 판, 릴리스 본문은 major 숫자를 보고 스스로 바뀝니다. `release.yml`은 `updater` 릴리스를 처음 만들 때만 설명을 쓰므로, 설명은 새 major를 게시한 뒤에 `gh release edit updater --notes`로 고쳐야 합니다(감사 #266 TD-376).
- 앱의 판과 crates.io, PyPI, NuGet의 라이브러리 판은 계속 따로 올립니다(ADR 0016). 라이브러리는 0.x이고 호환 약속은 그 판을 따릅니다.
- 사전 출시 판은 더 배포하지 않습니다. 다시 필요해지면 판 표기와 업데이터 주소를 이 ADR에서 먼저 정합니다.

## 결과

- 머지가 곧 릴리스 결정입니다. 문서나 CI만 바꾼 머지는 릴리스를 만들지 않습니다.
- 버전 올리기는 배포 키가 'Required checks' 룰셋을 우회할 수 있어야 성공합니다. 키나 우회 설정을 지우면 bump의 push가 막혀 릴리스가 실패합니다. GitHub은 여기에 github-actions를 우회 주체로 받지 않으므로 키를 다시 등록해야 합니다.
- 작업 브랜치는 머지 전에 main을 받아야 합니다. 버전 줄이 바뀌어 있을 수 있습니다.
- PR마다 CI의 `bundle` 잡이 같은 설치본을 만들어 실행 아티팩트로 남기므로, 릴리스 전에 설치해 볼 수 있습니다.
- CI(`ci.yml`)는 PR에서만 돕니다(2026-10-26 유지보수자 결정). PR의 CI가 main과 합친 결과를 이미 검사했으므로 머지한 커밋을 다시 검사하지 않고, 릴리스 빌드 잡이 패키징 전에 release 모드 테스트를 돌립니다. main의 캐시가 없어 PR마다 첫 CI는 캐시 없이 빌드합니다.
