// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! What the device already holds of the collection: the links, by object address.
//!
//! The read compares the `ETag` a listing names with the version of the link at that address, so an object that did not change is
//! not fetched again, and it knows which occurrences of a series the device holds, so one that left the object is reported as deleted.
//! The conversation runs on the `tx` thread and the links live in the agenda: whoever builds the read gives it a [`Known`], and
//! how it is held there (a copy, a packed table) is its own matter. [`Versions`] is the plain one.

use crate::text::pct;

/// One link at an object's address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownLink {
    /// The link's id: the object's `UID`.
    pub id: String,
    /// The `ETag` the device last synced.
    pub version: String,
    /// The occurrence of a series this link stands for; `None` for an event or task that is none.
    pub occ: Option<String>,
}

/// The links the device holds, asked by the address as the server sent it (compared decoded, `text::pct`).
pub trait Known: Send + Sync {
    /// Every link whose address is `href`, in any order (a series has one per occurrence in the window).
    fn links(&self, href: &str) -> Vec<KnownLink>;
}

/// Nothing is known: a first read.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoLinks;

impl Known for NoLinks {
    fn links(&self, _: &str) -> Vec<KnownLink> {
        Vec::new()
    }
}

/// A sorted table of (decoded address, link).
#[derive(Debug, Clone, Default)]
pub struct Versions {
    rows: Vec<(String, KnownLink)>,
}

impl Versions {
    /// From the links of the collection; an address that does not decode is left out (it can match nothing).
    pub fn new(links: impl IntoIterator<Item = (String, KnownLink)>) -> Versions {
        let mut rows: Vec<(String, KnownLink)> = links
            .into_iter()
            .filter_map(|(href, link)| Some((pct::decode(&href, usize::MAX).ok()?, link)))
            .collect();
        crate::sorted::by(&mut rows, |a, b| a.0.cmp(&b.0));
        Versions { rows }
    }

    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

impl Known for Versions {
    fn links(&self, href: &str) -> Vec<KnownLink> {
        let Ok(href) = pct::decode(href, usize::MAX) else {
            return Vec::new();
        };
        let first = self.rows.partition_point(|(h, _)| *h < href);
        self.rows[first..]
            .iter()
            .take_while(|(h, _)| *h == href)
            .map(|(_, link)| link.clone())
            .collect()
    }
}

impl<T: Known + ?Sized> Known for std::sync::Arc<T> {
    fn links(&self, href: &str) -> Vec<KnownLink> {
        (**self).links(href)
    }
}

/// The links of a collection in two blocks, for the `tx` thread: one arena of records (`address`, `id`, `version`, `occurrence`,
/// each ended by a zero byte, the address percent-decoded) and the records' offsets sorted by address. A link costs its text and
/// 4 bytes of index, in no block of its own ([`Versions`] holds four `String`s a link). It travels in an order, so
/// it is plain data: [`Table::add`] each link, then [`Table::sorted`].
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Table {
    arena: Vec<u8>,
    index: Vec<u32>,
}

impl Table {
    pub fn new() -> Table {
        Table::default()
    }

    /// Adds a link at `href`. One whose address does not decode, whose text holds a zero byte or that would pass the arena's
    /// 4 GiB is left out: it can match nothing.
    pub fn add(&mut self, href: &str, link: &KnownLink) {
        let Ok(href) = pct::decode(href, usize::MAX) else {
            return;
        };
        let parts = [
            href.as_str(),
            &link.id,
            &link.version,
            link.occ.as_deref().unwrap_or(""),
        ];
        let size: usize = parts.iter().map(|p| p.len() + 1).sum();
        let Ok(start) = u32::try_from(self.arena.len()) else {
            return;
        };
        if parts.iter().any(|p| p.contains('\0')) || u32::try_from(self.arena.len() + size).is_err()
        {
            return;
        }
        for part in parts {
            self.arena.extend_from_slice(part.as_bytes());
            self.arena.push(0);
        }
        self.index.push(start);
    }

    /// Orders the records by address; call once, after the last [`Table::add`].
    pub fn sorted(mut self) -> Table {
        let arena = &self.arena;
        self.index
            .sort_unstable_by(|a, b| Table::href_at(arena, *a).cmp(Table::href_at(arena, *b)));
        self.arena.shrink_to_fit();
        self.index.shrink_to_fit();
        self
    }

    pub fn len(&self) -> usize {
        self.index.len()
    }

    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    /// The bytes the table holds (the arena and the index).
    pub fn bytes(&self) -> usize {
        self.arena.len() + 4 * self.index.len()
    }

    fn field(arena: &[u8], from: usize) -> (&[u8], usize) {
        let rest = &arena[from..];
        let end = rest.iter().position(|b| *b == 0).unwrap_or(rest.len());
        (&rest[..end], from + end + 1)
    }

    fn href_at(arena: &[u8], at: u32) -> &[u8] {
        Table::field(arena, at as usize).0
    }

    fn link_at(&self, at: u32) -> KnownLink {
        let text = |bytes: &[u8]| String::from_utf8_lossy(bytes).into_owned();
        let (_, next) = Table::field(&self.arena, at as usize);
        let (id, next) = Table::field(&self.arena, next);
        let (version, next) = Table::field(&self.arena, next);
        let (occ, _) = Table::field(&self.arena, next);
        KnownLink {
            id: text(id),
            version: text(version),
            occ: (!occ.is_empty()).then(|| text(occ)),
        }
    }
}

impl std::fmt::Debug for Table {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Table({} links, {} B)", self.len(), self.bytes())
    }
}

impl Known for Table {
    fn links(&self, href: &str) -> Vec<KnownLink> {
        let Ok(href) = pct::decode(href, usize::MAX) else {
            return Vec::new();
        };
        let want = href.as_bytes();
        let first = self
            .index
            .partition_point(|at| Table::href_at(&self.arena, *at) < want);
        self.index[first..]
            .iter()
            .take_while(|at| Table::href_at(&self.arena, **at) == want)
            .map(|at| self.link_at(*at))
            .collect()
    }
}
