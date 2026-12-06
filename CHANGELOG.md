# Changelog

All notable changes to microNOTA are written here. The form follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and
the versions follow [Semantic Versioning](https://semver.org/).

## [Unreleased]

Nothing yet.

## [0.1.0] - unreleased

The first public release, prepared as `0.1.0-rc.1`. The date is written when the release is published.

### Added

- **Recording.** Hold a button, talk, and the memo is a WAV file on the microSD card. Checkpoints keep a completed memo safe through a
  power loss. Memos are played back, listed and deleted on the e-ink screen with two buttons.
- **Transcribing and organising** (optional, with your own API key): each memo can be transcribed by a cloud speech-to-text service and
  organised into a title, summary, tasks, projects, calendar entries and tags by the assistant, Nota.
- **Tasks, calendar and reminders** on the device: a task list, day, week and month calendars, projects, and reminders; the scheduled
  alarm is the only wake source besides the buttons.
- **A web page** on your home network (or the device's own protected hotspot) at `nota.local`, started with both buttons together on
  Home: play, download and delete memos, edit tasks and calendar entries, set the network, time zone and keys. A page password is
  asked for at the first set-up.
- **A device API and an MCP server** while the page is on, and **an outlet** that sends events to your own n8n workflow.
- **A CalDAV connector** for calendars and task lists (a preview: not every part of CalDAV is done).
- **Updates over the air:** the device looks for a newer release inside its normal Wi-Fi sessions and when asked (Check now); you start
  the download, the image's signature is checked, a separate updater installs it, and the old version is put back if the new one does
  not start properly. An image placed on the card is installed the same way.
- **A browser installer** on [micronota.io](https://micronota.io) that flashes a released image and keeps the settings on the board.
- **Security:** Wi-Fi passwords, API keys and connection secrets in encrypted flash (the key is in an eFuse); the page password and
  API tokens stored only as hashes; a new random hotspot password at every start; signed updates. Optional: an encrypted card and a
  screen lock.
- **Energy first:** deep sleep by default, the lowest adequate CPU speed, the radio only in a few named windows, no Bluetooth, no
  polling while idle.
- **The project:** Rust on ESP-IDF 6.0 with its own 1-bit renderer, a simulator, thousands of host tests and pixel-exact snapshots
  of every screen; the licence is GPL-3.0-or-later.

### Changed

- The firmware image is smaller than at the start of the release work (the standard library without its backtrace code, slimmer Wi-Fi
  and TLS settings, shared sort code, hand-written journal records): see [`docs/dependencies.md`](docs/dependencies.md) for the
  before-and-after table per dependency.

### Known limits

- **Previews:** the CalDAV sync and the n8n outlet have run against test servers and fakes, not yet against a hosted calendar service
  or a real n8n; no real AI agent has written to the device through the API yet; the card encryption and the screen lock have been
  tried on one board.
- **Battery life is not measured yet** for transcribing, organising and the display's refresh settings.
- **Not offered in this release:** Calendars and task lists on Microsoft and Google accounts, and a locked install (secure boot and
  flash encryption, which cannot be undone). The code for them is built but switched off in the product build.
- English only. One supported board: the Waveshare ESP32-S3-ePaper-1.54, black and white.
