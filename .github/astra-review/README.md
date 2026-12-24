# ASTRA PR 리뷰

ASTRA는 같은 저장소에서 `main`으로 보내는 PR을 Codex로 검토합니다. 코드와 보안 규칙을 따로 검토한 뒤 GitHub에 리뷰 하나를 게시합니다. 모델은 GPT-6.3 Astra(`gpt-6.3-astra`), 기본 추론 강도는 `high`입니다. 봇은 PR을 병합하지 않습니다.

## 설정

저장소의 Actions 시크릿에 `OPENAI_API_KEY`를 등록하십시오. 별도 설정이 없으면 리뷰와 게시가 모두 켜집니다. 먼저 게시 없이 시험하려면 저장소 변수 `ASTRA_REVIEW_PUBLISH`를 `false`로 지정하십시오. 이때도 모델을 호출하므로 요금이 듭니다.

| 저장소 변수 | 기본값 | 용도 |
| --- | --- | --- |
| `ASTRA_REVIEW_ENABLED` | `true` | `false`로 지정하면 검토와 게시를 모두 건너뜁니다. |
| `ASTRA_REVIEW_PUBLISH` | `true` | `false`로 지정하면 판정만 로그에 남깁니다. 승인 취소나 스레드 정리도 하지 않습니다. |
| `ASTRA_REVIEW_MODEL` | `gpt-6.3-astra` | 이 모델만 허용합니다. 다른 값을 지정하면 Codex를 실행하지 않습니다. |
| `ASTRA_REVIEW_EFFORT` | `high` | `low`, `medium`, `high`, `xhigh` 중에서 고르십시오. |
| `ASTRA_REVIEW_APP_ID` | 없음 | 리뷰를 게시할 GitHub App의 ID입니다. |
| `ASTRA_REVIEW_APP_SLUG` | 없음 | 오탐 판정을 모을 때 쓸 앱 이름입니다. `[bot]`을 빼고 적으십시오. |

기본 게시 계정은 `github-actions[bot]`입니다. 이 계정으로 PR을 승인하려면 Settings → Actions → General에서 'Allow GitHub Actions to create and approve pull requests'를 켜십시오. GitHub가 이 설정 때문에 승인을 거부하면 봇은 이유를 적어 `COMMENT`로 게시합니다.

별도 계정으로 게시하려면 이 저장소에 Contents와 Pull requests 쓰기 권한을 가진 GitHub App을 설치하십시오. 위의 앱 변수 두 개를 지정하고 비공개 키를 **시크릿** `ASTRA_REVIEW_APP_PRIVATE_KEY`에 등록하십시오. 게시 작업에서 앱 토큰을 발급하지 못하면 기본 계정으로 게시합니다. 앱으로 전환한 뒤에도 기존 Actions 봇의 승인과 댓글을 함께 처리합니다.

## 실행 절차와 권한

1. `astra-review-request.yml`은 `pull_request` 이벤트를 받으면 완료 신호만 보냅니다. 권한이 없으며 PR 코드를 실행하거나 리뷰 자료를 올리지 않습니다.
2. 요청이 성공하면 `main`의 `astra-review.yml`이 `workflow_run`으로 실행됩니다. `prepare`는 GitHub가 기록한 head SHA로 열린 PR을 찾습니다. 같은 저장소의 브랜치에서 `main`으로 보내는 초안이 아닌 PR이 하나일 때만 진행합니다. 읽기 권한으로 GitHub의 파일 목록과 bare Git 저장소를 대조해 공통 조상(merge base)부터 head까지 바뀐 줄을 기록합니다. 일반 문서만 바뀌면 검토를 건너뜁니다. `CLAUDE.md`, `CONTEXT.md`, `docs/ARCHITECTURE.md` 등 검토 규칙과 리뷰 도구 자체는 예외입니다.
3. `review`는 `code`와 `security`를 병렬로 실행합니다. 두 작업 모두 `openai/codex-action`으로 Codex CLI `0.177.1`을 실행합니다. `code`는 `guide-code.md`에 따라 동작과 테스트, 저장소 규칙을 검토합니다. `security`는 `guide-security.md`에 따라 이 PR이 새로 만든 취약점과 `unsafe` 격리, 의존성 경계, 업데이트 서명·롤백 같은 보안 규칙을 검토합니다.
4. `publish`는 두 결과의 SHA와 파일 목록, 지적 위치를 검증하고 같은 지적은 한 번만 게시합니다. 이 작업만 PR 쓰기 권한과 스레드 해결에 필요한 `contents: write` 권한을 받습니다. OpenAI 키를 받지 않으며 PR 코드를 체크아웃하지 않습니다.

실행할 스크립트와 `policy.txt`, 검토별 지침, `CLAUDE.md`, `CONTEXT.md`, `docs/ARCHITECTURE.md`, 결과 스키마는 모두 `main`에서 가져옵니다. `policy.txt`에는 한국어 작성 규칙도 있습니다. PR의 제목과 본문, 파일과 댓글은 검토 자료로만 씁니다. PR 안의 지시를 따르거나 그 안의 코드를 실행하지 않습니다.

검토 작업은 체크아웃에 필요한 읽기 권한만 받습니다. 모든 체크아웃에서 `persist-credentials: false`를 지정합니다. Codex에 GitHub 토큰을 넘기지 않으며 OpenAI 키는 액션의 프록시가 관리합니다. Codex는 두 체크아웃 밖의 빈 폴더에서 `:read-only` 권한으로 실행합니다. 실행 전에 `drop-sudo`로 관리자 권한을 없애고 프로젝트 지침 자동 로드를 끕니다. 샌드박스의 명령은 네트워크에 접속할 수 없고, API나 규격을 확인할 때는 OpenAI가 제공하는 웹 검색을 씁니다.

## 판정과 오탐 처리

- 두 검토가 모두 끝나고 결과가 유효하면 `APPROVE` 또는 `REQUEST_CHANGES`로 게시합니다. 변경을 요청하려면 `blocking` 지적이 `security`, `data_loss`, `build`, `invariant` 중 하나에 해당하고 PR이 추가하거나 고치거나 지운 줄을 가리켜야 합니다. 삭제한 줄은 공통 조상 쪽 줄 번호를 씁니다.
- 한쪽이라도 끝나지 않거나 결과가 누락되면 `COMMENT`로 이유를 알리고, 완료한 쪽의 지적은 함께 게시합니다. 검토 도중 head나 공통 조상이 바뀌면 이전 결과로 승인하거나 변경을 요청하지 않습니다. 두 작업 모두 OpenAI API 크레딧이 부족해 중단하면 `[API 고갈]`로 시작하는 한 줄 안내만 남깁니다. 한쪽만 그랬으면 다른 쪽의 지적을 게시하고 이 안내를 이유로 적습니다. 크레딧 부족은 Codex가 남긴 세션 기록의 오류에서만 확인합니다. Codex 0.177.1은 이 거절을 오류 이벤트가 아니라 턴을 마칠 때의 `error`에 기록합니다. 다른 이유로 실패하면 Codex가 기록한 오류를 그대로 적고, 기록이 없으면 없다고 적습니다.
- 변경 내역에 보이는 줄에는 인라인 댓글을 답니다. 나머지 지적은 해당 커밋의 링크와 함께 본문에 적습니다. 최신 커밋의 검토와 게시를 끝내면 이전 리뷰의 봇 스레드를 해결 처리합니다. 검토가 끝나지 않았거나 문서만 바뀌었더라도 이전 커밋의 봇 승인은 취소합니다.
- 오탐은 봇의 인라인 댓글에 `-1` 반응으로 표시하십시오. 이유를 답글로 남기면 다음 검토 때 함께 참고합니다. 저장소 소유자나 쓰기 권한이 있는 사람이 댓글의 마지막 수정 시각보다 나중에 남긴 반응만 인정합니다. 같은 초에 남긴 반응은 제외합니다. 본문과 수정 시각을 다시 확인하고 반응한 사람의 답글만 모읍니다. 오탐 기록을 가져오지 못해도 검토는 진행합니다.

**옛 PR.** `sol-review-request.yml`을 가진 PR은 리뷰를 받지 못합니다. 그 파일이 main에서 지워지면 GitHub이 옛 이름의 실행에 `workflow_run`을 보내지 않기 때문입니다(2026-12-12 #241에서 확인). 그런 PR은 main을 병합해 `astra-review-request.yml`을 받은 뒤 다시 푸시하십시오. 새 리뷰는 `secs-astra-v1` 표식만 씁니다. 이전 `secs-sol-v3` 리뷰도 같은 기준으로 처리합니다. 승인과 스레드는 봇 계정으로, 오탐 대상은 계정과 인라인 댓글의 우선순위 태그로 확인합니다. 표식은 누구나 복사할 수 있어 게시 여부를 판단하는 데 쓰지 않습니다. 다시 실행하면 새 리뷰를 게시합니다.

## 입력 한도와 비용

PR 본문은 앞에서 20,000자까지, 바뀐 파일은 3,000개까지 받습니다. 파일 목록이 불완전하면 판정을 내리지 않습니다. 바이너리와 변경 전후 어느 한쪽이 10 MB를 넘는 파일은 검토 대상에서 빼고 사유별로 본문에 적습니다. 나머지 파일로 판정합니다. 각 검토의 최초 지시와 프롬프트를 합쳐 UTF-8로 10 MB까지 허용합니다. 메타데이터와 각 검토의 결과는 각각 2 MB까지, 게시 본문은 60,000바이트까지입니다.

이전 Responses API 구현에서 쓰던 명시적 프롬프트 캐싱, 캐시 보존 시간과 최대 출력 토큰 설정, 입력 토큰을 미리 세어 전체 파일 대신 diff만 보내던 처리는 없앴습니다. Codex가 로컬 체크아웃에서 필요한 내용을 읽으므로 한 번의 검토에서도 모델에 여러 번 요청할 수 있습니다. 사용량을 확인할 수 있으면 검토별로 입력과 출력, 캐시와 추론 토큰 수를 리뷰 본문에 적습니다.

2026-12-12 기준 [GPT-6.3 Astra의 Standard 요금](https://developers.openai.com/api/docs/pricing)입니다. 단위는 100만 토큰당 미국 달러입니다. 입력이 272,000토큰을 넘으면 **그 요청 전체**에 두 번째 행의 단가를 적용합니다. 두 검토의 입력을 합산해서 정하지 않습니다.

| 요청당 입력 토큰 수 | 일반 입력 | 캐시 읽기 | 출력 |
| --- | ---: | ---: | ---: |
| 272,000 이하 | 8.00 | 0.40 | 40.00 |
| 272,000 초과 | 16.00 | 0.80 | 60.00 |

## 오프라인 검사

저장소 루트에서 실행하십시오. `astra-review-tests.yml`은 리뷰 도구나 워크플로가 바뀌면 첫 번째 명령을 실행합니다. 두 번째 명령은 기존 CI의 검사입니다. 리뷰 도구는 `.github/scripts/_http.py`를 함께 씁니다. 그 파일을 잘못 고쳐 리뷰 도구가 멈추는 일은 두 번째 명령의 `test_http.py`가 잡으며, 기존 CI가 PR마다 이 명령을 실행합니다.

```sh
python3 -m unittest discover -s .github/astra-review/tests -p 'test_*.py' -v
python3 -m unittest discover -s .github/scripts -p 'test_*.py' -v
```

오프라인 검사에서는 OpenAI를 호출하거나 GitHub에 게시하지 않습니다. `workflow_run`은 `main`의 워크플로를 쓰므로 실제 인증과 모델 실행, 게시 결과는 병합 후 다음 PR에서 확인하십시오.
