// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use proptest::prelude::*;

const HMAC_UP: u8 = 8;
const XTS_AES_128_KEY: u8 = 4;

fn digest(seed: u8) -> [u8; DIGEST_LEN] {
    core::array::from_fn(|i| seed.wrapping_add(i as u8))
}

fn block(purpose: u8, seed: Option<u8>) -> KeyBlock {
    KeyBlock {
        purpose,
        digest: seed.map(digest),
    }
}

/// A chip locked the way the lock needs it: secure boot, flash encryption (release), JTAG and download closed.
fn locked_fuses() -> Fuses {
    Fuses {
        secure_boot_en: true,
        spi_boot_crypt_cnt: 0b001,
        dis_download_manual_encrypt: true,
        enable_security_download: true,
        dis_pad_jtag: true,
        dis_usb_jtag: true,
        key_blocks: [
            block(XTS_AES_128_KEY, None),
            block(PURPOSE_DIGEST0, Some(1)),
            block(PURPOSE_DIGEST0 + 1, Some(2)),
            block(0, None),
            block(0, None),
            block(HMAC_UP, None),
        ],
        ..Fuses::default()
    }
}

#[test]
fn a_blank_chip_is_open() {
    let s = ChipState::from_fuses(&Fuses::default());
    assert_eq!(s.lock(), Lock::Open);
    assert!(s.usb_flash_offered());
    assert_eq!(s.download, DownloadMode::Normal);
    assert_eq!(s.jtag, Jtag::On);
    assert!(!s.secure_boot && !s.flash_encryption);
    assert_eq!(s.slots, [KeySlot::default(); 3]);
}

#[test]
fn the_users_board_with_only_the_nvs_key_is_open() {
    let mut f = Fuses::default();
    f.key_blocks[5] = block(HMAC_UP, None);
    let s = ChipState::from_fuses(&f);
    assert_eq!(s.lock(), Lock::Open);
}

#[test]
fn a_fully_locked_chip_is_locked_and_hides_usb_flash() {
    let s = ChipState::from_fuses(&locked_fuses());
    assert_eq!(s.lock(), Lock::Locked);
    assert!(!s.usb_flash_offered());
    assert!(s.secure_boot && s.flash_encryption && s.flash_encryption_release);
    assert_eq!(s.download, DownloadMode::Secure);
    assert_eq!(s.jtag, Jtag::Off);
    assert_eq!(s.slots[0].digest, Some(digest(1)));
    assert_eq!(s.slots[1].digest, Some(digest(2)));
    assert_eq!(s.slots[2].digest, None);
}

#[test]
fn flash_encryption_counts_ones_by_parity() {
    for (cnt, on) in [
        (0b000, false),
        (0b001, true),
        (0b011, false),
        (0b111, true),
        (0b100, true),
    ] {
        let f = Fuses {
            spi_boot_crypt_cnt: cnt,
            ..Fuses::default()
        };
        assert_eq!(
            ChipState::from_fuses(&f).flash_encryption,
            on,
            "cnt {cnt:03b}"
        );
    }
}

#[test]
fn soft_jtag_disable_counts_ones_by_parity_and_ignores_high_bits() {
    for (cnt, soft) in [
        (0b000, false),
        (0b010, true),
        (0b110, false),
        (0b111, true),
        (0b1000, false),
    ] {
        let f = Fuses {
            soft_dis_jtag: cnt,
            ..Fuses::default()
        };
        let want = if soft { Jtag::SoftOff } else { Jtag::On };
        assert_eq!(ChipState::from_fuses(&f).jtag, want, "cnt {cnt:04b}");
    }
}

#[test]
fn jtag_needs_both_ports_off_to_be_off_for_good() {
    let jtag = |pad, usb| {
        ChipState::from_fuses(&Fuses {
            dis_pad_jtag: pad,
            dis_usb_jtag: usb,
            ..Fuses::default()
        })
        .jtag
    };
    assert_eq!(jtag(false, false), Jtag::On);
    assert_eq!(jtag(true, false), Jtag::Partial);
    assert_eq!(jtag(false, true), Jtag::Partial);
    assert_eq!(jtag(true, true), Jtag::Off);
}

#[test]
fn download_disabled_wins_over_secure() {
    let f = Fuses {
        dis_download_mode: true,
        enable_security_download: true,
        ..Fuses::default()
    };
    assert_eq!(ChipState::from_fuses(&f).download, DownloadMode::Disabled);
}

#[test]
fn each_missing_piece_of_the_lock_is_partial_not_locked() {
    type Undo = fn(&mut Fuses);
    let cases: [(&str, Undo); 4] = [
        ("secure boot", |f| f.secure_boot_en = false),
        ("flash encryption", |f| f.spi_boot_crypt_cnt = 0),
        ("jtag", |f| f.dis_usb_jtag = false),
        ("download", |f| f.enable_security_download = false),
    ];
    for (name, undo) in cases {
        let mut f = locked_fuses();
        undo(&mut f);
        let s = ChipState::from_fuses(&f);
        assert_eq!(s.lock(), Lock::Partial, "{name}");
        assert!(!s.usb_flash_offered(), "{name}");
    }
}

#[test]
fn a_burned_usb_download_or_force_download_bit_is_not_open() {
    for f in [
        Fuses {
            dis_usb_serial_jtag_download: true,
            ..Fuses::default()
        },
        Fuses {
            dis_force_download: true,
            ..Fuses::default()
        },
        Fuses {
            dis_pad_jtag: true,
            ..Fuses::default()
        },
        Fuses {
            secure_boot_en: true,
            ..Fuses::default()
        },
    ] {
        assert_eq!(ChipState::from_fuses(&f).lock(), Lock::Partial);
    }
}

#[test]
fn slots_follow_the_purpose_not_the_block_position() {
    let f = Fuses {
        key_blocks: [
            block(PURPOSE_DIGEST0 + 2, Some(30)),
            block(PURPOSE_DIGEST0, Some(10)),
            block(0, None),
            block(0, None),
            block(PURPOSE_DIGEST0 + 1, Some(20)),
            block(HMAC_UP, None),
        ],
        digest_revoked: [false, true, false],
        ..Fuses::default()
    };
    let s = ChipState::from_fuses(&f);
    assert_eq!(
        s.slots[0],
        KeySlot {
            digest: Some(digest(10)),
            revoked: false
        }
    );
    assert_eq!(
        s.slots[1],
        KeySlot {
            digest: Some(digest(20)),
            revoked: true
        }
    );
    assert_eq!(
        s.slots[2],
        KeySlot {
            digest: Some(digest(30)),
            revoked: false
        }
    );
}

#[test]
fn a_revoked_slot_is_not_trusted() {
    let mut f = locked_fuses();
    f.digest_revoked[0] = true;
    let s = ChipState::from_fuses(&f);
    let trusted: Vec<_> = s.trusted_digests().collect();
    assert_eq!(trusted, [&digest(2)]);
}

#[test]
fn the_log_line_names_every_value_and_marks_a_revoked_slot() {
    let mut f = locked_fuses();
    f.digest_revoked[1] = true;
    let line = ChipState::from_fuses(&f).to_string();
    let d0: String = digest(1).iter().map(|b| format!("{b:02x}")).collect();
    let d1: String = digest(2).iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(
        line,
        format!(
            "chip lock=locked secure_boot=1 flash_enc=1 release=1 download=secure usb_download=1 force_download=1 jtag=off slot0={d0} slot1={d1}+revoked slot2=none"
        )
    );
    let open = ChipState::from_fuses(&Fuses::default()).to_string();
    assert_eq!(
        open,
        "chip lock=open secure_boot=0 flash_enc=0 release=0 download=normal usb_download=1 force_download=1 jtag=on slot0=none slot1=none slot2=none"
    );
}

/// Bytes carried by a block of another purpose (the settings' HMAC key, a flash key) are never
/// taken into the state or its log line, even if a caller put them there.
#[test]
fn secrecy_other_purposes_never_reach_the_state_or_the_line() {
    let secret = [0xA5u8; DIGEST_LEN];
    let mut f = Fuses::default();
    f.key_blocks[5] = KeyBlock {
        purpose: HMAC_UP,
        digest: Some(secret),
    };
    f.key_blocks[0] = KeyBlock {
        purpose: XTS_AES_128_KEY,
        digest: Some(secret),
    };
    let s = ChipState::from_fuses(&f);
    assert_eq!(s.slots, [KeySlot::default(); 3]);
    assert!(!s.to_string().contains("a5a5"));
}

proptest! {
    #[test]
    fn classification_is_total_and_consistent(
        sb: bool, crypt in 0u8..=255, rel: bool, dis_dl: bool, sec_dl: bool, usb_dl: bool, force: bool,
        pad: bool, usb: bool, soft in 0u8..=255, purposes in prop::array::uniform6(0u8..=20),
    ) {
        let f = Fuses {
            secure_boot_en: sb,
            spi_boot_crypt_cnt: crypt,
            dis_download_manual_encrypt: rel,
            dis_download_mode: dis_dl,
            enable_security_download: sec_dl,
            dis_usb_serial_jtag_download: usb_dl,
            dis_force_download: force,
            dis_pad_jtag: pad,
            dis_usb_jtag: usb,
            soft_dis_jtag: soft,
            key_blocks: purposes.map(|p| block(p, Some(p))),
            digest_revoked: [false; 3],
        };
        let s = ChipState::from_fuses(&f);
        let line = s.to_string();
        match s.lock() {
            Lock::Locked => prop_assert!(s.secure_boot && s.flash_encryption && s.jtag == Jtag::Off),
            Lock::Open => prop_assert!(!s.secure_boot && !s.flash_encryption && s.jtag == Jtag::On),
            Lock::Partial => {}
        }
        prop_assert_eq!(s.usb_flash_offered(), s.lock() == Lock::Open);
        prop_assert!(line.starts_with("chip lock="));
    }
}
