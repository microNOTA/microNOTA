# Building, testing and running

How to build the firmware, run the tests, look at the screens on your computer and run the firmware on a board. For how the
code is organised, read [architecture.md](architecture.md) first; for installing a released image on a device, see
[release.md](release.md).

The short version:

```sh
cargo test --locked          # the host tests: every rule lives in portable crates
tools/check.sh --host        # the host steps of the check set (format, lints, tests, generated files)
cargo +esp fw --locked       # build the firmware (after the one-time ESP setup below)
cargo +esp fw-run            # flash the board on USB and open the monitor
tools/check.sh --full        # the whole check set CI runs
```

Linux is the development platform; the check set and CI run on it.

## 1. Toolchains

microNOTA uses two Rust toolchains, because the ESP32-S3 is an Xtensa chip.

| Toolchain | For | How you get it | Pinned in |
|-----------|-----|----------------|-----------|
| **Stable Rust** | every portable crate, the host tests, the simulator, the snapshot tests | `rustup` reads `rust-toolchain.toml` (stable 1.99.1 with `rustfmt` and `clippy`) | `rust-toolchain.toml` |
| **The `esp` toolchain** | `nota-platform` and `firmware` (target `xtensa-esp32s3-espidf`, built with `-Zbuild-std`) | Espressif's [`espup`](https://github.com/esp-rs/espup): `espup install --toolchain-version 1.98.1.0 --targets esp32s3 --export-file ~/export-esp.sh` | this document and `ci.yml` |

You also need:

- **`ldproxy`** 0.3.5 (`cargo install ldproxy --version =0.3.5 --locked`), the linker wrapper the ESP-IDF target uses.
- **ESP-IDF v6.0.3**, which you do not install: the first firmware build fetches and builds it into `.embuild/` (git-ignored)
  through `embuild`, so that first build is slow and needs network access, `git`, CMake, Ninja and Python 3 with `venv`.
  The version is pinned in `.cargo/config.toml` together with the build flags; the component versions are locked in
  `components_esp32s3.lock`.
- **`espflash`** 4.3.0 to flash a board (`cargo install espflash --version =4.3.0 --locked`).
- **Python 3** for the tools. The check set uses `pillow` (the font tables) and `ast-grep-cli` (the project's lint rules)
  from `pip` (CI pins `pillow` 12.3.0 and `ast-grep-cli` 0.51.0).
- Optional: **`cargo-nextest`** (the check set runs the host tests faster with it and falls back to `cargo test` without it)
  and **`cargo-audit`** (the advisory step; without it the step warns).

Every shell that builds firmware first needs the ESP environment:

```sh
. ~/export-esp.sh        # the file espup wrote; for a POSIX shell such as bash or zsh
```

and uses `cargo +esp …` for the ESP crates. A plain `cargo` (the stable toolchain) builds and tests everything else; the
workspace's `default-members` leave `nota-platform` and `firmware` out so that `cargo test` works without the ESP setup.

## 2. The host: build and test

```sh
cargo test --locked                       # all host tests, the snapshot tests and the simulator's scenarios included
cargo test -p nota-core --locked          # one crate
cargo test -p nota-sim --test app_map     # one test binary
tools/check.sh --run-tests [selection]    # the same through cargo-nextest, faster; the selection is cargo's (-p, --lib, --test …)
```

Rules for tests (they are part of `AGENTS.md` too): a change comes with its tests in the same commit; failure paths are tested
as well as the happy path, and the simulator can fail the card, cut the power and lose the network on command; the tests that
touch a service use a recorded fixture or a fake, never a real account or a paid API.

The workspace lints deny `unwrap()`, `expect()` and `panic!` outside tests, and every `unsafe` block needs a `// SAFETY:`
comment; `cargo clippy --all-targets --locked -- -D warnings` must be clean. Formatting is `rustfmt` with its defaults
(`cargo fmt --all`).

### Generated files

Three kinds of file are generated and are never edited by hand: the time-zone table (`crates/core/src/tzdb.rs`,
`python3 tools/tzdb.py`), the font tables (`crates/ui/src/font/tables/*.rs`, `python3 tools/fontgen.py`, needs Pillow), and
the JSON schemas of the outlet (`docs/outlet/schema/`, `UPDATE_SCHEMAS=1 cargo test -p nota-core outlet::`). The check set
fails when a generated file is out of date.

## 3. The firmware

`.cargo/config.toml` defines the aliases; each is `cargo build -p firmware … --target xtensa-esp32s3-espidf -Zbuild-std=std,panic_abort`
with different flags. All of them run with `+esp`:

| Command | Builds |
|---------|--------|
| `cargo +esp fw --locked` | A, the application, in the release profile, with the placeholder screens and sample data |
| `cargo +esp fw --no-default-features --locked` | A **without** the placeholders: the product image |
| `cargo +esp fw-check --locked` | a type check of A only, no image |
| `cargo +esp fw-dev --locked` | A in the debug profile |
| `cargo +esp fw-updater --locked` | B, the updater |
| `cargo +esp fw-field --locked` | the field-test image (below) |
| `cargo +esp fw-run` | A, flashed to the board on USB, then the monitor |

(`--locked` keeps `Cargo.lock` as it is; the release workflow does too.)

**Features.** The default feature `placeholders` shows sample memos and stand-in screens that the screenshots and some tests use;
a release is built without it, and the check set greps the release image to prove that no sample text is in it. Debug
features (`trace`, `telemetry`, `fieldlog`, `fake-service`, `dev-console`, `fake-unsupported`) are listed with their
meaning in `firmware/Cargo.toml` and `firmware/AGENTS.md`; none of them is in a product image.

**Developer pre-fill.** Wi-Fi networks, the time zone and API keys are entered on the device's own page and stored in the
encrypted NVS. To skip that on your own board while developing, copy `firmware/nota.example.toml` to `firmware/nota.local.toml`
(git-ignored), fill in what you want, and build with `--features dev-prefill`; the file is read at build time and never printed.
**Never commit a key**: every `*.local.*` file is ignored for that reason.

**Field-test image.** `cargo +esp fw-field` builds the release profile with a field log: numbers and enumerated names only, a
timer wake every 30 minutes, the log written to the card. It exists to measure a day of real use on the battery; it is not a
product build.

**Sizes.** A's slot is 6.75 MiB and B's is 1 MiB; the check set fails an A image over 6.5 MiB or a B image over 896 KiB
(padded as secure boot needs). `tools/size/report.py` measures an image and names the crates and components that own the bytes. `tools/stack/frames.py` lists the
largest stack frames of a linked ELF.

### Flashing a board

```sh
cargo +esp fw-run        # builds A, writes bootloader + partition table + A with espflash, opens the monitor
```

The runner passes the partition table at `0x10000` and the app partition `app0`, which is where this firmware expects them
(see [hardware.md](hardware.md) and [architecture.md](architecture.md#5-a-and-b-the-two-images)). Pitfalls that cost time:

- A board on the battery sleeps 20 seconds after the last press and shows no USB device while it sleeps. **Wake it with the short
  chord** (A and B together, briefly) before flashing. A short press of A alone does not wake it.
- A deep sleep ends `espflash monitor`, and a new monitor stays silent until the board is reset (CTRL+R in the monitor).
- `espflash flash` writes the bootloader, the table and A, and never erases `otadata`: a board whose `otadata` selects the
  updater keeps booting it. Flashing B itself, an erase of the whole flash, or a locked install are done with the release
  files and the lines in [release.md](release.md).
- Running A alone is not enough to test an update: the updater must be flashed too, and the running image needs a signature block so
  that the update can keep it as `OLD.BIN`. The board-run tool below has options for both (`updater`, `sign_app`).

## 4. The check set: `tools/check.sh`

One script runs every check a change must pass. **A change is done when `tools/check.sh` passes**; the same steps run in CI.

```sh
tools/check.sh --list          # every step with its exact command
tools/check.sh                 # all steps, in parallel lanes
tools/check.sh --host          # the host steps only (no ESP toolchain needed)
tools/check.sh --esp           # the firmware builds and ESP lints only
tools/check.sh --full          # also the whole test suite without the placeholders
tools/check.sh --keep-going    # do not stop a lane at its first failure
```

`tools/check.sh --list` is the authority for what runs; the groups are:

| Lane | Steps |
|------|-------|
| **quick** | `cargo fmt --check`, the generated fonts are current, the Python tests of `tools/`, the **guard** (no process references or missing licence lines in the public files), the documentation's screenshots, the project's lint rules (`ast-grep`), the advisory check, the **link check** of the documentation |
| **host** | `clippy` with `-D warnings`, the whole test suite, the licence check of every dependency, the test suite and a check **without** the placeholders, the field-log feature's tests |
| **esp** | A and B built, their sizes against the limits, the image descriptors, B's symbol check (no Wi-Fi, audio, web or USB), the sdkconfig lines each build actually used, the TLS-verification check, the **release grep** on the image, the ESP lints with every feature turned on |
| **esp-np** | the same for the product image built without the placeholders (its own cargo profile, `release-np`, so both images stay cached) |
| **esp-fld** | the plain field-test image |

The lanes run side by side and a lane stops at its first failure. Each step's full output goes to `target/check/<nn>-<step>.log`;
the console gets one line per step and, for a failure, the last 40 lines. Exit status is 1 when a step failed.

Useful options (the header of `tools/check.sh` has them all):

- `--at <rev>` runs the checks of a committed revision in a second worktree whose build cache stays warm, so the main
  checkout is free meanwhile.
- A tree that passed is **recorded**, and a later run skips a step whose inputs did not change (a documentation-only change needs no
  rebuild); `--force` reruns everything.
- `--grep-image present|absent|…` runs the release grep on the last build by itself: words that must be in an image with the
  placeholders (the control) and absent from the product image (the sample titles, the test certificate authority's subject,
  debug-only lines).
- `--audit` runs the dependency advisory check against the database on disk (no network); `--audit-update` fetches it.

The `guard` and `links` steps are what keep this documentation honest: `python3 -I tools/guard/guard.py` reads the public files
for process references (requirement or task numbers, internal paths), and `python3 -I tools/docs/links.py` checks every relative
link and anchor in the Markdown files and every absolute link against a short list of allowed hosts
(`tools/docs/hosts.txt`; the check never fetches anything).

**Continuous integration** (`.github/workflows/ci.yml`) repeats a clean-machine build and test on pushes and pull requests and
uploads the firmware image; the local check set is what a change has to pass first. `release.yml` builds and signs a release
([release.md](release.md)).

## 5. Snapshot tests

The e-paper screen is the whole user interface, so what it draws is tested like an API. `crates/ui-snapshots` holds hundreds of
named fixtures: the component and screen gallery, and every screen in its states, drawn through the **real renderer** with the real
theme into a 200 × 200 frame. `tests/snapshots.rs` compares each frame with `golden/<name>.png`.

```sh
cargo test -p nota-ui-snapshots                          # compare; a mismatch writes the actual and diff PNGs to target/tmp/snapshots/
UPDATE_SNAPSHOTS=1 cargo test -p nota-ui-snapshots       # write the new goldens; then LOOK at every changed PNG as an image
cargo run -p nota-ui-snapshots --example render_screens -- <dir> [scale]   # every screen as enlarged PNGs for a person
```

A golden changes only when a drawing change is **intended**, and a changed golden is reviewed as a picture before it is committed.
Two more tests protect the display's budget: one counts the drawing work per fixture (blits, pixel rows) and holds each screen
to a ceiling of its class, and others print the host's render times. A host clock says nothing about the board, which is about
400 times slower, so the counts, not the milliseconds, are the guard.

The pictures in this documentation are goldens enlarged to 400 × 400 by `tools/docs/shots.py`, so they show the pixels the tests
hold:

![Home](images/home.png)

## 6. The simulator

`crates/sim` (`nota-sim`) runs the **real application** in virtual time, on your computer. A `World` holds the real `App`, the
real library and capture code on an in-memory card, and fake ports for everything else: a virtual clock, scripted buttons, a
fake clock chip, battery, settings, panel and power, and a speaker that records what was played. Nothing in it reads the wall
clock or sleeps, so a scenario of minutes runs in milliseconds.

```rust
// the idea of a scenario test: press A for a while, advance time, look at what the fakes recorded
Script::new().press(Button::A, ms(120))
```

What it simulates is what the board's executor does: `World` is the host model of the `app` thread's loop, and the sim's tests
are the evidence that the firmware's behaviour is right before it ever runs on a board. Beyond the ports it has:

- **fake services**: the speech-to-text service, the language model (scripted answers and every failure class), the outlet (the
  user's n8n), CalDAV, Google and Microsoft servers at the HTTP level, and the release host with signed images;
- **faults**: a write that fails, a power cut at any operation (the storage tests sweep a cut over every state change), a network
  that is out of range, a card that is full or unreadable;
- **B and the update**: a model of B's six ports that can cut the power before or after each operation and replay the boot of
  bootloader, B and the trial A;
- **the map walk** (`tests/app_map.rs`): a breadth-first walk over gesture sequences from Home that checks every screen's labels,
  that BACK works and that no screen is a dead end.

### The desktop runner

You can use the simulated device with your own hands:

```sh
cargo run -p nota-ui-snapshots --bin desk                     # then open http://127.0.0.1:8090/
cargo run -p nota-ui-snapshots --bin desk -- --fixture empty  # or memos, or sample (the default)
```

It serves the simulator's screen, drawn by the real renderer, as a 600 × 600 image in the browser. Keys `a` and `b` are the
buttons (hold for a long press, both for a chord), `n` jumps the virtual clock to the next deadline (a slept device is woken by
its alarm), and `p` opens the device's web page on `http://127.0.0.1:8091/`, served by the real server over a fake device.

The web page alone, over a fake device with switchable states (no network, a setup in progress, a full agenda, a problem with
the outlet and so on), runs with:

```sh
cargo run -p nota-web --example dev_server --features fake -- 127.0.0.1:8080
```

## 7. Fakes for the services

Device runs and tests never spend real credits. `tools/fakeservice/` has LAN stand-ins that the firmware's `fake-service` build
trusts through a throwaway test certificate authority (`make_ca.sh`; keys are `*.local.*` and never committed): the transcription
service, the language model (which answers from an evaluation set), the outlet, the release host, and Microsoft and Google
sign-in. `tools/caldav/` runs a real Radicale CalDAV server with seeded data under the same test CA. Each directory's `README.md`
says how to start them; the board runs below start them for you.

`tools/evalset/` is the one exception: its `run.py` calls the real language-model service to score prompts and needs
`--consent` because it spends money.

## 8. Board runs: `tools/devrun`

Agents and people cannot watch a board, so a **board run** is a recipe in a TOML file: build the committed tree, flash the board,
tell the person what to do, wait, copy the log off the card and check numbers in it. One command runs it:

```sh
tools/devrun/devrun run tools/devrun/examples/smoke.toml --dry-run   # prints the plan; builds and flashes nothing
tools/devrun/devrun run tools/devrun/examples/smoke.toml             # the run
```

[`tools/devrun/examples/smoke.toml`](../tools/devrun/examples/smoke.toml) is a complete run of the field image, shortened here:

```toml
[run]
name = "smoke"
user_minutes = 5
logs = ["NOTA/TELEM.TXT", "NOTA/LOG/FLD_*.LOG"]     # what the card step copies

[build]
features = ["fieldlog"]

[[step]]
kind = "flash"

[[step]]
kind = "user"
say = "Wait for the home screen on the panel, then press Enter."

[[step]]
kind = "wait"
seconds = 30

[[step]]
kind = "card"
say = "Take the card out of the board and put it in the computer's reader."

[[line]]                                             # a console line that must appear
name = "the-board-booted"
pattern = 'boot: ESP-IDF'
min = 1

[[check]]                                            # a number the log analyser computes
value = "crash.count"
op = "=="
limit = 0
```

The run ends with a verdict line, and the run folder (`/tmp/opencode/devrun/<name>-<nnnn>/` by default; `--root` changes it) holds `checks.md`
first, a longer `report.md`, the console capture and the copied card files. **Read the limits before using it on a board**:

- It builds only a **clean, committed** tree, and flashes only `/dev/ttyACM0`; it refuses a board whose partition table is not
  this firmware's (a board new from the factory must be erased once by hand with `espflash erase-flash`), and it never erases NVS
  or the whole flash.
- Its card step reads `/dev/mmcblk0p1` and **empties the card afterwards**: use a spare card on a dedicated board, never a card
  with recordings you want.
- Secrets in `board.local.toml` and in the build config are swept out of the run folder, and a run that would leave one fails.
- A run file with a `user` or `card` step needs a person; one without can be started unattended.

`tools/devrun/README.md` has the full file format: building variants, the LAN fakes, signed images for update runs, the Improv
Wi-Fi step, page checks over HTTP, and `devrun compare` for before/after tables.

## 9. The other tools

| Tool | What it does |
|------|--------------|
| `tools/guard/` | keeps process references and missing licence headers out of the public files |
| `tools/docs/` | the screenshots (`shots.py`) and the link check (`links.py`) |
| `tools/size/`, `tools/stack/` | image sizes by crate; the largest stack frames of an ELF |
| `tools/sdkconfig/` | checks that every line of `sdkconfig.defaults` reached the generated configuration |
| `tools/release/` | the release files and their checks, the licence check, the locked bootloader's script, the public keys |
| `tools/fieldlog/` | the analyser of the field log's files (what `devrun` checks run on) |
| `tools/cardcrypt/` | the recovery tool for an encrypted card |
| `tools/n8n/` | example n8n workflows for the outlet, and a replay tool |
| `tools/ast-grep/` | the project's own lint rules, with their tests |

Conventions for code (Rust style, what is always, ask-first and never allowed) are in `AGENTS.md`; the crates' own `AGENTS.md`
files hold the measured facts and pitfalls of each area. [`CONTRIBUTING.md`](../CONTRIBUTING.md) says how to propose a change.
