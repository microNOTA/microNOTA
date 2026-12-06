// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Every tunable parameter (`P_*`) and fixed constant (`K_*`) of the device, with its unit and the
//! reason for its value, grouped by the area that uses it.
//!
//! The code refers to these names, never to literals; a changed value is changed here only.

use std::net::Ipv4Addr;

use crate::date::Clock;
use crate::time::{Millis, Weekday};

/// A size in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Bytes(u64);

impl Bytes {
    pub const fn new(bytes: u64) -> Bytes {
        Bytes(bytes)
    }

    pub const fn kib(n: u64) -> Bytes {
        Bytes(n * 1024)
    }

    pub const fn mib(n: u64) -> Bytes {
        Bytes(n * 1024 * 1024)
    }

    pub const fn get(self) -> u64 {
        self.0
    }
}

/// A frequency in hertz.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Hz(u32);

impl Hz {
    pub const fn new(hz: u32) -> Hz {
        Hz(hz)
    }

    pub const fn get(self) -> u32 {
        self.0
    }
}

/// A voltage in millivolts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Millivolts(u16);

impl Millivolts {
    pub const fn new(mv: u16) -> Millivolts {
        Millivolts(mv)
    }

    pub const fn get(self) -> u16 {
        self.0
    }
}

const fn hours(n: u64) -> Millis {
    Millis::from_secs(n * 3600)
}

const fn days(n: u64) -> Millis {
    Millis::from_secs(n * 86_400)
}

// --- Input -------------------------------------------------------------------------------

/// A button must be stable this long to count.
pub const P_DEBOUNCE: Millis = Millis::new(15);
/// Pressed at least this long means *hold* (it was 400 ms); a user setting, this is the default.
pub const P_HOLD: Millis = Millis::new(500);
/// Values the `HOLD` setting cycles through.
pub const P_HOLD_STEPS: &[Millis] = &[
    Millis::new(400),
    Millis::new(500),
    Millis::new(600),
    Millis::new(800),
];
/// There are no double presses. The shortcut targets and defaults and the rail modes are the enums
/// `nav::Shortcut` and `nav::RailMode`.
/// Cards of the tutorial.
pub const P_TUTORIAL_CARDS: usize = 5;
/// `P_RAIL_SLIM`: the width of the slim rail in px.
pub const P_RAIL_SLIM: u16 = 20;
/// A and B pressed within this time of each other are a *chord*.
pub const P_CHORD: Millis = Millis::new(80);
/// Any dialog (not only the delete prompt) cancels itself after this.
pub const P_DELETE_TIMEOUT: Millis = Millis::from_secs(10);
/// A press of A that began less than this after the delete dialog appeared is not YES (a
/// fast run of taps must not answer a question nobody has read).
pub const P_DIALOG_GUARD: Millis = Millis::new(500);

// --- Recording ---------------------------------------------------------------------------

/// Capture rate (mono, 16-bit PCM).
pub const P_SAMPLE_RATE: Hz = Hz::new(16_000);
/// A capture shorter than this is treated as accidental and discarded (it was 2 s, then 1 s; the board kept a 2.06 s capture).
pub const P_MIN_KEEP: Millis = Millis::from_secs(3);
/// Capture refuses to start below this free space.
pub const P_FREE_START: Bytes = Bytes::mib(4);
/// Capture stops gracefully below this free space.
pub const P_FREE_STOP: Bytes = Bytes::mib(1);
/// A capture stops gracefully after this much recorded audio.
pub const P_MAX_REC: Millis = Millis::from_secs(3599);
/// The file header is made valid for the audio so far at least this often.
pub const P_CHECKPOINT: Millis = Millis::from_secs(5);
/// Minimum amount written to the card at once.
pub const P_WRITE_BATCH: Bytes = Bytes::kib(16);
/// Interval of the elapsed-time and level-band update on the recording screen. (it was 10 s): one partial refresh per second.
pub const P_REC_TICK: Millis = Millis::from_secs(1);
/// Each bar of the level band summarises this much audio.
pub const P_LEVEL_WINDOW: Millis = Millis::from_secs(1);

// --- Playback ----------------------------------------------------------------------------

/// Allowed volume levels in percent; the default is index 3 (80).
pub const P_VOLUME_STEPS: [u8; 5] = [20, 40, 60, 80, 100];
/// Silence appended so the last audio is not clipped.
pub const P_TAIL_SILENCE: Millis = Millis::new(160);

// --- List and display --------------------------------------------------------------------

/// Size the list must handle within its time target.
pub const P_LIST_MAX: u32 = 1000;
/// Target time to show the list after boot or wake with `P_LIST_MAX` recordings.
pub const P_LIST_TIME: Millis = Millis::from_secs(2);
/// Partial display updates between full refreshes. (it was 16): a
/// user setting, this is the default.
pub const P_FULL_REFRESH_EVERY: u8 = 80;
/// Values the `REFRESH` setting cycles through.
pub const P_FULL_REFRESH_STEPS: &[u8] = &[80, 50, 30];

// --- Time sync ---------------------------------------------------------------------------

/// The whole time sync (connect + NTP) gives up after this.
pub const P_TIMESYNC_TIMEOUT: Millis = Millis::from_secs(20);
/// After a failed time sync, none is attempted again for this long.
pub const P_TIMESYNC_COOLDOWN: Millis = hours(6);
/// Plausible clock years, inclusive.
pub const P_RTC_YEAR: (u16, u16) = (2024, 2099);

// --- Power -------------------------------------------------------------------------------

/// Idle time on any navigation screen before deep sleep; a user setting, this
/// is the default.
pub const P_SLEEP_LIST: Millis = Millis::from_secs(20);
/// Values the `SLEEP` setting cycles through.
pub const P_SLEEP_STEPS: &[Millis] = &[
    Millis::from_secs(10),
    Millis::from_secs(20),
    Millis::from_secs(30),
    Millis::from_secs(60),
];
/// Idle time on a paused playback before deep sleep.
pub const P_SLEEP_PAUSED: Millis = Millis::from_secs(60);
/// ADC readings per battery measurement; the median is used.
pub const P_BAT_SAMPLES: usize = 21;
/// Weight of a new measurement in the running average.
pub const P_BAT_SMOOTH: f32 = 0.18;
/// Readings outside this inclusive range are "no reading".
pub const P_BAT_VALID: (Millivolts, Millivolts) = (Millivolts::new(2800), Millivolts::new(4500));
/// Piecewise-linear cell voltage → percent curve for one 500 mAh Li-ion/LiPo cell. The points are
/// read from a manufacturer's published 0.2 C discharge curve of such a cell at 25 °C (about the
/// load the board draws while a screen is drawn, so the sag at the cell's internal resistance is
/// about 10 mV and left out): a point every 10 % of the remaining capacity, one more at 95 %
/// and at 5 % where the curve bends, rounded to 5 mV. 100 % is the charge cut-off of 4.2 V; 0 % is
/// the voltage at which a recording is no longer started or kept (`P_BAT_CUTOFF`).
pub const P_BAT_CURVE: [(Millivolts, u8); 13] = [
    (Millivolts::new(3450), 0),
    (Millivolts::new(3545), 5),
    (Millivolts::new(3625), 10),
    (Millivolts::new(3685), 20),
    (Millivolts::new(3715), 30),
    (Millivolts::new(3735), 40),
    (Millivolts::new(3765), 50),
    (Millivolts::new(3815), 60),
    (Millivolts::new(3885), 70),
    (Millivolts::new(3945), 80),
    (Millivolts::new(4045), 90),
    (Millivolts::new(4090), 95),
    (Millivolts::new(4200), 100),
];
/// Battery icon quantization: one bar per threshold the percent is strictly above.
pub const P_BAT_BARS: [u8; 3] = [66, 33, 10];
/// At or below this cell voltage during capture, the recording is finalized and capture stops.
pub const P_BAT_CUTOFF: Millivolts = Millivolts::new(3450);
/// Goal: deep-sleep standby on a 500 mAh cell, all board hardware included.
pub const P_GOAL_STANDBY: Millis = days(90);
/// Goal: continuous recording on a full 500 mAh cell.
pub const P_GOAL_RECORD: Millis = hours(8);
/// Goal: continuous playback at the default volume on a full 500 mAh cell.
pub const P_GOAL_PLAY: Millis = hours(6);

// --- Screens, text and chrome --------------------------------

/// A toast dismisses itself after this (one that waits for an operation has no timeout).
pub const P_TOAST: Millis = Millis::from_secs(5);
/// On a screen with a rail, the rail collapses this long after the last input.
pub const P_RAIL_COLLAPSE: Millis = Millis::from_secs(3);
/// The sideways scroll of the cursor's cut row starts this long after the cursor arrived.
pub const P_MARQUEE_DELAY: Millis = Millis::from_secs(1);
/// Time between two steps of the sideways scroll; above the measured partial refresh.
pub const P_MARQUEE_TICK: Millis = Millis::new(750);
/// Most steps in one pass of the sideways scroll (the step is an eighth of the row's text width, or wider).
pub const P_MARQUEE_STEPS: u8 = 10;
/// The sideways scroll rests at the text's end this long before it jumps back to the start.
pub const P_MARQUEE_HOLD: Millis = Millis::new(1500);
/// Passes of the sideways scroll per cursor stop; afterwards the row is still.
pub const P_MARQUEE_PASSES: u8 = 2;
/// Target: time to draw any screen into the frame buffer on the board.
pub const P_RENDER: Millis = Millis::new(20);
/// Target: time to draw Home into the frame buffer as the first frame of a start.
pub const P_RENDER_FIRST: Millis = Millis::new(65);
/// Longest button label, in characters (6, for `CANCEL`).
pub const P_LABEL_MAX: usize = 6;
/// Longest sample memo title, in characters: no screen cuts by it, the rows cut by pixel
/// width at a word (`font::fit_words`) and a generated title by [`P_ORG_TITLE_MAX`].
pub const P_TITLE_MAX: usize = 24;
/// Longest summary bullet on the device, in characters.
pub const P_BULLET_MAX: usize = 32;
/// Summary bullets shown on the device.
pub const P_BULLETS_MAX: usize = 3;
/// Viewport width in pixels below which the page stacks (rail as a strip, list above detail).
pub const P_WEB_NARROW: u16 = 860;

// --- Plan-level constants ------------------------------------------------------

/// Audio block size, equal to `P_WRITE_BATCH`.
pub const K_BLOCK: Bytes = P_WRITE_BATCH;
/// Blocks between the audio thread and the card thread.
pub const K_POOL_BLOCKS: usize = 5;
/// Checkpoint every N blocks, see [`checkpoint_blocks`].
pub const K_CHECKPOINT_BLOCKS: u32 = checkpoint_blocks();
/// Card probe interval while the list is shown.
pub const K_CARD_POLL: Millis = Millis::from_secs(5);
/// Retry after a refused sleep (wake button held).
pub const K_SLEEP_RETRY: Millis = Millis::from_secs(2);
/// A press made during a short transition is replayed only if younger than this.
pub const K_DEFER_MAX_AGE: Millis = Millis::from_secs(1);
/// Fade out/in on pause, stop and start, in samples.
pub const K_FADE: u32 = 256;
/// Wait after opening the DAC before samples (pop avoidance).
pub const K_CODEC_SETTLE: Millis = Millis::new(25);

/// Start and saved tones (raised-cosine envelope).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToneSpec {
    pub duration: Millis,
    pub start: Hz,
    pub saved: Hz,
    /// Peak level in percent of full scale.
    pub amplitude_pct: u8,
    /// Length of each raised-cosine ramp (rise and fall).
    pub ramp: Millis,
}

/// Which tone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToneKind {
    /// "Recording started": played before the capture keeps samples, never recorded.
    Start,
    /// "Recording saved".
    Saved,
    /// "A reminder is due": a struck bell.
    Reminder,
    /// "The battery is low": a short phrase of pulses (`K_TONE_LOW`).
    LowBattery,
}

impl ToneSpec {
    /// The pitch of a tone; for the reminder bell the fundamental.
    pub const fn frequency(&self, kind: ToneKind) -> Hz {
        match kind {
            ToneKind::Start => self.start,
            ToneKind::Saved => self.saved,
            ToneKind::Reminder => K_TONE_REMINDER.hz,
            ToneKind::LowBattery => K_TONE_LOW.notes[0].hz,
        }
    }
}

/// One note of a pulse phrase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Note {
    pub hz: Hz,
    pub duration: Millis,
}

/// A phrase of sine notes with silence between them; each note has `K_TONE`'s raised-cosine ramps
/// and peak level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PulseSpec {
    pub notes: &'static [Note],
    pub gap: Millis,
}

const fn note(hz: u32, ms: u64) -> Note {
    Note {
        hz: Hz::new(hz),
        duration: Millis::new(ms),
    }
}

/// The low-battery warning: a falling pair, 1 047 Hz for 120 ms then 698 Hz for
/// 160 ms, 320 ms in all. The user chose it over three pulses by ear in the M2 board run.
pub const K_TONE_LOW: PulseSpec = PulseSpec {
    notes: &[note(1047, 120), note(698, 160)],
    gap: Millis::new(40),
};

/// The reminder bell: a fundamental and one inharmonic partial, both decaying
/// exponentially. Peak level and the closing ramp are `K_TONE`'s.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BellSpec {
    pub duration: Millis,
    pub hz: Hz,
    /// The partial's frequency over the fundamental, in tenths.
    pub partial_ratio_tenths: u16,
    /// The partial's level at the strike, in percent of the fundamental's.
    pub partial_pct: u8,
    /// Time constants of the two decays.
    pub decay: Millis,
    pub partial_decay: Millis,
    /// Linear rise at the strike.
    pub attack: Millis,
}

/// Chosen by ear: candidate 3 of three, audible at every `VOLUME`
/// step and not harsh at the top one.
pub const K_TONE_REMINDER: BellSpec = BellSpec {
    duration: Millis::new(700),
    hz: Hz::new(1175),
    partial_ratio_tenths: 24,
    partial_pct: 40,
    decay: Millis::new(160),
    partial_decay: Millis::new(80),
    attack: Millis::new(4),
};

/// The tones; the start tone was chosen by ear.
pub const K_TONE: ToneSpec = ToneSpec {
    duration: Millis::new(150),
    start: Hz::new(1320),
    saved: Hz::new(880),
    amplitude_pct: 50,
    ramp: Millis::new(15),
};
/// Microphone gain in dB (measured on the board). The codec's top PGA step is 42 dB.
pub const K_MIC_GAIN: u8 = 42;
/// Extra digital gain of the ES8311 ADC in dB, in 0.5 dB steps, written at every open (+12 dB peaked at -0.1 dBFS for normal speech, +6 dB keeps about 6 dB more).
pub const K_MIC_ADC_BOOST_DB: u8 = 6;
/// Volume level index → ES8311 codec volume, `dB = −50 + vol / 2` (measured on the board). The default
/// level (index 3) is codec volume 93 (it was index 2, 85); no software gain on playback.
pub const K_VOL_MAP: [u8; 5] = [50, 68, 85, 93, 100];
/// Files header-checked at mount.
pub const K_REPAIR_NEWEST: usize = 2;

/// List window: rows visible and rows prefetched on each side.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowSpec {
    pub rows: u8,
    pub prefetch: u8,
}

pub const K_WINDOW: WindowSpec = WindowSpec {
    rows: 6,
    prefetch: 3,
};
/// Task watchdog timeout.
pub const K_WDT: Millis = Millis::from_secs(10);

// --- Network ----------------------------------------------------------------

/// A device-unique network name: a fixed prefix and a number of characters unique to the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UniqueName {
    pub prefix: &'static str,
    pub unique_len: usize,
}

/// Name on the local network (`nota.local`).
pub const P_HOSTNAME: &str = "nota";
/// Hotspot network name: `NOTA-` and 4 characters unique to the device.
pub const P_AP_NAME: UniqueName = UniqueName {
    prefix: "NOTA-",
    unique_len: 4,
};
/// Length of the hotspot password, drawn from [`K_AP_ALPHABET`].
pub const P_AP_PASS_LEN: usize = 10;
/// Devices that may join the hotspot at once.
pub const P_AP_CLIENTS: u8 = 2;
/// Home networks the device can save.
pub const P_NETWORKS_MAX: usize = 5;
/// Longest home network name, in bytes.
pub const P_SSID_MAX: usize = 32;
/// Allowed home network password length in characters, inclusive; empty (an open network) is
/// allowed too.
pub const P_WIFI_PASS: (usize, usize) = (8, 63);
/// Joining a home network, scan included, gives up after this in total.
pub const P_JOIN_TIMEOUT: Millis = Millis::from_secs(15);

// --- Web mode and power -----------------------------------------------------

/// Web mode closes after this long without a visitor.
pub const P_WEB_IDLE: Millis = Millis::from_secs(5 * 60);
/// Battery percent below which web mode does not start and ends.
pub const P_WEB_BAT_MIN: u8 = 15;
/// A change made on the page is visible on the device screen within this time.
pub const P_WEB_SYNC: Millis = Millis::from_secs(2);

// --- Page -------------------------------------------------------------------

/// Recordings per page of the list.
pub const P_WEB_PAGE: usize = 50;
/// Browsers served at the same time with acceptable speed.
pub const P_WEB_CLIENTS: usize = 2;
/// Target: first load of the recordings page with `P_LIST_MAX` recordings.
pub const P_WEB_LOAD: Millis = Millis::from_secs(2);
/// Target: answer to an action (delete, save a setting, next page).
pub const P_WEB_ACTION: Millis = Millis::from_secs(1);
/// Target: from play in the browser to sound, and after a seek.
pub const P_WEB_PLAY_START: Millis = Millis::from_secs(2);
/// Target: total size of the page's own files, uncompressed.
pub const P_WEB_ASSETS: Bytes = Bytes::kib(100);

// --- Web server and network ----------------------------------

/// Connections served at once (`P_WEB_CLIENTS`); a further one waits in the listen
/// queue.
pub const K_WEB_WORKERS: usize = 2;
/// Card read per send of a recording.
pub const K_WEB_CHUNK: Bytes = Bytes::kib(8);
/// Request line and headers; larger is answered with 431.
pub const K_WEB_HEAD_MAX: Bytes = Bytes::kib(4);
/// Form bodies; larger is answered with 413. 8 KiB so that a `K_TEXT_MAX` text fits percent-encoded;
/// the body is allocated per request, above `SPIRAM_MALLOC_ALWAYSINTERNAL` in PSRAM.
pub const K_WEB_BODY_MAX: Bytes = Bytes::kib(8);
/// Socket read and write timeout.
pub const K_WEB_IO_TIMEOUT: Millis = Millis::from_secs(10);
/// A worker's wait for the application's answer; then 503.
pub const K_WEB_REPLY: Millis = Millis::from_secs(3);
/// The one periodic deadline while web mode runs (the battery floor).
pub const K_WEB_TICK: Millis = Millis::from_secs(30);
/// The hotspot stays this long after a successful setup join.
pub const K_AP_LINGER: Millis = Millis::from_secs(3);
/// Fixed hotspot address.
pub const K_AP_ADDR: Ipv4Addr = Ipv4Addr::new(192, 168, 4, 1);
/// Hotspot password characters: no 0/O, 1/l/I, i.
pub const K_AP_ALPHABET: &str = "23456789abcdefghjkmnpqrstuvwxyz";

// --- Screens: further constants ----------------------------------

/// A stepper or toggle change is written this long after the last press.
pub const K_SETTINGS_SETTLE: Millis = Millis::from_secs(1);
/// Places the BACK stack keeps.
pub const K_NAV_DEPTH: usize = 6;
/// Between the reset request in the settings storage and the restart, so that a page's answer
/// leaves the socket.
pub const K_RESET_GRACE: Millis = Millis::from_secs(1);
/// Poll period of the wake gate while A is held (never shorter: a sleep under 10 ms starves the idle task).
pub const K_WAKE_POLL: Millis = Millis::new(10);
/// Rail width, expanded, in pixels.
pub const K_RAIL_W: u16 = 48;
/// Rail width, collapsed, in pixels.
pub const K_RAIL_W_SLIM: u16 = P_RAIL_SLIM;
/// Header bar height in pixels.
pub const K_HEADER_H: u16 = 18;
/// Bars of the level band (6 px bars, 2 px gaps).
pub const K_BAND_BARS: usize = 17;
/// Toast panel height in pixels, docked at the bottom.
pub const K_TOAST_H: u16 = 58;
/// First list row, in pixels from the top.
pub const K_ROWS_TOP: u16 = 22;
/// The status line, in pixels from the top.
pub const K_STATUS_Y: u16 = 188;

/// A list row height and how many such rows fit between [`K_ROWS_TOP`] and [`K_STATUS_Y`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RowFit {
    pub row_h: u16,
    pub rows: u16,
}

const fn row_fit(row_h: u16) -> RowFit {
    RowFit {
        row_h,
        rows: (K_STATUS_Y - K_ROWS_TOP) / row_h,
    }
}

/// Rows that fit: one-line rows of 24 px, two-line rows of 27 px, derived.
pub const K_VISIBLE_ROWS: [RowFit; 2] = [row_fit(24), row_fit(27)];

// --- Transcription -------------------------------------------

/// After a sync session found no saved network or could not join, a wake does not start another
/// for this long.
pub const P_TX_JOIN_COOLDOWN: Millis = Millis::from_secs(15 * 60);
/// Longest time the device stays awake past its idle time to finish the queue.
pub const P_TX_AWAKE_MAX: Millis = Millis::from_secs(15 * 60);
/// No sync session starts below this battery percent (same as [`P_WEB_BAT_MIN`]).
pub const P_TX_BAT_MIN: u8 = 15;
/// Attempts per memo and sync session for a transient failure.
pub const P_TX_TRIES: u8 = 3;
/// Pause between two attempts of the same memo within one session.
pub const P_TX_RETRY_WAIT: Millis = Millis::from_secs(30);
/// The speech-to-text model.
pub const P_TX_MODEL: &str = "gpt-transcribe";
/// The service's largest accepted upload.
pub const P_TX_UPLOAD_MAX: Bytes = Bytes::new(25_000_000);
/// One request (upload and answer) gives up after this.
pub const P_TX_TIMEOUT: Millis = Millis::from_secs(300);
/// Longest API key accepted on the page, in characters.
pub const P_TX_KEY_MAX: usize = 256;
/// Lines of the transcript shown in the memo detail on the device.
pub const P_TX_PREVIEW: usize = 3;
/// Largest queue count drawn next to the glyph; more shows `99+`.
pub const P_TX_COUNT_MAX: u8 = 99;

// --- Transcription: further constants ----------------------------------

/// Longest part sent in one request, in 16-bit audio (a µ-law part holds twice that much recording, 4
/// minutes in 3.84 MB); a longer memo is split. It was 10 minutes (19.2 MB, 20 minutes
/// of µ-law) until the field days: every request over 11 MB was lost, the largest that got through
/// was 6.9 MB.
pub const K_TX_PART: Millis = Millis::from_secs(2 * 60);
/// A cut is placed at the quietest 100 ms frame within this of the [`K_TX_PART`] mark.
pub const K_TX_SPLIT_WINDOW: Millis = Millis::from_secs(15);
/// Card read per TLS write.
pub const K_TX_CHUNK: Bytes = K_WEB_CHUNK;
/// No byte sent or received for this long ends the request as a timeout.
pub const K_TX_STALL: Millis = Millis::from_secs(30);
/// Largest answer body accepted; larger is *bad answer*.
pub const K_TX_ANSWER_MAX: Bytes = Bytes::kib(64);
/// Longest failure reason stored and shown, in characters.
pub const K_TX_REASON_MAX: usize = 24;
/// How much of the transcript the `store` thread reads for the device's preview.
pub const K_TX_PREVIEW_BYTES: Bytes = Bytes::new(512);
/// The service host, also the TLS server name.
pub const K_TX_HOST: &str = "api.openai.com";
/// The transcription request.
pub const K_TX_PATH: &str = "/v1/audio/transcriptions";
/// The free key check.
pub const K_TX_CHECK_PATH: &str = "/v1/models";
/// The memo state files, below the card's root.
pub const K_TX_STATE_DIR: &str = crate::card_path!("TX");
/// The WAV sample format of a sent part µ-law.
pub const K_TX_FORMAT: TxFormat = TxFormat::MuLaw;
/// The `tx` thread reports upload progress at most once per this many percent.
pub const K_TX_PROGRESS_STEP: u8 = 10;

/// The sample format of the WAV parts sent to the service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TxFormat {
    Pcm16,
    Pcm8,
    MuLaw,
}

// --- Organising ----------------------------------------------

/// The language model; the one place the id is written. The
/// timeout is a measured value.
pub const P_ORG_MODEL: &str = "gpt-6-luna";
/// One organising request gives up after this: measured 1.2 to 4.9 s a request.
pub const P_ORG_TIMEOUT: Millis = Millis::from_secs(30);
/// Most rounds (requests) one memo may take, follow-ups included.
pub const P_ORG_ROUNDS: u8 = 3;
/// Most organising requests in flight at once, beside one upload.
pub const P_ORG_PARALLEL: u8 = 1;
/// Attempts per memo and sync session for a transient failure.
pub const P_ORG_TRIES: u8 = 3;
/// Longest generated title stored, in characters (`P_ORG_TITLE_MAX`); a longer one ends at a word
/// with an ellipsis within it (`text::clip_words`).
pub const P_ORG_TITLE_MAX: usize = 40;
/// Most summary bullets generated.
pub const P_SUMMARY_MAX: usize = 3;
/// Most tasks, and separately events and changes, one short memo may create.
pub const P_ITEMS_MAX: usize = 10;
/// Most summary bullets for a long memo; between the two the limit grows with the transcript's
/// length (`organise::limits`).
pub const P_SUMMARY_LONG: usize = 8;
/// Most tasks, and separately events and changes, for a long memo.
pub const P_ITEMS_LONG: usize = 25;
/// Most project names sent to transcription as hints.
pub const P_TX_HINTS_MAX: usize = 20;
/// The amount the device handles without data loss or a broken screen.
pub const P_CAPACITY: Capacity = Capacity {
    memos: 1_000,
    tasks: 2_000,
    events: 1_000,
    projects: 100,
    tags: 200,
};
/// Most tasks or events sent as candidates in one follow-up round.
pub const P_EDIT_CANDIDATES: usize = 200;
/// Most questions one memo (or answer) may raise.
pub const P_QST_PER_MEMO: usize = 3;
/// Most questions waiting at once.
pub const P_QST_MAX: usize = 20;
/// LATER on a reminder alerts again after this.
pub const P_REMIND_SNOOZE: Millis = Millis::from_secs(10 * 60);
/// A reminder missed by more than this is shown as missed, without a tone.
pub const P_REMIND_LATE: Millis = hours(24);
/// Most instances one series may create.
pub const P_REPEAT_MAX: usize = 100;
/// Latest end of a series after its first instance, in years.
pub const P_REPEAT_HORIZON_YEARS: u8 = 2;
/// A done task stays at the end of the Tasks list this many days after it was done.
pub const P_TASKS_DONE_DAYS: u32 = 7;
/// The hours the Calendar's day view shows at least: first hour, last hour.
pub const P_CAL_DAY: (u8, u8) = (8, 18);
/// Narrowest block of an event on Home's timeline band, in pixels.
pub const P_TIMELINE_MIN: u16 = 2;

/// The most the device holds of each kind (`P_CAPACITY`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Capacity {
    pub memos: u32,
    pub tasks: u32,
    pub events: u32,
    pub projects: u32,
    pub tags: u32,
}

// --- Organising: further constants ----------------------------------

/// The service host, also the TLS server name.
pub const K_ORG_HOST: &str = "api.openai.com";
/// The organising request (Responses API).
pub const K_ORG_PATH: &str = "/v1/responses";
/// The schema version written into every result; raised with any change of the answer's shape.
pub const K_ORG_SCHEMA: u32 = 3;
/// `reasoning.effort` sent with [`P_ORG_MODEL`].
pub const K_ORG_EFFORT: &str = "none";
/// `max_output_tokens`: the answer the service can write within [`P_ORG_TIMEOUT`] (1.05 s + 6.5 ms a
/// token, measured; about 20 s at this limit), which holds 25 tasks with room to spare. 500
/// cut task lists of 10 to 25 items on the field days.
pub const K_ORG_OUTPUT_MAX: u32 = 3_000;
/// Largest answer body accepted; larger is a transient *bad answer*.
pub const K_ORG_ANSWER_MAX: Bytes = Bytes::kib(64);
/// Longest transcript sent; longer is memo-permanent *Too long*.
pub const K_ORG_TRANSCRIPT_MAX: Bytes = Bytes::kib(128);
/// No byte sent or received for this long ends the request as a timeout.
pub const K_ORG_STALL: Millis = Millis::from_secs(30);
/// Days of calendar sent before the recording day.
pub const K_ORG_CAL_BEFORE: u32 = 2;
/// Days of calendar sent after the recording day.
pub const K_ORG_CAL_AFTER: u32 = 14;
/// Longest organise failure reason, in characters.
pub const K_ORG_REASON_MAX: usize = 24;
/// The organise state files, below the card's root.
pub const K_ORG_DIR: &str = crate::card_path!("ORG");
/// The master copy of tasks, events and projects: snapshot, journal, index.
pub const K_AGENDA_DIR: &str = crate::card_path!("DATA");
/// The journal is folded into a new snapshot when it grows past this.
pub const K_JOURNAL_COMPACT: Bytes = Bytes::kib(256);
/// The index carries what the screens need for today and this many days ahead.
pub const K_INDEX_DAYS: u32 = 14;
/// A reminder further ahead than this is armed with a re-arm wake.
pub const K_ALARM_REACH: Millis = days(27);
/// Longest project or tag name, in characters.
pub const K_NAME_MAX: usize = 40;
/// Longest description, notes or summary bullet stored, in characters.
pub const K_TEXT_MAX: usize = 2_000;
/// Rows per page of the page's task, memo and tag lists.
pub const K_WEB_ROWS: usize = 50;

// --- Settings, reminders, battery, the card's folder ---

// Only used in constants, so a bad time is a compile error; the esp toolchain's clippy (newer than
// the pinned one) flags the `panic!` of a `const fn` where the pinned one does not.
#[allow(clippy::panic)]
const fn clock(hour: u8, minute: u8) -> Clock {
    match Clock::new(hour, minute) {
        Some(clock) => clock,
        None => panic!("not a time of day"),
    }
}

/// The length of an event with a start time and no end: the default of the setting.
pub const P_EVT_LEN: Millis = hours(1);
/// The values of the `EVENT LENGTH` setting, in the order it steps (`P_EVT_LEN` is the middle one).
pub const P_EVT_LEN_STEPS: [Millis; 3] = [Millis::from_secs(30 * 60), hours(1), hours(2)];
/// "Morning", a reminder with a day and no time, and "the weekend": the default.
pub const P_MORNING: Clock = clock(9, 0);
/// The values of the `MORNING` setting, in the order it steps.
pub const P_MORNING_STEPS: [Clock; 4] = [clock(7, 0), clock(8, 0), clock(9, 0), clock(10, 0)];
/// "Noon", "Mittag", "lunchtime".
pub const P_MIDDAY: Clock = clock(12, 0);
/// "Afternoon", "Nachmittag".
pub const P_AFTERNOON: Clock = clock(15, 0);
/// "Evening", "Abend", "tonight".
pub const P_EVENING: Clock = clock(19, 0);
/// The day "the weekend" means.
pub const P_WEEKEND_DAY: Weekday = Weekday::Sat;
/// A battery reading counts only after the radio, speaker and microphone were off this long.
pub const P_BAT_REST: Millis = Millis::from_secs(2);
/// The shown level goes up a step only when this many rest readings in a row agree.
pub const P_BAT_RISE: u8 = 2;
/// Battery saver starts at or below this level, in percent.
pub const P_BAT_SAVER: u8 = 20;
/// The low-battery warning at or below this level, in percent.
pub const P_BAT_WARN: u8 = 10;
/// In `FAST` and `SUPER FAST` the panel's analog supply stays on this long after the last screen
/// change, then it is switched off .
pub const P_DRAW_HOLD: Millis = Millis::from_secs(2);
/// The Tasks `WEEK` view reaches from today to today plus this many days.
pub const P_TASKS_WEEK: u32 = 7;

/// Longest transcript the transcript view loads, as [`K_ORG_TRANSCRIPT_MAX`].
pub const K_TRANSCRIPT_VIEW_MAX: Bytes = Bytes::kib(128);
/// The card's root folder as a literal, for `concat!` and format strings: the one place the name is
/// written. Every card path is `card_path!`, and the root alone is `card_root!()`.
#[macro_export]
macro_rules! card_root {
    () => {
        "NOTA"
    };
}

/// A path below the card's root folder as one literal: `card_path!("TX/R0000123.TXS")`. As a format
/// string it takes positional arguments: `format!(card_path!("R{:07}.WAV"), n)`.
#[macro_export]
macro_rules! card_path {
    ($rest:literal) => {
        concat!($crate::card_root!(), "/", $rest)
    };
}

/// The card's root folder (every path is built from it).
pub const K_CARD_ROOT: &str = card_root!();
/// The first word of a download's file name (`NOTA 2026-10-21 1403.wav`).
pub const K_DOWNLOAD_PREFIX: &str = "NOTA";
/// When a pointer on the page's week grid becomes a drag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DragStart {
    /// A mouse or finger that moves at least this many CSS pixels starts a drag.
    pub px: u32,
    /// A touch held this long starts a drag without moving.
    pub hold: Millis,
}

/// A pointer that moves less and lifts sooner is a tap.
pub const K_DRAG_START: DragStart = DragStart {
    px: 6,
    hold: Millis::new(250),
};
/// A dragged start or end snaps to this.
pub const K_DRAG_STEP: Millis = Millis::from_secs(15 * 60);

// --- Interfaces: outlet, API, data file, passwords ----------

/// A cap in events and in bytes, whichever is reached first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventCap {
    pub events: u32,
    pub bytes: Bytes,
}

/// An amount of money in millionths of a US dollar, so prices stay integers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MicroUsd(u32);

impl MicroUsd {
    pub const fn new(micro: u32) -> MicroUsd {
        MicroUsd(micro)
    }

    pub const fn get(self) -> u32 {
        self.0
    }
}

/// The outbox's cap; beyond it the oldest events are dropped and a gap is reported.
pub const P_OUT_MAX: EventCap = EventCap {
    events: 2_000,
    bytes: Bytes::mib(4),
};
/// At most this much in one delivery.
pub const P_OUT_BATCH: EventCap = EventCap {
    events: 20,
    bytes: Bytes::kib(64),
};
/// One delivery or pull request gives up after this.
pub const P_OUT_TIMEOUT: Millis = Millis::from_secs(20);
/// Failed deliveries in one session before the outlet waits for the next session.
pub const P_OUT_TRIES: u32 = 3;
/// A longer recording's audio is not sent to the outlet.
pub const P_OUT_AUDIO_MAX: Millis = Millis::from_secs(30 * 60);
/// A transcript longer than this is cut in the event and marked as cut.
pub const P_OUT_TEXT_MAX: Bytes = Bytes::kib(128);
/// At most this many commands are applied from one pull; the rest wait for the next.
pub const P_PULL_MAX: u32 = 50;
/// The longest external reference, in bytes.
pub const P_EXT_REF_MAX: usize = 128;
/// The shortest page password, in characters.
pub const P_AUTH_MIN: usize = 8;
/// Failed logins in a row before the login waits.
pub const P_AUTH_TRIES: u32 = 5;
/// The wait after [`P_AUTH_TRIES`] failures, and again after each further failure.
pub const P_AUTH_LOCK: Millis = Millis::from_secs(5 * 60);
/// API tokens that can exist at once.
pub const P_API_TOKENS: usize = 3;
/// Items per page of an API list.
pub const P_API_PAGE: usize = 50;
/// The transcription price per audio minute, the default of a setting.
pub const P_PRICE_TX: MicroUsd = MicroUsd::new(4_500);
/// The language model's price per million input tokens, the default of a setting.
pub const P_PRICE_IN: MicroUsd = MicroUsd::new(100_000);
/// The language model's price per million output tokens, the default of a setting.
pub const P_PRICE_OUT: MicroUsd = MicroUsd::new(500_000);
/// Characters per token where a model answer reports no usage.
pub const P_COST_CHARS: u32 = 4;
/// Months of usage kept for the overview; older months are summed into the total.
pub const P_COST_MONTHS: u32 = 24;

/// The format version of events, commands, the API and the data file.
pub const K_OUT_FORMAT: u32 = 1;
/// Longest outlet URL, in bytes.
pub const K_OUT_URL_MAX: usize = 512;
/// Longest outlet token, in bytes (as [`P_TX_KEY_MAX`]).
pub const K_OUT_TOKEN_MAX: usize = 256;
/// One request body in PSRAM: a batch up to [`P_OUT_BATCH`], or one event alone with its
/// transcript cut to [`P_OUT_TEXT_MAX`] (escaped).
pub const K_OUT_BODY_MAX: Bytes = Bytes::kib(320);
/// Largest outlet answer; a longer one is an outlet problem.
pub const K_OUT_ANSWER_MAX: Bytes = Bytes::kib(64);
/// In web mode, events wait this long for more of the same action before a delivery.
pub const K_OUT_WEB_DELAY: Millis = Millis::from_secs(10);
/// Bytes per second assumed for an audio request: its deadline is [`P_OUT_TIMEOUT`] plus the size
/// over this (stalls still end at [`K_TX_STALL`]).
pub const K_OUT_AUDIO_RATE: Bytes = Bytes::new(50_000);
/// Before-rows kept for the page's undo of command changes.
pub const K_OUT_UNDO: usize = 100;
/// The record kinds sent at the head of the next delivery.
pub const K_OUT_PRIORITY: [&str; 2] = ["gap", "command.result"];
/// PBKDF2 iterations; stored with the hash so a later change keeps old hashes readable. Measured
/// on the board (10 000 took 1.71 s per login on the board, so 2 500 takes about 0.43 s; the
/// target is at most 0.5 s per login at web mode's CPU speed).
pub const K_AUTH_ITER: u32 = 2_500;
/// Password salt, in bytes.
pub const K_AUTH_SALT: usize = 16;
/// Login cookies held at once; the oldest goes.
pub const K_AUTH_SESSIONS: usize = 8;
/// Entropy of an API token, in bits (`nota_` + 32 base32 characters).
pub const K_API_TOKEN_BITS: u32 = 160;
/// Largest data file the page accepts (`Content-Length`), parsed while it streams.
pub const K_IMP_MAX: Bytes = Bytes::mib(8);
/// The slowest rate an upload may have (bytes per second): its body is awaited for
/// `K_WEB_IO_TIMEOUT` plus its length at this rate, not for `K_WEB_IO_TIMEOUT` per read.
pub const K_IMP_RATE: Bytes = Bytes::kib(8);
/// A previewed import waits this long for its apply.
pub const K_IMP_HOLD: Millis = Millis::from_secs(5 * 60);
/// MCP protocol versions answered, newest first.
pub const K_MCP_VERSIONS: [&str; 2] = ["2026-07-28", "2025-11-25"];
/// Budget of `/a/more.js`.
pub const K_WEB_MORE_JS: Bytes = Bytes::kib(12);
/// Budget of `/a/more.css`.
pub const K_WEB_MORE_CSS: Bytes = Bytes::kib(6);

// --- Field log v4 -----------------------------

/// The most screen and gesture entries of a session's timeline; the rest is counted as dropped.
pub const P_FLD_TIMELINE: usize = 256;
/// The most user markers of a session.
pub const P_FLD_MARKS: usize = 99;
/// The event lines a `fieldlog` build keeps in a session, and the bytes of their text (PSRAM).
pub const K_FLD_EVENTS: usize = 512;
pub const K_FLD_EVENTS_TEXT: usize = 24 * 1024;
/// The `app` thread's new-low lines: at most this many a session, only below the free bytes.
pub const K_STK_LOW_LINES: usize = 16;
pub const K_STK_LOW_BELOW: u32 = 4_096;

// --- Field fixes: field log v5, dates, projects ----------

/// Sessions in a row a memo's transcription or organising may fail (every attempt of the session
/// used up, or a timed-out attempt) before it is set aside; attempts that never reached the service
/// do not count.
pub const P_SET_ASIDE: u32 = 3;
/// A "tomorrow" in a memo recorded from midnight up to this local time is asked about.
pub const P_SMALL_HOURS_END: Clock = clock(6, 0);
/// One step (one line) of the summary's scroll on the workbench.
pub const P_SUMMARY_SCROLL: Millis = Millis::from_secs(1);
/// The scroll rests this long on its first and its last page.
pub const P_SUMMARY_PAUSE: Millis = Millis::from_secs(3);
/// The player's progress bar is redrawn at most this often.
pub const P_PLAY_STEP_MIN: Millis = Millis::from_secs(1);
/// Most words of the user's own vocabulary list.
pub const P_VOCAB_MAX: usize = 30;
/// Longest word or name of that list, in characters.
pub const P_VOCAB_WORD_MAX: usize = 32;
/// Most names sent as spelling hints with one upload (product names, vocabulary, projects and
/// aliases together).
pub const P_HINTS_TOTAL_MAX: usize = 50;
/// Most aliases one project holds.
pub const P_ALIASES_MAX: usize = 5;
/// Levels of sub-projects: a sub-project has none of its own.
pub const P_SUBPROJECT_DEPTH: usize = 1;
/// While awake, the field-test build records heap, stacks, battery and CPU this often (set at
/// build time within [`P_FLD_POLL_AWAKE_RANGE`]).
pub const P_FLD_POLL_AWAKE: Millis = Millis::from_secs(5);
/// The build-time range of [`P_FLD_POLL_AWAKE`]: 1 to 5 s.
pub const P_FLD_POLL_AWAKE_RANGE: (Millis, Millis) = (Millis::from_secs(1), Millis::from_secs(5));
/// While asleep, the field-test build wakes on a timer this often (set at build time within
/// [`P_FLD_POLL_ASLEEP_RANGE`]).
pub const P_FLD_POLL_ASLEEP: Millis = Millis::from_secs(30 * 60);
/// The build-time range of [`P_FLD_POLL_ASLEEP`]: 15 to 30 min.
pub const P_FLD_POLL_ASLEEP_RANGE: (Millis, Millis) =
    (Millis::from_secs(15 * 60), Millis::from_secs(30 * 60));
/// The card space the field log may use in all its files before the oldest is dropped.
pub const P_FLD_ROOM: Bytes = Bytes::new(K_FLD_FILES as u64 * FLD_FILE_BYTES);

/// One field-log file's size, 4 MiB; the storage crate's `fieldlog::FILE_MAX` is this constant.
pub const FLD_FILE_BYTES: u64 = 4 * 1024 * 1024;
/// Most time one memo's attempts and waits may use in a session, each step.
pub const K_TX_MEMO_SESSION: Millis = Millis::from_secs(600);
/// Records of one session kept in the field-test build (PSRAM).
pub const K_FLD_RECORDS: usize = 512;
/// The field-test build hands its lines to the `store` when this many wait.
pub const K_FLD_FLUSH: usize = 256;
/// Field-log files that fill [`P_FLD_ROOM`]: 64 MiB of [`FLD_FILE_BYTES`] files.
pub const K_FLD_FILES: u32 = 16;
/// The vocabulary's NVS value, UTF-8, one word per line.
pub const K_VOCAB_BYTES: usize = 2_048;
/// Items one small-hours question moves; beyond it the rest keep the provisional day.
pub const K_QST_DAY_CANDIDATES: usize = 16;
/// A transcript of up to this many bytes (about 400 words) keeps the short limits of
/// `P_SUMMARY_MAX` and `P_ITEMS_MAX`.
pub const K_LIMIT_BASE_BYTES: usize = 2_400;
/// Beyond [`K_LIMIT_BASE_BYTES`] the summary gets one more bullet per this many further bytes.
pub const K_BULLET_STEP_BYTES: usize = 2_400;
/// Beyond [`K_LIMIT_BASE_BYTES`] each list gets one more item per this many further bytes.
pub const K_ITEM_STEP_BYTES: usize = 400;

// --- Product foundation: update, card encryption, lock ----------

/// A session or web mode looks for a new release at most this often.
pub const P_UPD_CHECK: Millis = hours(24);
/// The radio time one look adds to a session that runs anyway: the budget after which the look asks for no further manifest.
/// Measured on the board: about 2.3 s for each TLS connection, three for the list and the first manifest (the list's host,
/// the asset's host, the file's host after the redirect) and two for each further manifest, so 15 s reaches the third manifest.
pub const P_UPD_LOOK: Millis = Millis::from_secs(15);
/// One request to the release source gives up after this.
pub const P_UPD_TIMEOUT: Millis = Millis::from_secs(20);
/// A download stops after this; the part on the card is kept for a resume.
pub const P_UPD_DL_MAX: Millis = Millis::from_secs(600);
/// The battery percentage an update needs to start, unless the device runs on USB power.
pub const P_UPD_BAT: u8 = 30;
/// Free card space an update needs (the new image, the kept old one, a margin).
pub const P_UPD_ROOM: Bytes = Bytes::mib(16);
/// A new version that has not reached a healthy start within this after its first boot counts as
/// failed.
pub const P_UPD_HEALTHY: Millis = Millis::from_secs(60);
/// From the owner's confirmation to the new version's healthy start. Measured on the board with a 5.7 MB image on the home
/// network: 173 s (the join 7 s, the list and the manifest 7 s, the download 24 s, the checks and the keeping 47 s, B's copy 82 s, A's start 4 s).
pub const P_UPD_INSTALL: Millis = Millis::from_secs(180);
/// Installs of one image the updater tries before it gives the old version back.
pub const P_UPD_TRIES: u32 = 2;
/// Releases of the chosen channel the page lists to choose from.
pub const P_UPD_LIST: usize = 10;

/// The release channel an update looks in (the setting `P_UPD_CHANNEL`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateChannel {
    /// Releases only.
    Stable,
    /// Releases and pre-releases.
    Preview,
}

impl UpdateChannel {
    /// The word of the setting and the page.
    pub const fn name(self) -> &'static str {
        match self {
            UpdateChannel::Stable => "stable",
            UpdateChannel::Preview => "preview",
        }
    }
}

/// The channel before the owner changes it.
pub const P_UPD_CHANNEL: UpdateChannel = UpdateChannel::Stable;

/// The app image (A) above this fails the build; `tools/size/report.py` holds the
/// same number and a test compares them.
pub const P_SIZE_A: Bytes = Bytes::kib(6656);
/// The updater image (B) above this fails the build; its slot is 1 MiB.
pub const P_SIZE_B: Bytes = Bytes::kib(896);

/// Presses in an unlock pattern: the default and the range the owner may set.
pub const P_DLOCK_N: usize = 4;
pub const P_DLOCK_N_RANGE: (usize, usize) = (3, 5);
/// Wrong patterns in a row before the PIN is required.
pub const P_DLOCK_PATTERN_TRIES: u32 = 2;
/// Holding B this long clears the pattern's entry.
pub const P_DLOCK_CLEAR: Millis = Millis::from_secs(1);
/// Failed entries in a row without a wait: the wrong patterns and three wrong PINs.
pub const P_DLOCK_FREE: u32 = 5;
/// A wait that starts at failure number `from_failure` and holds until the next step begins.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DlockWaitStep {
    pub from_failure: u32,
    pub wait: Millis,
}

/// The wait before the next entry: 1 min after failure 6, 5 min after 7, 15 min after 8, 1 h after 9
/// and later.
pub const P_DLOCK_WAIT: [DlockWaitStep; 4] = [
    DlockWaitStep {
        from_failure: 6,
        wait: Millis::from_secs(60),
    },
    DlockWaitStep {
        from_failure: 7,
        wait: Millis::from_secs(300),
    },
    DlockWaitStep {
        from_failure: 8,
        wait: Millis::from_secs(900),
    },
    DlockWaitStep {
        from_failure: 9,
        wait: Millis::from_secs(3600),
    },
];
/// From this failure on the combination lock says how many tries are left before the wipe.
pub const P_DLOCK_WARN: u32 = 9;
/// The failure that wipes the device when the wipe is on (a setting, off by default).
pub const P_DLOCK_WIPE: u32 = 12;
/// The PIN's digits, fixed.
pub const P_PIN_LEN: usize = 4;
/// Two buttons down within this count as one `A+B` symbol of a pattern (until the spike S-B says otherwise).
pub const P_CHORD_LOCK: Millis = P_CHORD;

/// The USB drive reads at least this many bytes a second from an encrypted card;
/// 500 KB/s with KB = 1000 B.
pub const P_USB_RATE: Bytes = Bytes::new(500_000);
/// From pressing A on a sleeping device to the first sample in the file; the spike S-C
/// measured 517 ms with the early codec.
pub const P_REC_START: Millis = Millis::new(600);
/// Crash records a device keeps.
pub const P_CRASH_KEEP: usize = 5;

/// The wait after `failures` failed entries in a row, none up to [`P_DLOCK_FREE`].
pub const fn dlock_wait(failures: u32) -> Option<Millis> {
    let mut wait = None;
    let mut i = 0;
    while i < P_DLOCK_WAIT.len() {
        if failures >= P_DLOCK_WAIT[i].from_failure {
            wait = Some(P_DLOCK_WAIT[i].wait);
        }
        i += 1;
    }
    wait
}

const fn dlock_wait_rises() -> bool {
    let mut i = 1;
    while i < P_DLOCK_WAIT.len() {
        let (a, b) = (P_DLOCK_WAIT[i - 1], P_DLOCK_WAIT[i]);
        if a.from_failure >= b.from_failure || a.wait.get() >= b.wait.get() {
            return false;
        }
        i += 1;
    }
    true
}

/// The data generation of this firmware.
pub const K_DATA_GEN: u32 = 1;
/// B's own version, an integer; A's manifest names the oldest it needs.
pub const K_UPDATER_VERSION: u32 = 1;
/// The image descriptor's magic.
pub const K_IMAGE_MAGIC: &str = "NOTAIMG1";
/// As `manifest.json`'s `board`.
pub const K_BOARD_ID: &str = "waveshare-esp32-s3-epaper-1.54-v2";
/// The update's card folder.
pub const K_UPD_DIR: &str = crate::card_path!("UPD");
/// The owner's card file.
pub const K_CARD_FILE: &str = crate::card_path!("FIRMWARE.BIN");
/// The download's buffer.
pub const K_DL_CHUNK: Bytes = Bytes::kib(16);
/// B's read-write-verify unit.
pub const K_COPY_CHUNK: Bytes = Bytes::kib(16);
/// The first encrypted sector: 1 MiB, the usual card alignment.
pub const K_CRYPT_DATA_LBA: u32 = 2_048;
/// PBKDF2 rounds of the pattern and PIN hashes, as the page password's [`K_AUTH_ITER`].
pub const K_LOCK_ITER: u32 = 2_500;
/// The microphone ring kept before the hold is decided (the spike S-C kept it).
pub const K_PREROLL: Millis = Millis::from_secs(1);

// --- Connectors ----------

/// A button wake starts a session for a connection whose last read is older than this.
pub const P_CONN_STALE: Millis = hours(4);
/// While web mode runs, a change on the device reaches the other side within about this delay.
pub const P_CONN_WEB_DELAY: Millis = Millis::from_secs(30);
/// One request to a provider gives up after this.
pub const P_CONN_TIMEOUT: Millis = Millis::from_secs(20);
/// A connection's work in one session stops after this; the rest waits for the next session.
pub const P_CONN_BUDGET: Millis = Millis::from_secs(60);
/// Failed requests of one connection in one session before it waits for the next session.
pub const P_CONN_TRIES: u32 = 3;
/// At most this many changes from the other side are applied from one read.
pub const P_CONN_APPLY_MAX: usize = 200;
/// Events that ended up to this long ago are kept in sync.
pub const P_CONN_PAST: Millis = days(7);
/// Events that start up to this far ahead are kept in sync.
pub const P_CONN_AHEAD: Millis = days(90);
/// Tasks done on the other side longer ago than this are not imported.
pub const P_CONN_DONE_PAST: Millis = days(7);
/// At most this many lists of the task connection are synced (each one a project).
pub const P_CONN_LISTS: usize = 20;
/// A Connect started on the page must come back within this; afterwards its verifier is forgotten.
pub const P_SIGN_WAIT: Millis = Millis::from_secs(10 * 60);
/// The longest CalDAV server address, in bytes.
pub const P_CONN_URL_MAX: usize = 256;
/// The longest CalDAV user name, in bytes.
pub const P_CONN_USER_MAX: usize = 128;
/// The longest app password, client id or client secret the page accepts, in bytes.
pub const P_CONN_PASS_MAX: usize = 256;
/// ICS subscriptions at once (COULD).
pub const P_ICS_SUBS: usize = 3;
/// A subscription's file larger than this is refused; it is read in pieces, never whole.
pub const P_ICS_MAX: Bytes = Bytes::mib(2);

/// One link's text (id, version, href, occurrence id together); a longer one makes the item
/// not synced.
pub const K_CONN_LINK_MAX: usize = 512;
/// One answer body held in PSRAM; a longer one is a failure of the request.
pub const K_CONN_BODY_MAX: usize = 256 * 1024;
/// A CalDAV listing's answer (`sync-collection`, `PROPFIND` of the members, `calendar-query`): scanned in pieces, never held, so
/// its bound is time and not memory; a longer one is a failure of the request.
pub const K_CONN_REPORT_MAX: usize = 4 * 1024 * 1024;
/// One remote object's raw text; larger is refused as that item's problem (`text::ical::Reader::new`).
pub const K_CONN_ITEM_MAX: usize = 64 * 1024;
/// Read size from the connection into the scanners.
pub const K_CONN_PIECE: usize = 2 * 1024;
/// Items handed from `tx` to the App at once, and hrefs per `calendar-multiget`.
pub const K_CONN_BATCH: usize = 20;
/// Page size asked of Graph (`$top`, `odata.maxpagesize`) and Google (`maxResults`).
pub const K_CONN_PAGE: usize = 50;
/// Margin beyond [`P_CONN_AHEAD`] that a windowed delta covers.
pub const K_CONN_SLACK: Millis = days(7);
/// A windowed cursor is started again when the window has slid this far.
pub const K_CONN_REBASE: Millis = days(7);
/// Redirects followed in CalDAV discovery, same host only.
pub const K_CONN_REDIRECTS: u32 = 3;
/// A stored refresh token or app password (NVS).
pub const K_CONN_SECRET_MAX: usize = 4_096;
/// An access token in RAM.
pub const K_CONN_ACCESS_MAX: usize = 4_096;
/// PKCE verifier bytes (43 characters base64url).
pub const K_SIGN_VERIFIER: usize = 32;
/// State bytes (22 characters base64url).
pub const K_SIGN_STATE: usize = 16;
/// Hrefs or ids of one unfinished read kept in `NOTA/CONN/Cn.PND`.
pub const K_CONN_SEEN_MAX: usize = 2_000;

// --- Derived helpers ---------------------------------------------------------------------

/// Bytes of a [`K_TX_PART`] in the capture format: header plus 16 kHz mono 16-bit samples.
pub const fn tx_part_bytes() -> u64 {
    crate::recording::WAV_HEADER_LEN + K_TX_PART.get() / 1000 * crate::recording::PCM_BYTES_PER_SEC
}

/// Samples in one audio block (16-bit mono).
pub const fn block_samples() -> u64 {
    K_BLOCK.get() / 2
}

/// Duration of one audio block in whole milliseconds.
pub const fn block_millis() -> u64 {
    block_samples() * 1000 / P_SAMPLE_RATE.get() as u64
}

/// `floor(P_CHECKPOINT / block) − 1`: with block and sync latency the loss stays under
/// `P_CHECKPOINT`.
pub const fn checkpoint_blocks() -> u32 {
    (P_CHECKPOINT.get() / block_millis()).saturating_sub(1) as u32
}

/// Samples in the shortest capture that is kept.
pub const fn min_keep_samples() -> u64 {
    P_MIN_KEEP.get() * P_SAMPLE_RATE.get() as u64 / 1000
}

/// Samples in the longest capture (`P_MAX_REC`).
pub const fn max_rec_samples() -> u64 {
    P_MAX_REC.get() * P_SAMPLE_RATE.get() as u64 / 1000
}

const _: () = assert!(P_VOLUME_STEPS.len() == crate::volume::VolumeLevel::COUNT as usize);
const _: () = assert!(K_VOL_MAP.len() == P_VOLUME_STEPS.len());
const _: () = assert!(K_BLOCK.get() >= P_WRITE_BATCH.get());
const _: () = assert!(K_WEB_WORKERS >= P_WEB_CLIENTS);
const _: () = assert!(K_WEB_CHUNK.get() <= K_BLOCK.get());
const _: () = assert!(K_WAKE_POLL.get() >= 10);
const _: () = assert!(K_RAIL_W_SLIM < K_RAIL_W);
const _: () = assert!(P_TX_BAT_MIN == P_WEB_BAT_MIN);
const _: () = assert!(tx_part_bytes() < P_TX_UPLOAD_MAX.get());
const _: () = assert!(K_TX_CHUNK.get() <= K_BLOCK.get());
const _: () = assert!(K_TX_STALL.get() <= P_TX_TIMEOUT.get());
const _: () = assert!(K_ORG_STALL.get() <= P_ORG_TIMEOUT.get());
const _: () = assert!(P_ORG_PARALLEL >= 1 && P_ORG_TRIES >= 1 && P_ORG_ROUNDS >= 1);
const _: () = assert!(P_REMIND_SNOOZE.get() < P_REMIND_LATE.get());
const _: () = assert!(K_ALARM_REACH.get() < days(28).get());
const _: () = assert!(P_CAL_DAY.0 < P_CAL_DAY.1 && P_CAL_DAY.1 <= 24);
const _: () = assert!(K_ORG_REASON_MAX == K_TX_REASON_MAX);
const _: () = assert!(P_EVT_LEN_STEPS[1].get() == P_EVT_LEN.get());
const _: () = assert!(P_MORNING_STEPS[2].secs_of_day() == P_MORNING.secs_of_day());
const _: () = assert!(P_BAT_WARN < P_BAT_SAVER && P_BAT_SAVER <= 100);
const _: () = assert!(P_BAT_RISE >= 1);
const _: () = assert!(P_OUT_BATCH.bytes.get() <= K_OUT_BODY_MAX.get());
const _: () = assert!(P_OUT_TEXT_MAX.get() <= K_OUT_BODY_MAX.get());
const _: () = assert!(
    P_OUT_BATCH.events <= P_OUT_MAX.events && P_OUT_BATCH.bytes.get() <= P_OUT_MAX.bytes.get()
);
const _: () = assert!(K_OUT_TOKEN_MAX == P_TX_KEY_MAX);
const _: () = assert!(P_DLOCK_WAIT[0].from_failure == P_DLOCK_FREE + 1);
const _: () = assert!(dlock_wait_rises());
const _: () = assert!(P_DLOCK_N_RANGE.0 <= P_DLOCK_N && P_DLOCK_N <= P_DLOCK_N_RANGE.1);
const _: () = assert!(P_DLOCK_PATTERN_TRIES < P_DLOCK_FREE);
const _: () = assert!(P_DLOCK_WARN <= P_DLOCK_WIPE && P_DLOCK_FREE < P_DLOCK_WARN);
// The PIN has more codes than the longest pattern.
const _: () = assert!(10u64.pow(P_PIN_LEN as u32) > 3u64.pow(P_DLOCK_N_RANGE.1 as u32));
const _: () = assert!(P_SIZE_B.get() < Bytes::mib(1).get());
const _: () = assert!(P_OUT_TRIES >= 1 && P_AUTH_TRIES >= 1 && P_API_TOKENS >= 1);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derived_helpers_match_the_plan() {
        assert_eq!(block_samples(), 8192);
        assert_eq!(block_millis(), 512);
        assert_eq!(checkpoint_blocks(), 8);
        assert_eq!(K_CHECKPOINT_BLOCKS, 8);
        assert_eq!(min_keep_samples(), 48_000);
        assert_eq!(max_rec_samples(), 3_599 * 16_000);
    }

    #[test]
    fn byte_and_time_helpers() {
        assert_eq!(Bytes::kib(16).get(), 16_384);
        assert_eq!(Bytes::mib(4).get(), 4_194_304);
        assert_eq!(days(1), Millis::from_secs(86_400));
    }

    #[test]
    fn battery_curve_rises_and_stays_in_bounds() {
        for pair in P_BAT_CURVE.windows(2) {
            assert!(pair[0].0 < pair[1].0);
            assert!(pair[0].1 < pair[1].1);
        }
        assert!(P_BAT_CURVE.iter().all(|&(_, pct)| pct <= 100));
        assert!(P_BAT_VALID.0 < P_BAT_CUTOFF && P_BAT_CUTOFF < P_BAT_VALID.1);
    }

    #[test]
    fn bar_thresholds_fall_and_volume_steps_rise() {
        assert!(P_BAT_BARS.windows(2).all(|w| w[0] > w[1]));
        assert!(P_VOLUME_STEPS.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn volume_map_rises_and_the_default_level_is_codec_volume_93() {
        assert!(K_VOL_MAP.windows(2).all(|w| w[0] < w[1]));
        assert!(K_VOL_MAP.iter().all(|&v| (40..=100).contains(&v)));
        assert_eq!(
            K_VOL_MAP[crate::volume::VolumeLevel::DEFAULT.index() as usize],
            93
        );
    }

    #[test]
    fn hotspot_alphabet_has_no_look_alikes_and_about_49_bits() {
        let chars: Vec<char> = K_AP_ALPHABET.chars().collect();
        assert_eq!(chars.len(), 31);
        assert!(chars
            .iter()
            .all(|c| c.is_ascii_digit() || c.is_ascii_lowercase()));
        assert!(!chars.iter().any(|c| "0O1lIi".contains(*c)));
        let mut unique = chars.clone();
        unique.sort_unstable();
        unique.dedup();
        assert_eq!(unique.len(), chars.len());
        let bits = P_AP_PASS_LEN as f64 * (chars.len() as f64).log2();
        assert!((49.0..50.0).contains(&bits), "{bits}");
    }

    #[test]
    fn every_card_folder_sits_under_the_one_root() {
        assert_eq!(K_CARD_ROOT, crate::card_root!());
        assert_eq!(
            crate::card_path!("R0000001.WAV"),
            format!("{K_CARD_ROOT}/R0000001.WAV")
        );
        for dir in [K_TX_STATE_DIR, K_ORG_DIR, K_AGENDA_DIR] {
            assert!(dir.starts_with(&format!("{K_CARD_ROOT}/")), "{dir}");
        }
    }

    #[test]
    fn hotspot_name_and_address() {
        assert_eq!(P_AP_NAME.prefix.len() + P_AP_NAME.unique_len, 9);
        assert!(K_AP_ADDR.is_private());
        assert_eq!(K_AP_ADDR.to_string(), "192.168.4.1");
    }

    #[test]
    fn setting_step_lists_rise_and_hold_their_defaults() {
        for steps in [P_HOLD_STEPS, P_SLEEP_STEPS] {
            assert!(steps.windows(2).all(|w| w[0] < w[1]));
        }
        assert!(P_HOLD_STEPS.contains(&P_HOLD));
        assert!(P_SLEEP_STEPS.contains(&P_SLEEP_LIST));
        assert!(P_FULL_REFRESH_STEPS.windows(2).all(|w| w[0] > w[1]));
        assert_eq!(P_FULL_REFRESH_STEPS[0], P_FULL_REFRESH_EVERY);
    }

    #[test]
    fn gesture_timings_are_ordered_for_the_classifier() {
        assert!(P_DEBOUNCE < P_CHORD);
        assert!(P_CHORD < P_HOLD_STEPS[0]);
    }

    #[test]
    fn visible_rows_are_derived_from_the_screen_anchors() {
        assert_eq!(
            K_VISIBLE_ROWS,
            [RowFit { row_h: 24, rows: 6 }, RowFit { row_h: 27, rows: 6 }]
        );
        for fit in K_VISIBLE_ROWS {
            assert!(K_ROWS_TOP + fit.rows * fit.row_h <= K_STATUS_Y);
        }
    }

    #[test]
    fn a_transcription_part_is_two_minutes_of_capture_format_audio() {
        assert_eq!(tx_part_bytes(), 3_840_044);
        assert_eq!(K_TX_FORMAT, TxFormat::MuLaw);
    }

    #[test]
    fn the_capacity_row_lists_the_five_amounts() {
        let c = P_CAPACITY;
        assert_eq!(
            [c.memos, c.tasks, c.events, c.projects, c.tags],
            [1_000, 2_000, 1_000, 100, 200]
        );
    }

    #[test]
    fn the_level_band_fits_the_content_width() {
        // 6 px bars with 2 px gaps on the 139 px usable width of the expanded rail.
        let band = K_BAND_BARS as u16 * 6 + (K_BAND_BARS as u16 - 1) * 2;
        assert_eq!(band, 134);
        assert!(band <= 200 - K_RAIL_W - 1 - 2 * 6);
    }

    #[test]
    fn the_field_log_room_is_sixteen_files() {
        assert_eq!(P_FLD_ROOM, Bytes::mib(64));
        assert_eq!(P_FLD_ROOM.get() / FLD_FILE_BYTES, u64::from(K_FLD_FILES));
    }

    #[test]
    fn the_device_lock_wait_steps_start_after_the_free_tries() {
        assert_eq!(dlock_wait(0), None);
        assert_eq!(dlock_wait(P_DLOCK_FREE), None);
        assert_eq!(dlock_wait(6), Some(Millis::from_secs(60)));
        assert_eq!(dlock_wait(7), Some(Millis::from_secs(300)));
        assert_eq!(dlock_wait(8), Some(Millis::from_secs(900)));
        assert_eq!(dlock_wait(9), Some(Millis::from_secs(3600)));
        assert_eq!(dlock_wait(u32::MAX), Some(Millis::from_secs(3600)));
    }

    #[test]
    fn the_update_card_paths_sit_under_the_card_root() {
        assert_eq!(K_UPD_DIR, format!("{K_CARD_ROOT}/UPD"));
        assert_eq!(K_CARD_FILE, format!("{K_CARD_ROOT}/FIRMWARE.BIN"));
    }

    #[test]
    fn the_field_poll_periods_lie_in_their_build_ranges() {
        assert!((P_FLD_POLL_AWAKE_RANGE.0..=P_FLD_POLL_AWAKE_RANGE.1).contains(&P_FLD_POLL_AWAKE));
        assert!(
            (P_FLD_POLL_ASLEEP_RANGE.0..=P_FLD_POLL_ASLEEP_RANGE.1).contains(&P_FLD_POLL_ASLEEP)
        );
    }
}
