// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The texts of the sign-in on the page: the client ids, the two guides, the paste field, what the group says while a sign-in
//! is under way or was refused, the back page and the notices. Part of [`super`] (re-exported there). The wording is open for
//! the user's review; English only.

use nota_core::connect::{Kind, SignRefusal, Slot};

pub const SIGN_APPS_TITLE: &str = "Google and Microsoft sign-in";
pub const SIGN_APPS_NOTE: &str = "To connect Google or Microsoft you register a small app of your own with the provider once and enter its client id here. The device signs in with it: nothing passes through any server of ours.";
pub const SIGN_CLIENT_ID: &str = "Client id";
pub const SIGN_CLIENT_ID_HINT: &str = "Not secret. Leave empty and save to remove it.";
pub const SIGN_TENANT: &str = "Tenant";
pub const SIGN_TENANT_HINT: &str =
    "The directory id or domain of a single-tenant app. Empty: any account (common).";
pub const SIGN_SECRET: &str = "Client secret (only if Google asks for one)";
pub const SIGN_SECRET_HINT: &str =
    "Kept on the device and never shown again. Empty keeps the one stored.";
pub const SIGN_SECRET_STORED: &str = "A client secret is stored.";
pub const SIGN_SAVE: &str = "Save";
pub const SIGN_NOT_SET: &str = "No client id yet";

pub const SIGN_BOTH: &str = "Use this account for Calendar and Tasks";
pub const SIGN_NEEDS_CLIENT: &str = "Enter the client id of that provider below first.";

pub const SIGN_GUIDE_REDIRECT: &str = "Redirect address to register:";
pub const SIGN_GUIDE_SCOPES: &str =
    "Permissions to grant (calendar events and tasks only, read and write, kept when offline):";
pub const SIGN_GUIDE_GOOGLE_TITLE: &str = "How to make a Google client";
pub const SIGN_GUIDE_GOOGLE: &str = "In the Google Cloud console make a project, switch on the Google Calendar API and the Google Tasks API, set up the consent screen and publish it In production (a testing app signs you out after a week), then make an OAuth client of the type Web application with the redirect address below and copy its client id here.";
pub const SIGN_GUIDE_MICROSOFT_TITLE: &str = "How to make a Microsoft app";
pub const SIGN_GUIDE_MICROSOFT: &str = "In the Microsoft Entra admin center make an app registration, add a platform of the type Mobile and desktop applications with the redirect address below, switch on Allow public client flows, add the delegated permissions below, and copy its application (client) id here. For a single-tenant app enter its tenant too.";

pub const SIGN_WAITING: &str = "Waiting for the sign-in. Finish it in the browser window that opened; this page shows the result when the device has it.";
pub const SIGN_PASTE_TITLE: &str = "Did the browser not come back here?";
pub const SIGN_PASTE_HINT: &str = "Copy the address the browser ended on (the whole address bar) and paste it here. It holds a code that works once and only for this sign-in.";
pub const SIGN_PASTE_LABEL: &str = "Address";
pub const SIGN_PASTE_BUTTON: &str = "Use this address";
pub const SIGN_REDEEMING: &str = "The sign-in came back. The device finishes it the next time it is online and not busy; reload this page to see the account.";
pub const SIGN_REFUSED_TITLE: &str = "The sign-in did not work";

pub const SIGN_CONSENT: &str =
    "Permission was not given. Connect again and allow the calendar or the tasks.";
pub const SIGN_ADMIN: &str = "Your organisation needs an administrator to approve this app first.";
pub const SIGN_INVALID_CLIENT: &str =
    "The provider does not accept this client id. Check it and the app's settings.";
pub const SIGN_INVALID_GRANT: &str = "The sign-in code was not accepted any more. Connect again.";
pub const SIGN_OTHER: &str = "The provider answered with:";

pub const F_SIGN_CLIENT: &str = "client";
pub const F_SIGN_TENANT: &str = "tenant";
pub const F_SIGN_SECRET: &str = "secret";
pub const F_SIGN_BOTH: &str = "both";
pub const F_SIGN_ADDRESS: &str = "address";
pub const F_SIGN_CODE: &str = "code";
pub const F_SIGN_STATE: &str = "state";
pub const F_SIGN_ERROR: &str = "error";

/// The back page (`GET /connect/back`): fixed, outside the page password, and with nothing of the device in it.
pub const BACK_TITLE: &str = "Signing in";
pub const BACK_WORKING: &str = "Finishing the sign-in…";
pub const BACK_NO_SCRIPT: &str = "This page needs JavaScript to hand the sign-in to the device. Copy the address from the address bar and paste it into the device's page, under Calendar and tasks, then Waiting for the sign-in.";
pub const BACK_NOTHING: &str =
    "There is no sign-in in this address. Open the device's page and press Connect again.";

/// The fixed back page's script: it copies `code`, `state` and `error` from the address into the form, takes the query out of
/// the address bar and posts the form to the device (a post from the device's own page, so the login cookie comes with it).
pub const BACK_SCRIPT: &str = "(function(){var q=new URLSearchParams(location.search),f=document.getElementById('f'),n=0;['code','state','error'].forEach(function(k){var v=q.get(k);if(v){f.elements[k].value=v;n++}});history.replaceState(null,'',location.pathname);if(f.elements.state.value&&n>1){f.submit()}else{document.getElementById('w').hidden=true;document.getElementById('x').hidden=false}})();";

pub const MSG_CONN_NEEDS_CLIENT: &str = "conn-needs-client";
pub const MSG_CONN_CLIENT_BAD: &str = "conn-client-bad";
pub const MSG_CONN_SIGN_BACK: &str = "conn-sign-back";
pub const MSG_CONN_SIGN_EXPIRED: &str = "conn-sign-expired";
pub const MSG_CONN_PASTE_BAD: &str = "conn-paste-bad";
pub const NOTICE_CONN_NEEDS_CLIENT: &str =
    "Enter the client id of that provider first (Google and Microsoft sign-in, below).";
pub const NOTICE_CONN_CLIENT_BAD: &str =
    "That client id, tenant or secret cannot be used. Nothing was changed.";
pub const NOTICE_CONN_SIGN_BACK: &str =
    "The sign-in came back to the device. It finishes it when it is online and not busy.";
pub const NOTICE_CONN_SIGN_EXPIRED: &str =
    "The sign-in expired or did not come from this device. Press Connect again.";
pub const NOTICE_CONN_PASTE_BAD: &str =
    "That is not the address of a sign-in. Paste the whole address the browser ended on.";

/// The plain words of a refusal, and the provider's own word where it gave one.
pub const fn sign_refusal(why: &SignRefusal) -> &'static str {
    match why {
        SignRefusal::Consent => SIGN_CONSENT,
        SignRefusal::Admin => SIGN_ADMIN,
        SignRefusal::InvalidClient => SIGN_INVALID_CLIENT,
        SignRefusal::InvalidGrant => SIGN_INVALID_GRANT,
        SignRefusal::Other(_) => SIGN_OTHER,
    }
}

/// What the group says about a Connect under way for `slot`.
pub fn sign_for(slot: Slot, kind: Kind, both: bool) -> String {
    let what = match (both, slot) {
        (true, _) => "Calendar and Tasks".to_owned(),
        (false, slot) => super::conn_slot(slot).to_owned(),
    };
    format!("{} · {what}", super::conn_kind(kind))
}
