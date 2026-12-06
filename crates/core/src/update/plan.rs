// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! `NOTA/UPD/PLAN.TXT`, the line A and B hand the update to each other with: one ASCII line
//! `1|<step>|<new version>|<new sha256>|<old version>|<old sha256>|<tries>|<result>`, `step` one of `copy-new`, `trial-new`, `copy-old`,
//! `trial-old`, `done`, `stuck`, `result` `ok` or `failed:<version>`. The card file is outside bytes (a user can edit it): `decode`
//! refuses anything that is not exactly this, with a `PlanError`, and never panics. No hash is "none" when it is all zeros (`NO_OLD`:
//! a file the owner put on a card when no previous version was kept); a plan that is still going on has the result `ok`.

use super::version::{Version, MAX_LEN};
use std::fmt;

/// The line's format number.
pub const FORMAT: u8 = 1;
/// The longest line `decode` reads: the format, two versions of `MAX_LEN`, two hashes, the tries and `failed:` + a version, with room.
pub const MAX_LINE: usize = 2 + 12 + 2 * MAX_LEN + 2 * 65 + 3 + 8 + MAX_LEN + 2;

/// Where the update is; the name is what the file says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// A handed over: B checks `NEW.BIN` and copies it into `ota_0`.
    CopyNew,
    /// The new image is in `ota_0` and was set to boot: its first start is the trial.
    TrialNew,
    /// The new version failed: B copies `OLD.BIN` into `ota_0`.
    CopyOld,
    /// The previous version was set to boot.
    TrialOld,
    /// A reached its healthy start; the result says what the owner sees once.
    Done,
    /// B has nothing it may install; it waits for a button press.
    Stuck,
}

impl Step {
    const ALL: [(Step, &'static str); 6] = [
        (Step::CopyNew, "copy-new"),
        (Step::TrialNew, "trial-new"),
        (Step::CopyOld, "copy-old"),
        (Step::TrialOld, "trial-old"),
        (Step::Done, "done"),
        (Step::Stuck, "stuck"),
    ];

    pub fn name(self) -> &'static str {
        Step::ALL
            .iter()
            .find(|(step, _)| *step == self)
            .map_or("", |(_, name)| name)
    }

    fn parse(text: &str) -> Option<Step> {
        Step::ALL
            .iter()
            .find(|(_, name)| *name == text)
            .map(|(step, _)| *step)
    }
}

/// How the update went so far.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Ok,
    /// This version failed its trial (or could not be installed): shown once, not offered again.
    Failed(Version),
}

/// The decoded line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub step: Step,
    pub new: Version,
    pub new_sha: [u8; 32],
    pub old: Version,
    /// All zeros: there is no previous version to go back to.
    pub old_sha: [u8; 32],
    /// Copies of the image the step names that failed (B counts them, `P_UPD_TRIES`).
    pub tries: u32,
    pub outcome: Outcome,
}

/// `old_sha` of a plan without a previous version.
pub const NO_OLD: [u8; 32] = [0; 32];

/// Why a line is no plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanError {
    /// Empty or longer than `MAX_LINE`.
    Length,
    /// Not ASCII, or a line break inside the line.
    Text,
    /// Not eight `|`-separated fields.
    Fields,
    /// A format number other than `FORMAT`.
    Format,
    Step,
    Version,
    /// A hash that is not 64 lowercase hex digits.
    Hash,
    Tries,
    Outcome,
}

impl Plan {
    /// A plan that is under way: `ok` so far, no tries.
    pub fn new(
        step: Step,
        new: Version,
        new_sha: [u8; 32],
        old: Version,
        old_sha: [u8; 32],
    ) -> Plan {
        Plan {
            step,
            new,
            new_sha,
            old,
            old_sha,
            tries: 0,
            outcome: Outcome::Ok,
        }
    }

    pub fn has_old(&self) -> bool {
        self.old_sha != NO_OLD
    }

    /// The same plan one step on, with the tries as given.
    pub fn with(&self, step: Step, tries: u32) -> Plan {
        Plan {
            step,
            tries,
            ..self.clone()
        }
    }

    /// The line with its closing `\n`.
    pub fn encode(&self) -> Vec<u8> {
        let mut line = format!(
            "{FORMAT}|{}|{}|{}|{}|{}|{}|",
            self.step.name(),
            self.new,
            hex(&self.new_sha),
            self.old,
            hex(&self.old_sha),
            self.tries
        );
        match &self.outcome {
            Outcome::Ok => line.push_str("ok"),
            Outcome::Failed(version) => {
                line.push_str("failed:");
                line.push_str(&version.to_string());
            }
        }
        line.push('\n');
        line.into_bytes()
    }

    /// Reads a file's bytes: one line, its closing `\n` optional (`\r\n` is not a line break of ours).
    pub fn decode(bytes: &[u8]) -> Result<Plan, PlanError> {
        if bytes.is_empty() || bytes.len() > MAX_LINE {
            return Err(PlanError::Length);
        }
        let text = std::str::from_utf8(bytes).map_err(|_| PlanError::Text)?;
        let line = text.strip_suffix('\n').unwrap_or(text);
        if !line.is_ascii() || line.bytes().any(|b| b.is_ascii_control()) {
            return Err(PlanError::Text);
        }
        let fields: Vec<&str> = line.split('|').collect();
        let [format, step, new, new_sha, old, old_sha, tries, outcome] = fields[..] else {
            return Err(PlanError::Fields);
        };
        if format != "1" {
            return Err(PlanError::Format);
        }
        Ok(Plan {
            step: Step::parse(step).ok_or(PlanError::Step)?,
            new: Version::parse(new).map_err(|_| PlanError::Version)?,
            new_sha: unhex(new_sha)?,
            old: Version::parse(old).map_err(|_| PlanError::Version)?,
            old_sha: unhex(old_sha)?,
            tries: number(tries)?,
            outcome: parse_outcome(outcome)?,
        })
    }
}

fn parse_outcome(text: &str) -> Result<Outcome, PlanError> {
    if text == "ok" {
        return Ok(Outcome::Ok);
    }
    let version = text.strip_prefix("failed:").ok_or(PlanError::Outcome)?;
    Version::parse(version)
        .map(Outcome::Failed)
        .map_err(|_| PlanError::Outcome)
}

/// A decimal without sign, spaces or leading zeros (so one value has one spelling).
fn number(text: &str) -> Result<u32, PlanError> {
    if text.is_empty()
        || !text.bytes().all(|b| b.is_ascii_digit())
        || (text.len() > 1 && text.starts_with('0'))
    {
        return Err(PlanError::Tries);
    }
    text.parse().map_err(|_| PlanError::Tries)
}

fn hex(bytes: &[u8; 32]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Result<[u8; 32], PlanError> {
    if text.len() != 64 || !text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) {
        return Err(PlanError::Hash);
    }
    let mut out = [0u8; 32];
    for (byte, pair) in out.iter_mut().zip(text.as_bytes().chunks(2)) {
        let digit = |c: u8| (c as char).to_digit(16).unwrap_or(0) as u8;
        *byte = digit(pair[0]) << 4 | digit(pair[1]);
    }
    Ok(out)
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}
