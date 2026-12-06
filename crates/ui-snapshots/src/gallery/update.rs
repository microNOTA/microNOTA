// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The update sheet: Home's update mark (an up arrow out of a tray, left of the right group), the `UPDATE` card (the
//! offered version, its size and date or the owner's card file or a paused part; without an offer the running version
//! and the last look), a missing condition as a toast after `START`, the confirmation as the dialog box
//! (`NO RECORDING FOR 1 MIN`), the progress as one list of steps (the current one inverted, the download's bar under its
//! row; `REC` and `STOP` until the keeping, no label after it), a stop as a toast, "Updated to Y" and "Update to X
//! failed, back on Y" as toasts over Home; the updater's screens in the BODY face alone, its progress with a bar. Every
//! fixture calls the real drawers (`home`, `update`, `update::run`, `toast::over`, `dialog::install_dialog`,
//! `updater::updater`) over the flow's view models.

use nota_core::nav::Rail;
use nota_core::params::UpdateChannel;
use nota_core::settings::sending::{Day, Hm, Stamp};
use nota_core::time::{LocalTime, UnixSecs};
use nota_core::update::check::Refusal;
use nota_core::update::flow::install::{Failure, Stop};
use nota_core::update::flow::ports::{FetchError, Keep, Phase};
use nota_core::update::flow::start::Missing;
use nota_core::update::flow::store::{LookFailure, LookStatus};
use nota_core::update::flow::trial::Notice;
use nota_core::update::manifest::Refusal as Misfit;
use nota_core::update::shown::{Offer, Source, UpdateShown};
use nota_core::update::updater::{Need, Screen};
use nota_core::update::version::Version;
use nota_core::view::{
    HomeStats, HomeView, InstallDialogView, MemoCount, SettingState, SettingsLevel, SettingsView,
    Span, ToastKind, ToastView, UpdateRunView, UpdateView, ViewModel, WebUi, WifiState,
    FIRMWARE_VERSION,
};
use nota_core::web::WebIcon;
use nota_core::{BatteryReading, Theme};
use nota_ui::screens::dialog::install_dialog;
use nota_ui::screens::home::home;
use nota_ui::screens::toast;
use nota_ui::screens::update::{run, update};
use nota_ui::screens::updater::updater;
use nota_ui::{Scene, EN};

use crate::{need, Fallible, Fixture};

fn battery() -> BatteryReading {
    BatteryReading::new(3900, 82).unwrap_or_else(BatteryReading::none)
}

fn running() -> Version {
    Version::new(0, 1, 0)
}

fn offered() -> Version {
    Version::new(0, 2, 0)
}

// --- Home's mark ---------------------------------------------------------------------------------

fn home_view(web: Option<WebIcon>, update: bool) -> Fallible<HomeView> {
    Ok(HomeView {
        now: Some(need(LocalTime::new(2026, 10, 22, 14, 32, 0), "now")?),
        memos: MemoCount::Count(47),
        stats: Some(HomeStats {
            tasks: 4,
            events: 3,
        }),
        battery: battery(),
        web,
        rail: Rail::Expanded,
        shortcuts: nota_core::nav::LabelState::default().shortcuts,
        glyph: Default::default(),
        timeline: [(10 * 60, 11 * 60), (15 * 60, 16 * 60)]
            .map(|(start, end)| Span { start, end })
            .to_vec(),
        zone_missing: false,
        plain_card: false,
        saver: false,
        update,
    })
}

/// Home with the offer's mark, with or without the web icon beside it.
fn home_mark(web: Option<WebIcon>) -> Fallible<Scene> {
    Ok(home(&home_view(web, true)?, &EN))
}

/// Home as the notices of the restart find it: no offer is left.
fn home_plain() -> Fallible<Scene> {
    Ok(home(&home_view(None, false)?, &EN))
}

// --- the UPDATE card -----------------------------------------------------------------------------

/// What the card shows: running 0.1.0, looked today at 14:02 (or failed then), `offer` on the stable channel.
fn update_view(offer: Option<Offer>, failed: Option<LookFailure>) -> UpdateView {
    UpdateView {
        shown: UpdateShown {
            running: running(),
            channel: UpdateChannel::Stable,
            look: Some(UnixSecs::new(1_794_664_920)),
            result: Some(failed.map_or(LookStatus::Answered, LookStatus::Failed)),
            offer,
        },
        looked: Some(Stamp {
            day: Day::Today,
            at: Hm {
                hour: 14,
                minute: 2,
            },
        }),
        published: LocalTime::new(2026, 11, 12, 9, 0, 0),
        battery: battery(),
        rail: Rail::Slim,
        glyph: Default::default(),
    }
}

/// What the card's offer says under the version.
#[derive(Clone, Copy)]
enum Where {
    /// A release: its size and date.
    Release,
    /// The owner's file on the card.
    CardFile,
    /// A download that stopped with its part kept: `START` becomes `RESUME`.
    Paused,
}

fn offer_view(from: Where) -> UpdateView {
    let source = match from {
        Where::Release => Source::Release {
            published: Some(UnixSecs::new(1_794_474_000)),
            size: Some(4_587_520),
        },
        Where::CardFile => Source::CardFile,
        Where::Paused => Source::Paused {
            have: 1_887_436,
            size: 4_587_520,
        },
    };
    let offer = Offer {
        version: offered(),
        source,
    };
    update_view(Some(offer), None)
}

/// The card with an offer, drawn by the real `screens::update`.
fn offer(from: Where) -> Scene {
    update(&offer_view(from), &EN)
}

/// The card without an offer: the running version and the channel, the last look or its failure.
fn looked(failed: Option<LookFailure>) -> Scene {
    update(&update_view(None, failed), &EN)
}

// --- toasts ----------------------------------------------------------------------------------------

/// `kind` over `under`, with the countdown full as the toast appears.
fn toast_over(under: Scene, kind: ToastKind) -> Scene {
    toast::over(under, &ToastView::new(kind), &EN)
}

// --- the confirmation ------------------------------------------------------------------------------

/// `Install 0.2.0 now?` over Settings' top level, as the approved sheet drew it (the App puts the `UPDATE` card under it).
fn confirm() -> Scene {
    let state = SettingState::new(WifiState::Off { saved: 2 }, WebUi::Off);
    let rows = state.rows(SettingsLevel::Top);
    let under = ViewModel::Settings(SettingsView {
        level: SettingsLevel::Top,
        cursor: 0,
        rows,
        fw: FIRMWARE_VERSION,
        battery: battery(),
        rail: Rail::Expanded,
        glyph: Default::default(),
    });
    install_dialog(
        &InstallDialogView {
            version: offered(),
            under: Box::new(under),
        },
        &EN,
    )
}

// --- progress ---------------------------------------------------------------------------------------

/// The list of steps with `phase` current; the download stands at 1.8 of 4.4 MB, four segments.
fn progress(phase: Phase) -> Scene {
    let total = 4_587_520;
    run(
        &UpdateRunView {
            phase,
            to: offered(),
            running: running(),
            done: 1_887_436,
            total,
            battery: battery(),
            glyph: Default::default(),
        },
        &EN,
    )
}

// --- B's screens -----------------------------------------------------------------------------------

/// The updater's progress: the versions, "do not remove the card", and the copy's bar; `back` when it puts the
/// previous version back, where the updater's `to` is the previous version.
fn b_installing(back: bool, done: u8) -> Scene {
    let (from, to) = if back {
        (offered(), running())
    } else {
        (running(), offered())
    };
    updater(
        &Screen::Installing {
            from,
            to,
            back,
            done,
        },
        &EN,
    )
}

/// The updater's last resort.
fn b_last_resort(need: Need, refused: Option<Refusal>) -> Scene {
    updater(&Screen::LastResort { need, refused }, &EN)
}

// --- the fixtures ------------------------------------------------------------------------------------

pub fn fixtures() -> Fallible<Vec<Fixture>> {
    let mut sheets: Vec<(String, Scene, Theme)> = Vec::new();
    let mut add = |name: &str, scene: Scene, theme: Theme| {
        let full = match name.strip_prefix("b_") {
            Some(rest) => format!("updater_{rest}"),
            None => format!("update_{name}"),
        };
        sheets.push((full, scene, theme));
    };
    let normal = Theme::NORMAL;

    // Home's mark, alone and beside the web icon.
    add("home", home_mark(None)?, normal);
    add("home_inverted", home_mark(None)?, Theme::INVERTED);
    add("home_web", home_mark(Some(WebIcon::Web))?, normal);

    // The UPDATE card: an offer, the owner's card file, a paused download; none, a failed look.
    add("offer", offer(Where::Release), normal);
    add("offer_inverted", offer(Where::Release), Theme::INVERTED);
    add("offer_card_file", offer(Where::CardFile), normal);
    add("offer_paused", offer(Where::Paused), normal);
    add("looked", looked(None), normal);
    add("looked_failed", looked(Some(LookFailure::NoAnswer)), normal);

    // A missing condition, said after START; a release that does not fit has no detail.
    let missing = toast_over(
        offer(Where::Release),
        ToastKind::UpdateMissing(Missing::Battery),
    );
    add("missing", missing, normal);
    let misfit = toast_over(
        offer(Where::Release),
        ToastKind::UpdateMissing(Missing::Fit(Misfit::DataGeneration)),
    );
    add("missing_fit", misfit, normal);

    // The confirmation.
    add("confirm", confirm(), normal);
    add("confirm_inverted", confirm(), Theme::INVERTED);

    // The list of steps.
    for (name, phase) in [
        ("download", Phase::Downloading),
        ("check", Phase::Checking),
        ("keep", Phase::Keeping),
        ("restart", Phase::HandingOver),
    ] {
        add(&format!("progress_{name}"), progress(phase), normal);
    }
    add(
        "progress_download_inverted",
        progress(Phase::Downloading),
        Theme::INVERTED,
    );

    // A stop, A unchanged: the download paused, the check refused, the old version not kept.
    let stopped = toast_over(
        offer(Where::Paused),
        ToastKind::UpdatePaused(Stop::Net(FetchError::Cut)),
    );
    add("stopped", stopped, normal);
    let refused = toast_over(
        looked(None),
        ToastKind::UpdateRefused {
            why: Refusal::Hash,
            stays: running(),
        },
    );
    add("refused", refused, normal);
    let failed = toast_over(
        offer(Where::Release),
        ToastKind::UpdateFailed {
            why: Failure::Keep(Keep::Mismatch),
            stays: running(),
        },
    );
    add("failed", failed, normal);

    // The notice after the restart, once, over Home.
    let updated = || -> Fallible<Scene> {
        Ok(toast_over(
            home_plain()?,
            ToastKind::UpdateNotice(Notice::Updated(offered())),
        ))
    };
    add("updated", updated()?, normal);
    add("updated_inverted", updated()?, Theme::INVERTED);
    let back = toast_over(
        home_plain()?,
        ToastKind::UpdateNotice(Notice::Failed {
            failed: offered(),
            back_on: running(),
        }),
    );
    add("back", back, normal);

    // B: its progress (forward and back) with the bar, and its last resort.
    add("b_installing", b_installing(false, 4), normal);
    add(
        "b_installing_inverted",
        b_installing(false, 4),
        Theme::INVERTED,
    );
    add("b_back", b_installing(true, 7), normal);
    add(
        "b_insert_card",
        b_last_resort(Need::InsertCard, None),
        normal,
    );
    add("b_put_file", b_last_resort(Need::PutFile, None), normal);
    add(
        "b_put_file_refused",
        b_last_resort(Need::PutFile, Some(Refusal::BadSignature)),
        normal,
    );

    Ok(sheets
        .into_iter()
        .map(|(name, scene, theme)| Fixture::themed(&name, scene, theme))
        .collect())
}
