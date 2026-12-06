# Power budget (measured)

Status: the CPU frequency is measured; the mode table below waits for the runtime tests and a current meter.

Method for this section: three firmware builds on the board (USB powered, spare card, firmware commit `52c0b48` with the throwaway sweep), each a 10-minute capture with audio playing near the microphone, a playback and a paused playback until the sleep; FreeRTOS run-time table and `esp_pm_dump_locks` logged every 30 s. Date 2026-10-21. No current was measured (no meter); energy figures come from the ESP32-S3 datasheet v2.2.

| Mode | Method | Result | Goal | Verdict |
|------|--------|--------|------|---------|
| Deep sleep standby | | not measured | at least 90 days | |
| Idle awake on the list | | not measured | | |
| One display refresh (full/partial) | | not measured | | |
| Capture | runtime test | not measured | at least 8 h | |
| Playback per volume | runtime test | not measured | at least 6 h | |
| One wake-to-list cycle | telemetry | not measured | none | |

## Hardware floor (what cannot be switched off) and its source

Not measured yet. Known so far: ESP32-S3 deep sleep 7 µA (datasheet v2.2, Table 5-10, RTC memory on, RTC peripherals off); battery divider about 10 µA (two 200 kΩ resistors across the cell).

## CPU frequency justification

**Decision: dynamic scaling, 80 MHz maximum and 40 MHz minimum (`PM_DFS_INIT_AUTO`), no light sleep.** A fixed 40 MHz does not work on this board; a fixed 80 MHz would waste the idle time that later features will have. The first verdict ("fixed 80 MHz") was revised by the argument that the 8 % measured at 40 MHz came from one long capture dominating the run.

| Runs | 80 MHz fixed | dynamic 40 to 80 MHz | fixed 40 MHz |
|---|---|---|---|
| card mount | works | works | **fails**: `sdmmc_host_reset` returned `0x107` (reset bits never cleared, 5 s timeout), 8 retries in 41 s, no card |
| 10-min capture | 619.2 s, 0 overruns, pool low-water 3 of 5, longest mic gap 30 ms, 0 gaps over 40 ms | 635.6 s, 0 overruns, low-water 3 of 5, longest gap 30 ms, 0 gaps over 40 ms | not run (no card) |
| card appends of 16 KiB | 1 210, max 54 ms, 5 over 50 ms | 1 242, max 59 ms, 4 over 50 ms | not run |
| playback | 0 underruns, reads at most 8 ms | 0 underruns, reads at most 8 ms | not run |
| CPU idle in a capture | core 0 98.6 %, core 1 99.0 % | the same | not run |
| time at 40 MHz | 0 | 8 % of the run (paused playback and list only) | |

- **Why dynamic scaling does not help during audio:** the I2S driver holds its `APB_FREQ_MAX` lock for the whole capture and playback (90 to 96 % of the run), which pins the chip at 80 MHz. 40 MHz is reached only while audio is closed.
- **Why 40 MHz fixed fails (hypothesis from the IDF source, not measured):** a 40 MHz CPU runs from the crystal and the PLL is switched off; the SD host clock and the I2S default clock come from that PLL. 80 MHz (PLL divided by 6) is the lowest speed with the PLL on.
- **Headroom:** the CPU is more than 98 % idle during a capture; stalls come from the card (write max 59 ms, one checkpoint of 166 ms), not from the CPU. The 5 x 16 KiB pool absorbed all of them.
- **Datasheet currents (v2.2, Table 5-9, Modem-sleep, typical):** 80 MHz 22.0 mA (both cores waiting, peripheral clocks off) to 36.1 mA (clocks on); 40 MHz 13.2 to 18.8 mA. Not measured on this board.
- **What a lower speed could still gain:** about 9 mA at most while awake, and only if the PLL can stay on at 40 MHz (then the gain is lower by the PLL's own draw). Against the 62.5 mA average that the 8 h record goal allows, this is worth an experiment only if the mode measurements find the goal missed.
- **Wake check with dynamic scaling (6 real deep-sleep wakes, 1 018 recordings):** first list picture done 1 926 ms after the reset every time (fixed 80 MHz: 1 955 to 1 965 ms), the 2 s goal for the list met; partial refresh 589 to 600 ms, render 76 to 77 ms; clock sync after a power cycle worked (user's observation, no log); not yet measured: the saving in mA.
- **Open:** a 40 MHz CPU with the PLL held on (private API `rtc_clk_bbpll_add_consumer`, or I2S on another clock source) has not been tried.

## Card encryption measured on the product

Measured on the board (the product's `XTS|` and `card mounted in` lines, 2026-11-21; no current measured, no meter). The minute's cost is the estimate accepted for the instant record (below); the wake's +11 ms is new:

| Item | Result |
|------|--------|
| A minute of recording | 17 ‰ of its time in AES on the accelerator's DMA: 1.13 s in 67.6 s (about 1.0 s a minute; an earlier experiment: the same); the chip is at 80 MHz during audio anyway (the I2S lock), so the cost is the accelerator and the longer card writes (at most 23 ms against 12 to 15 ms plain); estimated 15 mC (0.004 mAh) a minute |
| A playback | 15 to 16 ‰ of its time (1.08 s in 67.4 s) |
| A wake | +about 11 ms: the encrypted mount 52 to 53 ms against 41 to 44 ms plain (the card's init, sector 0, the AES known answer) |
| Turning it on or off, FORMAT ENCRYPTED, the reset with the card | 4.4 to 4.5 s (8 GB), the reset's erase and format 2.8 s: once, at the owner's request |

## Shortfalls and causes

None recorded yet; they follow the mode measurements.

## Field day: a log, not the meter measurement

The field build (`fieldlog,telemetry-timer-wake`, 2-hour timer wake, RTC slow memory powered, so every standby figure is an upper bound) ran 55.35 h on the battery from 2026-10-28 11:38Z, USB out, 83 sessions. No current was measured; the figures come from the cell voltage at 1 mV resolution and the battery curve, and a cell is not a gauge.

| Item | Result |
|------|--------|
| Awake | 9 511 s = 4.8 % of the period; recording 2 794 s, radio 3 967 s (sessions 1 477 s, web 2 363 s, setup 113 s), playback 25 s (causes overlap) |
| Whole period | 4 098 mV to 3 942 mV, about 93 % to 77 %, about 80 mAh, about 1.4 mA averaged over everything (±50 %) |
| Standby, timer to timer | 2 mV in 4 h and 6 mV in 6 h: about 0.3 and 0.6 mA (±0.15 mA); the standby goal (0.23 mA) neither shown met nor missed |
| Wakes | 62 button, 9 alarm (within 1 s of plan), 11 timer, 1 power-up; 0 unexpected, 0 refused sleeps |
| Logger | 125 102 B and 1 220 ms of card writes in all, 2 824 B of RAM |

The meter run that decides the goals is still open. The analyser's own standby slope (2.85 mV/h) mixes loaded and resting readings and is not used.

## The instant record and card encryption

Measured on the test board (USB powered, spare card, no meter): the times are the board's own stamps, the charges are computed from them with the datasheet currents of the CPU section above (CPU held at 80 MHz by the I2S lock about 23 mA more than DFS's 40 MHz, codec and microphone up to 10 mA, 36 mA while the close runs); the numbers were accepted on 2026-11-21.

| Cost | Size | Basis |
|---|---|---|
| A tap wake with the early microphone | median **4.7 mC (0.0013 mAh)**, 90th percentile 6.7 mC, at most 10.0 mC; the codec on a median 86 ms (up to 245), the close (decision to the end of the early thread) a median 52.6 ms (up to 80.6); asleep 312 to 536 ms after the press (median 387) | 22 taps, run 1; run 2's 10 taps agree |
| The wake itself | about 10 mC (243 ms awake at 30 to 40 mA) | a measuring run |
| 1 000 taps | about 1.3 mAh of the 500 mAh | computed |
| A hold with the start tone | the speaker on for 242 ms (13 chunks) once the hold is decided, then it closes; no tap pays it | run 2 |
| Card encryption | about 15 mC (0.004 mAh) a minute of recording: 1.0 s of AES by DMA a minute (measured on the product: 17 ‰, see above) | estimate, no meter |
