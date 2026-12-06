// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! B's panel: the production driver and `nota-ui`'s renderer with the one face of `nota_ui::screens::updater`. The
//! first `Installing` and every `LastResort` refresh in full; the next `Installing` of the same versions refreshes partly, only the rows
//! that changed (the bar). A panel that cannot be set up leaves B working without a picture.

use esp_idf_svc::hal::peripherals::Peripherals;
use nota_core::ports::{Panel, RefreshMode};
use nota_core::update::updater::{Screen, Screens};
use nota_core::update::version::Version;
use nota_core::{Frame, Theme};
use nota_platform::panel::PlatformPanel;
use nota_ui::draw::Renderer;
use nota_ui::screens::updater::updater;
use nota_ui::EN;

/// The progress screen on the panel: its versions and direction, which decide whether the next one may refresh partly.
type Run = (Version, Version, bool);

pub struct PanelScreens {
    panel: Option<PlatformPanel<'static>>,
    shown: Option<(Box<Frame>, Option<Run>)>,
}

impl PanelScreens {
    pub fn new(peripherals: Peripherals) -> PanelScreens {
        let pins = peripherals.pins;
        let panel = PlatformPanel::new(
            peripherals.spi2,
            pins.gpio12,
            pins.gpio13,
            pins.gpio11,
            pins.gpio8,
        )
        .inspect_err(|e| log::error!("panel not set up: {e}"))
        .ok();
        PanelScreens { panel, shown: None }
    }
}

fn run_of(screen: &Screen) -> Option<Run> {
    match screen {
        Screen::Installing { from, to, back, .. } => Some((from.clone(), to.clone(), *back)),
        Screen::LastResort { .. } => None,
    }
}

impl Screens for PanelScreens {
    fn show(&mut self, screen: &Screen) {
        match screen {
            Screen::Installing { done, .. } => log::info!("screen: installing, {done} of 10"),
            Screen::LastResort { need, refused } => {
                log::info!("screen: last resort, {need:?}, refused {refused:?}");
            }
        }
        let Some(panel) = self.panel.as_mut() else {
            return;
        };
        let mut frame = Box::new(Frame::white());
        let scene = updater(screen, &EN);
        if let Err(e) = Renderer::new(Theme::NORMAL).render_into(&scene, &mut frame) {
            log::error!("screen not rendered: {e}");
            return;
        }
        let run = run_of(screen);
        let (mode, window) = match &self.shown {
            Some((before, before_run)) if run.is_some() && *before_run == run => {
                match frame.changed_rows(before) {
                    Some(rows) => (RefreshMode::Partial, Some(rows)),
                    None => return,
                }
            }
            _ => (RefreshMode::Full, None),
        };
        match panel.present(&frame, mode, window) {
            Ok(()) => self.shown = Some((frame, run)),
            Err(e) => {
                log::error!("screen not shown: {e}");
                self.shown = None;
            }
        }
    }
}
