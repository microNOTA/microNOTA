// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Telemetry for debug builds.
//!
//! `Telemetry` is the executor's counter for one session (wake to sleep). In a release build it is
//! an empty type whose methods do nothing, so nothing of the feature reaches the image:
//!
//! - `telemetry`: the line `T,boot=…,wake=…,awake_ms=…,vbat_start=…,vbat_end=…,rec_s=…,play_s=…,`
//!   `web_home_s=…,web_ap_s=…,req=…,wake_short=…` goes to the serial log when the sleep sequence
//!   is about to close the card (web time by the icon of the application, requests from the
//!   server's activity record; the short wake cycles of the wake gate since the
//!   previous session);
//! - `telemetry-card`: the same line is appended to `NOTA/TELEM.TXT`, by the `store` thread when
//!   it unmounts the card for the sleep (the `app` thread never touches the card);
//! - `fieldlog`: the session also keeps the field
//!   log (`nota_core::fieldlog`): the executor's events, effects, views and sleep request feed it,
//!   the other threads' numbers come from `nota_platform::fieldlog`, and the `store` thread
//!   appends the session line to `NOTA/TELEM.TXT` and the block of event lines to
//!   `NOTA/LOG/FLD_nnnn.LOG`, and while awake the lines go to the `store` thread in blocks
//!   (`Telemetry::flush`); the breadcrumb ring survives a panic or a watchdog reset;
//! - `telemetry-timer-wake`: the sleep also arms a timer (`nota_platform::power`); a wake by that
//!   timer measures the battery, logs (and with `telemetry-card` appends) a line and sleeps again,
//!   without the application, the panel or the audio ([`standby_wake`]).

#[cfg(feature = "fieldlog")]
pub use on::append_block;
#[cfg(feature = "telemetry-card")]
pub use on::append_pending;
#[cfg(feature = "telemetry-timer-wake")]
pub use on::standby_wake;
#[cfg(feature = "telemetry")]
pub use on::Telemetry;

#[cfg(not(feature = "telemetry"))]
pub use off::Telemetry;

#[cfg(not(feature = "telemetry"))]
mod off {
    use nota_core::app::{Effect, Event};
    use nota_core::view::ViewModel;
    use nota_core::web::WebIcon;
    use nota_core::{Millis, SleepReason, UnixSecs, WakeReason};
    use nota_platform::battery::PlatformBattery;

    use crate::web::Web;

    pub struct Telemetry;

    impl Telemetry {
        pub fn start(_wake: WakeReason) -> Telemetry {
            Telemetry
        }

        pub fn event(&mut self, _now: Millis, _event: &Event) {}

        pub fn effect(&mut self, _now: Millis, _effect: &Effect) {}

        pub fn battery(&mut self, _now: Millis, _samples_mv: &[u16], _rest: bool) {}

        pub fn shown(&mut self, _now: Millis, _view: &ViewModel) {}

        pub fn sleep(&mut self, _now: Millis, _reason: SleepReason, _alarm: Option<UnixSecs>) {}

        pub fn alarm_left(&self, _at: Option<UnixSecs>, _next: Option<UnixSecs>) {}

        pub fn restart_after_refusal(&self) {}

        pub fn web(&mut self, _now: Millis, _icon: Option<WebIcon>) {}

        pub fn web_requests(&mut self, _web: &Web) {}

        pub fn session_end(
            &mut self,
            _now: Millis,
            _battery: Option<&mut PlatformBattery>,
            _web: &Web,
            _percent: Option<u8>,
        ) {
        }
    }
}

#[cfg(feature = "telemetry")]
mod on {
    use nota_core::app::{Effect, Event};
    use nota_core::format::is_plausible_time;
    use nota_core::params::P_BAT_SAMPLES;
    use nota_core::telemetry::{cell_mv, wake_name, Session};
    use nota_core::view::ViewModel;
    use nota_core::web::WebIcon;
    use nota_core::{BatterySensor, Clock, Millis, SleepReason, UnixSecs, WakeReason};
    use nota_platform::battery::PlatformBattery;
    use nota_platform::clock::UptimeClock;
    use nota_platform::{clock, crashcap, power, telemetry};

    use crate::web::Web;

    pub struct Telemetry {
        session: Session,
    }

    impl Telemetry {
        /// Counts this start. Call once per start, on the path that runs the application.
        pub fn start(wake: WakeReason) -> Telemetry {
            let boot = telemetry::count_boot();
            let wake_short = telemetry::take_wake_short();
            log::info!(
                "telemetry: start {boot}, wake {}, short wake cycles before it {wake_short}",
                wake_name(wake)
            );
            #[cfg(feature = "fieldlog")]
            let mut session = field::session(boot, wake);
            #[cfg(not(feature = "fieldlog"))]
            let mut session = Session::new(boot, wake);
            session.wake_short(wake_short);
            if let Some(record) = crashcap::collected() {
                session.crashed(UptimeClock.now(), record);
            }
            Telemetry { session }
        }

        pub fn event(&mut self, now: Millis, event: &Event) {
            #[cfg(feature = "fieldlog")]
            if let Some(tag) = nota_core::fieldlog::event_tag(event) {
                nota_platform::fieldlog::crumb(tag, power::log_timestamp_ms());
            }
            #[cfg(feature = "fieldlog")]
            field::event_step(event);
            self.session.event(now, event);
            #[cfg(feature = "fieldlog")]
            self.mirror();
        }

        pub fn effect(&mut self, now: Millis, effect: &Effect) {
            #[cfg(feature = "fieldlog")]
            if let Some(tag) = nota_core::fieldlog::effect_tag(effect) {
                nota_platform::fieldlog::crumb(tag, power::log_timestamp_ms());
            }
            #[cfg(feature = "fieldlog")]
            field::effect_step(effect);
            self.session.effect(now, effect);
            #[cfg(feature = "fieldlog")]
            self.mirror();
        }

        /// The gestures the application classified in the step it just took (`App::last_gestures`),
        /// for the field log's timeline. Call it right after `handle`, before the effects run: a
        /// nested `handle` (the sleep sequence) clears them.
        #[cfg(feature = "fieldlog")]
        pub fn gestures(&mut self, now: Millis, gestures: &[nota_core::gesture::Gesture]) {
            self.session.gestures(now, gestures);
            self.mirror();
        }

        /// After an event and its effects: the `app` thread's stack margin and the
        /// poll the timer left, which becomes a line here, on the thread that owns
        /// the field log. `battery` is read once for it.
        #[cfg(feature = "fieldlog")]
        pub fn handled(&mut self, now: Millis, battery: Option<&mut PlatformBattery>) {
            self.session
                .app_stack_free(now, nota_platform::fieldlog::current_stack_free());
            self.poll_line(battery);
            self.mirror();
        }

        /// What the application noted in the step it just took (`App::field_notes`), for the field
        /// log's queue and commit lines. Call it right after `handle`, with the gestures.
        #[cfg(feature = "fieldlog")]
        pub fn notes(&mut self, now: Millis, notes: &[nota_core::fieldlog::Note]) {
            self.session.notes(now, notes);
            self.mirror();
        }

        /// The lines the field log wants handed on now (`K_FLD_FLUSH` of them, or a buffer three
        /// quarters full): the executor sends them to the `store` thread as `StoreCmd::FieldAppend`
        /// after a step, once the step's own lines are made. The `app` thread
        /// calls it after every event; it only looks at two counters.
        #[cfg(feature = "fieldlog")]
        pub fn flush(&mut self) -> Option<nota_core::fieldlog::FieldBlock> {
            self.session.field_mut()?.take_flush()
        }

        /// The sleep stopped after the session's line was made: the poll timer runs again.
        #[cfg(feature = "fieldlog")]
        pub fn sleep_aborted(&self) {
            nota_platform::fieldlog::start_poll_timer();
        }

        /// The console mirror: each event line the field log made since the last
        /// call, at `info` with target `fld`, so a run on USB shows them live. The RAM copy stays
        /// the record; the lines are numbers and enumerated names.
        #[cfg(feature = "fieldlog")]
        fn mirror(&mut self) {
            let Some(field) = self.session.field_mut() else {
                return;
            };
            for line in field.take_mirror().lines() {
                log::info!(target: "fld", "{line}");
            }
        }

        /// The `k=poll` line of the reading the timer left (`P_FLD_POLL_AWAKE`): the heap it
        /// sampled and, read now, each thread's stack low, one battery sample and the CPU clock.
        #[cfg(feature = "fieldlog")]
        fn poll_line(&mut self, battery: Option<&mut PlatformBattery>) {
            if !nota_platform::fieldlog::poll_due() {
                return;
            }
            let Some((up_ms, heap)) = nota_platform::fieldlog::take_poll() else {
                return;
            };
            let started = std::time::Instant::now();
            let mv = battery
                .and_then(|battery| battery.sample_mv(1).ok())
                .and_then(|samples| cell_mv(&samples));
            let stacks = nota_platform::fieldlog::stacks_now(nota_core::fieldlog::Thread::App);
            let reading = nota_core::fieldlog::PollReading {
                heap,
                stacks,
                mv,
                mhz: Some(nota_platform::pm::mhz()),
                us: u32::try_from(started.elapsed().as_micros()).ok(),
            };
            self.session.poll(u64::from(up_ms), &reading);
        }

        /// A measurement; `rest` is the application's verdict (`App::at_rest`), which the field
        /// log writes as `k=bat,what=rest`.
        pub fn battery(&mut self, now: Millis, samples_mv: &[u16], rest: bool) {
            self.session.battery_at(now, samples_mv, rest);
            #[cfg(feature = "fieldlog")]
            self.mirror();
        }

        /// A view the application is about to draw (the field log counts screens and toasts).
        pub fn shown(&mut self, now: Millis, view: &ViewModel) {
            self.session.shown(now, view);
            #[cfg(feature = "fieldlog")]
            self.mirror();
        }

        /// The sleep sequence starts; `alarm` is what it leaves in the clock chip.
        pub fn sleep(&mut self, now: Millis, reason: SleepReason, alarm: Option<UnixSecs>) {
            self.session.sleep(now, reason, alarm);
            #[cfg(feature = "fieldlog")]
            self.mirror();
        }

        /// The alarm the sleep left in the clock chip (the next start compares its wake with it) and
        /// the next pending reminder's moment, armed or not (a timer wake finds it passed).
        pub fn alarm_left(&self, at: Option<UnixSecs>, next: Option<UnixSecs>) {
            #[cfg(feature = "fieldlog")]
            {
                nota_platform::fieldlog::set_alarm_plan(at);
                nota_platform::fieldlog::set_remind_next(next);
            }
            #[cfg(not(feature = "fieldlog"))]
            let _ = (at, next);
        }

        /// The chip restarts after a refused sleep: the next session's line counts it.
        pub fn restart_after_refusal(&self) {
            #[cfg(feature = "fieldlog")]
            nota_platform::fieldlog::count_restart_after_refusal();
        }

        /// The icon web mode shows now; call it after every work step.
        pub fn web(&mut self, now: Millis, icon: Option<WebIcon>) {
            self.session.web(now, icon);
        }

        /// Takes the requests of the current web session into the count; call it before the
        /// server's record is replaced by the next session's.
        pub fn web_requests(&mut self, web: &Web) {
            self.session.requests(web.take_requests());
        }

        /// The sleep sequence is about to close the card: measures the end voltage, logs the line
        /// and (with `telemetry-card`) leaves it for the `store` thread to append. A refusal
        /// after this point makes the next line of the same start cumulative.
        pub fn session_end(
            &mut self,
            now: Millis,
            battery: Option<&mut PlatformBattery>,
            web: &Web,
            percent: Option<u8>,
        ) {
            self.web_requests(web);
            let vbat_end = measure(battery);
            let awake_ms = u64::from(power::log_timestamp_ms());
            #[cfg(feature = "fieldlog")]
            {
                // The poll timer ends before the card closes and before `esp_deep_sleep_start`;
                // what it read last still becomes its line (without the battery).
                nota_platform::fieldlog::stop_poll_timer();
                self.poll_line(None);
                let probes = field::probes();
                let mut finished =
                    self.session
                        .finish(now, utc(), awake_ms, vbat_end, percent, &probes);
                stamp(&mut finished.line);
                self.mirror();
                log::info!("telemetry: {}", finished.line);
                leave_for_card(finished.line.to_string(), finished.block);
            }
            #[cfg(not(feature = "fieldlog"))]
            {
                let _ = percent;
                let line = self.session.line(now, utc(), awake_ms, vbat_end);
                log::info!("telemetry: {line}");
                #[cfg(feature = "telemetry-card")]
                leave_for_card(line.to_string(), None);
            }
        }
    }

    /// The two keys every field-test line ends with: the build's commit id and
    /// whether the content switch is on. Nothing but a hash and a flag.
    #[cfg(feature = "fieldlog")]
    fn stamp(line: &mut nota_core::telemetry::Line) {
        let content = if cfg!(feature = "fieldlog-content") {
            "1"
        } else {
            "0"
        };
        if let Some(tail) = line.field.as_mut() {
            tail.0
                .push(("build".to_string(), env!("NOTA_BUILD").to_string()));
            tail.0.push(("fc".to_string(), content.to_string()));
        }
    }

    /// One battery measurement as a cell voltage; the sensor's failures are logged by its driver.
    fn measure(battery: Option<&mut PlatformBattery>) -> Option<u16> {
        battery
            .and_then(|battery| battery.sample_mv(P_BAT_SAMPLES).ok())
            .and_then(|samples| cell_mv(&samples))
    }

    fn utc() -> Option<UnixSecs> {
        Some(UnixSecs::new(clock::system_secs())).filter(|&t| is_plausible_time(t))
    }

    /// The field log's start-up and end-of-session reads of the platform.
    #[cfg(feature = "fieldlog")]
    mod field {
        use nota_core::app::{Effect, Event};
        use nota_core::fieldlog::crumbs::crash_lines;
        use nota_core::fieldlog::{is_crash, reset_word, MemoryProbe, Probes, StartInfo, Thread};
        use nota_core::telemetry::Session;
        use nota_core::{Clock, WakeReason};
        use nota_platform::clock::UptimeClock;
        use nota_platform::{fieldlog, power, sysinfo};

        /// The session of this start: why the chip started, the crash of the start before when
        /// there was one, then a fresh breadcrumb ring.
        pub fn session(boot: u32, wake: WakeReason) -> Session {
            let rst = reset_word(sysinfo::reset_reason_code());
            let crash = if is_crash(rst) {
                let dump = fieldlog::new_dump_summary();
                let lines = crash_lines(boot, rst, &fieldlog::ring(), dump.as_ref());
                for line in &lines {
                    log::warn!("telemetry: {line}");
                }
                lines
            } else {
                Vec::new()
            };
            fieldlog::reset_ring();
            let start = StartInfo {
                rst,
                restarts: fieldlog::take_restarts(),
                alarm_plan: fieldlog::alarm_plan(),
                utc: super::utc(),
                heap_free: u32::try_from(sysinfo::memory().internal_free).ok(),
                crash,
            };
            let mut session = Session::with_field(boot, wake, start);
            if let Some(field) = session.field_mut() {
                let base =
                    u64::from(power::log_timestamp_ms()).saturating_sub(UptimeClock.now().get());
                field.set_base(base);
                field.set_mirror(true);
            }
            fieldlog::start_poll_timer();
            session
        }

        /// The heap at a capture's end and a playback's start, and what is running.
        /// These are the `app` thread's own taps: nothing here runs on the audio or the capture
        /// writer's path.
        pub fn event_step(event: &Event) {
            use nota_core::app::AudioEvent;
            use nota_core::fieldlog::{HeapAt, Live};
            match event {
                Event::Audio(AudioEvent::CaptureFinished { .. }) => {
                    fieldlog::live(Live::Cap, false);
                    fieldlog::heap_step(HeapAt::CapStop, None);
                }
                Event::Audio(AudioEvent::PlaybackStarted) => {
                    fieldlog::live(Live::Play, true);
                    fieldlog::heap_step(HeapAt::PlayStart, None);
                }
                Event::Audio(AudioEvent::PlaybackEnded | AudioEvent::PlaybackFailed) => {
                    fieldlog::live(Live::Play, false);
                }
                _ => {}
            }
        }

        /// The heap when a capture is asked for, before the audio side starts.
        pub fn effect_step(effect: &Effect) {
            use nota_core::app::AudioCmd;
            use nota_core::fieldlog::{HeapAt, Live};
            if matches!(effect, Effect::Audio(AudioCmd::StartCapture { .. })) {
                fieldlog::live(Live::Cap, true);
                fieldlog::heap_step(HeapAt::CapStart, None);
            }
        }

        /// What the threads kept this session, with the memory now.
        pub fn probes() -> Probes {
            fieldlog::own_stack(Thread::App);
            let memory = sysinfo::memory();
            fieldlog::take(MemoryProbe {
                heap_free: u32::try_from(memory.internal_free).ok(),
                heap_min: u32::try_from(memory.internal_min_free).ok(),
                psram_free: u32::try_from(memory.psram_free).ok(),
            })
        }
    }

    #[cfg(feature = "telemetry-card")]
    struct Pending {
        line: String,
        /// The field log's event lines; only the `fieldlog` build writes them.
        #[cfg_attr(not(feature = "fieldlog"), allow(dead_code))]
        block: Option<String>,
    }

    #[cfg(feature = "telemetry-card")]
    static PENDING: std::sync::Mutex<Option<Pending>> = std::sync::Mutex::new(None);

    #[cfg(feature = "telemetry-card")]
    fn leave_for_card(line: String, block: Option<String>) {
        *PENDING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Pending { line, block });
    }

    /// Called by the `store` thread when it unmounts the card: appends what the session left, if
    /// there is something. A card that is not mounted keeps nothing of it (the log has it).
    /// `free` is the card's free space when it is known (the field log writes above the recording
    /// reserve only).
    #[cfg(feature = "telemetry-card")]
    pub fn append_pending<V: nota_storage::Vfs>(vfs: &mut V, mounted: bool, free: Option<u64>) {
        let pending = PENDING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(pending) = pending {
            if mounted {
                append(vfs, pending, free);
            } else {
                log::warn!("telemetry: no card, the line stays in the log only");
            }
        }
    }

    #[cfg(all(feature = "telemetry-card", not(feature = "fieldlog")))]
    fn append<V: nota_storage::Vfs>(vfs: &mut V, pending: Pending, _free: Option<u64>) {
        let file = nota_core::telemetry::CARD_FILE;
        match nota_storage::telemetry::append_line(vfs, &pending.line) {
            Ok(()) => log::info!("telemetry: line appended to {file}"),
            Err(e) => log::warn!("telemetry: line not written to {file}: {e}"),
        }
    }

    /// The session line and the block of event lines, in this order, and what the write cost.
    #[cfg(feature = "fieldlog")]
    fn append<V: nota_storage::Vfs>(vfs: &mut V, pending: Pending, free: Option<u64>) {
        use nota_storage::fieldlog::{append_events, append_session_line, Kept};
        let began = std::time::Instant::now();
        let mut bytes = pending.line.len() + 1;
        let line = append_session_line(vfs, &pending.line, free);
        let mut kept = matches!(line, Ok(Kept::Written));
        if let Err(e) = &line {
            log::warn!("telemetry: line not written: {e}");
        }
        if let Some(block) = &pending.block {
            bytes += block.len();
            let events = append_events(vfs, block, free);
            kept &= matches!(events, Ok(Kept::Written));
            if let Err(e) = &events {
                log::warn!("telemetry: events not written: {e}");
            }
        }
        let ms = u32::try_from(began.elapsed().as_millis()).unwrap_or(u32::MAX);
        nota_platform::fieldlog::write_done(u32::try_from(bytes).unwrap_or(u32::MAX), ms, kept);
        log::info!("telemetry: {bytes} B written in {ms} ms (kept: {kept})");
    }

    /// A block the `app` thread handed on in mid-session (`StoreCmd::FieldAppend`), appended to the
    /// newest event file above the recording reserve (`free`). A card that is not mounted or has no
    /// room loses it, which the next session line counts in `fl_lost`.
    #[cfg(feature = "fieldlog")]
    pub fn append_block<V: nota_storage::Vfs>(
        vfs: &mut V,
        mounted: bool,
        free: Option<u64>,
        block: &str,
    ) {
        use nota_storage::fieldlog::{append_events, Kept};
        let began = std::time::Instant::now();
        let kept = mounted
            && match append_events(vfs, block, free) {
                Ok(kept) => kept == Kept::Written,
                Err(e) => {
                    log::warn!("telemetry: block not written: {e}");
                    false
                }
            };
        if !kept {
            nota_platform::fieldlog::flush_lost();
        }
        log::info!(
            "telemetry: flush {} B in {} ms (kept: {kept})",
            block.len(),
            began.elapsed().as_millis()
        );
    }

    /// The wake by the standby timer: no application, no threads. The battery is measured, the
    /// line is logged (and appended to the card with `telemetry-card`), and the device sleeps
    /// again. If it cannot, it restarts, which runs the application as a software reset.
    #[cfg(feature = "telemetry-timer-wake")]
    pub fn standby_wake(mut boot: crate::boot::Boot) -> ! {
        use nota_core::telemetry::Line;
        use nota_core::{Power, SleepOutcome};

        let number = telemetry::count_boot();
        #[allow(unused_mut)]
        let mut line = Line::standby(
            number,
            utc(),
            u64::from(power::log_timestamp_ms()),
            measure(boot.battery.as_mut()),
        );
        #[cfg(feature = "fieldlog")]
        {
            let rst = nota_core::fieldlog::reset_word(nota_platform::sysinfo::reset_reason_code());
            let version = nota_core::fieldlog::VERSION.to_string();
            let mut pairs = vec![
                ("rst".to_string(), rst.to_string()),
                ("unexp".to_string(), "0".to_string()),
                ("fl".to_string(), version),
            ];
            pairs.extend(nota_core::fieldlog::standby_keys(&standby_facts(&boot)));
            line.field = Some(nota_core::fieldlog::tail::Tail(pairs));
            stamp(&mut line);
        }
        log::info!("telemetry: {line}");
        #[cfg(feature = "telemetry-card")]
        append_on_card(&line.to_string());
        if let Some(sleeper) = boot.power.as_mut() {
            let outcome: SleepOutcome = sleeper.enter_deep_sleep();
            log::error!("telemetry: no sleep after the standby wake ({outcome:?}), restarting");
        } else {
            log::error!("telemetry: no power object after the standby wake, restarting");
        }
        power::restart()
    }

    /// What the timer wake reads of the platform: the chip's time (what the boot
    /// read from it) against the system time as it was before the boot set it, the alarm the last
    /// sleep left and the next reminder's moment. Nothing here touches the panel, the radio or the
    /// codec.
    #[cfg(all(feature = "telemetry-timer-wake", feature = "fieldlog"))]
    fn standby_facts(boot: &crate::boot::Boot) -> nota_core::fieldlog::StandbyFacts {
        let chip = boot.report.clock.decision.utc();
        let drift_ms = match (chip, nota_platform::fieldlog::system_ms_at_start()) {
            (Some(chip), Some(system_ms)) => i64::try_from(system_ms)
                .ok()
                .map(|ms| chip.get() * 1000 - ms),
            _ => None,
        };
        nota_core::fieldlog::StandbyFacts {
            drift_ms,
            alarm: nota_platform::fieldlog::alarm_plan(),
            next: nota_platform::fieldlog::remind_next(),
            utc: chip,
        }
    }

    /// Mounts the card, appends the line and unmounts it again.
    #[cfg(all(feature = "telemetry-timer-wake", feature = "telemetry-card"))]
    fn append_on_card(line: &str) {
        use nota_platform::fatvfs::FatVfs;
        use nota_platform::sdcard::PlatformCard;
        use nota_storage::Card;

        let mut card = PlatformCard::new();
        if let Err(e) = card.mount() {
            log::warn!("telemetry: card not mounted ({e}), the line stays in the log only");
            return;
        }
        let free = card.free_bytes().ok();
        append(
            &mut FatVfs::new(),
            Pending {
                line: line.to_string(),
                block: None,
            },
            free,
        );
        card.unmount();
    }
}
