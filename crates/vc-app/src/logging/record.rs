// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! One entry of the log, and the text format that the file, the Logs page and
//! the report share (planning/07-logging.md, section 4.2). What is written can
//! be read back.

use std::fmt::{self, Write};

use tracing::Level;
pub use virtual_commando_core::Time;

/// Further lines of an entry start with this.
const INDENT: &str = "    ";

/// The number of a step, and of a side step if it is one: `#2` or `#2.1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StepId {
    pub step: u64,
    pub part: Option<u64>,
}

impl StepId {
    fn parse(text: &str) -> Option<Self> {
        let text = text.strip_prefix('#')?;
        let (step, part) = match text.split_once('.') {
            Some((step, part)) => (step, Some(part.parse().ok()?)),
            None => (text, None),
        };
        Some(Self {
            step: step.parse().ok()?,
            part,
        })
    }
}

impl fmt::Display for StepId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "#{}", self.step)?;
        match self.part {
            Some(part) => write!(f, ".{part}"),
            None => Ok(()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub time: Time,
    pub level: Level,
    pub step: Option<StepId>,
    /// The part of the app that it is about, such as "libvirt".
    pub area: String,
    pub message: String,
    pub fields: Vec<(String, String)>,
    /// What comes after the first line.
    pub lines: Vec<String>,
}

impl Record {
    /// The first line of `text` is the message.
    pub fn new(level: Level, step: Option<StepId>, area: &str, text: &str) -> Self {
        let mut lines = text.lines().map(printable);
        Self {
            time: Time::now(),
            level,
            step,
            area: area
                .chars()
                .map(|char| {
                    if is_plain(char) && char != ':' {
                        char
                    } else {
                        '_'
                    }
                })
                .collect(),
            message: lines.next().unwrap_or_default(),
            fields: Vec::new(),
            lines: lines.collect(),
        }
    }

    pub fn field(&self, key: &str) -> Option<&str> {
        let field = self.fields.iter().find(|(name, _)| name == key);
        field.map(|(_, value)| value.as_str())
    }

    pub fn set_field(&mut self, key: &str, value: String) {
        match self.fields.iter_mut().find(|(name, _)| name == key) {
            Some((_, old)) => *old = value,
            None => self.fields.push((key.into(), value)),
        }
    }

    /// The message and the fields, without what is in front of them.
    pub fn text(&self) -> String {
        let text = self.text_after(self.message.clone());
        let is_clear = !self.message.is_empty() && !self.message.contains(['=', '"']);
        if is_clear || split_fields(&text) == (self.message.clone(), self.fields.clone()) {
            return text;
        }
        // It would be read back as something else.
        let mut message = String::new();
        quote(&mut message, &self.message);
        self.text_after(message)
    }

    fn text_after(&self, mut text: String) -> String {
        for (key, value) in &self.fields {
            let _ = write!(text, " {key}=");
            if !value.is_empty() && value.chars().all(|char| is_plain(char) && char != '"') {
                text.push_str(value);
            } else {
                quote(&mut text, value);
            }
        }
        text
    }

    /// Reads a whole file. What does not look like an entry belongs to the one
    /// before it, so that nothing is lost.
    pub fn parse_all(text: &str) -> Vec<Self> {
        let mut records: Vec<Self> = Vec::new();
        for line in text.lines() {
            let further = line.strip_prefix(INDENT);
            let record = if further.is_some() {
                None
            } else {
                Self::parse_line(line)
            };
            match (record, records.last_mut()) {
                (Some(record), _) => records.push(record),
                (None, Some(last)) => last.lines.push(further.unwrap_or(line).into()),
                (None, None) => {}
            }
        }
        records
    }

    /// Reads the first line of an entry.
    pub fn parse_line(line: &str) -> Option<Self> {
        let (time, rest) = line.split_once(' ')?;
        let time = Time::parse(time)?;
        let (level, rest) = rest.split_once(' ')?;
        let level = match level {
            "ERROR" => Level::ERROR,
            "WARN" => Level::WARN,
            "INFO" => Level::INFO,
            "DEBUG" => Level::DEBUG,
            "TRACE" => Level::TRACE,
            _ => return None,
        };
        let (step, rest) = rest.trim_start().split_once(' ')?;
        let step = match step {
            "-" => None,
            step => Some(StepId::parse(step)?),
        };
        let (area, rest) = rest.split_once(": ")?;
        if area.contains(' ') {
            return None;
        }
        let (message, fields) = split_fields(rest);
        Some(Self {
            time,
            level,
            step,
            area: area.into(),
            message,
            fields,
            lines: Vec::new(),
        })
    }
}

/// Everything, with a line break at the end.
impl fmt::Display for Record {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} {:<5} ", self.time, self.level.as_str())?;
        match self.step {
            Some(step) => write!(f, "{step}")?,
            None => f.write_str("-")?,
        }
        writeln!(f, " {}: {}", self.area, self.text())?;
        for line in &self.lines {
            writeln!(f, "{INDENT}{line}")?;
        }
        Ok(())
    }
}

/// Whether a value needs no quotes for this character.
fn is_plain(char: char) -> bool {
    !char.is_whitespace() && !char.is_control() && char != '\\'
}

/// Without characters that would change how a terminal or editor shows it.
pub fn printable(line: &str) -> String {
    let is_odd = |char: char| char.is_control() && char != '\t';
    if !line.contains(is_odd) {
        return line.into();
    }
    line.replace(is_odd, "\u{fffd}")
}

fn quote(text: &mut String, value: &str) {
    text.push('"');
    for char in value.chars() {
        match char {
            '"' => text.push_str("\\\""),
            '\\' => text.push_str("\\\\"),
            '\n' => text.push_str("\\n"),
            char if char.is_control() => {
                let _ = write!(text, "\\u{{{:x}}}", u32::from(char));
            }
            char => text.push(char),
        }
    }
    text.push('"');
}

/// Reads a quoted value. Also returns what comes after it.
fn unquote(text: &str) -> Option<(String, &str)> {
    let mut value = String::new();
    let mut chars = text.strip_prefix('"')?.char_indices();
    while let Some((index, char)) = chars.next() {
        match char {
            '"' => return Some((value, &text[index + 2..])),
            '\\' => match chars.next()?.1 {
                'n' => value.push('\n'),
                'u' => {
                    let mut code = String::new();
                    chars.next().filter(|(_, char)| *char == '{')?;
                    loop {
                        match chars.next()?.1 {
                            '}' => break,
                            digit => code.push(digit),
                        }
                    }
                    value.push(char::from_u32(u32::from_str_radix(&code, 16).ok()?)?);
                }
                char @ ('"' | '\\') => value.push(char),
                _ => return None,
            },
            char => value.push(char),
        }
    }
    None
}

/// `None` unless all of `text` is fields.
fn parse_fields(mut text: &str) -> Option<Vec<(String, String)>> {
    let mut fields = Vec::new();
    loop {
        let (key, rest) = text.split_once('=')?;
        let is_key = key.starts_with(|char: char| char.is_ascii_alphabetic())
            && key
                .chars()
                .all(|char| char.is_ascii_alphanumeric() || "_-.".contains(char));
        if !is_key {
            return None;
        }
        let (value, rest) = if rest.starts_with('"') {
            unquote(rest)?
        } else {
            let end = rest.find(' ').unwrap_or(rest.len());
            let value = &rest[..end];
            if value.is_empty() || !value.chars().all(|char| is_plain(char) && char != '"') {
                return None;
            }
            (value.to_owned(), &rest[end..])
        };
        fields.push((key.to_owned(), value));
        if rest.is_empty() {
            return Some(fields);
        }
        text = rest.strip_prefix(' ')?;
    }
}

/// Separates the message from the fields after it.
fn split_fields(text: &str) -> (String, Vec<(String, String)>) {
    if let Some((message, rest)) = unquote(text) {
        let fields = rest.strip_prefix(' ').and_then(parse_fields);
        if rest.is_empty() || fields.is_some() {
            return (message, fields.unwrap_or_default());
        }
    }
    let spaces = text.match_indices(' ').map(|(index, _)| index);
    for index in spaces {
        if let Some(fields) = parse_fields(&text[index + 1..]) {
            return (text[..index].into(), fields);
        }
    }
    (text.into(), Vec::new())
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn it_looks_as_planned() {
        let mut record = Record::new(
            Level::ERROR,
            Some(StepId {
                step: 4,
                part: Some(2),
            }),
            "libvirt",
            "call failed\nnetwork 'default' is not active",
        );
        record.time = Time(1_798_142_741_433);
        record.set_field("name", "start".into());
        record.set_field("vm", "My \"VM\"".into());
        let text = "2026-12-24T20:05:41.433Z ERROR #4.2 libvirt: call failed name=start vm=\"My \\\"VM\\\"\"\n    \
                    network 'default' is not active\n";
        assert_eq!(record.to_string(), text);
        assert_eq!(Record::parse_all(text), [record]);
    }

    #[test]
    fn a_line_that_is_no_entry_belongs_to_the_one_before() {
        let text = "lost\n1970-01-01T00:00:00.000Z INFO  - app: hello\nodd\n    more\n";
        let records = Record::parse_all(text);
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].lines, ["odd", "more"]);
    }

    /// Text with many of the characters that mean something in the format.
    fn text() -> impl Strategy<Value = String> {
        prop_oneof![
            any::<String>(),
            proptest::collection::vec(
                prop_oneof![
                    Just(" "),
                    Just("="),
                    Just("\""),
                    Just("\\"),
                    Just("\n"),
                    Just("\r"),
                    Just("a"),
                    Just("a=b"),
                    Just("    "),
                    Just("#1"),
                    Just("\\u{"),
                    Just("}"),
                    Just("1970-01-01T00:00:00.000Z INFO  - app: x"),
                    Just("é")
                ],
                0..12
            )
            .prop_map(|parts| parts.concat()),
        ]
    }

    proptest! {
        #[test]
        fn what_is_written_can_be_read_back(
            time in 0i64..253_402_300_799_999,
            step in proptest::option::of((any::<u64>(), proptest::option::of(any::<u64>()))),
            area in text(),
            message in text(),
            values in proptest::collection::vec(("[a-z][a-z0-9_.-]{0,6}", text()), 0..4),
        ) {
            let step = step.map(|(step, part)| StepId { step, part });
            let mut record = Record::new(Level::DEBUG, step, &format!("x{area}"), &message);
            record.time = Time(time);
            record.fields = values;
            let mut other = record.clone();
            other.message = "after it".into();
            let text = format!("{record}{other}");
            prop_assert_eq!(Record::parse_all(&text), [record, other]);
        }
    }
}
