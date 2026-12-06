// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The wake path's stages and the heap by step The platform stamps each stage once per start and reads the heap at the taps the
//! threads already pass; this module holds the names, the bounds and the lines. Numbers and
//! enumerated names only.

use super::HEAP_FLOOR;

/// A step of the wake path, in the order a start passes them. Each is stamped once per start, in
/// milliseconds on the log clock (which starts at the chip's reset).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// `main` reached: the reset and the second-stage boot are behind it.
    Main,
    /// The wake gate decided (a button wake reads the pins here).
    Gate,
    /// The settings store was opened and the reset request read.
    Nvs,
    /// `boot::run` returned: bus, clock chip, time zone, battery.
    BootRun,
    /// The card is mounted (the `store` thread).
    Card,
    /// The card's list and the agenda's derived index are read.
    List,
    /// The agenda's full load ended.
    Agenda,
    /// The `ui` thread is up.
    Ui,
    /// The panel's rail, reset and init are done and it waits for a scene.
    Prepared,
    /// The first scene was built by the executor and posted.
    Scene,
    /// The first frame was handed to the panel (the present began).
    Handed,
    /// The panel is done with the first frame.
    Done,
}

impl Stage {
    pub const ALL: [Stage; 12] = [
        Stage::Main,
        Stage::Gate,
        Stage::Nvs,
        Stage::BootRun,
        Stage::Card,
        Stage::List,
        Stage::Agenda,
        Stage::Ui,
        Stage::Prepared,
        Stage::Scene,
        Stage::Handed,
        Stage::Done,
    ];

    /// The key of the stage in the `k=wake` line.
    pub const fn name(self) -> &'static str {
        match self {
            Stage::Main => "main",
            Stage::Gate => "gate",
            Stage::Nvs => "nvs",
            Stage::BootRun => "bootrun",
            Stage::Card => "card",
            Stage::List => "list",
            Stage::Agenda => "agenda",
            Stage::Ui => "ui",
            Stage::Prepared => "prepared",
            Stage::Scene => "scene",
            Stage::Handed => "handed",
            Stage::Done => "done",
        }
    }
}

/// How the first frame of a start was spent: the render, the whole present, and the controller's
/// own update (the waveform, from the update command until BUSY fell) inside it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FirstFrame {
    pub render_us: u32,
    pub present_ms: u32,
    pub wave_ms: u32,
}

/// A point where the heap is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeapAt {
    WebOpen,
    WebClose,
    /// A page connection was accepted (the line carries the count of open ones).
    Conn,
    /// The data file's upload began / ended (the line of the end carries the connection's count).
    UploadBegin,
    UploadEnd,
    /// A read of the upload's socket ended after a second or more.
    UploadWait,
    SessionJoin,
    SessionEnd,
    TxBegin,
    TxEnd,
    OrgBegin,
    OrgEnd,
    CapStart,
    CapStop,
    PlayStart,
}

impl HeapAt {
    pub const fn name(self) -> &'static str {
        match self {
            HeapAt::WebOpen => "web_open",
            HeapAt::WebClose => "web_close",
            HeapAt::Conn => "conn_open",
            HeapAt::UploadBegin => "upload_begin",
            HeapAt::UploadEnd => "upload_end",
            HeapAt::UploadWait => "upload_wait",
            HeapAt::SessionJoin => "sess_join",
            HeapAt::SessionEnd => "sess_end",
            HeapAt::TxBegin => "tx_begin",
            HeapAt::TxEnd => "tx_end",
            HeapAt::OrgBegin => "org_begin",
            HeapAt::OrgEnd => "org_end",
            HeapAt::CapStart => "cap_start",
            HeapAt::CapStop => "cap_stop",
            HeapAt::PlayStart => "play_start",
        }
    }
}

/// What was running when the heap reached a new low.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Live {
    Web,
    Tx,
    Org,
    Cap,
    Play,
    /// An HTTPS connection is open (a kept one holds memory too).
    Tls,
}

impl Live {
    const ALL: [Live; 6] = [
        Live::Web,
        Live::Tx,
        Live::Org,
        Live::Cap,
        Live::Play,
        Live::Tls,
    ];

    pub const fn bit(self) -> u8 {
        1 << self as u8
    }

    pub const fn name(self) -> &'static str {
        match self {
            Live::Web => "web",
            Live::Tx => "tx",
            Live::Org => "org",
            Live::Cap => "cap",
            Live::Play => "play",
            Live::Tls => "tls",
        }
    }
}

/// The names of the set bits of a live mask joined by `+` (`none` for an empty mask).
pub fn live_words(mask: u8) -> String {
    let words: Vec<&str> = Live::ALL
        .iter()
        .filter(|l| mask & l.bit() != 0)
        .map(|l| l.name())
        .collect();
    if words.is_empty() {
        "none".to_string()
    } else {
        words.join("+")
    }
}

/// The internal heap as the allocator reports it, in bytes: free now, the largest free block, and
/// the lowest ever (a lower bound, firmware AGENTS.md "Heap").
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeapReading {
    pub free: u32,
    pub largest: u32,
    pub min: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeapStep {
    pub up_ms: u32,
    pub at: HeapAt,
    pub reading: HeapReading,
    /// Open page connections (only at [`HeapAt::Conn`]).
    pub conn: Option<u8>,
    /// What was running, only on a step that reached a new low under [`HEAP_FLOOR`].
    pub live: Option<u8>,
}

/// The most ordinary steps a session keeps; the rest is counted.
pub const HEAP_STEPS_MAX: usize = 48;
/// Room beyond [`HEAP_STEPS_MAX`] that only a new low under the floor may use.
pub const HEAP_LOW_MAX: usize = 16;

/// The heap steps of one session: at most [`HEAP_STEPS_MAX`] ordinary ones and [`HEAP_LOW_MAX`]
/// new lows, allocated once at the first step.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeapSteps {
    steps: Vec<HeapStep>,
    dropped: u32,
    lowest: Option<u32>,
}

impl HeapSteps {
    /// Notes one reading. A reading whose `min` is under the floor and under every `min` seen
    /// before it is a new low: it names what was running (`live`) and may take a slot of the
    /// reserve.
    pub fn record(
        &mut self,
        up_ms: u32,
        at: HeapAt,
        reading: HeapReading,
        conn: Option<u8>,
        live: u8,
    ) {
        let low = reading.min < HEAP_FLOOR && self.lowest.is_none_or(|l| reading.min < l);
        self.lowest = Some(self.lowest.map_or(reading.min, |l| l.min(reading.min)));
        let lows = self.steps.iter().filter(|s| s.live.is_some()).count();
        let room = if low {
            lows < HEAP_LOW_MAX
        } else {
            self.steps.len() - lows < HEAP_STEPS_MAX
        };
        if !room {
            self.dropped = self.dropped.saturating_add(1);
            return;
        }
        if self.steps.capacity() == 0 {
            self.steps.reserve_exact(HEAP_STEPS_MAX + HEAP_LOW_MAX);
        }
        self.steps.push(HeapStep {
            up_ms,
            at,
            reading,
            conn,
            live: low.then_some(live),
        });
    }

    pub fn len(&self) -> usize {
        self.steps.len()
    }

    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// Readings that did not fit.
    pub const fn dropped(&self) -> u32 {
        self.dropped
    }

    pub fn steps(&self) -> &[HeapStep] {
        &self.steps
    }

    /// The bytes the table holds from the heap.
    pub fn capacity_bytes(&self) -> usize {
        self.steps.capacity() * core::mem::size_of::<HeapStep>()
    }

    /// Writes the `E,` lines of the steps, in the order they were taken, `\n` after each.
    pub fn write_to(&self, boot: u32, out: &mut impl core::fmt::Write) -> core::fmt::Result {
        for step in &self.steps {
            write!(
                out,
                "E,boot={boot},up={},k=heap,at={},free={},largest={},min={}",
                step.up_ms,
                step.at.name(),
                step.reading.free,
                step.reading.largest,
                step.reading.min
            )?;
            if let Some(conn) = step.conn {
                write!(out, ",conn={conn}")?;
            }
            if let Some(live) = step.live {
                write!(out, ",live={}", live_words(live))?;
            }
            out.write_char('\n')?;
        }
        Ok(())
    }

    /// The bytes [`write_to`](Self::write_to) writes, counted without allocating.
    pub fn text_len(&self, boot: u32) -> usize {
        struct Count(usize);
        impl core::fmt::Write for Count {
            fn write_str(&mut self, s: &str) -> core::fmt::Result {
                self.0 += s.len();
                Ok(())
            }
        }
        let mut count = Count(0);
        let _ = self.write_to(boot, &mut count);
        count.0
    }

    /// The lines as one string (tests; the block is written in place).
    pub fn text(&self, boot: u32) -> String {
        let mut text = String::with_capacity(self.text_len(boot));
        let _ = self.write_to(boot, &mut text);
        text
    }
}

/// The longest a heap line can be: a `boot` and an `up` of ten digits, three readings of ten, the
/// longest names and a full live list (a test holds every line to it).
#[cfg(test)]
const LINE_MAX: usize = 150;

/// The `k=wake` line of a start: every stage as milliseconds on the log clock (`na` when the
/// start did not pass it) and the first frame's render, present and waveform.
pub fn wake_line(
    boot: u32,
    up_ms: u64,
    stages: &[(Stage, u32)],
    first: Option<FirstFrame>,
) -> String {
    use core::fmt::Write;
    let mut line = format!("E,boot={boot},up={up_ms},k=wake");
    for stage in Stage::ALL {
        match stages.iter().find(|(s, _)| *s == stage) {
            Some((_, ms)) => {
                let _ = write!(line, ",{}={ms}", stage.name());
            }
            None => {
                let _ = write!(line, ",{}=na", stage.name());
            }
        }
    }
    match first {
        Some(f) => {
            let _ = write!(
                line,
                ",render_us={},present_ms={},wave_ms={}",
                f.render_us, f.present_ms, f.wave_ms
            );
        }
        None => line.push_str(",render_us=na,present_ms=na,wave_ms=na"),
    }
    line.push('\n');
    line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(free: u32, min: u32) -> HeapReading {
        HeapReading {
            free,
            largest: free / 2,
            min,
        }
    }

    #[test]
    fn a_step_is_one_line_of_numbers_and_names() {
        let mut steps = HeapSteps::default();
        steps.record(1_200, HeapAt::WebOpen, reading(90_000, 70_000), None, 0);
        steps.record(1_900, HeapAt::Conn, reading(80_000, 60_000), Some(3), 1);
        assert_eq!(
            steps.text(7),
            "E,boot=7,up=1200,k=heap,at=web_open,free=90000,largest=45000,min=70000\n\
             E,boot=7,up=1900,k=heap,at=conn_open,free=80000,largest=40000,min=60000,conn=3\n"
        );
    }

    #[test]
    fn a_new_low_under_the_floor_names_what_was_running() {
        let mut steps = HeapSteps::default();
        let live = Live::Web.bit() | Live::Tx.bit() | Live::Tls.bit();
        steps.record(10, HeapAt::TxBegin, reading(60_000, 50_000), None, live);
        steps.record(20, HeapAt::TxEnd, reading(60_000, 38_000), None, live);
        steps.record(30, HeapAt::TxBegin, reading(55_000, 38_000), None, live);
        steps.record(40, HeapAt::OrgBegin, reading(45_000, 30_000), None, 1);
        let lows: Vec<_> = steps.steps().iter().map(|s| s.live).collect();
        assert_eq!(lows, [None, Some(live), None, Some(Live::Web.bit())]);
        let text = steps.text(1);
        assert!(text.contains("min=38000,live=web+tx+tls\n"), "{text}");
        assert!(text.contains("min=30000,live=web\n"), "{text}");
        assert_eq!(text.matches("live=").count(), 2);
    }

    #[test]
    fn an_empty_mask_says_none() {
        assert_eq!(live_words(0), "none");
        assert_eq!(live_words(Live::Cap.bit() | Live::Play.bit()), "cap+play");
    }

    #[test]
    fn ordinary_steps_stop_at_forty_eight_and_the_drops_are_counted() {
        let mut steps = HeapSteps::default();
        for i in 0..60 {
            steps.record(i, HeapAt::Conn, reading(90_000, 80_000), Some(1), 0);
        }
        assert_eq!((steps.len(), steps.dropped()), (HEAP_STEPS_MAX, 12));
    }

    #[test]
    fn a_new_low_still_gets_a_line_when_the_ordinary_ones_are_used_up() {
        let mut steps = HeapSteps::default();
        for i in 0..HEAP_STEPS_MAX as u32 {
            steps.record(i, HeapAt::Conn, reading(90_000, 80_000), Some(1), 0);
        }
        steps.record(99, HeapAt::TxBegin, reading(30_000, 20_000), None, 2);
        assert_eq!(steps.len(), HEAP_STEPS_MAX + 1);
        assert_eq!(steps.dropped(), 0);
        steps.record(100, HeapAt::TxEnd, reading(30_000, 20_500), None, 2);
        assert_eq!(steps.dropped(), 1, "not a new low, not an ordinary slot");
    }

    #[test]
    fn the_new_lows_have_their_own_reserve() {
        let mut steps = HeapSteps::default();
        for i in 0..(HEAP_LOW_MAX as u32 + 10) {
            steps.record(i, HeapAt::TxBegin, reading(30_000, 30_000 - i), None, 2);
        }
        assert_eq!(steps.len(), HEAP_LOW_MAX);
        assert_eq!(steps.dropped(), 10);
    }

    #[test]
    fn the_worst_case_table_is_small_and_every_line_fits_the_bound() {
        let mut steps = HeapSteps::default();
        let all = Live::ALL.iter().fold(0, |m, l| m | l.bit());
        for i in 0..200u32 {
            let at = if i % 2 == 0 {
                HeapAt::OrgBegin
            } else {
                HeapAt::SessionJoin
            };
            steps.record(
                u32::MAX - i,
                at,
                HeapReading {
                    free: u32::MAX,
                    largest: u32::MAX,
                    min: if i % 3 == 0 {
                        1_000 - i.min(900)
                    } else {
                        u32::MAX
                    },
                },
                Some(255),
                all,
            );
        }
        assert_eq!(steps.len(), HEAP_STEPS_MAX + HEAP_LOW_MAX);
        for line in steps.text(u32::MAX).lines() {
            assert!(line.len() < LINE_MAX, "{} B: {line}", line.len());
        }
        assert!(steps.capacity_bytes() <= 2048, "{}", steps.capacity_bytes());
    }

    #[test]
    fn the_wake_line_has_every_stage_in_order_and_na_for_the_ones_not_passed() {
        let stages = [(Stage::Main, 95), (Stage::Gate, 140), (Stage::Done, 2_100)];
        let first = FirstFrame {
            render_us: 63_000,
            present_ms: 1_480,
            wave_ms: 1_300,
        };
        assert_eq!(
            wake_line(4, 2_300, &stages, Some(first)),
            "E,boot=4,up=2300,k=wake,main=95,gate=140,nvs=na,bootrun=na,card=na,list=na,\
             agenda=na,ui=na,prepared=na,scene=na,handed=na,done=2100,\
             render_us=63000,present_ms=1480,wave_ms=1300\n"
        );
        assert!(wake_line(4, 0, &[], None).ends_with("render_us=na,present_ms=na,wave_ms=na\n"));
    }
}
