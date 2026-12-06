// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The sideways scroll of a cut row as the scene shows it:
//! [`cut`] measures the cursor row of a view for the application (`nota_core::marquee::Ruler`),
//! [`scroll`] sets the offset of the scene's one [`Item::Marquee`]. The drawers emit that item
//! for the cursor's row alone and only when its title does not fit, so these two never look at
//! a screen's layout.

use nota_core::marquee::Cut;
use nota_core::ViewModel;

use crate::font;
use crate::scene::{Item, Scene};

/// The cut of the cursor row of `model`: its title's area and its whole width; `None` when the
/// view has no cut cursor row. Builds the scene once; the application asks it once per cursor
/// stop, not per step.
pub fn cut(model: &ViewModel) -> Option<Cut> {
    let scene = crate::view(model);
    scene.items.iter().find_map(|item| match item {
        Item::Marquee { w, face, text, .. } => Some(Cut {
            area: *w,
            text: font::measure(*face, text),
        }),
        _ => None,
    })
}

/// Moves the cursor row's title `offset` pixels to the left (never past its end).
pub fn scroll(scene: &mut Scene, offset: i32) {
    for item in &mut scene.items {
        if let Item::Marquee {
            w,
            face,
            text,
            offset: shown,
            ..
        } = item
        {
            *shown = offset.clamp(0, (font::measure(*face, text) - *w).max(0));
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use nota_core::refresh::Tone;

    use super::*;
    use crate::font::Face;
    use crate::scene::Align;

    const TITLE: &str = "Take the old television set to the tip";

    fn title(cursor: bool, text: &str) -> Item {
        Item::title(10, 20, 100, Face::Row, text, cursor)
    }

    #[test]
    fn only_the_cursors_cut_title_is_a_marquee() {
        assert!(matches!(
            title(true, TITLE),
            Item::Marquee {
                offset: 0,
                strike: None,
                ..
            }
        ));
        assert_eq!(
            title(false, TITLE),
            Item::line_words(10, 20, 100, Align::Left, Face::Row, TITLE)
        );
        assert_eq!(
            title(true, "Pay rent"),
            Item::line_words(10, 20, 100, Align::Left, Face::Row, "Pay rent"),
            "a title that fits never scrolls"
        );
        assert!(matches!(title(false, TITLE), Item::Text { text, .. } if text.ends_with('…')));
    }

    #[test]
    fn a_title_that_does_not_fit_is_cut_at_a_word() {
        let Item::Text { text, .. } = title(false, TITLE) else {
            panic!("a row that is not the cursor's is a text");
        };
        let kept = text.strip_suffix('\u{2026}').expect("cut with an ellipsis");
        assert!(TITLE.starts_with(kept), "{text}");
        assert!(TITLE[kept.len()..].starts_with(' '), "{text}");
    }

    #[test]
    fn scroll_sets_the_offset_but_never_past_the_end() {
        let width = font::measure(Face::Row, TITLE);
        let mut scene = Scene::new(Tone::Light);
        scene.push(title(true, TITLE));
        scroll(&mut scene, 40);
        assert!(matches!(&scene.items[0], Item::Marquee { offset: 40, .. }));
        scroll(&mut scene, 10_000);
        assert!(matches!(&scene.items[0], Item::Marquee { offset, .. } if *offset == width - 100));
        scroll(&mut scene, -5);
        assert!(matches!(&scene.items[0], Item::Marquee { offset: 0, .. }));
    }
}
