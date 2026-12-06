// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Every port trait can be implemented outside the crate, with nothing but the
//! public API, and is usable behind `dyn` (the executor may hold boxed ports).

use nota_core::frame::RowRange;
use nota_core::settings::{
    validate_key, KeyState, NetworkInput, Networks, Secret, SettingsChange, Ssid, UiSettings,
    ZoneName,
};
use nota_core::transcribe::answer::Problem;
use nota_core::volume::VolumeLevel;
use nota_core::{
    BatterySensor, Clock, Frame, Millis, Panel, PanelError, Power, RefreshMode, Rtc, RtcError,
    RtcReading, SensorError, Settings, SettingsError, SleepOutcome, TimeSync, TimeSyncError,
    UnixSecs, WakeReason,
};

struct FakeClock(Millis);

impl Clock for FakeClock {
    fn now(&self) -> Millis {
        self.0
    }
}

struct FakeRtc {
    reading: RtcReading,
    fail: bool,
}

impl Rtc for FakeRtc {
    fn read(&mut self) -> Result<RtcReading, RtcError> {
        if self.fail {
            Err(RtcError::Bus)
        } else {
            Ok(self.reading)
        }
    }

    fn write_utc(&mut self, t: UnixSecs) -> Result<(), RtcError> {
        if self.fail {
            return Err(RtcError::Bus);
        }
        self.reading = RtcReading::Valid(t);
        Ok(())
    }
}

struct FakeBattery(Option<u16>);

impl BatterySensor for FakeBattery {
    fn sample_mv(&mut self, samples: usize) -> Result<Vec<u16>, SensorError> {
        self.0
            .map(|mv| vec![mv; samples])
            .ok_or(SensorError::Unavailable)
    }
}

#[derive(Default)]
struct FakeSettings {
    volume: Option<u8>,
    sync_failure: Option<u64>,
    networks: Networks,
    zone: Option<ZoneName>,
    ui: UiSettings,
    transcribe: bool,
    key: Option<Secret<String>>,
    problem: Option<Problem>,
}

impl Settings for FakeSettings {
    fn volume(&mut self) -> Result<Option<u8>, SettingsError> {
        Ok(self.volume)
    }

    fn set_volume(&mut self, level_index: u8) -> Result<(), SettingsError> {
        self.volume = Some(level_index);
        Ok(())
    }

    fn last_sync_failure(&mut self) -> Result<Option<u64>, SettingsError> {
        Ok(self.sync_failure)
    }

    fn set_last_sync_failure(&mut self, uptime_s: u64) -> Result<(), SettingsError> {
        self.sync_failure = Some(uptime_s);
        Ok(())
    }

    fn networks(&mut self) -> Result<Networks, SettingsError> {
        Ok(self.networks.clone())
    }

    fn set_networks(&mut self, networks: &Networks) -> Result<(), SettingsError> {
        self.networks = networks.clone();
        Ok(())
    }

    fn zone(&mut self) -> Result<Option<ZoneName>, SettingsError> {
        Ok(self.zone)
    }

    fn set_zone(&mut self, zone: ZoneName) -> Result<(), SettingsError> {
        self.zone = Some(zone);
        Ok(())
    }

    fn ui_settings(&mut self) -> Result<UiSettings, SettingsError> {
        Ok(self.ui)
    }

    fn set_ui_settings(&mut self, change: &SettingsChange) -> Result<(), SettingsError> {
        change.stored_ui().ok_or(SettingsError::Refused)?;
        self.ui = self.ui.with(change);
        Ok(())
    }

    fn transcribe(&mut self) -> Result<bool, SettingsError> {
        Ok(self.transcribe)
    }

    fn set_transcribe(&mut self, on: bool) -> Result<(), SettingsError> {
        self.transcribe = on;
        Ok(())
    }

    fn api_key(&mut self) -> Result<Option<Secret<String>>, SettingsError> {
        Ok(self.key.clone())
    }

    fn set_api_key(&mut self, key: Secret<String>) -> Result<(), SettingsError> {
        self.key = Some(key);
        Ok(())
    }

    fn remove_api_key(&mut self) -> Result<(), SettingsError> {
        self.key = None;
        Ok(())
    }

    fn tx_problem(&mut self) -> Result<Option<Problem>, SettingsError> {
        Ok(self.problem)
    }

    fn set_tx_problem(&mut self, problem: Option<Problem>) -> Result<(), SettingsError> {
        self.problem = problem;
        Ok(())
    }
}

#[test]
fn apply_routes_the_transcription_settings_and_a_new_key_clears_the_problem() {
    let mut s = FakeSettings::default();
    assert_eq!(
        (s.transcribe(), s.key_state()),
        (Ok(false), Ok(KeyState::NotSet))
    );
    assert_eq!(s.apply(SettingsChange::Transcribe(true)), Ok(()));
    assert_eq!(s.transcribe(), Ok(true));
    let key = |text: &str| SettingsChange::SetApiKey(validate_key(text).expect("valid key"));
    assert_eq!(s.apply(key("sk-first")), Ok(()));
    assert_eq!(s.key_state(), Ok(KeyState::Set));
    assert_eq!(
        s.apply(SettingsChange::TxProblem(Some(Problem::KeyRejected))),
        Ok(())
    );
    assert_eq!(s.key_state(), Ok(KeyState::Rejected));
    assert_eq!(s.apply(key("sk-second")), Ok(()));
    assert_eq!(
        s.key_state(),
        Ok(KeyState::Set),
        "saving a key clears the problem"
    );
    assert_eq!(s.api_key().unwrap().unwrap().expose(), "sk-second");
    assert_eq!(
        s.apply(SettingsChange::TxProblem(Some(Problem::NoCredit))),
        Ok(())
    );
    assert_eq!(s.key_state(), Ok(KeyState::NoCredit));
    assert_eq!(s.apply(SettingsChange::TxProblem(None)), Ok(()));
    assert_eq!(s.apply(SettingsChange::RemoveApiKey), Ok(()));
    assert_eq!(s.key_state(), Ok(KeyState::NotSet));
    assert_eq!(s.apply(SettingsChange::Transcribe(false)), Ok(()));
    assert_eq!(s.transcribe(), Ok(false));
}

/// An adapter that has not learned the transcription entries (the device's before the transcription settings existed).
struct OldSettings;

impl Settings for OldSettings {
    fn volume(&mut self) -> Result<Option<u8>, SettingsError> {
        Ok(None)
    }
    fn set_volume(&mut self, _: u8) -> Result<(), SettingsError> {
        Ok(())
    }
    fn last_sync_failure(&mut self) -> Result<Option<u64>, SettingsError> {
        Ok(None)
    }
    fn set_last_sync_failure(&mut self, _: u64) -> Result<(), SettingsError> {
        Ok(())
    }
    fn networks(&mut self) -> Result<Networks, SettingsError> {
        Ok(Networks::new())
    }
    fn set_networks(&mut self, _: &Networks) -> Result<(), SettingsError> {
        Ok(())
    }
    fn zone(&mut self) -> Result<Option<ZoneName>, SettingsError> {
        Ok(None)
    }
    fn set_zone(&mut self, _: ZoneName) -> Result<(), SettingsError> {
        Ok(())
    }
    fn ui_settings(&mut self) -> Result<UiSettings, SettingsError> {
        Ok(UiSettings::DEFAULT)
    }
    fn set_ui_settings(&mut self, _: &SettingsChange) -> Result<(), SettingsError> {
        Ok(())
    }
}

#[test]
fn a_port_without_the_transcription_entries_reads_off_and_refuses_writes() {
    let mut s = OldSettings;
    assert_eq!(
        (s.transcribe(), s.key_state()),
        (Ok(false), Ok(KeyState::NotSet))
    );
    for change in [
        SettingsChange::Transcribe(true),
        SettingsChange::RemoveApiKey,
        SettingsChange::TxProblem(None),
        SettingsChange::SetApiKey(validate_key("sk-x").expect("valid key")),
    ] {
        assert_eq!(s.apply(change), Err(SettingsError::Refused));
    }
}

#[test]
fn apply_routes_the_device_settings_to_their_own_methods() {
    let mut s = FakeSettings::default();
    assert_eq!(s.ui_settings(), Ok(UiSettings::DEFAULT));
    let level = VolumeLevel::new(1).expect("level");
    assert_eq!(s.apply(SettingsChange::Volume(level)), Ok(()));
    assert_eq!(s.volume(), Ok(Some(1)));
    assert_eq!(s.apply(SettingsChange::Hold(Millis::new(800))), Ok(()));
    assert_eq!(s.apply(SettingsChange::Invert(true)), Ok(()));
    let ui = s.ui_settings().expect("settings");
    assert_eq!((ui.hold, ui.invert), (Millis::new(800), true));
    assert_eq!(
        s.apply(SettingsChange::Hold(Millis::new(123))),
        Err(SettingsError::Refused),
        "a value outside the step list"
    );
    assert_eq!(
        s.set_ui_settings(&SettingsChange::Volume(level)),
        Err(SettingsError::Refused),
        "the volume is not a UI entry"
    );
}

struct FakePower {
    reason: WakeReason,
    button_held: bool,
}

impl Power for FakePower {
    fn wake_reason(&self) -> WakeReason {
        self.reason
    }

    fn button_a_held(&self) -> bool {
        self.button_held
    }

    fn enter_deep_sleep(&mut self) -> SleepOutcome {
        if self.button_held {
            SleepOutcome::Refused
        } else {
            SleepOutcome::Resumed
        }
    }
}

#[derive(Default)]
struct FakePanel {
    shown: Vec<(Frame, RefreshMode)>,
}

impl Panel for FakePanel {
    fn present(
        &mut self,
        frame: &Frame,
        mode: RefreshMode,
        _window: Option<RowRange>,
    ) -> Result<(), PanelError> {
        if self.shown.is_empty() && mode != RefreshMode::Full {
            return Err(PanelError::Bus);
        }
        self.shown.push((frame.clone(), mode));
        Ok(())
    }
}

struct FakeTimeSync(Result<UnixSecs, TimeSyncError>);

impl TimeSync for FakeTimeSync {
    fn run(&mut self, deadline: Millis) -> Result<UnixSecs, TimeSyncError> {
        if deadline == Millis::ZERO {
            return Err(TimeSyncError::Timeout);
        }
        self.0
    }
}

#[test]
fn clock_reports_the_time_it_is_given() {
    assert_eq!(FakeClock(Millis::new(1234)).now(), Millis::new(1234));
}

#[test]
fn rtc_distinguishes_a_bad_chip_value_from_a_bus_error() {
    let mut rtc = FakeRtc {
        reading: RtcReading::Stopped,
        fail: false,
    };
    assert_eq!(rtc.read(), Ok(RtcReading::Stopped));
    let t = UnixSecs::new(1_760_000_000);
    assert_eq!(rtc.write_utc(t), Ok(()));
    assert_eq!(rtc.read(), Ok(RtcReading::Valid(t)));
    rtc.fail = true;
    assert_eq!(rtc.read(), Err(RtcError::Bus));
}

#[test]
fn battery_sensor_returns_the_requested_number_of_samples() {
    assert_eq!(
        FakeBattery(Some(1900)).sample_mv(21).map(|v| v.len()),
        Ok(21)
    );
    assert_eq!(
        FakeBattery(None).sample_mv(21),
        Err(SensorError::Unavailable)
    );
}

#[test]
fn settings_start_empty_and_keep_what_is_written() {
    let mut s = FakeSettings::default();
    assert_eq!((s.volume(), s.last_sync_failure()), (Ok(None), Ok(None)));
    assert_eq!(s.set_volume(3), Ok(()));
    assert_eq!(s.set_last_sync_failure(90), Ok(()));
    assert_eq!(
        (s.volume(), s.last_sync_failure()),
        (Ok(Some(3)), Ok(Some(90)))
    );
    assert_eq!((s.networks(), s.zone()), (Ok(Networks::new()), Ok(None)));
    let save = |name: &str, pass: &str| {
        SettingsChange::SaveNetwork(NetworkInput::parse(name, pass).expect("valid network"))
    };
    let berlin = ZoneName::parse("Europe/Berlin").map_err(|e| e.to_string());
    let Ok(berlin) = berlin else {
        panic!("valid zone rejected");
    };
    assert_eq!(s.apply(save("Home", "12345678")), Ok(()));
    assert_eq!(s.apply(save("Work", "")), Ok(()));
    assert_eq!(s.apply(save("Home", "")), Ok(()), "keeps the password");
    assert_eq!(s.apply(SettingsChange::SetZone(berlin)), Ok(()));
    let saved = s.networks().expect("networks");
    let names: Vec<&str> = saved.iter().map(|n| n.ssid.as_str()).collect();
    assert_eq!(names, ["Home", "Work"]);
    assert_eq!(
        saved.iter().next().map(|n| n.pass.expose()),
        Some("12345678")
    );
    assert_eq!(s.zone(), Ok(Some(berlin)));
    for name in ["c", "d", "e"] {
        assert_eq!(s.apply(save(name, "")), Ok(()));
    }
    assert_eq!(
        s.apply(save("f", "")),
        Err(SettingsError::Refused),
        "a sixth name"
    );
    assert_eq!(s.networks().map(|n| n.len()), Ok(5), "nothing changed");
    let work = Ssid::parse("Work").expect("ssid");
    assert_eq!(s.apply(SettingsChange::RemoveNetwork(work.clone())), Ok(()));
    assert_eq!(s.apply(SettingsChange::RemoveNetwork(work)), Ok(()));
    assert_eq!(s.networks().map(|n| n.len()), Ok(4));
}

#[test]
fn power_refuses_to_sleep_while_the_wake_button_is_held() {
    let mut p = FakePower {
        reason: WakeReason::ButtonA,
        button_held: true,
    };
    assert_eq!(p.wake_reason(), WakeReason::ButtonA);
    assert_eq!(p.enter_deep_sleep(), SleepOutcome::Refused);
    p.button_held = false;
    assert_eq!(p.enter_deep_sleep(), SleepOutcome::Resumed);
}

#[test]
fn panel_takes_a_frame_and_a_mode() {
    let mut panel = FakePanel::default();
    let frame = Frame::white();
    assert_eq!(
        panel.present(&frame, RefreshMode::Partial, None),
        Err(PanelError::Bus)
    );
    assert_eq!(panel.present(&frame, RefreshMode::Full, None), Ok(()));
    assert_eq!(panel.present(&frame, RefreshMode::Partial, None), Ok(()));
    assert_eq!(panel.shown.len(), 2);
}

#[test]
fn time_sync_returns_the_time_or_a_typed_failure() {
    let t = UnixSecs::new(1_760_000_000);
    let mut ok = FakeTimeSync(Ok(t));
    assert_eq!(ok.run(Millis::from_secs(20)), Ok(t));
    assert_eq!(ok.run(Millis::ZERO), Err(TimeSyncError::Timeout));
    let mut bad = FakeTimeSync(Err(TimeSyncError::Ntp));
    assert_eq!(bad.run(Millis::from_secs(20)), Err(TimeSyncError::Ntp));
}

#[test]
fn every_port_is_usable_as_a_trait_object() {
    let clock: Box<dyn Clock> = Box::new(FakeClock(Millis::ZERO));
    let rtc: Box<dyn Rtc> = Box::new(FakeRtc {
        reading: RtcReading::Implausible,
        fail: false,
    });
    let battery: Box<dyn BatterySensor> = Box::new(FakeBattery(Some(1900)));
    let settings: Box<dyn Settings> = Box::new(FakeSettings::default());
    let power: Box<dyn Power> = Box::new(FakePower {
        reason: WakeReason::PowerOn,
        button_held: false,
    });
    let panel: Box<dyn Panel> = Box::new(FakePanel::default());
    let sync: Box<dyn TimeSync> = Box::new(FakeTimeSync(Err(TimeSyncError::NoCredentials)));
    let _ = (clock, rtc, battery, settings, power, panel, sync);
}

#[test]
fn errors_have_readable_messages_and_no_secrets() {
    assert_eq!(
        TimeSyncError::NoCredentials.to_string(),
        "no Wi-Fi credentials configured"
    );
    assert_eq!(RtcError::Verify.to_string(), "clock chip read-back differs");
    let boxed: Box<dyn std::error::Error> = Box::new(PanelError::Timeout);
    assert_eq!(boxed.to_string(), "display did not finish refreshing");
}
