# Hardware reference

Facts about the target board. Sources: Waveshare ESP32-S3-ePaper-1.54 wiki
(<https://docs.waveshare.com/ESP32-S3-ePaper-1.54>), its schematic and example repository
(<https://github.com/waveshareteam/ESP32-S3-ePaper-1.54>, which ships ESP-IDF 5.5.1 examples), and chip datasheets.
Values marked **(verify)** were cross-checked only partially; verify them against the schematic
before relying on them.

## Board and variant

- **Waveshare ESP32-S3-ePaper-1.54**, black/white panel. The "-1.54G" four-colour variant is a different
  product and is **unsupported**.
- SoC module: ESP32-S3-PICO-1-N8R8, i.e. **8 MB flash + 8 MB octal PSRAM**. Older 4 MB/2 MB variants are unsupported.
- Wi-Fi 2.4 GHz and BLE 5 (BLE unused in baseline). USB-C (native USB, serial/JTAG).
- LiPo battery connector with charger, battery sense, power key. Speaker connector (MX1.25, 2-pin) and on-board microphone.

## Pin map (ESP32-S3 GPIO)

| Function | GPIO | Notes |
|----------|------|-------|
| E-paper SPI SCLK / MOSI (SDI) | 12 / 13 | SPI host: any free (`SPI2`) |
| E-paper CS / DC / RST / BUSY | 11 / 10 / 9 / 8 | BUSY high while refreshing |
| E-paper power switch | 6 | **Low = panel on, high = off (confirmed on the board)**; drive the panel's signal pins low whenever it is off (they back-power it otherwise); hold the off state through deep sleep |
| I2C SDA / SCL | 47 / 48 | Shared bus: ES8311, PCF85063, SHTC3. Internal pull-ups on. **The PCF85063 needs 300 kHz and at least 1 ms between transactions (measured on the board): at 100 kHz it refuses about every second read; a transaction 0.5 ms after the last one leaves SDA held low by the chip for seconds.** All three chips answer 37–66 ms after bus creation |
| RTC interrupt (PCF85063 INT) | 5 | Open drain, active low; RTC-capable. The alarm's wake pin, second in the EXT1 `ANY_LOW` mask next to GPIO18. **No pull-up on the board (measured: driven low and released it stays low)**: the sleep enables the digital and the RTC pull-up (`board::RTC_INT_PULL_UP`); INT goes low at the alarm second and high when `AF` is cleared; the alarm registers are `0x0B..=0x0F` as in the data sheet |
| I2S MCLK / BCLK / WS(LRCK) | 14 / 15 / 38 | Master |
| I2S data in (ADC → ESP, "ASDOUT") / data out (ESP → DAC, "DSDIN") | 16 / 45 | |
| Audio amp power enable (PA_EN) | 42 | **Low = amplifier on, high = off (confirmed by ear); it does not cut the ES8311's supply (the codec stays reachable on I2C).** The commercial device this one was inspired by drives it the same way (**low = on**, high = off); hold the off state through deep sleep |
| Audio amp control (PA_CTRL) | 46 | Used by the codec driver as the PA pin |
| microSD (SDMMC 1-bit): CLK / CMD / D0 | 39 / 41 / 40 | FAT; 1-bit 20 MHz works: mount 40 ms, CMD13 probe 0.2 ms; the 8 GB test card has 32 KiB clusters |
| Button B (was "upper", "REC") = BOOT key | 0 | Active low; strapping pin, input only after boot |
| Button A (was "lower", "PWR", BAT_KEY) | 18 | Active low; also the deep-sleep wake source |
| Battery power latch (BAT_Control) | 17 | Drive high to keep the board powered; hold through deep sleep |
| Battery voltage sense (BAT_ADC) | 4 | ADC1 channel 3; divider 200 kΩ / 200 kΩ, so V_bat = 2 × V_adc. **Measured on the board: eFuse curve-fitting calibration present (12 dB); 21 readings 1 ms apart take 21.9 ms; the doubled median reads 27 to 31 mV (0.7 %) below a multimeter at 4.16 V; uncalibrated it would be 12 % low** |
| Green user LED (LED_G) | 3 | **Schematic (2026-10-21):** 3V3 → R3 24 kΩ → green LED → GPIO3, so **low = LED on** (about 50 µA). GPIO3 is also on the header. Not driven by our firmware yet; for the sleep current keep it high or pulled up, never low |
| Free expansion pins | 1, 2 and header | Unused |

Button naming: the code says **button A = GPIO18 (PWR, the deep-sleep wake pin)** and **button B = GPIO0 (REC, the BOOT key)**; the older wording calls B "upper" and A "lower".

## On-board devices

| Device | Bus / address | Role |
|--------|---------------|------|
| ES8311 audio codec | I2C `0x18` (7-bit) + I2S | Microphone ADC and speaker DAC (one codec, mono mic path; amp via PA pins). **After `esp_codec_dev_open` the microphone stream is unusable for about 80 ms (clipped at 42 dB gain) and not clean until about 200 ms (a reproducible bump at 180 ms), measured on the board. Also: open 45 ms, close 18 ms (mute 1.4, close 8, delete 9); the DAC input data is audible only about 85 ms after it arrives (tone seen at the microphone from 175 to 180 ms, digital loopback shows it at 90 ms); ADC volume register `0x17` ramps slowly (about 280 ms from 0 back to `0xBF`). The component rewrites `0x17` = `0xBF` (0 dB, 0.5 dB steps up to `0xFF`) at every open, keeps the muted flag of the last close across a reopen and does not rewrite the loopback register `0x44` at a reopen; the RX ring (1 440 frames) holds the previous session's samples after a reopen** |
| PCF85063ATL RTC | I2C `0x51` | Battery-backed UTC clock, 32.768 kHz crystal. **It keeps its time only with the LiPo connected** (USB alone: `Stopped` after every power-up); software reset `0x58` to Control_1 clears the time and CAP_SEL (Control_1 reads `0x00`). **It can hold SDA low for 30 s or more after a flash/USB reset (measured on the board): nine clock pulses and 3.5 s of retries did not free it; unplug USB and the battery for 10 s or wait** (after a LiPo-unplug test it stayed silent through a flash and one power cycle and answered after a longer full unpower) |
| SHTC3 temperature/humidity | I2C `0x70` | Unused in baseline |
| 1.54" e-paper, 200×200, 1 bit | SPI | SSD1681-class controller **(verify)**; fast partial refresh and slower full refresh |
| microSD slot | SDMMC | Recordings and user data |

## Memory

- 8 MB flash. Layout (`partitions.csv`; fixed for this board's life): bootloader 0x0 (64 KiB room; the open one with app rollback is 14 448 B), **table at 0x10000** (`CONFIG_PARTITION_TABLE_OFFSET`), `nvs` 0x11000 (64 KiB), `otadata` 0x21000, `reserve` 0x23000 (52 KiB, unused), **A in `app0` (`ota_0`) 6.75 MiB at 0x30000**, **B in `updater` (`ota_1`) 1 MiB at 0x6F0000**, `coredump` 0x7F0000 (64 KiB) at the flash's end; no `phy_init` (the PHY data is in the app). The 768 KiB `spare` that followed `coredump` was folded into `app0` before the first public release (a board moves once, with its `nvs` kept). The first layout (before the move): table 0x8000, `nvs` 0x9000 (24 KiB), `otadata` 0xf000, `phy_init` 0x11000, `app0` 0x20000, `coredump` 0x620000, `spare` 0x630000; a board is moved once with its `nvs` copied.
- 8 MB OPI PSRAM for buffers, frames, caches and the TLS/HTTP working set. Keep internal RAM free for Wi-Fi/TLS/DMA.
- Audio capture requires an internal-RAM-safe path; display refresh and SD writes are slow, blocking operations
  that must never stall audio capture.

## The card's files (the device writes only inside `NOTA/`; names are 8.3 upper case, there are no long file names)

Every file, its format and how it is written are in [card.md](card.md), which follows the code; this page keeps only the board's
side of it. The recordings are 16 kHz, 16-bit, mono WAV files; everything else (transcripts, states, the agenda's snapshot and
journal, the outlet, the connections, the update) is plain text or small binary files beside them.

FAT's rename (`f_rename`, IDF 5.5.5 `vfs_fat_rename`; not tried again on 6.0.3) **fails when the target exists**, so replacing a
file is remove then rename; do not rely on an atomic replace, and never rename a file that is still open.

## Behavioral hardware notes

- **Microphone levels (absolute peak of a 1 s window of the 16-bit capture):** a quiet room 450 to 1 000 (the floor of this mic and gain, not digital silence), a whisper 1 000 to 3 000, normal speech 4 000 to 15 000 at about 30 cm, loud speech and claps reach 32 768 (clipped).
- E-paper retains its image without power. Partial refreshes are fast but accumulate ghosting; a periodic
  full ("clean") refresh restores contrast. The first frame after power-up must be a full refresh.
- The codec's DAC/ADC draw power while open; close both directions when idle.
- GPIO state of power switches must be *held* across deep sleep and released on wake.
- The BOOT key (GPIO0) doubles as bootloader entry: holding it during reset enters download mode.
- Deep sleep wake is a full reboot (no RAM retention is assumed).
- **Display and renderer timings (80 MHz CPU, `Instant` on the board):** the panel is mounted upside down, so the
  driver turns every frame by 180° in software (`Frame::rotate_half_turn_into`): 0.84 ms (717 to 869 µs); the controller cannot do
  it alone (its X-decrement mode reverses bytes, not the bits inside them). `present` session: rail 12 to 19 ms, SPI driver 1.2 ms,
  init 62 ms, upload of both planes 9.0 ms (each plane about 4.5 ms), full update 1 389 ms (session 1.48 s), partial update 505 ms
  (session 0.59 to 0.60 s; ESP-IDF 6.0.3: full session 1.48 to 1.50 s, partial 0.60 to 0.68 s). A RAM Y window uploads only some rows of the *new* plane (15 rows: 5.53 ms) and saves at most 3.5 ms per
  refresh. The new 1-bit renderer draws Home in 6.3 ms and the memo list (1 000 memos, widest row) in 4.7 to 5.3 ms.
- **Fast drive (same board, USB powered):** a one-frame waveform written to `0x32` (frame-rate code 2, about 20 ms per scan), the analog on once
  (`0xC0` 91 to 92 ms, `0x03` off 142 ms) and per scan two masks (RED plane black, BW plane white, `0x22 = 0x0C`), SPI 20 MHz: 31 ms per scan with 6 ms of planning, a closing scan
  of 25 ms; a screen change is final after n + 1 scans (8: 278 ms, 6: 216, 5: 184, 4: 153 with ghosting), the first change after 28 ms. Waveshare's partial voltages: `0x3F` 0x02,
  `0x03` 0x17, `0x04` 41 B0 32, `0x2C` 0x28, `0x37` all zero. No ghost after 1 000 updates; idle current of the held analog, a day's retention and a cold panel are not measured.

## USB power and charger (from the Waveshare schematic `04_Hardware/Schematics/ESP32-S3-Touch-ePaper-1.54-Schematic.pdf` (V2, Nov 2025; the touch variant, same power and pin circuit as our board), read 2026-10-21)

- **Charger ETA6098** (U4), input VBUS, charge current 0.2 A (ISET R35 820 kΩ). Its STAT pin drives the **orange charge LED** directly (VBAT → R33 10 kΩ → LED → STAT): the light is visible to people, **not to the ESP32** (STAT reaches no GPIO).
- **Power path:** VBUS → Schottky D4 → VSYS; P-channel MOSFET Q5 (gate = VBUS, 100 kΩ to GND) connects the cell to VSYS only while VBUS is absent. On USB the board therefore runs from USB and the cell is only charged.
- **No VBUS sense on any GPIO.** The only USB signals at the chip are D+/D− (GPIO19/20, USB serial/JTAG), which show a *computer*, not a plain charger. USB power detection needs either that (computer only, awake only) or an added divider from VBUS to a free RTC GPIO (1 or 2), which costs nothing on battery and can wake the chip.
- **The one USB PHY:** the USB-Serial/JTAG (console) and the OTG controller (the USB drive) share the internal PHY on GPIO19/20; bit 19 of `RTC_CNTL_USB_CONF_REG` picks the owner (0 at boot: the console). Handed to OTG and back without a restart, the console's host frames returned after 278 ms. A computer sends a start-of-frame every millisecond (1 008 counted in 1 s), a phone charger none; a pulled cable is only a bus suspend to the OTG side. The drive over the raw card at 20 MHz 1-bit: read 717 kB/s, write 695 kB/s (USB full speed, no overlap).
- **Wi-Fi:** a full-channel scan takes 2.5 s, a station join 4.2 to 4.8 s, the hotspot is up in 336 ms; the board's MAC gives the hotspot name (`NOTA-204C` on the user's board).
- **The cell voltage does not show USB:** on battery a load step (both cores at 80 MHz, the audio rail, Wi-Fi start, a panel refresh) moves the 21-sample median by 0 to 2 mV against 6 to 14 mV peak-to-peak noise; on USB Wi-Fi start and a panel refresh dip the reading about 6 mV for a moment (ADC disturbance). Internal resistance of the cell roughly 0.1 Ω (estimate). With USB in, the charge light was off at 4.124 V once (charge finished) and on again after an unplug.

## Power notes (for the energy work; verify by measurement)

- **Hardware floor:** the ESP32-S3 itself sleeps in the ~10 µA range, but whole-board standby also includes the always-connected battery divider
  (2 × 200 kΩ from the cell ≈ 10 µA), the charger/power path, the RTC (sub-µA), the microSD card (idle current commonly 0.1–0.5 mA if it cannot be
  unpowered), the codec/amplifier rails and the PSRAM. Expect a floor of roughly 100–300 µA until measured. No µA meter is available, so the floor is found by runtime tests and telemetry. Which parts can be switched off through
  GPIO6 (panel rail), GPIO42/46 (audio amplifier) and GPIO17 (battery latch) is still to be confirmed on the schematic.
- **Active costs (typical orders of magnitude, to be measured):** CPU awake without radio tens of mA depending on clock; card write bursts add tens of mA;
  the e-paper draws only during a refresh (about a second); the speaker amplifier dominates playback at higher volumes.
- **500 mAh arithmetic:** 500 mAh at 80 % usable = 400 mAh. 50 mA continuous = 8 h; 185 µA continuous = 90 days. Daily use is dominated by active time, not sleep.
- **GPIO0 (button B) is a strapping pin**; whether it can wake the chip from deep sleep without side effects must be verified.

**eFuses:** this board's key block 5 (`BLOCK_KEY5`) holds the NVS HMAC key (purpose `HMAC_UP`, read-protected, burned 2026-10-21); blocks 0 to 4 are free; no secure boot, no flash encryption, download mode enabled. `espefuse --chip esp32s3 --port /dev/ttyACM0 summary` reads them (read-only).

## Wake timings (chip uptime, the chip starts about 95 ms after the button edge)
| What | Result |
|------|--------|
| Chord wake to Home on the panel | 1 670 to 1 960 ms (15 wakes), about 2.0 s from the press; ESP-IDF 6.0.3: 1 918 ms, the first frame 2 603 ms |
| A held through the wake to the first captured sample | 1 409 ms (n = 1), recording screen on the panel at 2 407 ms |
| The same, ESP-IDF 6.0.3, 19 holds | first kept sample about 1 340 ms after the reset (1 435 from the press): `main` 99, the gate's decision 508, NVS 562, the old-folder look's card mount 605, boot run 621, card and file 739, codec open asked 925, open 979, first read 1 015, tone and settling to 1 359 |
| Codec opened at the gate's first reading (a measuring build, 21 holds) | asked 131 ms after the reset, open 194 ms (62 ms), sample 0 about 182 ms; a clipped transient 10 to 70 ms after it, a DC offset under 100 by about 450 ms; first kept sample (`MIC_SETTLE` 240 ms) 517 ms from the press |
| The same on the product (36 holds in two runs) | `main` at 99 ms (125 in run 2), the early codec asked 0.7 ms after it, open 86 to 93 ms later (up to 144 ms in 7 of 41 holds), first read 5 ms after the open, hand-over 1 161 to 1 241 ms after the reset with 700 to 820 ms of the 1 000 ms ring held, first kept sample **511 to 586 ms after the press**; a tap: asleep 312 to 536 ms after the press, the early thread ends 23 to 80 ms after the decision; the start tone: first chunk 4 to 13 ms after the decision, speaker start 2 ms, audible in the file 210 to 270 ms after its first sample |
| Lone A tap | no refresh, one short wake cycle counted; B alone does not wake the chip |
| Very short chord | woke 5 of 5 |

## Render and press-to-visible times (`trace` build, 1 031 memos, normal clock speed)
| What | Result |
|------|--------|
| Renderer, Menu / Processing / Joining / Memos / Settings | 3.2 to 5.7 ms (Settings up to 12.7 ms) |
| Renderer, Calendar / Home / WebReady / Recording / Standby / Tutorial | 6.4 to 13.1 ms |
| Renderer, MemoDetail | **41.9 to 42.8 ms** (over the 20 ms render goal) |
| Renderer, delete dialog | **23.5 ms** (over; draws the memo detail under it) |
| Panel, full / partial refresh | 1 400 to 1 480 ms / 574 to 655 ms (median 595); ESP-IDF 6.0.3: 1 476 to 1 504 ms / 598 to 675 ms |
| B short to visible, a partial | median 705 ms (659 to 1 297 ms with quick taps queued behind a refresh) |
| A or B short arriving at Home or Standby (full refresh) | 1 532 to 1 568 ms |
| First frame after a flash (PowerOn), 1 031 memos | 2 274 ms after reset (not a button wake) |
| Home idle, about 55 s | only the card probe every 5 s, then the Standby frame and the sleep |

