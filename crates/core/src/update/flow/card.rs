// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The card file: `Flow::scan_card` checks `NOTA/FIRMWARE.BIN` without a manifest (the signature and
//! the descriptor), offers a good one like a download (`CardOffer`) and reports a failing one once (its SHA-256 goes to `upd.bad`, so
//! the next start is quiet). Reading the file is the caller's (the card thread); nothing is moved or deleted here.

use super::super::check::{check, Expect, Refusal, Verifier};
use super::super::image::{ImageError, ImageSource};
use super::super::manifest::Relation;
use super::super::version::Version;
use super::store::Write;
use super::Flow;
use sha2::{Digest, Sha256};

/// A card file that passed its check, offered on the device and the page. The install is one path with a download's:
/// The install moves the file to `NOTA/UPD/NEW.BIN` at the owner's start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardOffer {
    pub version: Version,
    pub data_gen: u32,
    pub min_updater: u32,
    /// The file's SHA-256: what `PLAN.TXT` names.
    pub sha256: [u8; 32],
    /// An older version installs after the downgrade's confirmation.
    pub relation: Relation,
    /// The version is marked failed on this device: the owner's own file is offered anyway, the screen says so.
    pub failed: bool,
}

/// What a scan found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardScan {
    /// No file.
    Absent,
    /// A good file, now offered (`Flow::offers`).
    Offered,
    /// A file that fails its check, reported now for the first time: show `Strings::refusal`. The file stays on the card.
    Reported(Refusal),
    /// A file already reported: nothing is shown and it was not checked again.
    Known,
    /// The running version itself: nothing to install, nothing shown.
    Running,
}

/// A scan and the NVS writes it asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CardReport {
    pub scan: CardScan,
    pub writes: Vec<Write>,
}

/// The SHA-256 of the whole file, read in pieces.
pub fn digest<S: ImageSource + ?Sized>(src: &S) -> Result<[u8; 32], ImageError> {
    let mut hash = Sha256::new();
    let mut buf = [0u8; 1024];
    let mut at = 0u64;
    while at < src.len() {
        let n = buf.len().min((src.len() - at) as usize);
        src.read_at(at, &mut buf[..n])?;
        hash.update(&buf[..n]);
        at += n as u64;
        crate::pause::point();
    }
    Ok(hash.finalize().into())
}

impl Flow {
    /// The file is gone (deleted, moved to `NOTA/UPD/`): its offer goes.
    pub fn card_absent(&mut self) -> CardReport {
        self.card = None;
        CardReport {
            scan: CardScan::Absent,
            writes: Vec::new(),
        }
    }

    /// Checks the file at start, after the drive and on Check now. `expect.manifest` is ignored: a card file has none.
    pub fn scan_card<S: ImageSource + ?Sized>(
        &mut self,
        src: &S,
        running: &Version,
        expect: &Expect<'_>,
        verifier: &dyn Verifier,
    ) -> CardReport {
        self.card = None;
        let sha256 = match digest(src) {
            Ok(sha) => sha,
            Err(_) => return self.reported(Refusal::Unreadable, None),
        };
        if self.state.bad_files.contains(&sha256) {
            return report(CardScan::Known);
        }
        let expect = Expect {
            manifest: None,
            ..*expect
        };
        let checked = match check(src, &expect, verifier) {
            Ok(checked) => checked,
            Err(Refusal::Unreadable) => return self.reported(Refusal::Unreadable, None),
            Err(why) => return self.reported(why, Some(sha256)),
        };
        let relation = match checked.version.cmp(running) {
            std::cmp::Ordering::Greater => Relation::Newer,
            std::cmp::Ordering::Equal => return report(CardScan::Running),
            std::cmp::Ordering::Less => Relation::Older,
        };
        self.card = Some(CardOffer {
            failed: self.state.failed.contains(&checked.version),
            version: checked.version,
            data_gen: checked.data_gen,
            min_updater: checked.min_updater,
            sha256,
            relation,
        });
        report(CardScan::Offered)
    }

    /// A refusal is remembered by the file's hash, except a read error (a card glitch is not the file's fault): that one is shown
    /// again at the next scan.
    fn reported(&mut self, why: Refusal, sha256: Option<[u8; 32]>) -> CardReport {
        let mut writes = Vec::new();
        if let Some(sha) = sha256 {
            let write = Write::Bad(self.state.bad_files.with(sha));
            self.state.apply(&write);
            writes.push(write);
        }
        CardReport {
            scan: CardScan::Reported(why),
            writes,
        }
    }
}

fn report(scan: CardScan) -> CardReport {
    CardReport {
        scan,
        writes: Vec::new(),
    }
}
