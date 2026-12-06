# microNOTA

**NOTA**: **N**ote · **O**rganize · **T**ranscribe · **A**sk. Also Latin for *note*.

An open-source pocket voice device. Hold a button, talk, and the memo lands on a microSD card. It can be transcribed and sorted into tasks, calendar entries and reminders by a voice assistant named **Nota**, and the device sleeps the rest of the time so a 500 mAh cell lasts. At its core it is a simple, very energy-efficient voice recorder; everything else is optional and runs only in short windows.

microNOTA is firmware for the Waveshare ESP32-S3-ePaper-1.54: a 200×200 1-bit e-ink screen, two buttons, a microphone and speaker, a real-time clock and a microSD slot. It is written in Rust on ESP-IDF 6.0, with its own 1-bit renderer for the display. It is English only, and inspired by a commercial hobby device.

Website: [micronota.io](https://micronota.io).

## What it does

<p>
  <img src="docs/images/home.png" width="200" alt="The Home screen: the date, the number of memos, tasks, events and the battery">
  <img src="docs/images/recording.png" width="200" alt="The recording screen: the time and the level">
  <img src="docs/images/memo-detail.png" width="200" alt="A memo: the title, the player and the tasks, events and changes it made">
  <img src="docs/images/tasks.png" width="200" alt="The task list: overdue, today, upcoming and without a date">
  <img src="docs/images/calendar-week.png" width="200" alt="The calendar's week view">
</p>

*The screens above are the pictures the project's own tests compare the display with.*

- **Records** voice memos to WAV files on the card. Checkpoints keep a completed memo safe through a power loss.
- **Plays back, lists and deletes** memos on the e-ink screen, driven by two buttons.
- **Transcribes** each memo with a cloud speech-to-text service, then **organises** it into a title, summary, tasks, projects, calendar entries and tags. Both are optional and need your own API key. Nothing leaves the device without it.
- **Shows** your tasks, a day, week and month calendar and the projects on the device, and **reminds you** of what you asked for. The scheduled alarm is the only wake source besides the buttons.
- **Serves a web page** on your home network (or its own protected hotspot) at `nota.local`. You can play, download and delete memos there, edit tasks and calendar entries, and change the network, time zone and keys. Both buttons together on Home start it. See [docs/web.md](docs/web.md).
- **Talks to your own tools** while the page is on: a device API and an MCP server for your programs and AI agents ([docs/api.md](docs/api.md)), and an outlet that sends events to your own n8n workflow ([docs/outlet/README.md](docs/outlet/README.md)).
- **Syncs calendars and task lists** with a CalDAV server (a preview: not every part of CalDAV is done, and it has not yet run against a hosted calendar service).
- **Stays offline in normal use.** Wi-Fi is on only for the clock sync, setup, the web page and the sync sessions after a recording. Never Bluetooth, never polling while idle.

**Previews.** Some parts of 0.1.0 are young. The CalDAV sync and the n8n outlet have been run against test servers and fakes, not yet against a hosted calendar service or a real n8n; the device API and MCP server have run against test clients, and no real AI agent has written to the device yet; the card encryption and the screen lock have been tried on one board; and battery-life figures are not measured yet (transcribing, organising and the display's refresh settings). Expect to find rough edges there.

The web page is plain HTTP on your home network. Without a page password anyone on that network can use it, so the first-run setup asks for one; it keeps out other people on the network, not someone who reads the network's traffic or holds the device (the password and API tokens cross the network unencrypted).

### Under the hood

- **Rust on ESP-IDF 6.0** (`std`). Every rule lives in portable crates with no ESP dependency and no `unsafe`, tested on the host; only one thin platform crate touches the hardware and holds the `unsafe`.
- **Its own 1-bit renderer** and its own display driver with custom waveforms for fast partial refreshes: no LVGL, no C code for the screen.
- **Energy first.** Deep sleep by default, the lowest adequate CPU speed, peripherals powered only while used, card writes in batches, and the radio inside a few named windows only.
- **Security.** Wi-Fi passwords, API keys and connection secrets are kept in encrypted flash whose key is burned into an eFuse; the page password and the API tokens are stored only as hashes; the hotspot gets a new random password at every start; updates are signed. Optional hardening you can switch on: an encrypted card and a screen lock. A locked install (secure boot and flash encryption in the chip's eFuses) is not part of 0.1.0, because it cannot be undone.
- **Offline first.** The card is the database: plain files on FAT that you can open on any computer ([docs/card.md](docs/card.md)), written so that a power cut leaves something readable.
- **Tested without a board.** Thousands of host tests, hundreds of pixel-exact snapshots of every screen, and a simulator that runs the real application code over a fake card, clock, buttons and network, and can cut the power or the network on command ([docs/building.md](docs/building.md)).

## What to buy

- A **Waveshare ESP32-S3-ePaper-1.54**, the black-and-white one (the "-1.54G" four-colour variant is not supported), with its 8 MB of flash and 8 MB of PSRAM. The board's page is [docs.waveshare.com/ESP32-S3-ePaper-1.54](https://docs.waveshare.com/ESP32-S3-ePaper-1.54).
- A **single-cell LiPo battery**, 500 mAh, with the plug the board's battery connector takes. Without it the clock forgets the time whenever USB is unplugged.
- A **microSD card**, FAT formatted (the device never formats it).
- Optionally a small **speaker** on the board's speaker connector, to hear the memos you play back.

The pins, chips and measured facts are in [docs/hardware.md](docs/hardware.md).

## Install and update

**From the website.** Connect the board to your computer by USB-C and use the browser installer at [micronota.io](https://micronota.io): it flashes a released image and keeps the settings already on the board.

**From source.** Build the firmware and flash the board on USB with `cargo +esp fw-run`; the toolchain setup is in [docs/building.md](docs/building.md). The files of a release can also be flashed by hand ([docs/release.md](docs/release.md)).

**Updates arrive over the air.** The device looks for a newer release inside its normal Wi-Fi sessions and when you ask (**Check now** on the device's update screen or on the web page), and tells you when one exists. You start the download; the image is checked against its signature before anything is replaced, a small separate updater installs it, and if the new version does not start properly the old one is put back. An image you put on the card yourself is installed the same way.

## Build and test

You need Linux, the pinned Rust toolchain (`rust-toolchain.toml`), the Espressif `esp` toolchain installed by [`espup`](https://github.com/esp-rs/espup), `ldproxy` and Python 3. ESP-IDF itself is fetched and built by cargo into `.embuild/` on the first firmware build.

```sh
cargo test --locked          # host tests: all the rules live in portable crates
cargo +esp fw --locked       # firmware build
cargo +esp fw-run            # flash and monitor (the board on USB)
tools/check.sh --full        # the whole check set CI runs
```

Wi-Fi networks, the time zone and API keys are entered on the device's own page and stored in encrypted flash. An optional git-ignored build config (`*.local.*`) only pre-fills them for development. Never commit a key. The details, including the snapshot tests and the simulator, are in [docs/building.md](docs/building.md).

How the code is organised: `crates/core` holds the domain types and every rule; `crates/{storage,audio,ui,web,sim,ui-snapshots}` the card and files, the audio, the renderer and screens, the web page and server, the simulator and the image tests; `crates/platform` and `firmware` the ESP-IDF adapters and the binary. [`docs/architecture.md`](docs/architecture.md) is the map, and [`AGENTS.md`](AGENTS.md) is the project's rulebook.

## Roadmap

These are things that may come next. None is promised, and none has a date.

- Calendars and task lists on Microsoft and Google accounts, and the parts of CalDAV that are not finished yet.
- More languages.
- Asking Nota questions about your memos.
- Local and other model providers for transcription and organising.

## State of the project

Early, and in daily use by its one developer. Expect rough edges and keep a copy of any recording that matters to you. The project is built with AI coding agents under a written rulebook ([`AGENTS.md`](AGENTS.md)) and a large automatic check set, and every change must pass it.

## Contributing

Bug reports, questions, documentation fixes and code are welcome. Read [`CONTRIBUTING.md`](CONTRIBUTING.md) first: how to build and test, the conventions, and the sign-off every commit needs (`git commit -s`). Security problems are reported privately, as [`SECURITY.md`](SECURITY.md) describes. Everyone taking part follows the [Code of Conduct](CODE_OF_CONDUCT.md). What changed in each version is in [`CHANGELOG.md`](CHANGELOG.md).

## License

GPL-3.0-or-later, text in [`LICENSE`](LICENSE) and [`LICENSES/`](LICENSES/); each file names its licence. The third-party material (dependencies, fonts, time-zone data) keeps its own licences, listed in `THIRD-PARTY.md`, which ships with every release; what each dependency does and costs is in [docs/dependencies.md](docs/dependencies.md).

The licence covers the logo and the icon files too, but the name microNOTA and the logo identify this project: if you build and share a changed version, please give it a name and logo of its own so that people can tell the two apart.
