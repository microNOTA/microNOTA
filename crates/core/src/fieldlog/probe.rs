// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the threads of the device keep for the field log and hand over once per session:
//! plain numbers and enumerated names. The platform fills a [`Probes`] from counters
//! the threads already update; the sim fills one by hand. Nothing here holds a title, a name or a
//! URL.

use super::events::Drops;
use super::steps::{FirstFrame, HeapSteps, Stage};

/// A thread whose stack margin the log reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Thread {
    Main,
    Ui,
    App,
    Store,
    Input,
    Audio,
    Stream,
    Net,
    Tx,
    Org,
    Web,
    Dns,
}

impl Thread {
    pub const fn name(self) -> &'static str {
        match self {
            Thread::Main => "main",
            Thread::Ui => "ui",
            Thread::App => "app",
            Thread::Store => "store",
            Thread::Input => "input",
            Thread::Audio => "audio",
            Thread::Stream => "stream",
            Thread::Net => "net",
            Thread::Tx => "tx",
            Thread::Org => "org",
            Thread::Web => "web",
            Thread::Dns => "dns",
        }
    }
}

/// The frames of one screen in a session (from the `ui` thread).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FrameStat {
    pub name: String,
    pub n: u32,
    pub render_max_us: u32,
    pub render_sum_us: u64,
    /// The render time of the view's first frame in the session, apart from the later ones.
    pub first_render_us: u32,
    /// The slowest render of the view's frames after the first (0 while there is only one): the
    /// limit of a first frame is not the limit of the later ones.
    pub later_max_us: u32,
    pub present_max_ms: u32,
    pub present_sum_ms: u64,
    pub full: u32,
    pub partial: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemoryProbe {
    pub heap_free: Option<u32>,
    pub heap_min: Option<u32>,
    pub psram_free: Option<u32>,
}

/// Capture and playback, summed over the session by the `stream` thread when each ends.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AudioProbe {
    pub captures: u32,
    pub overruns: u32,
    pub pool_low: Option<u32>,
    pub write_max_ms: u32,
    /// Card writes of a capture by duration: up to 5, 10, 20, 30, 50 ms, and over.
    pub stall: [u32; 6],
    pub plays: u32,
    pub underruns: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CardProbe {
    pub mounts: u32,
    pub mount_ms_max: u32,
    pub mount_fail: u32,
    pub read_err: u32,
    pub write_err: u32,
    pub other_err: u32,
    pub wrote_b: u64,
    pub free_mib: Option<u32>,
}

/// The agenda's last full load: how long, and the sizes of its two files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AgendaProbe {
    pub load_ms: Option<u32>,
    pub snapshot_b: Option<u32>,
    pub journal_b: Option<u32>,
}

/// A thing that happened once, with the uptime it ended at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Record {
    /// A radio session: why it ran, the join, the signal, the failure class (`ok` for none).
    Radio {
        reason: &'static str,
        join_ms: Option<u32>,
        rssi: Option<i8>,
        tries: u8,
        on_s: u32,
        fail: &'static str,
        up_ms: u32,
    },
    /// The clock chip's time minus the network's, at a clock sync.
    ClockSync { offset_ms: Option<i64>, up_ms: u32 },
    /// A transcription request.
    Tx {
        bytes: u32,
        ms: u32,
        class: &'static str,
        /// The service's message of a failed request.
        #[cfg(feature = "fieldlog-content")]
        err: Option<String>,
        up_ms: u32,
    },
    /// The data file's upload to the page: the bytes the handler read, the length the
    /// browser promised (0 when the head named none), the time from the request to its answer, the
    /// longest wait of one read of the socket, and
    /// `ok` or `io` (the connection or the handler failed). It also holds the reads of the socket
    /// and the milliseconds they waited in all (the rest of `ms` is the device's own), the Wi-Fi
    /// power-save mode (`none`, `min`, `max`, `n/a`) and the station's signal at the end.
    Upload {
        bytes: u32,
        of: u32,
        ms: u32,
        gap_ms: u32,
        reads: u32,
        wait_ms: u32,
        ps: &'static str,
        rssi: Option<i8>,
        class: &'static str,
        up_ms: u32,
    },
    /// One read of an upload's socket that waited a second or more: the bytes the
    /// handler had read when the wait began, and the wait. The heap at its end is the step
    /// `upload_wait`.
    UploadWait { at: u32, ms: u32, up_ms: u32 },
    /// Web mode fell back to the hotspot: why, the saved networks, and the join
    /// of each one tried (by index).
    #[cfg(feature = "fieldlog")]
    Hotspot {
        why: super::v4::HotspotWhy,
        nets: u8,
        joins: Vec<super::v4::Join>,
        up_ms: u32,
    },
    /// An organising round, with the tokens the response reports.
    Org {
        round: u8,
        ms: u32,
        class: &'static str,
        tokens_in: u32,
        tokens_out: u32,
        /// The service's message of a failed request.
        #[cfg(feature = "fieldlog-content")]
        err: Option<String>,
        up_ms: u32,
    },
}

impl Record {
    /// The `k=` of the line this record becomes: what `drop=` names when it is dropped.
    pub const fn kind(&self) -> &'static str {
        match self {
            Record::Radio { .. } => "radio",
            Record::ClockSync { .. } => "sync",
            Record::Tx { .. } => "tx",
            Record::Upload { .. } => "upload",
            Record::UploadWait { .. } => "upload_wait",
            #[cfg(feature = "fieldlog")]
            Record::Hotspot { .. } => "hot",
            Record::Org { .. } => "org",
        }
    }
}

/// A warning or an error of an allow-listed log target, cut short.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warn {
    pub target: &'static str,
    pub error: bool,
    pub up_ms: u32,
    pub msg: String,
}

/// Everything the threads hand over at the end of a session.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Probes {
    pub memory: MemoryProbe,
    pub stacks: Vec<(Thread, u32)>,
    pub frames: Vec<FrameStat>,
    pub audio: AudioProbe,
    pub card: CardProbe,
    pub agenda: AgendaProbe,
    /// The slowest `store` command of the session: its name and milliseconds.
    pub slow: Option<(&'static str, u32)>,
    pub records: Vec<Record>,
    /// The records the table had no room for, by kind.
    pub records_dropped: Drops,
    pub warns: Vec<Warn>,
    pub warns_dropped: u32,
    /// Bytes and milliseconds of the card write at the end of the previous session.
    pub prev_write: Option<(u32, u32)>,
    /// Blocks and lines the previous writes could not keep (files full, no room).
    pub lost: u32,
    /// The wake path's stages, each once, as milliseconds on the log clock.
    pub stages: Vec<(Stage, u32)>,
    /// The first frame's render, present and waveform.
    pub first_frame: Option<FirstFrame>,
    /// The heap at the taps the threads pass.
    pub heap: HeapSteps,
    /// The CPU clock and the power-management locks at the first frame.
    #[cfg(feature = "fieldlog")]
    pub pm: Option<super::v4::Pm>,
    /// The codec start, the panel refresh per mode and the TLS client heap.
    #[cfg(feature = "fieldlog")]
    pub hw: super::v4::Hw,
}

impl Probes {
    /// The smallest free stack seen for `thread`, over all its reports.
    pub fn stack(&self, thread: Thread) -> Option<u32> {
        self.stacks
            .iter()
            .filter(|(t, _)| *t == thread)
            .map(|(_, free)| *free)
            .min()
    }
}
