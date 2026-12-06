// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The long-run layout of `partitions.csv`: the table at
//! `0x10000` after the bootloader's 64 KiB, `nvs` 64 KiB at `0x11000` (the user's settings copied there once), A in `app0`
//! (6.75 MiB at `0x30000`), B in `updater` (1 MiB at `0x6F0000`); nothing overlaps and the table ends at the 8 MB flash's end.

use std::fs;
use std::io;
use std::path::PathBuf;

const FLASH_END: u32 = 0x80_0000;
const TABLE_OFFSET: u32 = 0x1_0000;
const TABLE_SECTOR: u32 = 0x1000;

struct Row {
    name: String,
    kind: String,
    subtype: String,
    offset: u32,
    size: u32,
}

fn hex(field: &str) -> io::Result<u32> {
    u32::from_str_radix(field.trim_start_matches("0x"), 16)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, format!("{field}: {e}")))
}

fn repo_file(name: &str) -> io::Result<String> {
    fs::read_to_string(
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(name),
    )
}

fn rows() -> io::Result<Vec<Row>> {
    repo_file("partitions.csv")?
        .lines()
        .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
        .map(|l| {
            let f: Vec<&str> = l.split(',').map(str::trim).collect();
            assert_eq!(f.len(), 5, "five columns: {l}");
            Ok(Row {
                name: f[0].to_string(),
                kind: f[1].to_string(),
                subtype: f[2].to_string(),
                offset: hex(f[3])?,
                size: hex(f[4])?,
            })
        })
        .collect()
}

fn sdkconfig_value(option: &str) -> io::Result<Option<String>> {
    let prefix = format!("{option}=");
    Ok(repo_file("sdkconfig.defaults")?
        .lines()
        .find_map(|l| l.strip_prefix(&prefix).map(str::to_string)))
}

#[test]
fn every_partition_is_where_the_plan_puts_it() -> io::Result<()> {
    let expected = [
        ("nvs", "data", "nvs", 0x11000, 0x10000),
        ("otadata", "data", "ota", 0x21000, 0x2000),
        ("reserve", "data", "undefined", 0x23000, 0xD000),
        ("app0", "app", "ota_0", 0x30000, 0x6C0000),
        ("updater", "app", "ota_1", 0x6F0000, 0x100000),
        ("coredump", "data", "coredump", 0x7F0000, 0x10000),
    ];
    let got: Vec<_> = rows()?
        .into_iter()
        .map(|r| (r.name, r.kind, r.subtype, r.offset, r.size))
        .collect();
    let want: Vec<_> = expected
        .iter()
        .map(|(n, k, s, o, z)| (n.to_string(), k.to_string(), s.to_string(), *o, *z))
        .collect();
    assert_eq!(got, want);
    Ok(())
}

#[test]
fn a_is_six_and_three_quarter_mib_in_ota_0_and_b_one_mib_in_ota_1() -> io::Result<()> {
    let apps: Vec<_> = rows()?.into_iter().filter(|r| r.kind == "app").collect();
    let got: Vec<_> = apps
        .iter()
        .map(|r| (r.name.as_str(), r.subtype.as_str(), r.size))
        .collect();
    assert_eq!(
        got,
        [
            ("app0", "ota_0", 0x6C0000),
            ("updater", "ota_1", 1024 * 1024)
        ]
    );
    for app in apps {
        assert_eq!(app.offset % 0x1_0000, 0, "{} is 64 KiB aligned", app.name);
    }
    Ok(())
}

#[test]
fn the_table_sits_after_the_bootloaders_64_kib_and_before_every_partition() -> io::Result<()> {
    assert_eq!(
        sdkconfig_value("CONFIG_PARTITION_TABLE_OFFSET")?.as_deref(),
        Some("0x10000")
    );
    for r in rows()? {
        assert!(
            r.offset >= TABLE_OFFSET + TABLE_SECTOR,
            "{} starts inside the bootloader or the table",
            r.name
        );
    }
    Ok(())
}

#[test]
fn app_rollback_is_on() -> io::Result<()> {
    assert_eq!(
        sdkconfig_value("CONFIG_BOOTLOADER_APP_ROLLBACK_ENABLE")?.as_deref(),
        Some("y")
    );
    Ok(())
}

#[test]
fn partitions_do_not_overlap_and_end_inside_the_flash() -> io::Result<()> {
    let mut rows = rows()?;
    rows.sort_by_key(|r| r.offset);
    for pair in rows.windows(2) {
        assert!(
            pair[0].offset + pair[0].size <= pair[1].offset,
            "{} overlaps {}",
            pair[0].name,
            pair[1].name
        );
    }
    for r in &rows {
        assert_eq!(r.offset % TABLE_SECTOR, 0, "{} is sector aligned", r.name);
    }
    let last = rows
        .last()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "no partitions"))?;
    assert_eq!(
        last.offset + last.size,
        FLASH_END,
        "the table fills the 8 MB flash"
    );
    Ok(())
}
