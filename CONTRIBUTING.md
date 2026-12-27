# Contributing

## Setup

Install Rust via rustup. The tests run on your computer and need nothing else. Then:

```sh
git config user.email "ID+username@users.noreply.github.com"
```

Find your noreply address under GitHub → Settings → Emails. Use only that address in commits.

Building firmware also needs:

- nRF52840 boards: nothing extra, rustup installs the target. `cargo xtask build` makes the `.uf2` and `-dfu-ota.zip` itself.
- Heltec ESP32-S3 boards: the Xtensa toolchain from [espup](https://github.com/esp-rs/espup) and `espflash`. CI pins their versions in `.github/workflows/build-images.yml`.

## Workflow

1. Every change starts from an issue. Split large work into sub-issues.
2. Branch from `develop`, keep the change focused on one issue.
3. Write tests first or alongside. Every behaviour needs an automated test; use the simulated mesh for anything that involves more than one node.
4. Run the tests, Clippy and rustfmt before opening a PR; CI runs the tests again and compiles every board. A PR that changes only documents or the web pages skips the Rust tests, and the comparisons on the simulated mesh run only when it changes the firmware, the protocol or the simulator.
5. Open a PR into `develop` with a conventional title. PRs are squash-merged, so the title becomes the commit.

## Tasks

| Command | Purpose |
| --- | --- |
| `cargo test --locked` | All tests |
| `cargo test --locked --features mqtt` | All tests, with MQTT reporting |
| `cargo test --locked -p terp-repeater --test mesh` | Simulated mesh only |
| `cargo clippy --locked --all-targets` | Lint; add no new warnings |
| `rustfmt --edition 2024 <files>` | Format the files you changed |
| `cargo xtask build solar-p1` | Firmware for an nRF52840 board in `dist`: `.elf`, `.uf2` and `-dfu-ota.zip`; also `rak4631`, `xiao-nrf52840` and `heltec-t096` |
| `cargo xtask build heltec-v3` | Firmware for a Heltec board in `dist`; also `heltec-v4` and `heltec-wsl3`. Needs the `esp` toolchain and `espflash` |
| `cargo xtask build <board> --profile uk.conf` | The same with a profile from `profiles/` |
| `cargo xtask emulate dist/terp-rak4631-*.uf2` | Runs that file on an emulated board and checks it, in about 15 seconds; also for `solar-p1`. Needs [Renode](https://github.com/renode/renode/releases) 1.17.1, at `RENODE` when it isn't in the path, and a C++ compiler |
| `cargo xtask app` | The desktop app for this system as one file in `dist` |
| `cargo xtask licences` | The licence texts of what is in the firmware, as `terp-licences.txt` in `dist` |
| `cargo xtask` | Every other task |
| `node --test tools/*.test.mjs` | Tests of the web pages; they make their images with `cargo xtask`, and need `unzip` |
| `cd crates/terp-cli && cargo test --locked` | Tests of `terp`, which has its own workspace |
| `cd crates/terp-desktop && cargo test --locked` | Tests of the desktop app, also its own workspace |

## Simulated mesh

`crates/terp-repeater/tests/mesh/` runs complete repeaters on a simulated radio channel and clock. To watch the runs, write `target/mesh.html` and open it in a browser:

```sh
cargo test -p terp-repeater --test mesh -- --ignored write_viewer
```

`cargo xtask compare-official play` writes the page with the official firmware next to ours, and needs git and a C++ compiler. It also writes `tools/mesh-runs.json`, which the same page plays on the website; the workflow that updates the performance chart commits it, so don't commit it by hand. Every pull request that touches the Rust tests links that page in a comment; the results below it appear only when the firmware, protocol or simulator changed.

To see what a change does to the mesh, compare your working tree with `develop` or another commit:

```sh
cargo xtask compare-mesh develop
```

It runs the same meshes 200 times on both and prints a table. Pull requests get the same table in that comment. Bold differences are unlikely to be chance:

- **Delivered:** share of the repeaters that got each message, or of the replies that reached whoever asked.
- **Time to cross:** from sending a message until the last delivery.
- **Collisions:** receptions lost because transmissions overlapped.
- **Airtime:** total time the repeaters spent sending.

To compare with the official MeshCore repeater, run the script below or the Compare With Official Firmware workflow. It downloads a pinned version and builds it unchanged, so it needs git, curl and a C++ compiler:

```sh
cargo xtask compare-official
```

The chart in the README, `docs/src/performance.svg`, and its table, `docs/src/performance.md`, update themselves: after a merge into `develop` that changes the firmware, protocol or simulator, a workflow measures them and commits them if they changed. Don't edit them by hand. A pull request shows the new numbers and the change in its comment. To write both files yourself:

```sh
cargo xtask compare-official chart
```

Everything else is updated by hand when the results change: the other tables in `docs/src/simulated-mesh.md`, of which `cargo xtask compare-official capacity` measures the highest message rate, and the numbers in the text there and in the README. The animation there is `target/mesh.svg`, written together with the playback page; copy it to `docs/src/mesh.svg`.

### Documentation

The pages are in `docs/src/`; the settings page is `CONFIG.md`. With [mdBook](https://rust-lang.github.io/mdBook/) installed, `mdbook serve docs --open` shows them while you write. A test fails when a setting is not in `CONFIG.md` or a link between pages is broken.

The simulation does not model noise, varying signal strength, the capture effect, storage or the hardware watchdog, and it counts every collision as a loss. Use it to compare changes, not to predict a real mesh. Changes to radio, sleep, storage or updates also need a scenario on the emulated board, in `crates/xtask/src/emulate.rs`. It runs the finished firmware on a model of the chip, so it doesn't show range, power use, faults of a board or an update by the bootloader. For those, test on a board, and say in the PR which one you used, or that it is untested on hardware.

## File size

Aim to keep new files under 500 lines. When one grows a distinct concern, make it a submodule. Upstream's larger files stay as they are, because splitting them makes merges harder; put new features in their own module instead.

## Firmware size

Pull requests fail when the firmware grows past our limit, which is about 90% of the space
on the board. Sizes are for v0.3.2; the summary of each
[Check Firmware](https://github.com/borrowcheckmate/terp/actions/workflows/check-firmware.yml)
run has the current ones.

| Boards | Firmware | Our limit | Space on the board |
| --- | --- | --- | --- |
| Heltec v3, v4, WSL3 | 1648 KiB | 1850 KiB | 2048 KiB |
| RAK4631, Heltec T096 | 625 KiB | 715 KiB | 784 KiB |
| Solar P1, XIAO nRF52840 | 624 KiB | 715 KiB | 780 KiB |

The limits are `max_kib` in `.github/workflows/check-firmware.yml`. Make room before raising one, and explain a raise in the PR.

## Fuzzing

Fuzzing uses `cargo-fuzz`, which requires nightly Rust:

```sh
rustup toolchain install nightly
cargo install cargo-fuzz
cargo +nightly fuzz run protocol_packet
cargo +nightly fuzz run protocol_payloads
```

## Upstream

Terp started as a fork of [neilalexander/mcrs](https://github.com/neilalexander/mcrs) and is its own project now, with its own layout and names. `main` mirrors upstream. Never commit to it. Fetch upstream with `--no-tags`: its version tags have the same names as ours.

- Take in upstream changes with a merge commit, not a squash: `git merge main` on a branch from `develop`. Git follows the moved folders; check the result with the tests and the simulated mesh.
- Offer small, general fixes upstream, on a branch from `main`.

## Commits

[Conventional commits](https://www.conventionalcommits.org): `feat`, `fix`, `perf`, `refactor`, `docs`, `test`, `build`, `ci`, `chore`, `style`, `revert`.

## Pull requests

Short and concrete: what changed, why, how it is tested. Link the issue with `Closes #N`. No filler.

## Releases

Raise `version` in `crates/terp-repeater`, `terp-nrf52840` and `terp-esp32`, with their lock files. The owner pushes a tag such as `v0.1.0` on `develop`. When its images are built, `release.yml` makes a draft release with them, `terp-licences.txt` and `SHA256SUMS`. Check the notes and publish it by hand.

## Issues

State the goal, point to the ARCHITECTURE.md section and modules involved, and list verifiable acceptance criteria. The reader should not have to read the whole codebase.

## Dependencies

Firmware space is limited, so prefer `core`, `alloc` and what is already here. A new crate needs:

- `no_std` support, with `default-features = false` and only the features you use,
- an active, trustworthy maintainer and a licence compatible with MIT,
- a sentence in the PR on why it is needed and what it adds to the firmware size.

`terp` in `crates/terp-cli` and the window in `crates/terp-desktop` run on a computer, so `no_std` and the firmware size don't apply there. The maintainer, the licence and the sentence on why still do.

## Tests and data

Tests must pass on any machine: no absolute paths, no network, no radio. Never commit real private keys, passwords or locations of real repeaters.
