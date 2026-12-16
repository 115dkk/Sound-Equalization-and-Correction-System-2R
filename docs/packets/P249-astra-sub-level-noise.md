# P249 (ASTRA): the subwoofer level check plays band noise, not one tone (#236)

Worktree `E:\wt\sublevel` (branch `fix/sub-level-check`, cut from main at
`v0.63.0`). Every cargo command runs in the foreground with

```
CARGO_TARGET_DIR=C:\cargo-target\sublevel
CARGO_INCREMENTAL=0
CARGO_PROFILE_DEV_DEBUG=0
CARGO_PROFILE_TEST_DEBUG=0
```

Test the crates you touch (`cargo test -p secs-audio --locked`,
`cargo test -p secs-service --locked`), never `--workspace`. Node 24:
`npm ci` once in `apps\secs2r\ui`. One local commit at the end, explicit
paths, no push. Title:
`fix: 서브우퍼 레벨 점검을 30~80 Hz 대역 노이즈로 바꿈 (#236)`. End the message
with `Co-Authored-By: Claude Mythos 5.2 <noreply@anthropic.com>`.

Do **not** edit `CHANGELOG.md` or `docs\DEVIATIONS.md` (another branch edits
them at the same time); put the text for both in your report instead.

## The defect (issue #236, reported 2026-12-10 on 0.61.2)

In the level check a user's two subwoofers read −21.2 dBFS and −32.9 dBFS
(the second marked 'low'), while REW's level check read 69 dB and 71 dB SPL
for the same two subs. The subs were not 11.7 dB apart.

Cause: `crates\secs-service\src\measure\native.rs` (`level_io`) gives every
role that starts with `SW` `LevelSignal::SubSine { frequency: 50.0 }`
(ported from upstream, which plays a 50 Hz sine on subs). A single steady
tone measures the room's standing-wave pattern at 50 Hz at the microphone,
not the speaker's level: one sub sits in a null, the other on a peak. REW
uses band noise for this reason.

## Decision (made; do not reopen)

- Subwoofers play **pink noise limited to 30 to 80 Hz** (1/f power inside
  the band, nothing outside), built deterministically like the existing
  `LevelSignal::Pink` (fixed seed, spectrum then `irfft`), RMS equal to the
  requested level. Add it to `secs-audio` as a new `LevelSignal` variant
  (for example `SubNoise`, with the band as constants in `level.rs`); keep
  `SubSine` in the enum so the crate's API only grows.
- The service uses the new signal for subs in `level_io`. Nothing else in
  the level check changes: duration, target window (−30…−15 dBFS), the
  analysis of the captured input, clipping detection, SPL.
- Crest factor: the signal must be accepted (`level_signal` refuses a burst
  whose peak exceeds full scale) at every output level at which today's
  `Pink` signal of the same duration and sample rates (44.1, 48, 96, 192
  kHz) is accepted. If plain random phases make it peakier than `Pink`,
  choose the phases to lower the crest (for example Schroeder phases) while
  staying deterministic. Report the crest factor of `Pink` and of the new
  signal at 48 kHz, 2.5 s.

## Tests

`crates\secs-audio` (existing files `tests\level_calibration.rs` and the
tests named in `features.toml` under `measure.level_check`):

1. The new signal: RMS equals the requested level; at least 99 % of its
   power lies in 30 to 80 Hz; deterministic (two calls equal); accepted
   wherever `Pink` is accepted (the crest rule above).
2. A regression for #236 with the simulated room (`sim_room.rs`; read how
   `level_check_uses_simulated_capture_and_calibration` drives it): two
   capture paths of equal broadband gain, one with a deep narrow notch at
   50 Hz (at least 15 dB) and one without. With the 50 Hz sine their
   reported `input_dbfs` differ by more than 10 dB; with the new signal by
   less than 2 dB. If the simulator cannot shape a response, apply the
   notch to the generated samples in the test and analyse with
   `analyse_level`, and say so in the report.

`crates\secs-service`: the level request for a role starting with `SW`
carries the new signal, and other roles still carry `Pink` (test at the
level where `level_io`'s result is visible; if it is private, a unit test in
the same module).

Register the new tests in `features.toml` under `measure.level_check` and
update its note.

## Screen text (both catalogues, keys unchanged)

`apps\secs2r\ui\src\i18n\ko.json` and `en.json`:

| key | ko | en |
|---|---|---|
| `connect.level.description` | 채널마다 소리를 내어 마이크 입력이 −30…−15 dBFS 안에 드는지 확인합니다. 서브우퍼는 30~80 Hz 대역 노이즈, 나머지는 핑크 노이즈를 2.5초 냅니다. | Plays each channel and checks that the mic input lands within −30…−15 dBFS. Subwoofers play 30–80 Hz band noise and the other speakers pink noise, for 2.5 s. |
| `connect.level.sub_tone` | 30~80 Hz | 30–80 Hz |
| `help.connect.steps.7.see` | 2.5초 동안 소리가 납니다. 서브는 30~80 Hz 대역 노이즈, 나머지는 핑크 노이즈입니다. 미터가 적정 구간(−30…−15 dBFS)에 들어와야 합니다. | It plays for 2.5 s: 30–80 Hz band noise on subs, pink noise on the others. The meter should land in the recommended range (−30…−15 dBFS). |
| `help.connect.real.4` | 레벨 점검은 핑크 노이즈를, 서브에서는 30~80 Hz 대역 노이즈를 냅니다. 방이 조용해야 값이 흔들리지 않습니다. | The level check plays pink noise, and 30–80 Hz band noise on subs. Keep the room quiet so the values stay steady. |

Search both catalogues and the UI sources for any other '50 Hz' or 'sine'
that describes the level check and fix it the same way; list what you
found. If the catalogues have a font-subset or key-sync gate
(`npm test` covers it), keep it green. No markup or style change. Update
the matching rows of `docs\M5-reach.md` (the level-check row says '서브 50 Hz
사인'). Leave `docs\M5-inventory.md` alone (it describes upstream).

If the IPC recorded answers or bindings mention the tone, regenerate them
with the tests that own them; do not hand-edit.

## Gates

```
cargo fmt --all -- --check
cargo clippy -p secs-audio -p secs-service --all-targets --locked -- -D warnings
cargo test -p secs-audio --locked
cargo test -p secs-service --locked
(cd apps\secs2r\ui && npm run typecheck && npm test && npm run build)
```

## Report

Commit hash; files changed; the gates' final lines; crest factors (Pink,
new signal) and the highest accepted level of each at 48 kHz; the
regression test's numbers (sine difference, noise difference); every other
'50 Hz'/'sine' mention you found and what you did; text for
`CHANGELOG.md` (one entry under 고친 것 for 0.63.1, Korean 합니다 style, what
the user notices: 서브우퍼 레벨 점검 값이 방의 정재파에 따라 서브마다 크게
달라지던 문제) and for a `docs\DEVIATIONS.md` row (upstream plays a 50 Hz
sine on subs; SECS 2R plays 30 to 80 Hz pink noise; the test names);
anything you could not satisfy or were unsure of.
