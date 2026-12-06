// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The key digests A trusts, built in: `BUILT_IN` is the project's, the backup's and, with
//! the feature `dev-console` only, the development key's (`build.rs` makes them from `tools/release/keys/*.pub.pem`).
//! `trusted` makes `update::check::Expect::trusted` of them, the owner's key and the chip's eFuse slots; the card file's scan reads it,
//! as does `about`, so the table is in every image and the release grep can tell a build with the development key's digest from one without. Public data, safe to log.

use esp_idf_svc::sys::EspError;
use nota_core::about::{trusted_keys, AboutFacts, KeyName};
use nota_core::view::FIRMWARE_VERSION;
use nota_platform::imagecheck;
use nota_platform::settings::PlatformSettings;

mod generated {
    include!(concat!(env!("OUT_DIR"), "/trusted_keys.rs"));
}

pub use generated::BUILT_IN;

/// `update::check::Expect::trusted` for this device: the chip's unrevoked eFuse digests when secure boot is on,
/// else `BUILT_IN` and the owner's key from the encrypted settings (`key.owner`, filled by the page; an unreadable one counts as none).
/// An eFuse that cannot be read is an error and the caller refuses the image.
pub fn trusted(settings: &mut PlatformSettings) -> Result<Vec<[u8; 32]>, EspError> {
    let owner = settings.owner_key_digest().unwrap_or_else(|e| {
        log::warn!("owner key unreadable: {e:?}");
        None
    });
    imagecheck::trusted(&BUILT_IN, owner)
}

/// What `ABOUT ›` shows: the chip's state from the eFuses (`None` when they cannot be read), A's version,
/// the keys an image check trusts, named as `trusted` picks them (the owner's from the encrypted settings). B's version is the one in
/// `ota_1`'s descriptor (`None` without B: the card says `NONE`). Read once at start: a few register reads, one NVS read and one flash read.
pub fn about(settings: &mut PlatformSettings) -> AboutFacts {
    let chip = nota_platform::lockdown::read()
        .inspect_err(|e| log::warn!("about: eFuses unreadable: {e}"))
        .ok();
    let owner = settings.owner_key_digest().unwrap_or_else(|e| {
        log::warn!("owner key unreadable: {e:?}");
        None
    });
    let names = [KeyName::Project, KeyName::Backup, KeyName::Development];
    let built_in: Vec<(KeyName, [u8; 32])> = names.into_iter().zip(BUILT_IN).collect();
    AboutFacts {
        keys: trusted_keys(chip.as_ref(), &built_in, owner),
        chip,
        firmware: FIRMWARE_VERSION,
        updater: nota_platform::ota::updater_version(),
    }
}

/// The `dev-console` build's start-up lines: the chip's lock-down state, the digests it trusts, how
/// many an image check would trust, and the mbedTLS verifier's self-test (`imagecheck selftest ok|FAIL <name>`).
#[cfg(feature = "dev-console")]
pub fn log_dev_console(settings: &mut PlatformSettings) {
    nota_platform::lockdown::log_state();
    for (name, digest) in ["project", "backup", "dev"].iter().zip(BUILT_IN.iter()) {
        let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
        log::info!("dev-console: trusts {name} key {hex}");
    }
    match trusted(settings) {
        Ok(list) => log::info!(
            "dev-console: an image check trusts {} key digests",
            list.len()
        ),
        Err(e) => log::warn!("dev-console: the trusted key digests are unreadable: {e}"),
    }
    imagecheck::selftest();
    forget_update_state(settings);
}

/// A developer run starts from a device with no update state: a start after a flash (a power-on, USB or pin reset, never a wake from deep
/// sleep or the update's own restart) erases the `upd.*` keys but the data generation, which a flash does not reset. Left in place, an offer
/// or a channel from the run before shows its mark on the first screen and a look from an earlier day keeps the first session from
/// looking for a day. A product build has no such code.
#[cfg(feature = "dev-console")]
fn forget_update_state(settings: &mut PlatformSettings) {
    use nota_core::update::flow::store::{Key, Kv};
    use nota_core::ResetKind;
    if !matches!(
        nota_platform::power::reset_kind(),
        ResetKind::PowerOn | ResetKind::Usb | ResetKind::External
    ) {
        return;
    }
    let failed = [
        Key::Look,
        Key::Result,
        Key::Offer,
        Key::Chan,
        Key::Fail,
        Key::Bad,
    ]
    .into_iter()
    .filter(|key| Kv::erase(settings, *key).is_err())
    .count();
    if failed == 0 {
        log::info!("dev-console: this start forgets the update's state (upd.look, res, offer, chan, fail, bad)");
    } else {
        log::warn!("dev-console: {failed} key(s) of the update's state could not be forgotten");
    }
}
