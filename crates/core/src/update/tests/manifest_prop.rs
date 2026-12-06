// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The tokenizer, the release-list reader and the manifest reader never panic on any bytes in any pieces,
//! and the pieces never change the answer.

use super::manifest::{read_list, read_manifest};
use crate::update::manifest::json::{Event, Tokenizer};
use crate::update::manifest::releases::ListReader;
use crate::update::manifest::ManifestReader;
use proptest::prelude::*;

const LIST: &[u8] = include_bytes!("../../../tests/fixtures/update/github-releases.json");
const MANIFEST: &[u8] = include_bytes!("../../../tests/fixtures/update/manifest-2.json");

/// Cuts `bytes` at the given offsets (taken modulo the length, in any order).
fn pieces<'a>(bytes: &'a [u8], cuts: &[usize]) -> Vec<&'a [u8]> {
    let mut at: Vec<usize> = cuts.iter().map(|c| c % (bytes.len() + 1)).collect();
    at.push(0);
    at.push(bytes.len());
    at.sort_unstable();
    at.windows(2).map(|w| &bytes[w[0]..w[1]]).collect()
}

fn events(
    bytes: &[u8],
    cuts: &[usize],
) -> (
    Vec<String>,
    Result<(), crate::update::manifest::json::JsonError>,
) {
    let mut tok = Tokenizer::new(1 << 20);
    let mut seen = Vec::new();
    let mut sink = |e: Event<'_>| seen.push(format!("{e:?}"));
    for piece in pieces(bytes, cuts) {
        if let Err(e) = tok.feed(piece, &mut sink) {
            return (seen, Err(e));
        }
    }
    let end = tok.finish(&mut sink);
    (seen, end)
}

fn edited(base: &[u8], edits: &[(usize, u8)], cut: usize) -> Vec<u8> {
    let mut bytes = base.to_vec();
    for (at, b) in edits {
        let at = at % bytes.len();
        bytes[at] = *b;
    }
    bytes.truncate(bytes.len() - cut % (bytes.len() / 2));
    bytes
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(64))]

    #[test]
    fn any_bytes_in_any_pieces_never_panic(
        bytes in proptest::collection::vec(any::<u8>(), 0..400),
        cuts in proptest::collection::vec(any::<usize>(), 0..6),
    ) {
        let _ = events(&bytes, &cuts);
        let mut list = ListReader::new();
        let mut manifest = ManifestReader::new();
        for piece in pieces(&bytes, &cuts) {
            let _ = list.feed(piece);
            let _ = manifest.feed(piece);
        }
        let _ = list.finish();
        let _ = manifest.finish();
    }

    #[test]
    fn json_looking_bytes_never_panic(
        text in r#"[\[\]{}",:0-9a-z\\ .eE+-]{0,200}"#,
        cuts in proptest::collection::vec(any::<usize>(), 0..6),
    ) {
        let _ = events(text.as_bytes(), &cuts);
        let mut list = ListReader::new();
        for piece in pieces(text.as_bytes(), &cuts) {
            let _ = list.feed(piece);
        }
        let _ = list.finish();
    }

    #[test]
    fn the_pieces_never_change_the_events(
        edits in proptest::collection::vec((any::<usize>(), any::<u8>()), 0..4),
        cut in any::<usize>(),
        cuts in proptest::collection::vec(any::<usize>(), 0..8),
    ) {
        let bytes = edited(LIST, &edits, cut);
        prop_assert_eq!(events(&bytes, &cuts), events(&bytes, &[]));
    }

    #[test]
    fn a_damaged_list_or_manifest_is_an_answer_never_a_panic(
        edits in proptest::collection::vec((any::<usize>(), any::<u8>()), 0..4),
        cut in any::<usize>(),
        chunk in 1usize..300,
    ) {
        let list = edited(LIST, &edits, cut);
        prop_assert_eq!(read_list(&list, chunk), read_list(&list, list.len().max(1)));
        let manifest = edited(MANIFEST, &edits, cut);
        prop_assert_eq!(read_manifest(&manifest, chunk), read_manifest(&manifest, manifest.len().max(1)));
    }
}
