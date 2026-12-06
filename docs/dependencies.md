# Dependencies: what the firmware is made of, and what it costs

Before 0.1.0 every dependency of the firmware image was looked at once, with a number next to it: what it does for us, where it is
used, how many bytes it puts into the image, its licence, its age and any known advisory. Then each candidate for removal,
replacement or slimming was tried on its own and kept only if the gain held. This page is the result: what was changed, the
before-and-after table per dependency, what was kept and why, and how to repeat the measurement.

The licences of everything that reaches an image are in `THIRD-PARTY.md`, which ships with every release; the licence of microNOTA
itself is in [`LICENSE`](../LICENSE) and [`LICENSES/`](../LICENSES/).

## The rules a change had to pass

- **A replacement, a dropped feature or a changed build setting is kept only if it saves at least 16 KiB of the image or removes a
  named risk** (an advisory, a licence problem). Smaller gains are not worth new code to maintain.
- **Never replaced: a cryptographic primitive, TLS, the Wi-Fi stack, USB.** They may be slimmed by build settings, nothing more.
- **No file or wire format changes.** A rewrite of our own code starts with golden bytes of today's output; the new code must write
  the same bytes and read the old ones.
- **Nothing that slows a hot path.** A setting that makes code slower costs wake time and so battery; it is checked against the
  timing and energy budgets, or not applied.
- **Every direct crate is pinned** to one exact version (`=` in `Cargo.toml`), `Cargo.lock` is committed, and every build uses
  `--locked`.

## What was changed

Each row was applied on its own and measured against the step before; the image is padded to 64 KiB steps, so a small gain shows in
the sections (the bytes the image holds) and not always in the image.

| change | flash and RAM the image holds | image A | image B (updater) |
|---|---:|---:|---:|
| the standard library without its backtrace code (`build-std-features`, every build) | −149 148 B | −131 072 B | −131 072 B |
| WPA2-Enterprise off (`ESP_WIFI_ENTERPRISE_SUPPORT=n`; the device joins PSK networks only) | −340 B | 0 | 0 |
| OWE off (`ESP_WIFI_ENABLE_WPA3_OWE_STA=n`) | −1 708 B | −65 536 B | 0 |
| mbedTLS client only (`MBEDTLS_TLS_CLIENT_ONLY=y`; nothing of ours is a TLS server) | −6 348 B | 0 | 0 |
| assertion text off (`COMPILER_OPTIMIZATION_ASSERTIONS_SILENT=y`; assertions still stop the board) | −59 034 B | −65 536 B | −65 536 B |
| the journal's records read and written by hand instead of derived (same bytes) | −93 828 B | | |
| one shared index sort for 52 call sites instead of many generic instances | −196 348 B | | |

The first five together took A from 5 898 240 B to 5 636 096 B and B from 786 432 B to 589 824 B; the last two took A down to
5 373 952 B. A at the go is bigger (5 439 488 B, below), because the code added in between outweighs part of that gain. Notes on
single rows:

- **The crash record still has a panic's file and line.** Dropping the backtrace code removes the symbolizer, not the location the
  panic hook records; a test catches a real panic and follows the location into the record.
- **Rewriting the journal's `Op` by hand** was done with 65 write and 131 read golden cases taken from the old code first; four
  deliberate mutations of the new code are caught by them.
- **The sort helper** keeps every order and its stability (a property test per helper); the Tasks view at full capacity takes
  0.84 ms on the host before and after.
- **Several of these remove code and nothing else.** None adds a wake-up, a timer, a poll or a powered peripheral.

## Before and after, per dependency

Bytes in the product image (the build without the sample-data feature), by who owns them, measured with `tools/size/report.py`:
**before** is the code at the start of the review (2026-11-23), **after** the code at the go for 0.1.0. The report books a symbol
to the crate or component that defines it, and generic code to the crate that defines the generic; so bytes move between
`serde`, `serde_core` and `serde_json` when our own code changes, and the three are best read together. The own crates also hold
everything added between the two measurements, so their rows are not savings.

| owner | before (B) | after (B) | change (B) | verdict |
|---|---:|---:|---:|---|
| **Crates from crates.io** | | | | |
| `serde`, `serde_core`, `serde_json` | 498 564 | 494 114 | −4 450 | kept; the largest dependency, and the one most often asked about (below) |
| `sha2`, `hmac`, `pbkdf2` | 12 664 | 14 007 | +1 343 | kept: a cryptographic primitive is never replaced (`pbkdf2` is inlined; `sha2` 0.11.3 since) |
| `esp-idf-svc`, `-hal`, `-sys`, `embedded-svc`, `heapless` | 20 089 | 19 456 | −633 | kept |
| `qrcodegen` | 1 769 | 1 769 | 0 | kept |
| `zmij`, `itoa` (under `serde_json`) | 5 002 | 5 002 | 0 | kept |
| `log` | 158 | 158 | 0 | kept |
| **The Rust standard library and its support code** | | | | |
| `core` (the sort code lives here) | 575 934 | 329 398 | −246 536 | our sorts share one index sort |
| `std` | 270 577 | 229 278 | −41 299 | built without its backtrace code |
| `alloc`, `hashbrown`, `compiler_builtins` | 153 065 | 151 906 | −1 159 | kept |
| the backtrace symbolizer (`addr2line`, `gimli`, `rustc_demangle`, `object`, `miniz_oxide`) | 47 541 | 0 | −47 541 | gone with `std`'s `backtrace` feature |
| **microNOTA's own crates** | | | | |
| `nota_core` | 1 369 987 | 1 313 843 | −56 144 | every rule; smaller despite the code added since |
| `nota_web` | 340 734 | 368 097 | +27 363 | the web page and server; it grew with the page |
| `nota_ui`, `nota_storage`, `nota_audio`, `nota_platform` | 311 227 | 311 487 | +260 | |
| `firmware` | 484 213 | 485 039 | +826 | |
| **Components from the ESP Component Registry** | | | | |
| `esp_codec_dev` | 11 450 | 11 485 | +35 | kept |
| `mdns` | 26 496 | 26 676 | +180 | kept |
| `esp_tinyusb` | 17 885 | 17 865 | −20 | kept |
| **ESP-IDF** | | | | |
| the Wi-Fi radio (`net80211`, `pp`, `phy`, `esp_wifi`, `esp_phy`, `esp_coex`) | 206 993 | 206 794 | −199 | kept: prebuilt libraries |
| `wpa_supplicant` | 66 305 | 64 140 | −2 165 | slimmed: WPA2-Enterprise and OWE off |
| the IP stack (`lwip`, `esp_netif`, `esp_event`) | 97 327 | 91 698 | −5 629 | kept |
| TLS (`mbedtls`, `mbedcrypto`, `mbedx509`, `esp-tls`, `tcp_transport`) | 80 424 | 74 355 | −6 069 | slimmed: the TLS server side off; the full certificate bundle stays |
| HTTPS requests (`esp_http_client`, `http_parser`) | 17 900 | 17 513 | −387 | kept |
| the card (`fatfs`, `sdmmc`, `esp_driver_sdmmc`, `esp_driver_sd_intf`, `vfs`) | 48 049 | 47 638 | −411 | kept |
| the crash record (`espcoredump`) | 9 915 | 9 787 | −128 | kept |
| the rest: system, drivers, `freertos`, `heap`, `nvs_flash`, `efuse`, … (53 components) | 218 793 | 212 512 | −6 281 | kept; assertion text off |
| **The C library and what no crate or component owns** | | | | |
| picolibc and libstdc++ | 31 835 | 31 803 | −32 | kept |
| symbols in no crate or component (libgcc, compiler support, a few Rust helpers) | 104 824 | 95 915 | −8 909 | kept |
| bytes no symbol covers: string literals and constants | 848 555 | 789 536 | −59 019 | assertion text and panic strings are the part that shrank |
| **Everything** | **5 878 275** | **5 421 271** | **−457 004** | |

The sections behind the totals:

| section | before (B) | after (B) | change (B) |
|---|---:|---:|---:|
| flash code | 5 034 868 | 4 641 168 | −393 700 |
| flash read-only data | 708 600 | 654 144 | −54 456 |
| internal RAM code | 78 863 | 75 355 | −3 508 |
| internal RAM data | 30 082 | 24 768 | −5 314 |
| internal RAM zeroed (not in the image) | 25 674 | 25 648 | −26 |

| image | before (B) | after (B) | its limit (B) | free (B) |
|---|---:|---:|---:|---:|
| A, the application (`FIRMWARE.BIN`, padded) | 5 898 240 | 5 439 488 | 6 815 744 | 1 376 256 |
| B, the updater (`UPDATER.BIN`, padded) | 786 432 | 589 824 | 917 504 | 327 680 |

A's size limit was raised from 6 029 312 B to 6 815 744 B when its partition grew into a spare one. The release job prints the padded sizes of the images it builds and fails when either is over its limit, so
a release's own figures are in its log. The PSRAM is the heap, not static data, so no static RAM sits there; the heap after boot was
not part of this review.

## What was kept, and why

- **`serde` and `serde_json`.** They read and write every JSON file and message we own: the journal, the data export and import,
  the outlet's wire format, the connectors' bodies, the organiser's model answers, the web API. About 500 kB by the report, but
  most of it is generic code instantiated for our own types and would stay with a hand-written layer. A replacement by our own
  JSON reader and writer is the largest possible change with the largest risk to every file format, so it is **not part of
  0.1.0**; the biggest derived types were rewritten by hand instead (above) and a replacement may follow.
- **`sha2`, `hmac`, `pbkdf2`.** The page password, the API tokens, the gate and the update image's checksum. Never replaced.
- **`esp-idf-svc`, `esp-idf-hal`, `esp-idf-sys`.** The safe wrappers and bindings to ESP-IDF; replacing them would mean more
  `unsafe`, not fewer bytes (the wrappers we use are 20 kB).
- **`qrcodegen`, `log`.** About 2 kB together; our own code would be no smaller.
- **`esp_codec_dev`.** The ES8311 codec's register sequences and the I2S glue. An own driver would save under 11 kB minus its own
  code, on the audio path whose timings are measured facts.
- **`mdns`.** The `nota.local` name. An own responder would save at most about 18 kB for a feature we would then have to keep
  correct, name conflicts included.
- **`esp_tinyusb`.** The card as a USB drive. USB is never replaced.
- **`esp_http_client`.** HTTPS requests on the TLS path; an own HTTP/1.1 client would save about 10 kB.
- **The full certificate bundle** (about 67 kB). A smaller bundle of common roots would save space, but a server with an uncommon
  root (a self-chosen domain, a Nextcloud instance) would stop connecting, and the device cannot add a certificate.
- **Wi-Fi, TLS, the card drivers and the system components.** ESP-IDF is the platform; only settings slim it.

## What was looked at and not done

- **`opt-level = "z"` for `nota_core` and `nota_web`.** Slower code is wake time and so energy, and the gain is unknown. The profile
  stays at `opt-level = "s"` with fat LTO.
- **`-Zfmt-debug`, `-Zlocation-detail`, `panic_immediate_abort`.** The first would blank the serial log, which every board check
  reads; the other two would drop the panic's file and line from the crash record.
- **Error names off (`ESP_ERR_TO_NAME_LOOKUP=n`).** 7 476 B, under the limit, and the log would print `UNKNOWN ERROR`.
- **IPv6 off (`CONFIG_LWIP_IPV6=n`).** About 24 kB; not applied until mDNS and the connectors have been checked without it on a
  board.
- **Dropping the 41 ESP-IDF components that build but put no byte into the image.** They cost build time, not flash or RAM.

## Advisories

`cargo audit` (the check set's `audit` step, run from the advisory database on disk) reports no vulnerability. It lists
`chrono` as unmaintained: it is a build-time dependency of `esp-idf-sys` and not in the image. `rustix` was moved to 1.1.6 in
`Cargo.lock` to remove an advisory in a dev-only path (`proptest`, host tests). `cargo audit` does not cover C code: the
ESP-IDF components and the registry components are read against Espressif's security advisories by hand before a release.

## Repeating the measurement

```sh
cargo +esp fw --no-default-features --locked      # the product image
python3 -I tools/size/report.py --profile release # the image, sections and owners, the change against the last record
tools/check.sh --audit                            # the advisory check
python3 -I tools/release/licences.py --out /tmp/THIRD-PARTY.md   # the notices file and the licence gate
```

Details of the report (what an owner is, why `(no symbol)` is large) are in `tools/size/README.md`.
