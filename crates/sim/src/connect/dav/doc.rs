// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! A small reader for the XML bodies a client sends to the fake CalDAV server: a tree of elements by local name (prefixes and
//! namespaces are ignored, so `d:prop` and `prop` are alike), attributes, and the text of each element. It is written apart
//! from the device's scanner on purpose: the fake must not share a bug with the code it tests.

/// One element.
#[derive(Debug, Default, Clone)]
pub(super) struct Node {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub text: String,
    pub kids: Vec<Node>,
}

impl Node {
    /// This element or the first one below it, in document order, with that local name.
    pub fn find(&self, name: &str) -> Option<&Node> {
        if self.name == name {
            return Some(self);
        }
        self.kids.iter().find_map(|kid| kid.find(name))
    }

    /// Every element below this one (not this one) with that local name.
    pub fn all<'a>(&'a self, name: &str, out: &mut Vec<&'a Node>) {
        for kid in &self.kids {
            if kid.name == name {
                out.push(kid);
            }
            kid.all(name, out);
        }
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn names(&self) -> Vec<String> {
        self.kids.iter().map(|kid| kid.name.clone()).collect()
    }

    pub fn trimmed(&self) -> &str {
        self.text.trim()
    }
}

/// The root element of `src`; `None` when the text is empty, not well-formed, or has a DTD.
pub(super) fn parse(src: &str) -> Option<Node> {
    let mut stack: Vec<Node> = Vec::new();
    let mut root = None;
    let mut rest = src;
    while !rest.is_empty() {
        let Some(lt) = rest.find('<') else {
            text(&mut stack, rest);
            break;
        };
        text(&mut stack, &rest[..lt]);
        rest = &rest[lt..];
        if let Some(r) = rest.strip_prefix("<?") {
            rest = &r[r.find("?>")? + 2..];
        } else if let Some(r) = rest.strip_prefix("<!--") {
            rest = &r[r.find("-->")? + 3..];
        } else if let Some(r) = rest.strip_prefix("<![CDATA[") {
            let end = r.find("]]>")?;
            if let Some(top) = stack.last_mut() {
                top.text.push_str(&r[..end]);
            }
            rest = &r[end + 3..];
        } else if rest.starts_with("<!") {
            return None;
        } else if let Some(r) = rest.strip_prefix("</") {
            let end = r.find('>')?;
            let node = stack.pop()?;
            if node.name != local(r[..end].trim()) {
                return None;
            }
            close(&mut stack, &mut root, node);
            rest = &r[end + 1..];
        } else {
            let (node, empty, used) = open(&rest[1..])?;
            rest = &rest[1 + used..];
            if empty {
                close(&mut stack, &mut root, node);
            } else {
                stack.push(node);
            }
        }
    }
    if stack.is_empty() {
        root
    } else {
        None
    }
}

fn text(stack: &mut [Node], raw: &str) {
    if let Some(top) = stack.last_mut() {
        top.text.push_str(&unescape(raw));
    }
}

fn close(stack: &mut [Node], root: &mut Option<Node>, node: Node) {
    match stack.last_mut() {
        Some(parent) => parent.kids.push(node),
        None => {
            root.get_or_insert(node);
        }
    }
}

/// A start tag after its `<`: the element, whether it ends with `/>`, and the bytes used.
fn open(s: &str) -> Option<(Node, bool, usize)> {
    let b = s.as_bytes();
    let blank = |c: u8| c.is_ascii_whitespace();
    let mut i = 0;
    while i < b.len() && !blank(b[i]) && b[i] != b'/' && b[i] != b'>' {
        i += 1;
    }
    let name = local(&s[..i]);
    if name.is_empty() {
        return None;
    }
    let mut node = Node {
        name: name.to_owned(),
        ..Node::default()
    };
    loop {
        while i < b.len() && blank(b[i]) {
            i += 1;
        }
        match *b.get(i)? {
            b'>' => return Some((node, false, i + 1)),
            b'/' => {
                return (*b.get(i + 1)? == b'>').then_some((node, true, i + 2));
            }
            _ => {}
        }
        let start = i;
        while i < b.len() && b[i] != b'=' && !blank(b[i]) && b[i] != b'>' && b[i] != b'/' {
            i += 1;
        }
        let key = &s[start..i];
        while i < b.len() && blank(b[i]) {
            i += 1;
        }
        if *b.get(i)? != b'=' {
            return None;
        }
        i += 1;
        while i < b.len() && blank(b[i]) {
            i += 1;
        }
        let quote = *b.get(i)?;
        if quote != b'"' && quote != b'\'' {
            return None;
        }
        i += 1;
        let from = i;
        while *b.get(i)? != quote {
            i += 1;
        }
        let value = &s[from..i];
        i += 1;
        if !key.starts_with("xmlns") {
            node.attrs.push((local(key).to_owned(), unescape(value)));
        }
    }
}

fn local(name: &str) -> &str {
    name.rsplit(':').next().unwrap_or(name)
}

/// The five predefined entities and numeric ones; anything else stays as written.
pub(super) fn unescape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        let decoded = rest.find(';').and_then(|semi| {
            let ch = match &rest[1..semi] {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                num => {
                    let code = match num.strip_prefix("#x") {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => num.strip_prefix('#')?.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            };
            Some((ch, semi + 1))
        });
        match decoded {
            Some((ch, used)) => {
                out.push(ch);
                rest = &rest[used..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Text for an element or attribute of an answer.
pub(super) fn escape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for c in raw.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
    out
}

/// A path segment or a whole path, percent-decoded (invalid escapes stay as written).
pub(super) fn decode(path: &str) -> String {
    let b = path.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        match (
            b[i],
            b.get(i + 1).copied().and_then(hex),
            b.get(i + 2).copied().and_then(hex),
        ) {
            (b'%', Some(hi), Some(lo)) => {
                out.push((hi * 16 + lo) as u8);
                i += 3;
            }
            (c, _, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A path segment percent-encoded as a server writes it: everything but unreserved characters and `/`; Nextcloud writes the
/// hex digits in lower case.
pub(super) fn encode(path: &str, lower: bool) -> String {
    let mut out = String::with_capacity(path.len());
    for &b in path.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~' | b'/') {
            out.push(b as char);
        } else {
            out.push_str(&if lower {
                format!("%{b:02x}")
            } else {
                format!("%{b:02X}")
            });
        }
    }
    out
}
