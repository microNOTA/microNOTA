// SPDX-FileCopyrightText: 2026 Gregor Thume and the microNOTA contributors
// SPDX-License-Identifier: GPL-3.0-or-later

//! Google's partial responses: the `fields` query parameter (`items(id,start/dateTime),nextPageToken`) keeps only the named
//! properties of an answer. A path is `a/b`, a group `a(b,c)`, `*` every property of that level; arrays apply the selection to
//! each element. A name the answer does not have is left out (Google refuses one the resource does not define; the fake does not
//! know the full schemas).

use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Node {
    name: String,
    subs: Vec<Node>,
}

/// Reads a field mask; `None` when it is not well formed.
pub(super) fn parse(text: &str) -> Option<Vec<Node>> {
    let chars: Vec<char> = text.chars().collect();
    let mut at = 0;
    let nodes = list(&chars, &mut at)?;
    (at == chars.len() && !nodes.is_empty()).then_some(nodes)
}

fn list(chars: &[char], at: &mut usize) -> Option<Vec<Node>> {
    let mut nodes = Vec::new();
    loop {
        nodes.push(path(chars, at)?);
        match chars.get(*at) {
            Some(',') => *at += 1,
            _ => return Some(nodes),
        }
    }
}

fn path(chars: &[char], at: &mut usize) -> Option<Node> {
    let start = *at;
    while chars
        .get(*at)
        .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '*' | '.'))
    {
        *at += 1;
    }
    if *at == start {
        return None;
    }
    let name: String = chars[start..*at].iter().collect();
    let subs = match chars.get(*at) {
        Some('/') => {
            *at += 1;
            vec![path(chars, at)?]
        }
        Some('(') => {
            *at += 1;
            let subs = list(chars, at)?;
            if chars.get(*at) != Some(&')') {
                return None;
            }
            *at += 1;
            subs
        }
        _ => Vec::new(),
    };
    Some(Node { name, subs })
}

/// The value with only the selected properties.
pub(super) fn apply(value: &Value, nodes: &[Node]) -> Value {
    match value {
        Value::Object(map) => {
            let mut out = Map::new();
            for node in nodes {
                let take = |key: &str, v: &Value, out: &mut Map<String, Value>| {
                    let kept = if node.subs.is_empty() {
                        v.clone()
                    } else {
                        apply(v, &node.subs)
                    };
                    out.insert(key.to_owned(), kept);
                };
                if node.name == "*" {
                    for (key, v) in map {
                        take(key, v, &mut out);
                    }
                } else if let Some(v) = map.get(&node.name) {
                    take(&node.name, v, &mut out);
                }
            }
            Value::Object(out)
        }
        Value::Array(items) => Value::Array(items.iter().map(|v| apply(v, nodes)).collect()),
        other => other.clone(),
    }
}
