// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A list of records kept as their JSON text in one buffer.
//!
//! The board gives every allocation of at most 2 048 bytes to the internal heap first
//! (`CONFIG_SPIRAM_MALLOC_ALWAYSINTERNAL`), and the Wi-Fi driver and lwIP live in that heap. A list of
//! a thousand records that each own a dozen `String`s is ten thousand small blocks, enough to empty
//! it: that is what stalled the page's import upload. A [`Packed`] list holds the same records in
//! two large blocks (the text and the end of each record), so nothing grows with the number of
//! records but those two buffers, which the allocator puts in PSRAM. A record is made again from
//! its text when it is read (`get`, `iter`) and lives only as long as the caller holds it.
//!
//! The bytes are `serde_json`'s, so the same value always packs to the same bytes (the lists compare
//! by them) and a list serialises and deserialises as the plain JSON array of its records: a
//! `Packed<TaskRow>` in a journal line reads and writes like the `Vec<TaskRow>` it replaces.
//!
//! The import's `Checked`, the `MergePlan` rows and `Op::Import` use it, as does
//! `normalise::key_hash`.
//!
//! A `Packed` item that cannot be read back is `Unpackable`, with `From` conversions into the
//! journal's `Error::Syntax`, `ImportError::Unreadable` and `MergeError::Invalid`.

use std::fmt;
use std::marker::PhantomData;

use serde::de::{self, DeserializeOwned, SeqAccess, Visitor};
use serde::ser::{Error as _, SerializeSeq};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The first buffers' size: above the 2 KiB the board keeps for internal memory, so a list never
/// starts in the internal heap while it grows by doubling.
const FIRST_BYTES: usize = 4_096;
const FIRST_RECORDS: usize = 1_024;

/// A record that does not pack (a value `serde_json` cannot write) or does not read back, or a
/// list that outgrew its 32-bit offsets. A list this module wrote reads back whole, so this is a
/// fault of the caller, never of a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unpackable;

impl fmt::Display for Unpackable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a record could not be packed or unpacked")
    }
}

impl std::error::Error for Unpackable {}

/// Records of type `T` as JSON text: see the module.
pub struct Packed<T> {
    bytes: Vec<u8>,
    /// The end of each record in `bytes`; the first starts at 0.
    ends: Vec<u32>,
    records: PhantomData<fn() -> T>,
}

impl<T> Default for Packed<T> {
    fn default() -> Self {
        Packed {
            bytes: Vec::new(),
            ends: Vec::new(),
            records: PhantomData,
        }
    }
}

impl<T> Clone for Packed<T> {
    fn clone(&self) -> Self {
        Packed {
            bytes: self.bytes.clone(),
            ends: self.ends.clone(),
            records: PhantomData,
        }
    }
}

impl<T> PartialEq for Packed<T> {
    fn eq(&self, other: &Self) -> bool {
        self.ends == other.ends && self.bytes == other.bytes
    }
}

impl<T> Eq for Packed<T> {}

/// Counts only: the records hold the user's words.
impl<T> fmt::Debug for Packed<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Packed({})", self.ends.len())
    }
}

impl<T> Packed<T> {
    pub fn new() -> Packed<T> {
        Packed::default()
    }

    pub fn len(&self) -> usize {
        self.ends.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    /// The size of the text, in bytes.
    pub fn byte_len(&self) -> usize {
        self.bytes.len()
    }

    fn span(&self, at: usize) -> Option<&[u8]> {
        let end = *self.ends.get(at)? as usize;
        let start = match at {
            0 => 0,
            _ => *self.ends.get(at - 1)? as usize,
        };
        self.bytes.get(start..end)
    }
}

impl<T: Serialize + DeserializeOwned> Packed<T> {
    /// A list of `rows`, in order.
    pub fn from_slice(rows: &[T]) -> Result<Packed<T>, Unpackable> {
        let mut list = Packed::new();
        for row in rows {
            list.push(row)?;
        }
        Ok(list)
    }

    /// Adds `row` at the end. A record that fails to pack leaves the list as it was.
    pub fn push(&mut self, row: &T) -> Result<(), Unpackable> {
        crate::pause::point();
        if self.bytes.capacity() == 0 {
            self.bytes.reserve(FIRST_BYTES);
            self.ends.reserve(FIRST_RECORDS);
        }
        let before = self.bytes.len();
        let packed = serde_json::to_writer(&mut self.bytes, row)
            .ok()
            .and_then(|()| u32::try_from(self.bytes.len()).ok());
        match packed {
            Some(end) => {
                self.ends.push(end);
                Ok(())
            }
            None => {
                self.bytes.truncate(before);
                Err(Unpackable)
            }
        }
    }

    /// The record at `at`, made again from its text.
    pub fn get(&self, at: usize) -> Result<T, Unpackable> {
        crate::pause::point();
        let text = self.span(at).ok_or(Unpackable)?;
        serde_json::from_slice(text).map_err(|_| Unpackable)
    }

    /// Every record in order, each made again as it is asked for.
    pub fn iter(&self) -> impl Iterator<Item = Result<T, Unpackable>> + '_ {
        (0..self.len()).map(|at| self.get(at))
    }
}

impl<T: Serialize + DeserializeOwned> Serialize for Packed<T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(self.len()))?;
        for row in self.iter() {
            seq.serialize_element(&row.map_err(S::Error::custom)?)?;
        }
        seq.end()
    }
}

impl<'de, T: Serialize + DeserializeOwned> Deserialize<'de> for Packed<T> {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Rows<T>(PhantomData<fn() -> T>);

        impl<'de, T: Serialize + DeserializeOwned> Visitor<'de> for Rows<T> {
            type Value = Packed<T>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an array")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Packed<T>, A::Error> {
                let mut list = Packed::new();
                while let Some(row) = seq.next_element::<T>()? {
                    list.push(&row).map_err(de::Error::custom)?;
                }
                Ok(list)
            }
        }

        d.deserialize_seq(Rows(PhantomData))
    }
}

#[cfg(test)]
mod tests;
