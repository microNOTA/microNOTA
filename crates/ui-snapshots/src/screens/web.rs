// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The setup, hotspot, joining and web ready screens: the three views of both setup
//! screens, the failed-join toast, the longest hotspot name, joining with one name, several
//! networks and the longest name, web ready with both names; each at both rail widths, two of
//! them inverted.

use std::net::Ipv4Addr;

use nota_core::nav::Rail;
use nota_core::params::{K_AP_ADDR, P_HOSTNAME};
use nota_core::settings::{Secret, Ssid};
use nota_core::view::{JoiningView, SetupPage, SetupView, ToastKind, ToastView, WebReadyView};
use nota_core::web::{ap_name, fallback_host_name, ApInfo, HotspotReason};
use nota_core::{Theme, ViewModel};

use super::battery;
use crate::{Fallible, Fixture, HOME, LONGEST, MAC};

fn ap(ssid: String) -> ApInfo {
    ApInfo {
        ssid,
        pass: Secret::new("k7mq2xpa9d".to_string()),
        addr: K_AP_ADDR,
    }
}

fn setup(
    kind: HotspotReason,
    page: SetupPage,
    ssid: String,
    join_failed: Option<&str>,
    rail: Rail,
) -> Fallible<ViewModel> {
    let view = ViewModel::Setup(SetupView {
        kind,
        page,
        ap: ap(ssid),
        first_run: false,
        battery: battery(82),
        rail,
        glyph: Default::default(),
    });
    Ok(match join_failed {
        Some(name) => ViewModel::Toast {
            under: Box::new(view),
            toast: ToastView::new(ToastKind::SetupJoinFailed(Ssid::parse(name)?)),
        },
        None => view,
    })
}

const fn page_suffix(page: SetupPage) -> &'static str {
    match page {
        SetupPage::Join => "join",
        SetupPage::Page => "page",
        SetupPage::Text => "text",
    }
}

fn ready(name: String, addr: Ipv4Addr, rail: Rail) -> ViewModel {
    ViewModel::Ready(WebReadyView {
        name,
        addr,
        first_run: false,
        battery: battery(82),
        rail,
        glyph: Default::default(),
    })
}

fn joining(ssid: Option<&str>, rail: Rail) -> Fallible<ViewModel> {
    Ok(ViewModel::Joining(JoiningView {
        ssid: ssid.map(Ssid::parse).transpose()?,
        battery: battery(82),
        rail,
        glyph: Default::default(),
    }))
}

/// Every model at the expanded rail, by name; the slim twin is `<name>_slim`.
fn models(rail: Rail) -> Fallible<Vec<(String, ViewModel)>> {
    let mut out = Vec::new();
    for (kind, prefix) in [
        (HotspotReason::Setup, "setup"),
        (HotspotReason::Fallback, "hotspot"),
    ] {
        for page in SetupPage::ALL {
            out.push((
                format!("{prefix}_{}", page_suffix(page)),
                setup(kind, page, ap_name(MAC), None, rail)?,
            ));
        }
    }
    for page in [SetupPage::Join, SetupPage::Text] {
        out.push((
            format!("setup_join_failed_{}", page_suffix(page)),
            setup(HotspotReason::Setup, page, ap_name(MAC), Some(HOME), rail)?,
        ));
    }
    out.push((
        "setup_longest_ap_name".to_string(),
        setup(
            HotspotReason::Setup,
            SetupPage::Join,
            LONGEST.to_string(),
            None,
            rail,
        )?,
    ));
    out.push(("joining".to_string(), joining(Some(HOME), rail)?));
    out.push(("joining_several".to_string(), joining(None, rail)?));
    out.push((
        "joining_longest_name".to_string(),
        joining(Some(LONGEST), rail)?,
    ));
    out.push((
        "ready".to_string(),
        ready(P_HOSTNAME.to_string(), Ipv4Addr::new(192, 168, 1, 37), rail),
    ));
    out.push((
        "ready_fallback_name".to_string(),
        ready(
            fallback_host_name(MAC),
            Ipv4Addr::new(192, 168, 100, 200),
            rail,
        ),
    ));
    out.push((
        "setup_page_first_run".to_string(),
        first_run(setup(
            HotspotReason::Setup,
            SetupPage::Page,
            ap_name(MAC),
            None,
            rail,
        )?),
    ));
    out.push((
        "ready_first_run".to_string(),
        first_run(ready(
            P_HOSTNAME.to_string(),
            Ipv4Addr::new(192, 168, 1, 37),
            rail,
        )),
    ));
    Ok(out)
}

/// The same screen while the first setup is still to be done.
fn first_run(model: ViewModel) -> ViewModel {
    match model {
        ViewModel::Setup(view) => ViewModel::Setup(SetupView {
            first_run: true,
            ..view
        }),
        ViewModel::Ready(view) => ViewModel::Ready(WebReadyView {
            first_run: true,
            ..view
        }),
        other => other,
    }
}

pub fn fixtures() -> Fallible<Vec<Fixture>> {
    let fixture =
        |name: &str, model: &ViewModel, theme| Fixture::themed(name, nota_ui::view(model), theme);
    let mut all = Vec::new();
    for (name, model) in models(Rail::Expanded)? {
        all.push(fixture(&name, &model, Theme::NORMAL));
        if name == "setup_join" || name == "ready" {
            all.push(fixture(
                &format!("{name}_inverted"),
                &model,
                Theme::INVERTED,
            ));
        }
    }
    for (name, model) in models(Rail::Slim)? {
        all.push(fixture(&format!("{name}_slim"), &model, Theme::NORMAL));
    }
    Ok(all)
}
