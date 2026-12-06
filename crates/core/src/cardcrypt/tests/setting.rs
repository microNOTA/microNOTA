// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The card's NVS keys: the encodings of `card.on`, `card.key` and `card.plain`, the order of the writes, outside bytes, secrecy.

use std::collections::BTreeMap;

use super::{hex, test_secret};
use crate::cardcrypt::{
    CardSetting, SettingKey, SettingKv, SettingKvError, SettingValue, SettingWrite, KEY_KEY,
    KEY_ON, KEY_PLAIN,
};

#[derive(Default)]
struct Map {
    map: BTreeMap<&'static str, SettingValue>,
    puts: Vec<&'static str>,
    fail_after: Option<usize>,
}

impl SettingKv for Map {
    fn get(&mut self, key: SettingKey) -> Option<SettingValue> {
        self.map.get(key.name()).cloned()
    }

    fn put(&mut self, key: SettingKey, value: SettingValue) -> Result<(), SettingKvError> {
        if self.fail_after == Some(self.puts.len()) {
            return Err(SettingKvError);
        }
        self.puts.push(key.name());
        self.map.insert(key.name(), value);
        Ok(())
    }

    fn erase(&mut self, key: SettingKey) -> Result<(), SettingKvError> {
        if self.fail_after == Some(self.puts.len()) {
            return Err(SettingKvError);
        }
        self.puts.push(key.name());
        self.map.remove(key.name());
        Ok(())
    }
}

#[test]
fn the_names_fit_the_nvs_and_match_the_plan() {
    assert_eq!(
        (KEY_ON, KEY_KEY, KEY_PLAIN),
        ("card.on", "card.key", "card.plain")
    );
    for key in SettingKey::ALL {
        assert!(key.name().len() <= 15);
    }
}

#[test]
fn the_encodings_are_a_u8_and_the_sixteen_bytes() {
    let [_, key, on] = CardSetting::turn_on(test_secret());
    assert_eq!(on.value(), Some(SettingValue::U8(1)));
    assert_eq!(
        key.value(),
        Some(SettingValue::Blob((0u8..16).collect::<Vec<_>>()))
    );
    let [off, gone, _] = CardSetting::turn_off();
    assert_eq!(off.value(), Some(SettingValue::U8(0)));
    assert_eq!(gone.value(), None);
}

#[test]
fn the_turn_on_writes_the_key_before_the_flag_and_the_turn_off_clears_the_flag_first() {
    let mut kv = Map::default();
    let mut setting = CardSetting::default();
    setting
        .commit(&CardSetting::turn_on(test_secret()), &mut kv)
        .expect("written");
    assert_eq!(kv.puts, ["card.plain", "card.key", "card.on"]);
    assert!(setting.encrypted());
    assert_eq!(setting.secret(), Some(&test_secret()));
    assert_eq!(CardSetting::load(&mut kv), setting);

    kv.puts.clear();
    setting
        .commit(&CardSetting::turn_off(), &mut kv)
        .expect("written");
    assert_eq!(kv.puts, ["card.on", "card.key", "card.plain"]);
    assert!(!setting.encrypted());
    assert_eq!(setting.secret(), None);
    assert!(!kv.map.contains_key("card.key"));
    assert_eq!(CardSetting::load(&mut kv), setting);
}

#[test]
fn a_cut_turn_on_never_says_on_without_the_key_and_a_cut_turn_off_says_off() {
    let mut kv = Map {
        fail_after: Some(1),
        ..Map::default()
    };
    let mut setting = CardSetting::default();
    assert!(setting
        .commit(&CardSetting::turn_on(test_secret()), &mut kv)
        .is_err());
    assert!(!CardSetting::load(&mut kv).encrypted());

    let mut kv = Map::default();
    let mut setting = CardSetting::default();
    setting
        .commit(&CardSetting::turn_on(test_secret()), &mut kv)
        .expect("written");
    kv.puts.clear();
    kv.fail_after = Some(1);
    assert!(setting.commit(&CardSetting::turn_off(), &mut kv).is_err());
    let loaded = CardSetting::load(&mut kv);
    assert!(!loaded.encrypted());
    assert_eq!(loaded.secret(), None);
}

#[test]
fn outside_bytes_are_absent_never_a_panic() {
    let on = SettingValue::U8(1);
    let key = SettingValue::Blob((0u8..16).collect());
    let cases: [(Option<SettingValue>, Option<SettingValue>, bool); 9] = [
        (Some(on.clone()), Some(key.clone()), true),
        (None, Some(key.clone()), false),
        (Some(SettingValue::U8(0)), Some(key.clone()), false),
        (Some(SettingValue::U8(2)), Some(key.clone()), false),
        (Some(on.clone()), None, false),
        (
            Some(on.clone()),
            Some(SettingValue::Blob(vec![7; 15])),
            false,
        ),
        (
            Some(on.clone()),
            Some(SettingValue::Blob(vec![7; 17])),
            false,
        ),
        (Some(on.clone()), Some(SettingValue::U8(7)), false),
        (Some(SettingValue::Blob(vec![1])), Some(key), false),
    ];
    for (i, (on, key, encrypted)) in cases.into_iter().enumerate() {
        let mut kv = Map::default();
        if let Some(on) = on {
            kv.map.insert(KEY_ON, on);
        }
        if let Some(key) = key {
            kv.map.insert(KEY_KEY, key);
        }
        assert_eq!(
            CardSetting::load(&mut kv).encrypted(),
            encrypted,
            "case {i}"
        );
    }
}

#[test]
fn nothing_prints_the_key() {
    let [_, key, on] = CardSetting::turn_on(test_secret());
    let mut setting = CardSetting::default();
    setting.apply(&key);
    setting.apply(&on);
    let text = format!(
        "{key:?} {on:?} {setting:?} {:#?} {:?}",
        key.value(),
        key.value()
    );
    for piece in [
        hex(test_secret().expose()),
        format!("{:?}", test_secret().expose()),
        "185G".into(),
    ] {
        assert!(!text.contains(&piece), "{text}");
    }
    assert!(text.contains("Blob(16 B)"));
}

#[test]
fn a_plain_card_is_allowed_while_encryption_is_off_or_the_owner_chose_it() {
    let mut setting = CardSetting::default();
    assert!(setting.allow_plain(), "off");
    for write in CardSetting::turn_on(test_secret()) {
        setting.apply(&write);
    }
    assert!(!setting.allow_plain(), "on, nothing chosen");
    for write in CardSetting::use_plain() {
        setting.apply(&write);
    }
    assert!(
        setting.allow_plain() && setting.plain_chosen(),
        "on, plain chosen"
    );
    for write in CardSetting::format_kept() {
        setting.apply(&write);
    }
    assert!(!setting.allow_plain(), "formatted encrypted again");
    for write in CardSetting::turn_off() {
        setting.apply(&write);
    }
    assert!(
        setting.allow_plain() && !setting.plain_chosen(),
        "off clears the choice"
    );
}

#[test]
fn the_plain_choice_is_stored_as_a_u8_and_read_back() {
    let mut kv = Map::default();
    let mut setting = CardSetting::default();
    setting
        .commit(&CardSetting::turn_on(test_secret()), &mut kv)
        .expect("written");
    setting
        .commit(&CardSetting::use_plain(), &mut kv)
        .expect("written");
    assert_eq!(kv.map.get(KEY_PLAIN), Some(&SettingValue::U8(1)));
    assert_eq!(CardSetting::load(&mut kv), setting);
    assert_eq!(
        SettingWrite::Plain(false).value(),
        Some(SettingValue::U8(0))
    );
    kv.map.insert(KEY_PLAIN, SettingValue::U8(2));
    assert!(!CardSetting::load(&mut kv).plain_chosen(), "only 1 is yes");
    kv.map.insert(KEY_PLAIN, SettingValue::Blob(vec![1]));
    assert!(
        !CardSetting::load(&mut kv).plain_chosen(),
        "a blob is absent"
    );
}
