// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 AnnoyingTechnology

//! The GLib key file Shotwell stores its edits in, read as
//! `g_key_file_load_from_data` and `g_key_file_get_string` read it: the
//! subset of the format a key file without lists or translations uses.
//!
//! - Each line loses its leading whitespace. An empty line, or one that
//!   starts with `#`, is a comment.
//! - `[name]` starts a group (whitespace may follow the `]`). A name is not
//!   empty and holds no `[`, `]` or control character. A group named twice
//!   is one group.
//! - `key=value`: the key loses its trailing whitespace, the value its
//!   leading whitespace. A key named twice in a group keeps its last value.
//!   A key holds no `=`, `[` or `]`, except a `[locale]` suffix, and does
//!   not start or end with a space.
//! - Values are unescaped: `\s`, `\n`, `\t`, `\r`, `\\`.
//!
//! Anything else (a line of another kind, a key before the first group,
//! an unknown escape) fails the whole text, as it fails GLib; Shotwell then
//! cannot read the photo's edits at all.

use std::collections::HashMap;

/// A key file's groups, by name, each with its keys' unescaped values.
#[derive(Debug, Default, PartialEq)]
pub(crate) struct KeyFile {
    groups: HashMap<String, HashMap<String, String>>,
}

impl KeyFile {
    /// Reads `text`, or says why GLib would refuse it.
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        let mut file = Self::default();
        let mut current: Option<String> = None;
        for (number, line) in text.split('\n').enumerate() {
            let line = line.trim_start_matches(|c: char| c.is_ascii_whitespace());
            let number = number + 1;
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some(name) = group_name(line) {
                if !is_group_name(name) {
                    return Err(format!("line {number}: invalid group name"));
                }
                file.groups.entry(name.to_owned()).or_default();
                current = Some(name.to_owned());
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                return Err(format!(
                    "line {number}: not a key-value pair, group, or comment"
                ));
            };
            let key = key.trim_end_matches(|c: char| c.is_ascii_whitespace());
            if !is_key_name(key) {
                return Err(format!("line {number}: invalid key name"));
            }
            let Some(group) = current.as_ref() else {
                return Err("the text does not start with a group".to_owned());
            };
            let value = unescape(value.trim_start_matches(|c: char| c.is_ascii_whitespace()))
                .map_err(|error| format!("line {number}: {error}"))?;
            file.groups
                .entry(group.clone())
                .or_default()
                .insert(key.to_owned(), value);
        }
        Ok(file)
    }

    /// The keys of group `name`, if it has any (Shotwell skips an empty
    /// group).
    pub(crate) fn group(&self, name: &str) -> Option<&HashMap<String, String>> {
        self.groups.get(name).filter(|keys| !keys.is_empty())
    }

    /// The names of the groups that have keys.
    pub(crate) fn group_names(&self) -> impl Iterator<Item = &str> {
        self.groups
            .iter()
            .filter(|(_, keys)| !keys.is_empty())
            .map(|(name, _)| name.as_str())
    }
}

/// The name between `[` and the last `]` of a group line, whitespace
/// allowed after it.
fn group_name(line: &str) -> Option<&str> {
    let inner = line.strip_prefix('[')?;
    let end = inner.find(']')?;
    inner[end + 1..]
        .chars()
        .all(|c| c == ' ' || c == '\t')
        .then(|| &inner[..end])
}

fn is_group_name(name: &str) -> bool {
    !name.is_empty() && !name.chars().any(|c| c == '[' || c == ']' || c.is_control())
}

fn is_key_name(key: &str) -> bool {
    let (name, locale) = match key.split_once('[') {
        Some((name, rest)) => match rest.strip_suffix(']') {
            Some(locale) => (name, Some(locale)),
            None => return false,
        },
        None => (key, None),
    };
    !name.is_empty()
        && !name.starts_with(' ')
        && !name.ends_with(' ')
        && !name.contains(['=', ']'])
        && locale.is_none_or(|locale| {
            locale
                .chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '@'))
        })
}

fn unescape(value: &str) -> Result<String, String> {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        out.push(match chars.next() {
            Some('s') => ' ',
            Some('n') => '\n',
            Some('t') => '\t',
            Some('r') => '\r',
            Some('\\') => '\\',
            Some(_) => return Err("invalid escape sequence".to_owned()),
            None => return Err("escape character at end of line".to_owned()),
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_shotwell_writes() {
        let file = KeyFile::parse(
            "[crop]\nleft=10\ntop=20\nright=300\nbottom=200\n\n[straighten]\nangle=2.5\n",
        )
        .expect("valid");
        let crop = file.group("crop").expect("crop");
        assert_eq!(crop.get("left").map(String::as_str), Some("10"));
        assert_eq!(crop.get("bottom").map(String::as_str), Some("200"));
        assert_eq!(
            file.group("straighten")
                .and_then(|group| group.get("angle"))
                .map(String::as_str),
            Some("2.5")
        );
    }

    #[test]
    fn follows_glib_on_whitespace_comments_and_repeats() {
        let file = KeyFile::parse(
            "# comment\n  [adjustments]  \n exposure  =  3\nexposure=4\n[empty]\n[adjustments]\n\
             contrast = a\\sb\n",
        )
        .expect("valid");
        let adjustments = file.group("adjustments").expect("merged group");
        assert_eq!(adjustments.get("exposure").map(String::as_str), Some("4"));
        assert_eq!(adjustments.get("contrast").map(String::as_str), Some("a b"));
        assert!(
            file.group("empty").is_none(),
            "a group without keys is skipped"
        );
        assert_eq!(file.group_names().collect::<Vec<_>>(), ["adjustments"]);
    }

    #[test]
    fn refuses_what_glib_refuses() {
        for text in [
            "left=1\n",
            "[crop]\nno equals sign\n",
            "[crop]\n=1\n",
            "[]\n",
            "[cr[op]\nleft=1\n",
            "[crop] x\nleft=1\n",
            "[crop]\nleft=\\x\n",
            "[crop]\nleft=1\\\n",
            "[crop]\n left[fr=1\n",
        ] {
            assert!(KeyFile::parse(text).is_err(), "{text:?}");
        }
    }
}
