// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The page's own files: style, script, the favicon, the logo and the two fonts, compiled into the
//! image and served with `Cache-Control` and an `ETag` (the page is type and hairlines; its only
//! icons are the state shapes of `more.css`).
//!
//! The `ETag` is the build id of the files: a hash of their bytes, so it changes exactly when one
//! of them does. The pages link the style and the script with it as `?v=`, so a new firmware is
//! never shown with yesterday's style. The fonts are linked from the style without a version and
//! marked immutable: they change with a font, not with a page.
//!
//! The fonts are `fonts/{label,content}.woff2`, served immutable at `/assets/fonts/`; `app.js` holds no text.

use std::fmt;

use crate::http::{Body, Response, StatusCode};

/// One file and where it is served.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Asset {
    pub path: &'static str,
    pub content_type: &'static str,
    pub body: &'static [u8],
    /// The `Cache-Control` value.
    pub cache: &'static str,
}

/// How long a browser keeps a versioned file before it asks again (with the `ETag`).
const DAY: &str = "max-age=86400";
/// The fonts: a year, and no revalidation.
const IMMUTABLE: &str = "max-age=31536000, immutable";

pub const STYLE: Asset = Asset {
    path: "/a/style.css",
    content_type: "text/css; charset=utf-8",
    body: include_bytes!("../assets/style.css"),
    cache: DAY,
};

pub const SCRIPT: Asset = Asset {
    path: "/a/app.js",
    content_type: "text/javascript; charset=utf-8",
    body: include_bytes!("../assets/app.js"),
    cache: DAY,
};

pub const FAVICON: Asset = Asset {
    path: "/favicon.svg",
    content_type: "image/svg+xml",
    body: include_bytes!("../assets/favicon.svg"),
    cache: DAY,
};

/// The logo of the rail: one black path that the style paints as a mask in the page's ink.
pub const LOGO: Asset = Asset {
    path: "/logo.svg",
    content_type: "image/svg+xml",
    body: include_bytes!("../assets/logo.svg"),
    cache: DAY,
};

/// The chrome face (labels, readouts, the rail numbers): a Latin subset of Silkscreen.
pub const LABEL_FONT: Asset = Asset {
    path: "/assets/fonts/label.woff2",
    content_type: "font/woff2",
    body: include_bytes!("../assets/fonts/label.woff2"),
    cache: IMMUTABLE,
};

/// The content face (titles, rows, prose): a Latin subset of Space Grotesk, weights 500 to 700.
pub const CONTENT_FONT: Asset = Asset {
    path: "/assets/fonts/content.woff2",
    content_type: "font/woff2",
    body: include_bytes!("../assets/fonts/content.woff2"),
    cache: IMMUTABLE,
};

/// The second script and style sheet: loaded only by the Outlet group and
/// the pages that need it, so the budgets of `app.js` and `style.css` stay as they were. Their own
/// budgets are `K_WEB_MORE_JS` and `K_WEB_MORE_CSS`.
pub const MORE_STYLE: Asset = Asset {
    path: "/a/more.css",
    content_type: "text/css; charset=utf-8",
    body: include_bytes!("../assets/more.css"),
    cache: DAY,
};

pub const MORE_SCRIPT: Asset = Asset {
    path: "/a/more.js",
    content_type: "text/javascript; charset=utf-8",
    body: include_bytes!("../assets/more.js"),
    cache: DAY,
};

pub const ALL: [Asset; 8] = [
    STYLE,
    SCRIPT,
    FAVICON,
    LOGO,
    MORE_STYLE,
    MORE_SCRIPT,
    LABEL_FONT,
    CONTENT_FONT,
];

/// The text files of every page among them (the fonts are binary): the 40 KiB budget.
pub const TEXT: [Asset; 4] = [STYLE, SCRIPT, FAVICON, LOGO];

/// The text files of the second set: each has its own budget.
pub const MORE: [Asset; 2] = [MORE_STYLE, MORE_SCRIPT];

/// FNV-1a (64 bit) of every file, in order.
const BUILD: u64 = {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    let mut file = 0;
    while file < ALL.len() {
        let bytes = ALL[file].body;
        let mut i = 0;
        while i < bytes.len() {
            hash ^= bytes[i] as u64;
            hash = hash.wrapping_mul(0x0100_0000_01b3);
            i += 1;
        }
        file += 1;
    }
    hash
};

/// The build id of the files, as 16 hex digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuildId;

impl fmt::Display for BuildId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{BUILD:016x}")
    }
}

impl Asset {
    /// The file as text (the text files are UTF-8 by construction).
    pub fn text(&self) -> &'static str {
        std::str::from_utf8(self.body).unwrap_or_default()
    }
}

/// The file served at `path`, if any.
pub fn find(path: &str) -> Option<Asset> {
    ALL.into_iter().find(|asset| asset.path == path)
}

/// The file, or 304 when the browser holds this build of it (`If-None-Match`).
pub fn response(asset: Asset, if_none_match: Option<&str>) -> Response {
    let etag = format!("\"{BuildId}\"");
    let held = if_none_match.is_some_and(|tags| {
        tags.split(',')
            .map(|tag| tag.trim().trim_start_matches("W/"))
            .any(|tag| tag == etag || tag == "*")
    });
    let response = if held {
        Response::new(StatusCode::NOT_MODIFIED)
    } else {
        Response::new(StatusCode::OK)
            .header("Content-Type", asset.content_type)
            .body(Body::Static(asset.body))
    };
    response
        .header("Cache-Control", asset.cache)
        .header("ETag", etag)
}

#[cfg(test)]
mod tests;
