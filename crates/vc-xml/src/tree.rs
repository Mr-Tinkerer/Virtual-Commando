// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

use std::fmt;

use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion, escape::resolve_xml_entity};

/// An element with its namespace prefix removed from its name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Element {
    pub name: String,
    pub attributes: Vec<(String, String)>,
    pub children: Vec<Element>,
    pub text: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XmlError(String);

impl fmt::Display for XmlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid XML: {}", self.0)
    }
}

impl std::error::Error for XmlError {}

fn invalid(error: impl fmt::Display) -> XmlError {
    XmlError(error.to_string())
}

impl Element {
    /// Reads a document whose root must be called `root`.
    pub fn parse(xml: &str, root: &str) -> Result<Self, XmlError> {
        let mut reader = Reader::from_str(xml);
        // The last one is the innermost open element. The first one is not
        // part of the document, and only collects the root.
        let mut open = vec![Self::default()];
        loop {
            let current = open.last_mut().expect("never empty");
            match reader.read_event().map_err(invalid)? {
                Event::Start(tag) => open.push(Self::from_tag(&tag)?),
                Event::Empty(tag) => current.children.push(Self::from_tag(&tag)?),
                // The reader checks that every end tag has a matching start.
                Event::End(_) => {
                    let done = open.pop().expect("never empty");
                    let parent = open.last_mut().ok_or_else(|| invalid("stray end tag"))?;
                    parent.children.push(done);
                }
                Event::Text(text) => current.text += &text.xml10_content(),
                Event::CData(text) => current.text += &text.xml10_content(),
                Event::GeneralRef(entity) => match entity.resolve_char_ref().map_err(invalid)? {
                    Some(character) => current.text.push(character),
                    None => {
                        let name = entity.xml10_content();
                        current.text += resolve_xml_entity(&name)
                            .ok_or_else(|| invalid(format!("unknown entity {name}")))?;
                    }
                },
                Event::Eof => break,
                Event::Comment(_) | Event::Decl(_) | Event::PI(_) | Event::DocType(_) => {}
            }
        }
        if open.len() != 1 {
            return Err(invalid("the document ends too early"));
        }
        let roots = open.remove(0).children;
        match <[Self; 1]>::try_from(roots) {
            Ok([element]) if element.name == root => Ok(element),
            _ => Err(invalid(format!("expected one <{root}> element"))),
        }
    }

    fn from_tag(tag: &BytesStart<'_>) -> Result<Self, XmlError> {
        let attributes = tag
            .attributes()
            .map(|attribute| {
                let attribute = attribute.map_err(invalid)?;
                let value = attribute
                    .normalized_value(XmlVersion::Implicit1_0)
                    .map_err(invalid)?;
                Ok((attribute.key.as_ref().to_owned(), value.into_owned()))
            })
            .collect::<Result<_, _>>()?;
        Ok(Self {
            name: tag.local_name().as_ref().to_owned(),
            attributes,
            ..Self::default()
        })
    }

    pub fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Self> {
        self.children.iter().filter(move |child| child.name == name)
    }

    /// The first match for each step of `path`, such as `["devices", "disk"]`.
    pub fn find(&self, path: &[&str]) -> Option<&Self> {
        path.iter().try_fold(self, |element, name| {
            element.children.iter().find(|child| child.name == *name)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_attributes_and_nesting_are_read() {
        let root = Element::parse(
            "<?xml version='1.0'?><!-- hi --><a x='1 &amp; 2' y=\"&#65;\">\
             <n:b>R&amp;D &lt;&#x41;&gt;</n:b><b/><c><![CDATA[<raw>]]></c></a>\n",
            "a",
        )
        .unwrap();
        assert_eq!(root.attribute("x"), Some("1 & 2"));
        assert_eq!(root.attribute("y"), Some("A"));
        assert_eq!(root.attribute("z"), None);
        assert_eq!(root.find(&["b"]).unwrap().text, "R&D <A>");
        assert_eq!(root.all("b").count(), 2);
        assert_eq!(root.find(&["c"]).unwrap().text, "<raw>");
        assert_eq!(root.find(&["c", "d"]), None);
    }

    #[test]
    fn broken_documents_are_rejected() {
        for xml in [
            "",
            "text",
            "<a>",
            "<a></b>",
            "</a>",
            "<a/><a/>",
            "<b/>",
            "<a x=1/>",
            "<a>&nope;</a>",
        ] {
            assert!(Element::parse(xml, "a").is_err(), "{xml}");
        }
    }
}
