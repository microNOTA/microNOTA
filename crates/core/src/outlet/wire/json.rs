// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! The JSON the device API writes: `serde_json` behind
//! core, so `nota-web` (which depends on `nota-core` only) writes an answer with the same
//! serializer that writes the events, and every word is escaped by it. A record is written after
//! whatever the buffer holds, one at a time, so a list is never held as JSON whole.
//!
//! `write` and `serde_json`'s `json!`, `Value`, `to_value`, `to_vec` and `from_slice`, re-exported so
//! `nota-web` depends on core only.

use std::io;

pub use serde_json::{from_slice, json, to_value, to_vec, Value};

/// `value` as JSON after whatever `out` holds.
pub fn write<T: serde::Serialize + ?Sized>(value: &T, out: &mut Vec<u8>) -> io::Result<()> {
    serde_json::to_writer(out, value).map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_word_is_escaped_and_the_buffer_keeps_what_it_held() {
        let mut out = b"[1,".to_vec();
        write("a\"b\\c\nd\u{7}</script>", &mut out).unwrap();
        assert_eq!(out, br#"[1,"a\"b\\c\nd\u0007</script>""#);
    }
}
