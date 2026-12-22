// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Random edits never break a definition or change anything else in it.

use proptest::prelude::*;
use virtual_commando_xml::{AppData, Document, DomainDef, Element, diff, merge};

const DOMAIN: &str = include_str!("golden/virsh-devices-inactive.xml");

/// Paths that are in `DOMAIN`, that are not, and that are only partly.
const PATHS: &[&str] = &[
    "name",
    "title",
    "@type",
    "@new",
    "memory",
    "memory@unit",
    "vcpu@current",
    "os/type@machine",
    "os/loader",
    "features/acpi@x",
    "cpu/topology@sockets",
    "devices/disk@type",
    "devices/disk/serial",
    "devices/disk/source@file",
    "devices/interface/link@state",
    "devices/rng/backend",
    "devices/rng/backend@model",
    "new/deep/path",
    "new/deep@x",
    "new@y",
];

/// What XML can hold.
fn text() -> impl Strategy<Value = String> {
    prop_oneof![
        any::<String>().prop_map(|text| {
            text.chars()
                .filter(|c| *c >= ' ' && !matches!(c, '\u{fffe}' | '\u{ffff}'))
                .collect()
        }),
        "[a-z<>&'\"\\] \n\t\r]{0,12}",
    ]
}

fn edits() -> impl Strategy<Value = Vec<(&'static str, Option<String>)>> {
    let path = proptest::sample::select(PATHS);
    proptest::collection::vec((path, proptest::option::weighted(0.7, text())), 1..12)
}

fn element() -> impl Strategy<Value = Element> {
    let leaf = ("[a-z]{1,5}", text()).prop_map(|(name, text)| Element::new(&name).with("", &text));
    leaf.prop_recursive(4, 20, 4, |inner| {
        let children = proptest::collection::vec(inner, 0..4);
        ("[a-z]{1,5}", text(), children).prop_map(|(name, value, children)| {
            children.into_iter().fold(
                Element::new(&name).with("@value", &value),
                Element::with_child,
            )
        })
    })
}

proptest! {
    #[test]
    fn values_are_read_back(edits in edits()) {
        let mut document = Document::parse(DOMAIN).unwrap();
        for (path, value) in &edits {
            document.root_mut().set(path, value.as_deref());
            let expected = value.as_deref().filter(|value| {
                path.contains('@') || !value.trim().is_empty()
            });
            prop_assert_eq!(document.root().get(path), expected);
        }
        let text = document.to_string();
        let again = Document::parse(&text).unwrap();
        prop_assert_eq!(again.to_string(), text);
        for path in PATHS {
            prop_assert_eq!(again.root().get(path), document.root().get(path), "{}", path);
        }
    }

    #[test]
    fn an_edit_leaves_every_other_line_alone(
        path in proptest::sample::select(PATHS),
        value in "[a-z<&' ]{0,8}x",
    ) {
        let mut document = Document::parse(DOMAIN).unwrap();
        let existed = document.root().get(path).is_some();
        document.root_mut().set(path, Some(&value));
        let text = document.to_string();
        let lines: Vec<_> = text.lines().collect();
        let mut rest = lines.iter();
        let missing = DOMAIN
            .lines()
            .filter(|line| !rest.clone().any(|other| other == line) || !rest.any(|other| other == line))
            .count();
        // The line with the value. A new child also opens an empty element.
        prop_assert!(missing <= 1, "{} lines changed:\n{}", missing, text);
        if existed {
            prop_assert_eq!(lines.len(), DOMAIN.lines().count());
        }
    }

    #[test]
    fn new_elements_are_read_back(element in element()) {
        let mut domain = DomainDef::parse(DOMAIN).unwrap();
        domain.add_device(element.clone());
        let again = DomainDef::parse(domain.xml()).unwrap();
        prop_assert_eq!(diff(&domain, &again), []);
        let count = again.devices().count();
        prop_assert_eq!(count, domain.devices().count());
    }

    #[test]
    fn app_data_is_read_back(
        icon in proptest::option::of("[a-z&]{1,9}"),
        notes in proptest::option::of("[a-z<>&\n]{0,9}[a-z]"),
        favourite: bool,
    ) {
        let data = AppData { icon, notes, favourite, ..AppData::default() };
        let mut domain = DomainDef::parse(DOMAIN).unwrap();
        domain.set_app_data(&data);
        let mut again = DomainDef::parse(domain.xml()).unwrap();
        prop_assert_eq!(again.app_data(), data);
        again.set_app_data(&AppData::default());
        prop_assert_eq!(again.xml(), DOMAIN);
    }

    /// Edits to different things can be made in either order.
    #[test]
    fn merging_keeps_both_sides(vcpus in 1_u32..9, title in "[a-z]{1,9}", heads in 2_u32..9) {
        let base = DomainDef::parse(DOMAIN).unwrap();
        let mut ours = base.clone();
        ours.set_vcpus(vcpus, 9);
        let mut theirs = base.clone();
        theirs.set_title(Some(&title));
        theirs.videos_mut().next().unwrap().set_heads(Some(heads));
        let one = merge(&base, &ours, &theirs).unwrap();
        let other = merge(&base, &theirs, &ours).unwrap();
        prop_assert_eq!(diff(&one, &other), []);
        prop_assert_eq!(one.vcpus(), vcpus);
        prop_assert_eq!(one.title(), Some(title.as_str()));
    }
}
