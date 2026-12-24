# 컨볼루션 내보내기의 병렬 변환 (감사 #266 TD-361)

`prepare_convolution`이 경로마다 하는 변환(WAV 바이트와 주파수 응답 CSV)을 `Context::try_map`으로 돌립니다. 13입력 MIMO 설계의 내보내기가 네 스레드에서 4.15초에서 1.61초로, 96 kHz를 더하면 12.19초에서 4.21초로 줄어듭니다.

## 잰 설계

`crates/secs-filters/examples/convolution_perf.rs`의 합성 설계입니다. 메인 13, 서브 4, LFE, RC FIR 2,048탭, 입력마다 FIR 서포트 4개(48 kHz에서 8,000탭)이고, 도달하는 입력·출력 짝은 95개, 짝마다 16,384샘플입니다. 필터 길이는 새 프로젝트의 저지연 모드에 맞췄고 값은 실제 방의 것이 아닙니다.

```sh
cargo build -p secs-filters --release --example convolution_perf
chrt -f 1 target/release/examples/convolution_perf <스레드 수> [추가 레이트]...
```

기계가 쉬고 있으면 `chrt -f 1`은 필요 없습니다.

## 결과

2026-12-22, Intel Xeon 2.10 GHz, 논리 CPU 4개, release 빌드(`ae48d70f`의 작성기). 내보내기 전체(`prepare_convolution`)의 벽시계 시간이고 3회의 중앙값입니다. 다른 빌드가 같은 기계를 쓰고 있어서 실시간 우선순위(`chrt -f 1`)로 재었습니다.

| 추가 레이트 | 1스레드 (s) | 2스레드 (s) | 4스레드 (s) |
|---|---:|---:|---:|
| 없음 | 4.15 | 2.39 | 1.61 |
| 96 kHz | 12.19 | 6.83 | 4.21 |

- 한 스레드의 비용은 순차 코드와 같습니다. 바꾸기 전 빌드의 CPU 시간은 4.82초, 바꾼 뒤 한 스레드는 4.79초였습니다(96 kHz를 더하면 12.22초와 11.76초. 예제가 따로 재는 헤드룸과 렌더 0.7~1.0초를 포함합니다).
- 내보낸 파일은 바꾸기 전 빌드와 모든 스레드 수에서 해시가 같습니다. 스레드 수가 순서와 바이트를 바꾸지 않는 것은 `secs-filters::convolution_files_do_not_depend_on_the_thread_count_td361`이 지킵니다.

## 코드에 남긴 것

- 렌더(48 kHz에서 약 0.2초)와 헤드룸 계산(약 0.5초)은 순차로 둡니다.
- `exact_dtft_cancellable`에는 `#[inline(never)]`가 필요합니다. 이것이 없으면 클로저 안으로 인라인되면서 한 스레드의 CPU 시간이 4.2~4.4초에서 5.4초로 늘었습니다(두 번 번갈아 잰 5회 중앙값).
