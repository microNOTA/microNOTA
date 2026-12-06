// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Test helpers of the streaming scanners: any way to cut an input into pieces, and the proptest strategy that makes the cuts, so
//! "any split gives the same output" is one line in each scanner's tests (`text::xml`, `text::pct`, later `text::ical`).

use proptest::prelude::*;

/// `bytes` cut at `cuts` (each taken modulo `len + 1`, sorted, repeats dropped); the pieces joined are `bytes` again.
pub(crate) fn split_at<'a>(bytes: &'a [u8], cuts: &[usize]) -> Vec<&'a [u8]> {
    let mut at: Vec<usize> = cuts.iter().map(|c| c % (bytes.len() + 1)).collect();
    at.sort_unstable();
    at.dedup();
    let mut pieces = Vec::new();
    let mut from = 0;
    for cut in at {
        pieces.push(&bytes[from..cut]);
        from = cut;
    }
    pieces.push(&bytes[from..]);
    pieces
}

/// `bytes` in pieces of `size` (the last one shorter).
pub(crate) fn chunks(bytes: &[u8], size: usize) -> Vec<&[u8]> {
    bytes.chunks(size).collect()
}

/// Every way to cut `bytes` in two (the empty pieces at the ends included).
pub(crate) fn two_ways(bytes: &[u8]) -> impl Iterator<Item = Vec<&[u8]>> + '_ {
    (0..=bytes.len()).map(|at| vec![&bytes[..at], &bytes[at..]])
}

/// `base` with some bytes changed, inserted or removed: each edit is (position, kind, byte).
pub(crate) fn mutated(base: &[u8], edits: &[(usize, u8, u8)]) -> Vec<u8> {
    let mut bytes = base.to_vec();
    for &(at, kind, byte) in edits {
        if bytes.is_empty() {
            break;
        }
        let at = at % bytes.len();
        match kind % 3 {
            0 => bytes[at] = byte,
            1 => bytes.insert(at, byte),
            _ => {
                bytes.remove(at);
            }
        }
    }
    bytes
}

/// Up to 12 raw cut points for [`split_at`].
pub(crate) fn cuts() -> impl Strategy<Value = Vec<usize>> {
    prop::collection::vec(any::<usize>(), 0..12)
}

#[test]
fn the_pieces_joined_are_the_input() {
    let bytes = b"0123456789";
    for cuts in [
        vec![],
        vec![0],
        vec![3, 3, 7],
        vec![10, 11, 25],
        vec![1, 2, 3, 4],
    ] {
        let joined: Vec<u8> = split_at(bytes, &cuts).concat();
        assert_eq!(joined, bytes);
    }
    assert_eq!(split_at(b"", &[5]), vec![&b""[..], &b""[..]]);
    assert_eq!(
        chunks(bytes, 4),
        vec![&b"0123"[..], &b"4567"[..], &b"89"[..]]
    );
    assert_eq!(two_ways(b"ab").count(), 3);
}
