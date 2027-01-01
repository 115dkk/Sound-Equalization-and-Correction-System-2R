# SECS 2R

> English · [한국어](README.ko.md) · [Русский](README.ru.md)

<img src="apps/secs2r/icons/128x128@2x.png" alt="SECS 2R logo" width="112" align="right">

SECS 2R measures your speakers and designs correction filters suited to your room, from stereo up to 9.1.6, including setups with several subwoofers. It is a fork of the room correction design program [SECS 2](https://github.com/Kim-O-O/Sound-Equalization-and-Correction-System-2), rebuilt with a Rust core and a Tauri interface, and runs on Windows, macOS and Linux.

**1.0.0 is the first official release.** The pre-releases from 0.0.1 through 0.66 ported every SECS 2 feature and fixed problems that Speaker Gallery users found by using it in real rooms. See the [changelog](CHANGELOG.md) for what changed. Installed copies from 0.39.0 on receive 1.0.0 through automatic updates; earlier and portable copies should download a fresh build below.

## What it can do

The screens follow the order of connect and check, measure and import, correct, export. First-time users can practice the whole process on a sample room in the in-app tutorial.

- **Measure:** a microphone is all it takes — the app plays and records the sweeps itself. You can also measure through REW Pro's API, or import measurements from REW mdat files and Dirac Live projects (`.liveproject`).
- **Target:** pick Harman, flat or cinema, or draw your own curve by dragging points on the graph.
- **Room correction (RC):** designs PEQ and FIR that bring the combined response of the mains and subs to the target. Delays can be chosen for the use at hand, from 0 ms to 200 ms.
- **Bass alignment (BA) and crossover:** matches the gain, delay and polarity of several subs and mains, and recommends a crossover frequency that fits the room.
- **MIMO:** other speakers help one speaker's bass, cutting the bass that lingers late in the room. Needs measurements at three or more positions.
- **Export:** apply straight to CamillaDSP and Equalizer APO, or save as convolution impulse responses, filter values as text, and REW mdat.

## Getting it

Download the file for your system from [Releases](https://github.com/115dkk/Sound-Equalization-and-Correction-System-2R/releases). For a first try, the [latest official release](https://github.com/115dkk/Sound-Equalization-and-Correction-System-2R/releases/latest) is recommended. `SHA256SUMS.txt` lets you check that a download is intact.

| System | File | Notes |
|---|---|---|
| Windows 10/11 (64-bit) | `SECS2R-<version>-windows-x64-setup.exe` | Installs for the current user only; no administrator rights needed. |
| Windows 10/11 (64-bit) | `SECS2R-<version>-windows-x64-portable.zip` | Runs from the unpacked folder without installing. |
| macOS (Apple silicon, Intel) | `SECS2R-<version>-macos-universal.dmg` | One file runs on both kinds of Mac. Move the app to the Applications folder before opening it; opened inside the dmg, it does not update itself. |
| Linux (x86_64) | `SECS2R-<version>-linux-x86_64.AppImage`, `SECS2R-<version>-linux-amd64.deb` | The AppImage carries the libraries it needs; the deb uses the WebKitGTK 4.1 package. |
| CLI (the command-line tool without a screen) | `SECS2R-<version>-windows-x64-cli.zip`, `SECS2R-<version>-macos-universal-cli.tar.gz`, `SECS2R-<version>-linux-x86_64-cli.tar.gz` | The `secs2r-cli` of the same version as the app. The Windows installer and portable zip also carry it next to `SECS 2R.exe`. |

The Windows installer does not have a code signing certificate yet. If an "unknown publisher" warning appears, press **More info → Run**.

The macOS app is signed with the project's own certificate `SECS 2R (self-signed)` ([ADR 0041](docs/adr/0041-macos-self-signed-certificate.md)). It is not notarized by Apple, so the first opening shows a warning that Apple cannot check the app for malicious code. Close the warning, then press **Open Anyway** under **System Settings → Privacy & Security** and enter your password. On macOS 14 or older you can instead Control-click the app and pick **Open**. The first measurement opens a microphone permission dialog; once granted, a version upgrade will not ask again (upgrading from 0.53.0 or older asks once more).

Check that a downloaded app is signed with the project's certificate by its fingerprint, not its name, since anyone can make a certificate of the same name. Run the command below in a terminal; if it ends without output the app is right, and an app signed with another certificate raises an error. The public half of the certificate is in `apps/secs2r/macos/codesign.pem`.

```sh
codesign --verify -R '=certificate root = H"c202de54a24d45771d563d048eb14372157c817c"' "/Applications/SECS 2R.app"
```

Libraries that call the engine from other programs come from package repositories. For Rust, the crate `sound-equalization-and-correction-system-rust-api` on crates.io; for .NET, the package `Secs2R` on NuGet. The Python package `secs2r` is on PyPI and conda-forge.

```sh
python -m pip install secs2r            # Python 3.9 or newer
conda install -c conda-forge secs2r     # Python 3.11 or newer
```

## Begging

To mark the official release, I will beg.

SECS 2R is free. There is no paid edition, no ads, and no locked features. Still, this kitchen keeps taking orders like "the rice bowls are different sizes", "the side dishes are late", "the rice bowl is bigger than the kimchi stew", and every time I cook the rice again. So if your room sounds better for it, please put one bowl of rice in the kitchen.

**[Buy the kitchen a bowl of rice on GitHub Sponsors](https://github.com/sponsors/115dkk)**

If you have no money, sweat works too. These are just as welcome:

- Press the star on this repository. Stars are free.
- Leave the layout and results of the room you tried in the [issues](https://github.com/115dkk/Sound-Equalization-and-Correction-System-2R/issues) or your community. Stories of success and of failure are both good.
- If something is strange, tell us with the measurement files. CI has no speakers, no microphone and no room, so problems that happen on real hardware only reach us through you.

Ignoring the begging does not take away a single feature. The cook just sulks a little.

## Relation to SECS 2

Every SECS 2 feature has been ported. The upstream version ported is in [`UPSTREAM.toml`](UPSTREAM.toml), and the version the app and the exported files are based on is written there too. The upstream calculation methods are followed as they are, and defects are fixed with a number. Every place that behaves differently is in [`docs/DEVIATIONS.md`](docs/DEVIATIONS.md). The big differences:

- **Systems:** SECS 2 is Windows only; SECS 2R runs on Windows, macOS and Linux.
- **Measuring:** you can measure without REW. Windows uses WASAPI; macOS and Linux use CoreAudio and ALSA. Dirac Live projects import too ([format document](docs/DIRAC_LIVEPROJECT.md)).
- **Speed:** on the same computer every calculation is faster than SECS 2 ([timing records](docs/perf/engine.md)). MIMO's FIR filter design can also run on an NVIDIA GPU ([GPU computing guide](docs/GPU.md)).
- **Cancelling and stale results:** a cancellation actually stops the calculation. Changing a setting does not erase the previous results but marks them as "recalculation needed".
- **Screen:** the settings used often are on the cards, the rare ones live under "Advanced". The interface comes in Korean, English and Russian, with light and dark themes and three skins.

The upstream Python code stays untouched in `src/`, `tests/` and `tools/`. It serves only as the standard for checking that the port is right, and it does not go into the installers. The upstream README and changelog are in [`docs/upstream/`](docs/upstream).

## Limits of responsibility

SECS 2R is given **AS IS** under GPL v3, with no warranty of any kind (`LICENSE` sections 15 and 16). The developer and contributors are not responsible for problems that come from using it or being unable to, including damage to equipment such as speakers and amps, hearing damage, data loss, and errors in measurement and correction results.

- Start with the amp volume low before measuring. A sweep can hurt tweeters and ears.
- After the filters you made are loaded into the DSP, listen first at a small volume.

## Building from source

You need [rustup](https://rustup.rs) (the toolchain is fixed by `rust-toolchain.toml`), Node.js 24, and on Linux the Tauri packages.

```sh
# Linux (Ubuntu): Tauri and ALSA packages
sudo apt-get install libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libsoup-3.0-dev libasound2-dev patchelf

cargo test --workspace                       # Rust tests and policy gates
cd apps/secs2r/ui && npm ci && npm test      # screen dependencies and tests
cd .. && node ui/node_modules/@tauri-apps/cli/tauri.js dev     # run in development mode
node ui/node_modules/@tauri-apps/cli/tauri.js build            # make an installer
```

The screen-less CLI can be tried with `cargo run -p secs2r-cli -- --help`. The structure is in [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md), the grounds for decisions in [`docs/adr/`](docs/adr).

## License

The SECS 2R app is, like the upstream, **GNU General Public License v3** (GPL-3.0-only). The full text is in [`LICENSE`](LICENSE).

The 16 crates published to crates.io (the public API crate `sound-equalization-and-correction-system-rust-api` and the `secs-*` crates it depends on), the PyPI package `secs2r` and the NuGet package `Secs2R` are **GNU Affero General Public License v3** (AGPL-3.0-only). The full text is in [`LICENSE-AGPL`](LICENSE-AGPL). The upstream author KIM-O-O (김ㅇㅇ of Speaker Gallery) permitted this relicensing (2026-10-30, [permission note](docs/licensing/SECS2-AGPL-PERMISSION.md), [ADR 0023](docs/adr/0023-agpl-for-published-crates.md)). If you change these crates or packages and offer them as a network service, you must give the users of that service the source of your changes. Code brought in from other repositories and its licenses are in [`docs/THIRD_PARTY.md`](docs/THIRD_PARTY.md).

## Thanks

SECS 2 began in the Korean audio community Speaker Gallery as the Sound Equalization and Correction System project, and this fork exists because its source was released under GPL v3. Thanks to the upstream author and to the people of Speaker Gallery.
