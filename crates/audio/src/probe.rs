// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Where does a known signal show up in a returned stream? Used by a device check to count
//! how much of the start tone the codec's digital loopback returns and at which offset, so the
//! first part of a tone that is lost on the way (or not) is a number, not an impression.

const ANCHOR_SEGMENTS: usize = 8;

/// The best placement of a reference signal inside a stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Embedding {
    /// Stream index at which `reference[0]` would sit.
    pub shift: usize,
    /// Non-zero reference samples that came back exactly at that placement.
    pub matched: usize,
    /// Non-zero reference samples in all.
    pub nonzero: usize,
    /// First and last reference index that came back exactly (non-zero samples only).
    pub first: Option<usize>,
    pub last: Option<usize>,
    /// Longest run of consecutive reference samples that all came back exactly.
    pub longest_run: usize,
}

fn anchors(reference: &[i16]) -> Vec<usize> {
    let len = reference.len();
    (0..ANCHOR_SEGMENTS)
        .filter_map(|segment| {
            let range = segment * len / ANCHOR_SEGMENTS..(segment + 1) * len / ANCHOR_SEGMENTS;
            range
                .max_by_key(|&k| i32::from(reference[k]).abs())
                .filter(|&k| reference[k] != 0)
        })
        .collect()
}

fn matched_at(reference: &[i16], stream: &[i16], shift: usize) -> usize {
    reference
        .iter()
        .enumerate()
        .filter(|&(k, &r)| r != 0 && stream.get(shift + k) == Some(&r))
        .count()
}

/// Finds where `reference` best sits in `stream`: the placement with the most exactly returned
/// non-zero samples. Candidates come from the places where the strongest sample of each eighth of
/// the reference occurs in the stream, so a lost beginning or end does not hide the rest.
/// `None` if none of those samples occurs at all.
pub fn find_embedded(reference: &[i16], stream: &[i16]) -> Option<Embedding> {
    let mut candidates: Vec<usize> = Vec::new();
    for k in anchors(reference) {
        for (j, sample) in stream.iter().enumerate() {
            if *sample == reference[k] && j >= k {
                candidates.push(j - k);
            }
        }
    }
    candidates.sort_unstable();
    candidates.dedup();
    let (shift, matched) = candidates
        .into_iter()
        .map(|shift| (shift, matched_at(reference, stream, shift)))
        .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))?;

    let mut first = None;
    let mut last = None;
    let (mut run, mut longest_run) = (0usize, 0usize);
    for (k, &r) in reference.iter().enumerate() {
        let back = stream.get(shift + k) == Some(&r);
        if back && r != 0 {
            first.get_or_insert(k);
            last = Some(k);
        }
        run = if back { run + 1 } else { 0 };
        longest_run = longest_run.max(run);
    }
    Some(Embedding {
        shift,
        matched,
        nonzero: reference.iter().filter(|&&r| r != 0).count(),
        first,
        last,
        longest_run,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(len: usize) -> Vec<i16> {
        (0..len)
            .map(|i| {
                let edge = i.min(len - 1 - i).min(200) as f32 / 200.0;
                ((i as f32 * 0.52).sin() * edge * 16_000.0) as i16
            })
            .collect()
    }

    fn embed(prefix: usize, reference: &[i16], suffix: usize) -> Vec<i16> {
        let mut stream = vec![0i16; prefix];
        stream.extend_from_slice(reference);
        stream.resize(prefix + reference.len() + suffix, 0);
        stream
    }

    #[test]
    fn a_whole_tone_is_found_at_its_offset() {
        let reference = tone(2_400);
        let stream = embed(1_234, &reference, 3_000);
        let found = find_embedded(&reference, &stream).expect("found");
        assert_eq!(found.shift, 1_234);
        assert_eq!(found.matched, found.nonzero);
        assert_eq!(
            found.first,
            Some(reference.iter().position(|s| *s != 0).unwrap_or(0))
        );
        assert_eq!(found.longest_run, reference.len());
    }

    #[test]
    fn a_lost_beginning_shows_as_a_late_first_sample() {
        let reference = tone(2_400);
        let mut stream = embed(900, &reference, 3_000);
        for sample in &mut stream[900..900 + 1_100] {
            *sample = 0;
        }
        let found = find_embedded(&reference, &stream).expect("found");
        assert_eq!(found.shift, 900);
        let first = found.first.expect("some came back");
        assert!((1_100..1_110).contains(&first), "first {first}");
        assert!(found.last.is_some());
        assert!(found.matched < found.nonzero);
        assert!(found.longest_run <= 1_300);
    }

    #[test]
    fn a_lost_end_is_found_too() {
        let reference = tone(2_400);
        let stream = embed(500, &reference, 0);
        let cut = &stream[..500 + 1_500];
        let found = find_embedded(&reference, cut).expect("found");
        assert_eq!(found.shift, 500);
        assert_eq!(found.last.map(|l| l < 1_500), Some(true));
    }

    #[test]
    fn a_stream_without_the_tone_finds_nothing() {
        let reference = tone(2_400);
        assert!(find_embedded(&reference, &vec![0i16; 5_000]).is_none());
        assert!(find_embedded(&reference, &[]).is_none());
    }

    #[test]
    fn an_empty_reference_finds_nothing() {
        assert!(find_embedded(&[], &[1, 2, 3]).is_none());
    }
}
