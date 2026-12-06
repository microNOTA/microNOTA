// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The texts of the signing keys card, the owner's key pages and their answers. Part of [`super`] (re-exported there).
//! English only; the fingerprint is the whole SHA-256 of the key fields, the value `espsecure digest_sbv2_public_key`
//! writes for the same file.

use nota_core::about::KeyName;
use nota_core::chip::Lock;
use nota_core::update::keys::KeyError;

pub const F_KEY_PEM: &str = "pem";
pub const F_KEY_CONFIRM: &str = "confirm";

pub const MSG_KEY_ADDED: &str = "key-added";
pub const MSG_KEY_REMOVED_OWN: &str = "key-removed-own";
pub const NOTICE_KEY_ADDED: &str =
    "Your key is added. Images signed with it now install and start like official ones.";
pub const NOTICE_KEY_REMOVED_OWN: &str =
    "Your key is removed. Images signed only with it are refused from now on.";

pub const KEYS_TITLE: &str = "Signing keys";
pub const KEYS_LEDE: &str =
    "An update installs only when it is signed by one of these keys. A fingerprint is the SHA-256 of the key as secure boot stores it.";
pub const KEYS_STATE: &str = "Lock state";
pub const KEYS_NOT_READ: &str = "Not read";
pub const KEYS_NONE: &str = "No key is trusted.";
pub const KEYS_ADD: &str = "Add your own key";
pub const KEYS_REMOVE: &str = "Remove your key";
pub const KEYS_OWN_NOTE: &str =
    "A key of your own lets you install firmware you built and signed yourself. Only the public half is ever needed.";
pub const KEYS_LOCKED_NOTE: &str =
    "This device is locked: its keys are in the chip and cannot be changed from this page.";
pub const KEYS_UNREAD_NOTE: &str =
    "The device could not read its chip, so it cannot add a key now.";
pub const KEYS_UNAVAILABLE: &str = "This device shows no keys.";

pub fn keys_lock(lock: Option<Lock>) -> &'static str {
    match lock {
        Some(Lock::Open) => "Open",
        Some(Lock::Partial) => "Partly locked",
        Some(Lock::Locked) => "Locked",
        None => KEYS_NOT_READ,
    }
}

pub fn key_name(name: KeyName) -> String {
    match name {
        KeyName::Project => "Project key".to_owned(),
        KeyName::Backup => "Backup key".to_owned(),
        KeyName::Development => "Development key".to_owned(),
        KeyName::Owner => "Your key".to_owned(),
        KeyName::Slot(n) => format!("Key {}", u16::from(n) + 1),
    }
}

pub const OWN_KEY_ADD_TITLE: &str = "Add your own key";
pub const OWN_KEY_ADD_LEDE: &str =
    "Paste the public half of your signing key: the text of the .pub.pem file, from -----BEGIN PUBLIC KEY----- to -----END PUBLIC KEY-----. The page shows its fingerprint before anything is stored.";
pub const OWN_KEY_ADD_FIELD: &str = "Public key";
pub const OWN_KEY_ADD_NEVER: &str =
    "Never paste a private key: the device refuses it and keeps nothing, but it should not leave your computer.";
pub const OWN_KEY_ADD_SHOW: &str = "Show the fingerprint";
pub const OWN_KEY_REFUSED_TITLE: &str = "That key was not accepted";

/// Why a pasted text is no key this device can trust (nothing of the text is repeated).
pub fn key_refusal(error: KeyError) -> &'static str {
    match error {
        KeyError::Private => {
            "That text holds a private key. Nothing was kept. Paste the public half only; openssl rsa -pubout or espsecure extract_public_key makes it from the private file."
        }
        KeyError::Pem => {
            "That is not a public key in PEM form. It must be one block from -----BEGIN PUBLIC KEY----- to -----END PUBLIC KEY-----."
        }
        KeyError::Der => {
            "That public key is not an RSA-3072 key with exponent 65537, the only kind secure boot v2 uses."
        }
        KeyError::Modulus => {
            "That key cannot be used by secure boot: its modulus is even or does not use all 3072 bits."
        }
    }
}

pub const OWN_KEY_CONFIRM_TITLE: &str = "Add this key?";
pub const OWN_KEY_FINGERPRINT: &str = "Fingerprint";
pub const OWN_KEY_CONFIRM_CHECK: &str =
    "Compare it with the digest of your file: espsecure digest_sbv2_public_key --keyfile <your .pub.pem> --output digest.bin, written as hex.";
pub const OWN_KEY_CONFIRM_EFFECT: &str =
    "From now on an update signed with this key installs and starts like an official one. The key is kept in this device's encrypted settings and can be removed here.";
pub const OWN_KEY_CONFIRM_YES: &str = "Add the key";
pub const OWN_KEY_REPLACES: &str = "It replaces the key you added before.";

/// The key is trusted already, under this name: nothing to add.
pub fn key_already(name: KeyName) -> String {
    format!("This is the {} already: nothing to add.", key_name(name))
}

pub const OWN_KEY_REMOVE_TITLE: &str = "Remove your key?";
pub const OWN_KEY_REMOVE_EFFECT: &str =
    "Updates signed only with this key are refused from now on, and a card file signed with it is refused too. What is installed already keeps running.";
pub const OWN_KEY_REMOVE_YES: &str = "Remove the key";
pub const OWN_KEY_BACK: &str = "Back to the updates";
