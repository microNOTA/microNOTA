// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Renders every snapshot fixture to a PNG file so that a person can look at the screens:
//! `cargo run -p nota-ui-snapshots --example render_screens -- <out-dir> [scale]`.
//!
//! The scale (default 3) enlarges every pixel; the frames themselves are 200 × 200. Prints one line
//! per file with the frame's CRC32 and the render time.

use std::error::Error;
use std::fs;
use std::path::Path;
use std::process::ExitCode;
use std::time::Instant;

use nota_core::Frame;
use nota_ui::draw::Renderer;
use nota_ui::png::{frame_crc32, frame_to_png};
use nota_ui::SceneRenderer;
use nota_ui_snapshots::{fixtures, Fixture};

fn run(dir: &Path, scale: usize) -> Result<(), Box<dyn Error>> {
    fs::create_dir_all(dir)?;
    for fixture in fixtures()? {
        write(dir, scale, &fixture)?;
    }
    Ok(())
}

fn write(dir: &Path, scale: usize, fixture: &Fixture) -> Result<(), Box<dyn Error>> {
    let started = Instant::now();
    let frame: Frame = Renderer::new(fixture.theme).render(&fixture.scene)?;
    let elapsed = started.elapsed();
    let path = dir.join(format!("{}.png", fixture.name));
    fs::write(&path, frame_to_png(&frame, scale))?;
    println!(
        "{} crc32 {:08x} {elapsed:?}",
        path.display(),
        frame_crc32(&frame)
    );
    Ok(())
}

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let Some(dir) = args.next() else {
        eprintln!("usage: render_screens <out-dir> [scale]");
        return ExitCode::from(2);
    };
    let scale = args.next().and_then(|s| s.parse().ok()).unwrap_or(3);
    match run(Path::new(&dir), scale) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("render_screens failed: {error}");
            ExitCode::FAILURE
        }
    }
}
