// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The desktop runner: `cargo run -p nota-ui-snapshots --bin desk -- [--fixture empty|sample|memos]`
//! starts a simulated device and shows its panel at ×3 in a browser tab on http://127.0.0.1:8090/ (this computer only);
//! in the tab `a` and `b` press the buttons, `n` moves the clock to the next deadline and `p` opens
//! the device's page, served over a fake device on http://127.0.0.1:8091/.

use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use nota_ui_snapshots::desk::{
    bind, serve, serve_device_page, world_for, Desk, FIXTURES, PAGE_PORT, PORT,
};

const USAGE: &str = "usage: desk [--fixture empty|sample|memos]";

fn main() -> ExitCode {
    let mut name = "sample".to_string();
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match (arg.as_str(), args.next()) {
            ("--fixture", Some(value)) => name = value,
            _ => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    let Some(world) = world_for(&name) else {
        eprintln!("desk: no fixture {name:?} (one of {FIXTURES:?})\n{USAGE}");
        return ExitCode::from(2);
    };
    let listener = match bind(PORT) {
        Ok(listener) => listener,
        Err(error) => {
            eprintln!("desk: cannot listen on 127.0.0.1:{PORT}: {error}");
            return ExitCode::FAILURE;
        }
    };
    let page = match serve_device_page(PAGE_PORT, &name) {
        Ok(page) => Some(page),
        Err(error) => {
            eprintln!("desk: the device's page is not served on 127.0.0.1:{PAGE_PORT}: {error}");
            None
        }
    };
    println!(
        "desk: fixture {name}, open http://127.0.0.1:{PORT}/ (keys a, b, n, p; CTRL+C ends it)"
    );
    serve(listener, Arc::new(Mutex::new(Desk::new(world))));
    drop(page);
    ExitCode::SUCCESS
}
