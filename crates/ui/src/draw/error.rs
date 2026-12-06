// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Why the renderer could not draw a scene.

use std::fmt;

use nota_core::frame::BitmapSizeError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RenderError {
    /// An icon's bytes do not match its size.
    Bitmap(BitmapSizeError),
}

impl fmt::Display for RenderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RenderError::Bitmap(e) => write!(f, "icon: {e}"),
        }
    }
}

impl std::error::Error for RenderError {}

impl From<BitmapSizeError> for RenderError {
    fn from(e: BitmapSizeError) -> RenderError {
        RenderError::Bitmap(e)
    }
}
