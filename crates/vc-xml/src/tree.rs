// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! An XML tree that can be edited, and is written back exactly as it was read
//! everywhere else. libvirt's own output, comments, unknown elements, quotes
//! and whitespace all survive.

use std::fmt::{self, Write};

use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion, escape::resolve_xml_entity};

/// The same limit as libxml2, which libvirt uses.
const MAX_DEPTH: usize = 256;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XmlError(String);

impl fmt::Display for XmlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid XML: {}", self.0)
    }
}

impl std::error::Error for XmlError {}

pub(crate) fn invalid(error: impl fmt::Display) -> XmlError {
    XmlError(error.to_string())
}

/// A whole XML document.
#[derive(Clone, PartialEq, Eq)]
pub struct Document {
    /// Everything around the root element, such as `<?xml …?>` and comments.
    before: String,
    root: Element,
    after: String,
}

impl Document {
    pub fn parse(xml: &str) -> Result<Self, XmlError> {
        Parser::new(xml).document()
    }

    pub fn root(&self) -> &Element {
        &self.root
    }

    pub fn root_mut(&mut self) -> &mut Element {
        &mut self.root
    }
}

impl fmt::Display for Document {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.before)?;
        self.root.write(f, 0)?;
        f.write_str(&self.after)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Node {
    Element(Element),
    Text {
        raw: String,
        value: String,
    },
    /// A comment or processing instruction.
    Other(String),
}

impl Node {
    fn is_blank(&self) -> bool {
        matches!(self, Self::Text { value, .. } if value.trim().is_empty())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Attribute {
    /// From the end of what comes before it to the opening quote.
    lead: String,
    name: String,
    quote: char,
    raw: String,
    value: String,
}

/// An element of a `Document`, or one that is not part of a document yet.
///
/// Names include the namespace prefix, such as `qemu:commandline`. `get`,
/// `set` and `find` take a path of element names, which can end with `@` and
/// an attribute: `name`, `target@bus`, `@type`, `os/firmware`. Where several
/// elements have the same name, a path means the first one.
#[derive(Clone, PartialEq, Eq)]
pub struct Element {
    name: String,
    attributes: Vec<Attribute>,
    /// The whitespace before `>` or `/>`.
    tail: String,
    children: Vec<Node>,
    /// The end tag as it was read. `None` for `<empty/>` and for new elements.
    end: Option<String>,
    /// Added by us, so writing it has to add the whitespace around it.
    fresh: bool,
}

impl fmt::Debug for Element {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self}")
    }
}

impl fmt::Display for Element {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.write(f, 0)
    }
}

/// Splits `a/b@c` into `a/b` and `c`.
fn split_path(path: &str) -> (&str, Option<&str>) {
    match path.split_once('@') {
        Some((elements, attribute)) => (elements, Some(attribute)),
        None => (path, None),
    }
}

fn steps(path: &str) -> impl Iterator<Item = &str> {
    path.split('/').filter(|step| !step.is_empty())
}

impl Element {
    pub fn new(name: &str) -> Self {
        Self {
            name: name.into(),
            attributes: Vec::new(),
            tail: String::new(),
            children: Vec::new(),
            end: None,
            fresh: true,
        }
    }

    /// Reads a single element, such as one device from the XML editor.
    pub fn parse(xml: &str) -> Result<Self, XmlError> {
        Ok(Document::parse(xml)?.root)
    }

    /// For building new elements: `Element::new("disk").with("@type", "file")`.
    #[must_use]
    pub fn with(mut self, path: &str, value: &str) -> Self {
        self.set(path, Some(value));
        self
    }

    #[must_use]
    pub fn with_child(mut self, child: Self) -> Self {
        self.push(child);
        self
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    /// The name without its namespace prefix.
    pub fn local_name(&self) -> &str {
        self.name.rsplit(':').next().unwrap_or_default()
    }

    pub fn attributes(&self) -> impl Iterator<Item = (&str, &str)> {
        self.attributes
            .iter()
            .map(|attribute| (attribute.name.as_str(), attribute.value.as_str()))
    }

    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes()
            .find(|(key, _)| *key == name)
            .map(|(_, value)| value)
    }

    pub fn set_attribute(&mut self, name: &str, value: &str) {
        let raw = || escape(value, true);
        match self.attributes.iter_mut().find(|a| a.name == name) {
            Some(attribute) if attribute.value == value => {}
            Some(attribute) => {
                attribute.raw = raw();
                attribute.value = value.into();
            }
            None => self.attributes.push(Attribute {
                lead: format!(" {name}="),
                name: name.into(),
                quote: '\'',
                raw: raw(),
                value: value.into(),
            }),
        }
    }

    pub fn remove_attribute(&mut self, name: &str) {
        self.attributes.retain(|attribute| attribute.name != name);
    }

    /// The text directly inside this element, or "" if there is none.
    pub fn text(&self) -> &str {
        self.children
            .iter()
            .find_map(|node| match node {
                Node::Text { value, .. } if !node.is_blank() => Some(value.as_str()),
                _ => None,
            })
            .unwrap_or_default()
    }

    /// Replaces the text. Child elements and comments stay.
    pub fn set_text(&mut self, text: &str) {
        if self.text() == text {
            return;
        }
        let new = Node::Text {
            raw: escape(text, false),
            value: text.into(),
        };
        let mut old = self
            .children
            .iter()
            .position(|node| matches!(node, Node::Text { .. }) && !node.is_blank());
        if old.is_none() && self.elements().next().is_none() {
            old = self
                .children
                .iter()
                .position(|node| matches!(node, Node::Text { .. }));
        }
        match old {
            Some(index) if text.is_empty() => {
                self.children.remove(index);
            }
            Some(index) => self.children[index] = new,
            None if text.is_empty() => {}
            None => self.children.insert(0, new),
        }
        self.tidy();
    }

    pub fn elements(&self) -> impl DoubleEndedIterator<Item = &Self> {
        self.children.iter().filter_map(|node| match node {
            Node::Element(element) => Some(element),
            _ => None,
        })
    }

    pub fn elements_mut(&mut self) -> impl DoubleEndedIterator<Item = &mut Self> {
        self.children.iter_mut().filter_map(|node| match node {
            Node::Element(element) => Some(element),
            _ => None,
        })
    }

    pub fn all<'a>(&'a self, name: &'a str) -> impl DoubleEndedIterator<Item = &'a Self> {
        self.elements().filter(move |child| child.name == name)
    }

    pub fn all_mut<'a>(
        &'a mut self,
        name: &'a str,
    ) -> impl DoubleEndedIterator<Item = &'a mut Self> {
        self.elements_mut().filter(move |child| child.name == name)
    }

    pub fn find(&self, path: &str) -> Option<&Self> {
        steps(path).try_fold(self, |element, name| {
            element.elements().find(|child| child.name == name)
        })
    }

    pub fn find_mut(&mut self, path: &str) -> Option<&mut Self> {
        steps(path).try_fold(self, |element, name| {
            element.elements_mut().find(|child| child.name == name)
        })
    }

    /// Finds an element, and adds what is missing of its path.
    pub fn find_or_add(&mut self, path: &str) -> &mut Self {
        steps(path).fold(self, |element, name| {
            let existing = element
                .children
                .iter()
                .position(|node| matches!(node, Node::Element(child) if child.name == name));
            let index = existing.unwrap_or_else(|| element.insert(Self::new(name), &[]));
            match &mut element.children[index] {
                Node::Element(child) => child,
                _ => unreachable!("the index is of an element"),
            }
        })
    }

    /// The attribute or text at `path`. Blank text counts as missing.
    pub fn get(&self, path: &str) -> Option<&str> {
        let (elements, attribute) = split_path(path);
        let element = self.find(elements)?;
        match attribute {
            Some(name) => element.attribute(name),
            None => Some(element.text()).filter(|text| !text.is_empty()),
        }
    }

    /// Changes the attribute or text at `path`. `None` removes it, and also
    /// the elements on the path that are empty because of that.
    pub fn set(&mut self, path: &str, value: Option<&str>) {
        let (elements, attribute) = split_path(path);
        let Some(value) = value else {
            if self.get(path).is_some() {
                self.clear(elements, attribute);
            }
            return;
        };
        let element = self.find_or_add(elements);
        match attribute {
            Some(name) => element.set_attribute(name, value),
            None => element.set_text(value),
        }
    }

    fn clear(&mut self, path: &str, attribute: Option<&str>) {
        let mut names = steps(path);
        match names.next() {
            None => match attribute {
                Some(name) => self.remove_attribute(name),
                None => self.set_text(""),
            },
            Some(name) => {
                let rest = path.split_once('/').map_or("", |(_, rest)| rest);
                if let Some(child) = self.find_mut(name) {
                    child.clear(rest, attribute);
                    if child.is_empty() {
                        self.remove(name);
                    }
                }
            }
        }
    }

    /// Whether it has no attributes, child elements or text.
    pub fn is_empty(&self) -> bool {
        self.attributes.is_empty() && self.children.iter().all(Node::is_blank)
    }

    /// Adds `child` after the last element.
    pub fn push(&mut self, child: Self) {
        self.insert(child, &[]);
    }

    /// Adds `child` where it belongs according to `order`: after its last
    /// sibling whose name comes before its own, or has the same name.
    pub fn insert_in_order(&mut self, child: Self, order: &[&str]) {
        self.insert(child, order);
    }

    fn insert(&mut self, mut child: Self, order: &[&str]) -> usize {
        child.make_fresh();
        let rank = |name: &str| order.iter().position(|other| *other == name);
        let own = rank(&child.name);
        let after = self
            .children
            .iter()
            .enumerate()
            .rev()
            .find(|(_, node)| match (node, own) {
                (Node::Element(sibling), Some(own)) => {
                    sibling.name == child.name
                        || rank(&sibling.name).is_some_and(|other| other <= own)
                }
                (Node::Element(_), None) => true,
                _ => false,
            })
            .map(|(index, _)| index);
        let has_elements = self.elements().next().is_some();
        // An element with only blank text in it starts over.
        if !has_elements && self.children.iter().all(Node::is_blank) {
            self.children.clear();
        }
        let index = match after {
            Some(index) => index + 1,
            None if has_elements => 0,
            None => self.children.len(),
        };
        self.children.insert(index, Node::Element(child));
        index
    }

    /// Puts `new` in the place of the first child called `name`, or adds it.
    pub fn replace(&mut self, name: &str, new: Self, order: &[&str]) {
        match self.find_mut(name) {
            Some(old) => old.put(new),
            None => {
                self.insert(new, order);
            }
        }
    }

    /// Puts `new` in the place of this element.
    pub(crate) fn put(&mut self, mut new: Self) {
        new.make_fresh();
        // Otherwise, the whitespace around it is already there.
        new.fresh = self.fresh;
        *self = new;
    }

    /// The XML with our own line breaks and indentation, as if it was a
    /// document of its own.
    pub fn to_pretty_string(&self) -> String {
        let mut copy = self.clone();
        copy.make_fresh();
        copy.to_string()
    }

    /// Removes the first child called `name`.
    pub fn remove(&mut self, name: &str) -> Option<Self> {
        let mut found = false;
        self.take(|child| child.name == name && !std::mem::replace(&mut found, true))
            .pop()
    }

    /// Removes attributes such as `driver@queues`, and whole elements such as
    /// `wwn` or `driver/iothreads`. For options that belong to an old choice.
    pub(crate) fn remove_options<'a>(&mut self, paths: impl IntoIterator<Item = &'a str>) {
        for path in paths {
            if path.contains('@') {
                self.set(path, None);
                continue;
            }
            let (parent, name) = path.rsplit_once('/').unwrap_or(("", path));
            if let Some(parent) = self.find_mut(parent) {
                parent.remove(name);
            }
        }
    }

    /// Copies the same kind of options from `saved`, except those that it has.
    pub(crate) fn restore_options<'a>(
        &mut self,
        saved: &Self,
        paths: impl IntoIterator<Item = &'a str>,
    ) {
        for path in paths {
            if path.contains('@') {
                if let (None, Some(value)) = (self.get(path), saved.get(path)) {
                    self.set(path, Some(value));
                }
            } else if let (None, Some(option)) = (self.find(path), saved.find(path)) {
                let (parent, _) = path.rsplit_once('/').unwrap_or(("", path));
                self.find_or_add(parent).push(option.clone());
            }
        }
    }

    /// Removes the children that `which` picks.
    pub fn remove_all(&mut self, which: impl FnMut(&Self) -> bool) {
        self.take(which);
    }

    fn take(&mut self, mut which: impl FnMut(&Self) -> bool) -> Vec<Self> {
        let mut taken = Vec::new();
        let mut kept: Vec<Node> = Vec::with_capacity(self.children.len());
        for node in std::mem::take(&mut self.children) {
            match node {
                Node::Element(child) if which(&child) => {
                    // The line break and indentation before it go too.
                    if !child.fresh && kept.last().is_some_and(Node::is_blank) {
                        kept.pop();
                    }
                    taken.push(child);
                }
                node => kept.push(node),
            }
        }
        self.children = kept;
        if !taken.is_empty() {
            self.tidy();
        }
        taken
    }

    /// Goes back to `<empty/>` when only whitespace is left.
    fn tidy(&mut self) {
        if self.children.iter().all(Node::is_blank) {
            self.children.clear();
            self.end = None;
        }
    }

    /// Forgets the formatting between elements, because it is moving.
    fn make_fresh(&mut self) {
        self.fresh = true;
        if self.elements().next().is_some() {
            self.children.retain(|node| !node.is_blank());
        }
        for child in self.elements_mut() {
            child.make_fresh();
        }
    }

    /// The namespace that `prefix` stands for, if it is declared here.
    pub fn namespace(&self, prefix: &str) -> Option<&str> {
        self.attributes().find_map(|(name, value)| {
            let declared = match name.strip_prefix("xmlns") {
                Some("") => "",
                Some(rest) => rest.strip_prefix(':')?,
                None => return None,
            };
            (declared == prefix).then_some(value)
        })
    }

    /// The namespace prefix of its name, or "".
    pub fn prefix(&self) -> &str {
        self.name.split_once(':').map_or("", |(prefix, _)| prefix)
    }

    /// Removes the prefixes and declarations of `namespace`.
    pub(crate) fn without_namespace(&self, namespace: &str) -> Self {
        fn strip(element: &mut Element, prefix: &str) {
            if element.prefix() == prefix {
                element.name = element.local_name().into();
                element.end = None;
            }
            element
                .elements_mut()
                .for_each(|child| strip(child, prefix));
        }
        let mut copy = self.clone();
        copy.make_fresh();
        strip(&mut copy, self.prefix());
        copy.attributes
            .retain(|a| !(a.name.starts_with("xmlns") && a.value == namespace));
        copy
    }

    fn write(&self, f: &mut fmt::Formatter<'_>, depth: usize) -> fmt::Result {
        write!(f, "<{}", self.name)?;
        for attribute in &self.attributes {
            let Attribute {
                lead, quote, raw, ..
            } = attribute;
            write!(f, "{lead}{quote}{raw}{quote}")?;
        }
        f.write_str(&self.tail)?;
        if self.children.is_empty() && self.end.is_none() {
            return f.write_str("/>");
        }
        f.write_char('>')?;
        self.write_children(f, depth)?;
        match &self.end {
            Some(end) => f.write_str(end),
            None => write!(f, "</{}>", self.name),
        }
    }

    fn write_children(&self, f: &mut fmt::Formatter<'_>, depth: usize) -> fmt::Result {
        // Everything on one line stays on one line.
        let compact =
            self.elements().any(|child| !child.fresh) && !self.children.iter().any(Node::is_blank);
        let indent = self.children.windows(2).find_map(|pair| match pair {
            [Node::Text { raw, .. }, Node::Element(child)] if !child.fresh => {
                raw.rfind('\n').map(|start| &raw[start..])
            }
            _ => None,
        });
        let mut last_is_fresh = false;
        for node in &self.children {
            last_is_fresh = false;
            match node {
                Node::Element(child) => {
                    if child.fresh && !compact {
                        match indent {
                            Some(indent) => f.write_str(indent)?,
                            None => write!(f, "\n{:1$}", "", (depth + 1) * 2)?,
                        }
                        last_is_fresh = true;
                    }
                    child.write(f, depth + 1)?;
                }
                Node::Text { raw, .. } | Node::Other(raw) => f.write_str(raw)?,
            }
        }
        if last_is_fresh {
            write!(f, "\n{:1$}", "", depth * 2)?;
        }
        Ok(())
    }
}

/// Characters that XML cannot contain are left out.
fn escape(value: &str, attribute: bool) -> String {
    let mut raw = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '&' => raw += "&amp;",
            '<' => raw += "&lt;",
            '>' => raw += "&gt;",
            '\'' if attribute => raw += "&apos;",
            '"' if attribute => raw += "&quot;",
            // These would be read back as something else.
            '\n' | '\t' if attribute => {
                let _ = write!(raw, "&#{};", character as u32);
            }
            '\r' => raw += "&#13;",
            '\n' | '\t' => raw.push(character),
            '\0'..='\x1f' | '\u{fffe}' | '\u{ffff}' => {}
            _ => raw.push(character),
        }
    }
    raw
}

struct Parser<'a> {
    xml: &'a str,
    reader: Reader<&'a [u8]>,
}

impl<'a> Parser<'a> {
    fn new(xml: &'a str) -> Self {
        // The reader would skip it, and its positions would be off.
        let text = xml.strip_prefix('\u{feff}').unwrap_or(xml);
        Self {
            xml: text,
            reader: Reader::from_str(text),
        }
    }

    fn position(&self) -> usize {
        self.reader.buffer_position() as usize
    }

    fn document(mut self) -> Result<Document, XmlError> {
        let mut root = None;
        let mut root_range = 0..0;
        // The last one is the innermost open element.
        let mut open: Vec<Element> = Vec::new();
        loop {
            let start = self.position();
            let event = self.reader.read_event().map_err(invalid)?;
            let raw = &self.xml[start..self.position()];
            let mut done = None;
            match event {
                Event::Start(tag) => {
                    if open.len() >= MAX_DEPTH {
                        return Err(invalid("too many nested elements"));
                    }
                    if open.is_empty() {
                        root_range.start = start;
                    }
                    open.push(element(&tag, raw)?);
                }
                Event::Empty(tag) => {
                    if open.is_empty() {
                        root_range.start = start;
                    }
                    done = Some(element(&tag, raw)?);
                }
                // The reader checks that every end tag has a matching start.
                Event::End(_) => {
                    let mut element = open.pop().ok_or_else(|| invalid("stray end tag"))?;
                    element.end = Some(raw.into());
                    done = Some(element);
                }
                Event::Text(text) => add_text(&mut open, raw, &text.xml10_content())?,
                Event::CData(text) => {
                    if open.is_empty() {
                        return Err(invalid("text outside of the root element"));
                    }
                    add_text(&mut open, raw, &text.xml10_content())?;
                }
                Event::GeneralRef(entity) => {
                    let value = match entity.resolve_char_ref().map_err(invalid)? {
                        Some(character) => character.to_string(),
                        None => {
                            let name = entity.xml10_content();
                            resolve_xml_entity(&name)
                                .ok_or_else(|| invalid(format!("unknown entity {name}")))?
                                .into()
                        }
                    };
                    if open.is_empty() {
                        return Err(invalid("text outside of the root element"));
                    }
                    add_text(&mut open, raw, &value)?;
                }
                Event::Comment(_) | Event::PI(_) => {
                    if let Some(parent) = open.last_mut() {
                        parent.children.push(Node::Other(raw.into()));
                    }
                }
                Event::Decl(_) | Event::DocType(_) => {}
                Event::Eof => break,
            }
            if let Some(element) = done {
                match open.last_mut() {
                    Some(parent) => parent.children.push(Node::Element(element)),
                    None if root.is_some() => return Err(invalid("more than one root element")),
                    None => {
                        root = Some(element);
                        root_range.end = self.position();
                    }
                }
            }
        }
        if !open.is_empty() {
            return Err(invalid("the document ends too early"));
        }
        Ok(Document {
            before: self.xml[..root_range.start].into(),
            root: root.ok_or_else(|| invalid("no root element"))?,
            after: self.xml[root_range.end..].into(),
        })
    }
}

/// Text, character references and CDATA next to each other are one text.
fn add_text(open: &mut [Element], raw: &str, value: &str) -> Result<(), XmlError> {
    let Some(parent) = open.last_mut() else {
        // The document keeps what is around its root as it is.
        return if value.trim().is_empty() {
            Ok(())
        } else {
            Err(invalid("text outside of the root element"))
        };
    };
    if let Some(Node::Text {
        raw: old_raw,
        value: old_value,
    }) = parent.children.last_mut()
    {
        *old_raw += raw;
        *old_value += value;
    } else {
        parent.children.push(Node::Text {
            raw: raw.into(),
            value: value.into(),
        });
    }
    Ok(())
}

/// `raw` is the whole tag, from `<` to `>`.
fn element(tag: &BytesStart<'_>, raw: &str) -> Result<Element, XmlError> {
    let name: &str = tag.name().into_inner();
    let mut rest = &raw[1 + name.len()..];
    let mut attributes = Vec::new();
    for attribute in tag.attributes() {
        let attribute = attribute.map_err(invalid)?;
        let value = attribute
            .normalized_value(XmlVersion::Implicit1_0)
            .map_err(invalid)?;
        let broken = || invalid("an attribute without quotes");
        let open = rest.find(['\'', '"']).ok_or_else(broken)?;
        let quote = if rest[open..].starts_with('"') {
            '"'
        } else {
            '\''
        };
        let length = rest[open + 1..].find(quote).ok_or_else(broken)?;
        let close = open + 1 + length;
        attributes.push(Attribute {
            lead: rest[..open].into(),
            name: attribute.key.as_ref().to_owned(),
            quote,
            raw: rest[open + 1..close].into(),
            value: value.into_owned(),
        });
        rest = &rest[close + 1..];
    }
    Ok(Element {
        name: name.into(),
        attributes,
        tail: rest.trim_end_matches('>').trim_end_matches('/').into(),
        children: Vec::new(),
        end: None,
        fresh: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Applies `edit` to the root, and returns the document.
    fn edited(xml: &str, edit: impl FnOnce(&mut Element)) -> String {
        let mut document = Document::parse(xml).unwrap();
        assert_eq!(document.to_string(), xml, "changed without an edit");
        edit(document.root_mut());
        document.to_string()
    }

    #[test]
    fn text_attributes_and_nesting_are_read() {
        let root = Element::parse(
            "<?xml version='1.0'?><!-- hi --><a x='1 &amp; 2' y=\"&#65;\">\
             <n:b>R&amp;D &lt;&#x41;&gt;</n:b><b/><c><![CDATA[<raw>]]></c></a>\n",
        )
        .unwrap();
        assert_eq!(root.attribute("x"), Some("1 & 2"));
        assert_eq!(root.get("@y"), Some("A"));
        assert_eq!(root.get("@z"), None);
        assert_eq!(root.get("n:b"), Some("R&D <A>"));
        assert_eq!(root.find("n:b").unwrap().local_name(), "b");
        assert_eq!(root.get("b"), None);
        assert_eq!(root.get("c"), Some("<raw>"));
        assert!(root.find("c/d").is_none());
    }

    #[test]
    fn broken_documents_are_rejected() {
        let deep = "<a>".repeat(300) + &"</a>".repeat(300);
        for xml in [
            "",
            "text",
            "<a>",
            "<a></b>",
            "</a>",
            "<a/><a/>",
            "<a/>text",
            "&amp;<a/>",
            "<a x=1/>",
            "<a x='1' x='2'/>",
            "<a>&nope;</a>",
            &deep,
        ] {
            assert!(Document::parse(xml).is_err(), "{xml}");
        }
    }

    #[test]
    fn odd_formatting_survives() {
        for xml in [
            "\n<!-- a --><?xml-stylesheet x?>\n<a  x = \"1'\"\n y='&quot;'  ><b /><!-- c --></a >\n<!-- d -->\n",
            "<a>\r\n\t<b>x<![CDATA[ & ]]>&#13;</b>\r\n</a>",
            "<!DOCTYPE a><a><b></b><c/ ></a>"
                .replace("/ >", "/>")
                .as_str(),
        ] {
            edited(xml, |_| {});
        }
        // The byte order mark is not part of the text.
        assert!(Document::parse("\u{feff}<a/>").is_ok());
    }

    #[test]
    fn an_edit_changes_only_its_own_value() {
        let xml = "<a  x = \"1\" y='2'>\n  <b>old</b><!-- kept -->\n</a>";
        assert_eq!(
            edited(xml, |root| root.set("@x", Some("<\"'&\n"))),
            xml.replace("\"1\"", "\"&lt;&quot;&apos;&amp;&#10;\"")
        );
        assert_eq!(
            edited(xml, |root| root.set("b", Some("a & b"))),
            xml.replace("old", "a &amp; b")
        );
        assert_eq!(edited(xml, |root| root.set("b", Some("old"))), xml);
        assert_eq!(edited(xml, |root| root.set("nope@x", None)), xml);
    }

    #[test]
    fn options_go_away_and_come_back() {
        let xml = "<a>\n  <b x='1' y='2'>\n    <c z='3'/>\n  </b>\n  <d>4</d>\n</a>";
        let saved = Element::parse(xml).unwrap();
        let paths = ["b@x", "b/c", "d", "nope@x", "nope/x"];
        let without = "<a>\n  <b y='2'/>\n</a>";
        assert_eq!(edited(xml, |root| root.remove_options(paths)), without);
        let restored = edited(without, |root| root.restore_options(&saved, paths));
        let restored = Element::parse(&restored).unwrap();
        for path in ["b@x", "b@y", "b/c@z", "d"] {
            assert_eq!(restored.get(path), saved.get(path), "{path}");
        }
        assert!(restored.find("nope").is_none());
        // What is there already stays.
        let other = xml.replace('4', "5");
        assert_eq!(
            edited(&other, |root| root.restore_options(&saved, paths)),
            other
        );
    }

    #[test]
    fn new_elements_are_indented_like_their_siblings() {
        let xml = "<a>\n  <b/>\n  <d/>\n</a>";
        let order = ["b", "c", "d"];
        let child = || Element::new("c").with("e/f@g", "1");
        assert_eq!(
            edited(xml, |root| root.insert_in_order(child(), &order)),
            "<a>\n  <b/>\n  <c>\n    <e>\n      <f g='1'/>\n    </e>\n  </c>\n  <d/>\n</a>"
        );
        assert_eq!(
            edited(xml, |root| root
                .push(Element::parse("<x> <y/> </x>").unwrap())),
            "<a>\n  <b/>\n  <d/>\n  <x>\n    <y/>\n  </x>\n</a>"
        );
        assert_eq!(
            edited("<a><b/></a>", |root| root.push(Element::new("c"))),
            "<a><b/><c/></a>"
        );
        assert_eq!(
            edited("<a>\n  <b/>\n</a>", |root| root.set("b/c", Some("1"))),
            "<a>\n  <b>\n    <c>1</c>\n  </b>\n</a>"
        );
        assert_eq!(
            edited("<a>\n  <d/>\n</a>", |root| {
                root.insert_in_order(child(), &order);
            }),
            "<a>\n  <c>\n    <e>\n      <f g='1'/>\n    </e>\n  </c>\n  <d/>\n</a>"
        );
    }

    #[test]
    fn removing_takes_the_line_with_it() {
        let xml = "<a>\n  <b/>\n  <c>\n    <d x='1' y='2'/>\n  </c>\n</a>";
        assert_eq!(
            edited(xml, |root| drop(root.remove("b"))),
            "<a>\n  <c>\n    <d x='1' y='2'/>\n  </c>\n</a>"
        );
        // Only what the edit made empty goes away.
        assert_eq!(
            edited(xml, |root| root.set("c/d@x", None)),
            xml.replace(" x='1'", "")
        );
        assert_eq!(
            edited(xml, |root| {
                root.set("c/d@x", None);
                root.set("c/d@y", None);
            }),
            "<a>\n  <b/>\n</a>"
        );
        assert_eq!(edited(xml, |root| root.remove_all(|_| true)), "<a/>");
    }

    #[test]
    fn adding_and_removing_again_changes_nothing() {
        let xml = "<a>\n  <b/>\n</a>";
        assert_eq!(
            edited(xml, |root| {
                root.set("c/d@x", Some("1"));
                root.set("c/d@x", None);
            }),
            xml
        );
    }

    #[test]
    fn a_replacement_keeps_its_place() {
        let new = Element::parse("<b>\n        <c/></b>").unwrap();
        assert_eq!(
            edited("<a>\n  <b/>\n  <d/>\n</a>", |root| {
                root.replace("b", new, &[]);
            }),
            "<a>\n  <b>\n    <c/>\n  </b>\n  <d/>\n</a>"
        );
    }

    #[test]
    fn characters_that_xml_cannot_hold_are_left_out() {
        let element = Element::new("a").with("b", "x\u{1}\ty\r\nz");
        let copy = Element::parse(&element.to_string()).unwrap();
        assert_eq!(copy.get("b"), Some("x\ty\r\nz"));
    }
}
