# P239 (Daybreak): one channel rule for both audio transports (A43)

Worktree `E:\wt\a26-step3` (branch `fix/audit-2026-12-audio`; P237 and P238
are committed there). Set `CARGO_TARGET_DIR=C:\cargo-target\a26-step3`,
`CARGO_INCREMENTAL=0`, `CARGO_PROFILE_DEV_DEBUG=0` and
`CARGO_PROFILE_TEST_DEBUG=0` for every cargo command. Do not commit, do not
push. Run every command in the foreground and end your turn only after the
report.

Allowed files: `crates\secs-sys\src\wasapi.rs`, `crates\secs-sys\src\cpal.rs`,
`crates\secs-sys\src\lib.rs`, a new `crates\secs-sys\src\channels.rs`, and
`crates\secs-audio\src\audio.rs` (doc comments only, no code change). Nothing
else. `secs-sys` keeps its unsafe budget (no new `unsafe`).

## Why (2026-12 architecture review, A43)

Both transports apply the same channel rule, each in its own code:

- `wasapi.rs` (always built): `validate_spec` (about line 49),
  `validate_shared_channels` (63), `validate_frame_aligned` (84), and the
  byte-level copies `widen_float32` (96: caller frames into the first device
  channels, the rest zeroed) and `narrow_float32` (128: the first caller
  channels of each device frame).
- `cpal.rs` (macOS and Linux only): `validate` (64), `aligned` (73), and
  inside the real-time `render` callback (about 504-546) the same
  "first channels, rest silent" copy with a clamp and a sample-format
  conversion.

The rule itself is written down nowhere a caller of `secs_audio::AudioBackend`
would read it (`crates\secs-audio\src\audio.rs`, about lines 164-209).

The two transports must not become one: WASAPI shared mode lets Windows
convert (`autoconvert`, ADR 0005), CPAL never resamples; WASAPI detects a
stall from sample progress and keeps a `VecDeque` with a backlog limit, CPAL
from callback arrival with fixed packets. Those stay where they are.

## What to do (a refactor: behaviour stays)

1. **`channels.rs`**, a private, OS-independent module of `secs-sys` built on
   every platform (like `wasapi.rs`'s shared code), with `pub(crate)` items:
   - `validate_spec(spec: StreamSpec) -> Result<(), AudioError>`: rate and
     channel count above zero.
   - `frame_aligned(len: usize, channels: u16) -> Result<(), AudioError>`.
   - `fits_device(requested: u16, device: u16) -> Result<(), AudioError>`:
     the request may not be wider than the device.
   - one generic frame copy for each direction that the three copies above
     use, for example
     `widen_frames<T: Copy>(source: &[f32], target: &mut [T], caller: usize, device: usize, silence: T, convert: impl Fn(f32) -> T)`
     and its capture counterpart. It must not allocate and must not block,
     because CPAL calls it from the audio callback. `widen_float32` and
     `narrow_float32` keep their byte layout (little-endian f32 bytes, bit for
     bit); if the generic copy cannot express the byte view without a cost
     in the hot path, keep their loops and share only the checks, and say so.
   - Error messages: use the WASAPI wording (it names the numbers); CPAL's
     shorter texts change to it. Error variants stay `UnsupportedFormat`.
   Both `wasapi.rs` and `cpal.rs` use these; delete their copies.
2. **Move the existing unit tests** of the moved checks and copies
   (`widening_preserves_frame_order_and_zeroes_unused_channels`,
   `narrowing_selects_first_channels_without_mixing_frames`,
   `equal_channel_counts_copy_transport_bits`,
   `channel_copy_rejects_partial_frames_and_mismatched_lengths`,
   `shared_mode_rejects_more_channels_than_mix_format`,
   `dst_length_must_be_frame_aligned`) next to the code they test if they
   test only moved code; keep their names. CPAL's render still converts and
   clamps exactly as now.
3. **Document the contract** on `secs_audio::AudioBackend`, `OutputSession`
   and `InputSession` in `audio.rs` (doc comments only): buffers are
   interleaved f32 frames of `StreamSpec::channels`; the transport carries
   those channels on the device's first channels in order and leaves the
   other device channels silent (output) or unread (input); it never mixes
   channels; whether the rate is converted depends on the transport and the
   share mode (Windows shared mode converts, see ADR 0005; CPAL does not).
   State only what both transports do today.

## Verify (foreground)

```
cargo fmt --all -- --check
cargo clippy -p secs-sys -p secs-audio --all-targets --locked -- -D warnings
cargo clippy -p secs-sys --all-targets --locked --target x86_64-pc-windows-msvc -- -D warnings
cargo test -p secs-sys -p secs-audio --all-targets --locked
cargo test -p secs-policy --locked
RUSTDOCFLAGS="-D warnings" cargo doc -p secs-sys -p secs-audio --no-deps --document-private-items --locked
```

`cpal.rs` is not built on Windows. Also check it compiles for Linux in WSL
Debian (`wsl -d Debian -- bash -lc '...'`): copy nothing, run
`cargo check -p secs-sys --all-targets --locked` from `/mnt/e/wt/a26-step3`
with `CARGO_TARGET_DIR=/root/cargo-target/a26-step3`. If WSL is not
available, say so in the report instead of skipping silently.

Record the per-binary test counts before and after; they must match.

## Report

- Files changed; the `channels.rs` items as written.
- Whether `widen_float32` and `narrow_float32` use the generic copy or only
  the shared checks, and why.
- Baseline and final counts; the WSL check output.
- Every error message whose text changed.
