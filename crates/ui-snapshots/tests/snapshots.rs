// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Snapshot tests: every fixture is rendered through
//! `nota_ui::draw::Renderer` with its theme and compared pixel by pixel with `golden/<name>.png`.
//!
//! A mismatch writes `<name>.actual.png` and `<name>.diff.png` (the differing pixels in black) to
//! `target/tmp/snapshots/` and fails the test. `UPDATE_SNAPSHOTS=1` writes the goldens instead (new
//! and changed ones only, stale ones are deleted); the new images are then reviewed as images.
//! The CRC32 of every frame goes to `crc32.txt` next to them, for the comparison with the device.

#![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)]

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use nota_core::frame::{Color, Frame, FRAME_BYTES, HEIGHT, ROW_BYTES, WIDTH};
use nota_ui::draw::Renderer;
use nota_ui::png::{frame_crc32, frame_to_png};
use nota_ui::SceneRenderer;
use nota_ui_snapshots::{fixtures, Fixture};

fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("golden")
}

fn output_dir() -> PathBuf {
    Path::new(env!("CARGO_TARGET_TMPDIR")).join("snapshots")
}

fn updating() -> bool {
    std::env::var("UPDATE_SNAPSHOTS").is_ok_and(|v| !v.is_empty() && v != "0")
}

/// The pixels of a golden PNG in the frame's own layout, or why it cannot be one.
fn decode_golden(path: &Path) -> Result<[u8; FRAME_BYTES], String> {
    let bytes = fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let mut reader = png::Decoder::new(std::io::Cursor::new(bytes.as_slice()))
        .read_info()
        .map_err(|e| format!("{} is not a PNG: {e}", path.display()))?;
    let info = reader.info();
    if (info.width, info.height) != (WIDTH as u32, HEIGHT as u32)
        || info.color_type != png::ColorType::Grayscale
        || info.bit_depth != png::BitDepth::One
    {
        return Err(format!(
            "{} must be a {WIDTH}x{HEIGHT} 1-bit grayscale PNG, it is {}x{} {:?} {:?}",
            path.display(),
            info.width,
            info.height,
            info.color_type,
            info.bit_depth
        ));
    }
    let size = reader
        .output_buffer_size()
        .ok_or_else(|| format!("{} is too large to decode", path.display()))?;
    let mut buffer = vec![0; size];
    let frame = reader
        .next_frame(&mut buffer)
        .map_err(|e| format!("cannot decode {}: {e}", path.display()))?;
    <[u8; FRAME_BYTES]>::try_from(&buffer[..frame.buffer_size()])
        .map_err(|_| format!("{} has the wrong amount of pixel data", path.display()))
}

/// Black where the two images differ, white elsewhere, and the number of differing pixels.
fn diff(expected: &[u8; FRAME_BYTES], actual: &Frame) -> (Frame, usize) {
    let mut image = Frame::white();
    let mut count = 0;
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let index = y * ROW_BYTES + x / 8;
            let golden_white = expected[index] & (0x80 >> (x % 8)) != 0;
            if golden_white != (actual.get(x, y) == Color::White) {
                image.set(x, y, Color::Black);
                count += 1;
            }
        }
    }
    (image, count)
}

/// Whether a fixture belongs to this run: the `field_*` ones (the field-test build's mark)
/// only in a run with the feature `fieldlog`, whose other screens draw the mark too and are not
/// the product goldens; every other one only without it.
fn in_run(name: &str) -> bool {
    name.starts_with("field_") == cfg!(feature = "fieldlog")
}

/// Every fixture of this run with its frame.
fn render_all() -> Vec<(Fixture, Frame)> {
    fixtures()
        .expect("fixtures")
        .into_iter()
        .filter(|f| in_run(&f.name))
        .map(|f| {
            let frame = Renderer::new(f.theme)
                .render(&f.scene)
                .unwrap_or_else(|e| panic!("{} does not render: {e}", f.name));
            (f, frame)
        })
        .collect()
}

#[test]
fn fixture_names_are_unique_file_names() {
    let all = fixtures().expect("fixtures");
    assert!(
        all.len() >= 180,
        "the gallery and every screen: {} fixtures",
        all.len()
    );
    let names: BTreeSet<_> = all.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names.len(), all.len(), "duplicate fixture name");
    for name in names {
        assert!(
            name.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
            "{name}: only a-z, 0-9 and _"
        );
    }
}

#[test]
fn every_screen_matches_its_golden() {
    let all = render_all();
    let (golden, out) = (golden_dir(), output_dir());
    fs::create_dir_all(&golden).expect("golden dir");
    fs::create_dir_all(&out).expect("output dir");
    let update = updating();
    let mut problems = Vec::new();
    let mut crcs = String::new();

    for (fixture, frame) in &all {
        writeln!(crcs, "{:08x} {}", frame_crc32(frame), fixture.name).expect("string write");
        let path = golden.join(format!("{}.png", fixture.name));
        let expected = decode_golden(&path);
        if matches!(&expected, Ok(bytes) if bytes == frame.as_bytes()) {
            continue;
        }
        if update {
            fs::write(&path, frame_to_png(frame, 1)).expect("write golden");
            println!("updated {}", path.display());
            continue;
        }
        let actual = out.join(format!("{}.actual.png", fixture.name));
        fs::write(&actual, frame_to_png(frame, 1)).expect("write actual");
        match expected {
            Ok(bytes) => {
                let (image, count) = diff(&bytes, frame);
                let diff_path = out.join(format!("{}.diff.png", fixture.name));
                fs::write(&diff_path, frame_to_png(&image, 1)).expect("write diff");
                problems.push(format!(
                    "{}: {count} pixels differ, see {}",
                    fixture.name,
                    diff_path.display()
                ));
            }
            Err(message) => problems.push(format!("{}: {message}", fixture.name)),
        }
    }
    fs::write(out.join("crc32.txt"), &crcs).expect("write crc32 list");
    println!("frame CRC32 list: {}", out.join("crc32.txt").display());

    let known: BTreeSet<String> = all.iter().map(|(f, _)| format!("{}.png", f.name)).collect();
    for entry in fs::read_dir(&golden).expect("read golden dir") {
        let path = entry.expect("dir entry").path();
        let file = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if known.contains(file) || !in_run(file.trim_end_matches(".png")) {
            continue;
        }
        if update {
            fs::remove_file(&path).expect("remove stale golden");
            println!("removed {}", path.display());
        } else {
            problems.push(format!("{file}: golden without a fixture"));
        }
    }
    assert!(
        problems.is_empty(),
        "{} snapshot problem(s); UPDATE_SNAPSHOTS=1 accepts them after review:\n{}",
        problems.len(),
        problems.join("\n")
    );
}

#[test]
fn rendering_is_repeatable() {
    let frames = |all: Vec<(Fixture, Frame)>| all.into_iter().map(|(_, f)| f).collect::<Vec<_>>();
    assert_eq!(
        frames(render_all()),
        frames(render_all()),
        "a second pass of the same fixtures differs"
    );
}

/// Whether (x, y) lies in a QR code of the scene, quiet zone included.
fn in_code(fixture: &Fixture, x: usize, y: usize) -> bool {
    fixture.scene.items.iter().any(|item| match item {
        nota_ui::Item::Modules {
            x: cx,
            y: cy,
            module_px,
            quiet,
            code,
        } => {
            let side = nota_ui::Item::modules_side(code.size(), *module_px, *quiet);
            let (x, y) = (x as i32, y as i32);
            (*cx..cx + side).contains(&x) && (*cy..cy + side).contains(&y)
        }
        _ => false,
    })
}

/// `INVERT` swaps every pixel but a QR code's, which stays dark on light for the phones.
#[test]
fn an_inverted_sheet_is_the_complement_of_its_normal_sheet_but_for_its_codes() {
    let all = render_all();
    let frame_of = |name: &str| {
        all.iter()
            .find(|(f, _)| f.name == name)
            .map(|(_, frame)| frame)
            .unwrap_or_else(|| panic!("no fixture {name}"))
    };
    let mut pairs = 0;
    let mut codes = 0;
    for (fixture, inverted) in &all {
        let Some(base) = fixture.name.strip_suffix("_inverted") else {
            continue;
        };
        let normal = frame_of(base);
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let code = in_code(fixture, x, y);
                assert_eq!(
                    normal.get(x, y) == inverted.get(x, y),
                    code,
                    "{} at ({x}, {y}) against {base}",
                    fixture.name
                );
                codes += usize::from(code);
            }
        }
        pairs += 1;
    }
    let (least_pairs, has_codes) = if cfg!(feature = "fieldlog") {
        (2, false)
    } else {
        (5, true)
    };
    assert!(pairs >= least_pairs, "only {pairs} inverted pairs found");
    assert!(codes > 0 || !has_codes, "no inverted sheet holds a code");
}
