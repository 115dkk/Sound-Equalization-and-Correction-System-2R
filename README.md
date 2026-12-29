# SECS 2R

<img src="apps/secs2r/icons/128x128@2x.png" alt="SECS 2R 로고" width="112" align="right">

SECS 2R은 스피커 응답을 측정해 방에 맞는 보정 필터를 설계하는 프로그램입니다. 스테레오부터 9.1.6까지, 서브우퍼가 여러 대인 구성까지 다룹니다. 룸 보정 설계 프로그램 [SECS 2](https://github.com/Kim-O-O/Sound-Equalization-and-Correction-System-2)를 러스트 코어와 Tauri 화면으로 다시 만든 포크이며, Windows, macOS, Linux에서 쓸 수 있습니다.

**1.0.0은 첫 정식 판입니다.** 0.0.1부터 0.66까지의 사전 출시판에서 SECS 2의 기능을 모두 옮겼고, 스피커 갤러리 사용자들이 실제 방에서 써 보고 알려 준 문제를 고쳤습니다. 바뀐 점은 [변경 기록](CHANGELOG.md)에 있습니다. 0.39.0 이후의 설치본은 자동 업데이트로 1.0.0을 받고, 그보다 앞선 판이나 포터블 판은 아래에서 새로 받으십시오.

## 할 수 있는 일

화면은 연결·점검, 측정·가져오기, 보정, 내보내기 순서로 되어 있습니다. 처음 쓰는 분은 앱 안의 튜토리얼에서 예시 방으로 전 과정을 연습할 수 있습니다.

- **측정:** 마이크만 있으면 앱이 직접 스윕을 재생하고 녹음합니다. REW Pro의 API로 측정하거나, REW mdat와 Dirac Live 프로젝트(`.liveproject`)의 측정을 가져와도 됩니다.
- **타겟:** 하만, 플랫, 시네마 가운데 고르거나 그래프에서 점을 끌어 직접 만들 수 있습니다.
- **룸 보정(RC):** 메인과 서브를 합친 응답을 타겟에 맞추는 PEQ와 FIR을 설계합니다. 지연은 0 ms부터 200 ms까지 쓰임새에 맞게 고를 수 있습니다.
- **서브 정렬(BA)과 크로스오버:** 여러 서브와 메인의 게인, 지연, 극성을 맞추고, 방에 맞는 크로스오버 주파수를 추천합니다.
- **MIMO:** 한 스피커의 저음을 다른 스피커들이 도와 방에 늦게까지 남는 저음을 줄입니다. 위치 3곳 이상의 측정이 필요합니다.
- **내보내기:** CamillaDSP와 Equalizer APO에 바로 적용하거나, 컨볼루션 IR, 필터 값 텍스트, REW mdat로 저장할 수 있습니다.

## 받는 법

[Releases](https://github.com/115dkk/Sound-Equalization-and-Correction-System-2R/releases)에서 운영체제에 맞는 파일을 받으십시오. 처음이라면 [최신 정식 판](https://github.com/115dkk/Sound-Equalization-and-Correction-System-2R/releases/latest)을 권합니다. `SHA256SUMS.txt`로 받은 파일이 온전한지 확인할 수 있습니다.

| 운영체제 | 파일 | 비고 |
|---|---|---|
| Windows 10/11 (64비트) | `SECS2R-<버전>-windows-x64-setup.exe` | 사용자 계정에만 설치되고 관리자 권한이 필요 없습니다. |
| Windows 10/11 (64비트) | `SECS2R-<버전>-windows-x64-portable.zip` | 설치 없이 압축을 푼 폴더에서 실행합니다. |
| macOS (Apple 실리콘, Intel) | `SECS2R-<버전>-macos-universal.dmg` | 한 파일이 두 종류 Mac에서 모두 돕니다. 앱을 '응용 프로그램' 폴더로 옮긴 뒤 여십시오. dmg 안에서 바로 열면 자동으로 업데이트되지 않습니다. |
| Linux (x86_64) | `SECS2R-<버전>-linux-x86_64.AppImage`, `SECS2R-<버전>-linux-amd64.deb` | AppImage는 필요한 라이브러리를 함께 담고, deb는 WebKitGTK 4.1 패키지를 씁니다. |
| CLI (화면 없이 쓰는 명령줄 도구) | `SECS2R-<버전>-windows-x64-cli.zip`, `SECS2R-<버전>-macos-universal-cli.tar.gz`, `SECS2R-<버전>-linux-x86_64-cli.tar.gz` | 앱과 같은 판의 `secs2r-cli`입니다. Windows 설치본과 포터블 zip에도 `SECS 2R.exe` 옆에 들어 있습니다. |

Windows 설치본에는 코드 서명 인증서가 아직 없습니다. '알 수 없는 게시자' 경고가 뜨면 **추가 정보 → 실행**을 누르세요.

macOS 앱은 프로젝트가 스스로 발급한 인증서 `SECS 2R (self-signed)`로 서명했습니다([ADR 0041](docs/adr/0041-macos-self-signed-certificate.md)). Apple이 공증한 앱은 아니어서, 처음 열면 Apple이 악성 코드 여부를 확인할 수 없다는 경고가 뜹니다. 경고 창을 닫은 뒤 **시스템 설정 → 개인정보 보호 및 보안**에서 **그래도 열기**를 누르고 암호를 넣으세요. macOS 14 이하에서는 앱을 Control 키를 누른 채 클릭하고 **열기**를 골라도 됩니다. 처음 측정할 때 마이크 사용 허락 창이 열리고, 한 번 허락하면 판을 올려도 다시 묻지 않습니다(0.53.0 이하에서 올렸다면 한 번 더 묻습니다).

받은 앱이 프로젝트의 인증서로 서명된 것인지는 이름이 아니라 지문으로 확인하세요. 같은 이름의 인증서는 누구나 만들 수 있기 때문입니다. 터미널에서 아래 명령을 실행해 출력 없이 끝나면 맞는 앱이고, 다른 인증서로 서명된 앱이면 오류가 납니다. 인증서의 공개 절반은 `apps/secs2r/macos/codesign.pem`에 있습니다.

```sh
codesign --verify -R '=certificate root = H"c202de54a24d45771d563d048eb14372157c817c"' "/Applications/SECS 2R.app"
```

엔진을 다른 프로그램에서 부르는 라이브러리는 패키지 저장소에서 받습니다. Rust는 crates.io의 `sound-equalization-and-correction-system-rust-api`, .NET은 NuGet의 `Secs2R`입니다. Python 패키지 `secs2r`는 PyPI와 conda-forge에 있습니다.

```sh
python -m pip install secs2r            # Python 3.9 이상
conda install -c conda-forge secs2r     # Python 3.11 이상
```

## 구걸

정식 출시 기념으로 구걸을 하겠습니다.

SECS 2R은 공짜입니다. 유료 판도 없고, 광고도 없고, 잠가 둔 기능도 없습니다. 그런데 이 가게에는 "공깃밥 크기가 서로 달라요", "반찬이 늦게 나와요", "공깃밥이 김치찌개보다 크다" 같은 주문이 꾸준히 들어오고, 저는 그때마다 밥을 다시 풉니다. 덕분에 방의 소리가 나아졌다면, 주방에 공깃밥 한 그릇만 넣어 주십시오.

**[GitHub Sponsors에서 공깃밥 사 주기](https://github.com/sponsors/115dkk)**

돈이 없으면 몸으로 때워도 됩니다. 아래 것들도 똑같이 반갑습니다.

- 이 저장소에 별(Star)을 눌러 주십시오. 별은 공짜입니다.
- 써 본 방의 구성과 결과를 [이슈](https://github.com/115dkk/Sound-Equalization-and-Correction-System-2R/issues)나 커뮤니티에 남겨 주십시오. 잘된 이야기도, 망한 이야기도 좋습니다.
- 이상하면 측정 파일과 함께 알려 주십시오. CI에는 스피커도 마이크도 방도 없어서, 실제 장비에서 생기는 문제는 여러분이 알려 주셔야 압니다.

구걸을 무시해도 기능은 하나도 줄어들지 않습니다. 다만 주방장이 조금 시무룩해집니다.

## SECS 2와의 관계

SECS 2의 기능을 모두 옮겼습니다. 이식한 업스트림 판은 [`UPSTREAM.toml`](UPSTREAM.toml)에 있고, 앱과 내보낸 파일에도 어느 판을 기준으로 했는지 적혀 있습니다. 업스트림의 계산 방법은 그대로 따르고, 결함은 번호를 붙여 고칩니다. 다르게 동작하는 곳은 [`docs/DEVIATIONS.md`](docs/DEVIATIONS.md)에 모두 있습니다. 크게 다른 점은 다음과 같습니다.

- **운영체제:** SECS 2는 Windows 전용이고, SECS 2R은 Windows, macOS, Linux에서 쓸 수 있습니다.
- **측정:** REW 없이도 측정할 수 있습니다. Windows는 WASAPI, macOS와 Linux는 CoreAudio와 ALSA를 씁니다. Dirac Live 프로젝트도 가져옵니다([형식 문서](docs/DIRAC_LIVEPROJECT.md)).
- **속도:** 같은 컴퓨터에서 모든 계산이 SECS 2보다 빠릅니다([측정 기록](docs/perf/engine.md)). MIMO의 FIR 필터 설계는 NVIDIA GPU로도 계산할 수 있습니다([GPU 계산 안내](docs/GPU.md)).
- **계산 중 취소와 낡은 결과:** 취소하면 계산이 실제로 멈춥니다. 설정을 바꿔도 이전 결과를 지우지 않고 '다시 계산 필요'로 표시합니다.
- **화면:** 자주 쓰는 설정은 카드에, 드물게 쓰는 설정은 '고급'에 있습니다. 한국어와 영어, 밝은 테마와 어두운 테마, 스킨 세 가지를 고를 수 있습니다.

업스트림 파이썬 코드는 `src/`, `tests/`, `tools/`에 고치지 않은 채 남아 있습니다. 이식한 결과가 맞는지 확인하는 기준으로만 쓰고 설치본에는 넣지 않습니다. 업스트림의 README와 변경 기록은 [`docs/upstream/`](docs/upstream)에 있습니다.

## 책임의 한계

SECS 2R은 GPL v3에 따라 **있는 그대로(AS IS)** 제공되며 어떤 보증도 하지 않습니다(`LICENSE` 15, 16조). 스피커와 앰프 같은 장비 손상, 청력 손상, 데이터 손실, 측정과 보정 결과의 오류를 포함해, 쓰거나 쓰지 못해 생긴 문제에 대해 개발자와 기여자는 책임지지 않습니다.

- 측정 전에는 앰프 볼륨을 낮게 두고 시작하세요. 스윕 신호가 트위터와 귀를 상하게 할 수 있습니다.
- 만든 필터를 DSP에 올린 뒤에는 작은 소리로 먼저 들어 보세요.

## 소스에서 빌드

필요한 것은 [rustup](https://rustup.rs)(툴체인은 `rust-toolchain.toml`이 정함), Node.js 24, 그리고 Linux에서는 Tauri용 패키지입니다.

```sh
# Linux (Ubuntu): Tauri와 ALSA 패키지
sudo apt-get install libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libsoup-3.0-dev libasound2-dev patchelf

cargo test --workspace                       # 러스트 테스트와 정책 게이트
cd apps/secs2r/ui && npm ci && npm test      # 화면 의존성과 테스트
cd .. && node ui/node_modules/@tauri-apps/cli/tauri.js dev     # 개발 모드로 실행
node ui/node_modules/@tauri-apps/cli/tauri.js build            # 설치본 만들기
```

화면 없이 쓰는 CLI는 `cargo run -p secs2r-cli -- --help`로 볼 수 있습니다. 구조는 [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md), 결정의 근거는 [`docs/adr/`](docs/adr)에 있습니다.

## 라이선스

SECS 2R 앱은 업스트림을 따라 **GNU General Public License v3**(GPL-3.0-only)입니다. 전문은 [`LICENSE`](LICENSE)에 있습니다.

crates.io에 올리는 크레이트 16개(공개 API 크레이트 `sound-equalization-and-correction-system-rust-api`와 그것이 의존하는 `secs-*` 크레이트), PyPI 패키지 `secs2r`, NuGet 패키지 `Secs2R`는 **GNU Affero General Public License v3**(AGPL-3.0-only)입니다. 전문은 [`LICENSE-AGPL`](LICENSE-AGPL)에 있습니다. 업스트림 저작자 KIM-O-O(스피커 갤러리 김ㅇㅇ)께서 이 재라이선스를 허락해 주셨습니다(2026-10-30, [허가 글](docs/licensing/SECS2-AGPL-PERMISSION.md), [ADR 0023](docs/adr/0023-agpl-for-published-crates.md)). 이 크레이트나 패키지를 고쳐 네트워크 서비스로 제공하면 그 서비스의 사용자에게 수정한 소스를 제공해야 합니다. 다른 저장소에서 가져온 코드와 그 라이선스는 [`docs/THIRD_PARTY.md`](docs/THIRD_PARTY.md)에 있습니다.

## 도움 주신 분들

SECS 2는 한국 오디오 커뮤니티 스피커 갤러리의 Sound Equalization and Correction System 프로젝트에서 시작한 시스템이고, 그 소스를 GPL v3로 공개해 주신 덕분에 이 포크가 있습니다. 업스트림 저작자와 스피커 갤러리 여러분께 감사드립니다.

---

## English

SECS 2R measures your speakers and designs correction filters for your room, from stereo to 9.1.6 with several subwoofers. It is a fork of [SECS 2](https://github.com/Kim-O-O/Sound-Equalization-and-Correction-System-2), rewritten with a Rust core and a Tauri user interface, and runs on Windows, macOS and Linux.

**1.0.0 is the first official release.** Every SECS 2 feature has been ported; deliberate differences are listed in [`docs/DEVIATIONS.md`](docs/DEVIATIONS.md). Installed copies from 0.39.0 on update themselves to 1.0.0; older and portable copies need a download.

- **Measure** with the app itself and a microphone, through REW Pro's API, or import REW mdat files and Dirac Live projects (`.liveproject`).
- **Choose a target**: Harman, flat, cinema, or your own curve, drawn on the graph.
- **Correct**: room correction (RC) with PEQ and FIR, bass alignment (BA) for several subs, crossover recommendations, and MIMO correction that shortens late bass.
- **Export** to CamillaDSP and Equalizer APO (or apply directly), convolution impulse responses, filter values as text, and REW mdat.

Download the installer for your system from the [latest release](https://github.com/115dkk/Sound-Equalization-and-Correction-System-2R/releases/latest). The interface is available in English and Korean; most documents are in Korean.

### Begging

It is free: no paid edition, no ads, no locked features. If it made your room sound better, please [buy the kitchen a bowl of rice on GitHub Sponsors](https://github.com/sponsors/115dkk). No money? A star, a report of how it went in your room, or a bug report with your measurement files is just as welcome.

### License

The app is GPL-3.0-only. The 16 crates published to crates.io, the PyPI package and the NuGet package are AGPL-3.0-only, relicensed with the upstream author's permission ([ADR 0023](docs/adr/0023-agpl-for-published-crates.md)). The Python package installs with `python -m pip install secs2r` or `conda install -c conda-forge secs2r` (conda-forge builds need Python 3.11 or newer). Pull requests and issues are welcome in English too.
