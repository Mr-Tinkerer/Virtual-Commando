// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Lists which parts of libvirt's XML have typed accessors, by comparing them
//! with libvirt's schemas. The others can only be changed in the XML editor.
//!
//! ```text
//! cargo run -p virtual-commando-xml --example coverage [-- PREFIX [FOLDER]]
//! ```
//!
//! Without arguments it prints a summary. With a prefix, such as
//! `domain/devices/disk`, it prints a checklist of everything below that.
//! FOLDER has the schemas, normally `/usr/share/libvirt/schemas`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use virtual_commando_xml::{COVERAGE, Element};

const SCHEMAS: &str = "/usr/share/libvirt/schemas";
const FILES: [&str; 5] = [
    "domain.rng",
    "network.rng",
    "storagepool.rng",
    "storagevol.rng",
    "domainsnapshot.rng",
];

/// A RELAX NG grammar with everything that it includes.
#[derive(Default)]
struct Grammar {
    start: Vec<Element>,
    defines: HashMap<String, Vec<Element>>,
}

impl Grammar {
    fn load(folder: &Path, file: &str) -> Result<Self, String> {
        let mut grammar = Self::default();
        grammar.include(folder, file, &mut BTreeSet::new())?;
        Ok(grammar)
    }

    fn include(
        &mut self,
        folder: &Path,
        file: &str,
        seen: &mut BTreeSet<String>,
    ) -> Result<(), String> {
        if !seen.insert(file.into()) {
            return Ok(());
        }
        let path = folder.join(file);
        let error = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
        let xml = std::fs::read_to_string(&path).map_err(|e| error(&e))?;
        let root = Element::parse(&xml).map_err(|e| error(&e))?;
        self.add(&root, folder, seen)
    }

    fn add(
        &mut self,
        parent: &Element,
        folder: &Path,
        seen: &mut BTreeSet<String>,
    ) -> Result<(), String> {
        for child in parent.elements() {
            match child.name() {
                "include" => {
                    let file = child.attribute("href").unwrap_or_default();
                    self.include(folder, file, seen)?;
                    // It can replace some of the definitions.
                    self.add(child, folder, seen)?;
                }
                // Only the outermost file says where to start.
                "start" if self.start.is_empty() => self.start = vec![child.clone()],
                "define" => {
                    let name = child.attribute("name").unwrap_or_default();
                    let parts = self.defines.entry(name.into()).or_default();
                    parts.push(child.clone());
                }
                "div" => self.add(child, folder, seen)?,
                _ => {}
            }
        }
        Ok(())
    }

    /// Every element, `path`, and attribute, `path@name`, that it allows.
    fn paths(&self) -> BTreeSet<String> {
        let mut walk = Walk {
            grammar: self,
            stack: Vec::new(),
            done: BTreeSet::new(),
            found: BTreeSet::new(),
        };
        for start in &self.start {
            walk.inside(start, "");
        }
        walk.found
    }
}

struct Walk<'a> {
    grammar: &'a Grammar,
    /// The definitions around the current place, to stop at recursive ones.
    stack: Vec<&'a str>,
    done: BTreeSet<(String, &'a str)>,
    found: BTreeSet<String>,
}

impl<'a> Walk<'a> {
    fn inside(&mut self, pattern: &'a Element, path: &str) {
        for child in pattern.elements() {
            self.pattern(child, path);
        }
    }

    fn pattern(&mut self, pattern: &'a Element, path: &str) {
        match pattern.name() {
            "element" => {
                for name in names(pattern) {
                    let separator = if path.is_empty() { "" } else { "/" };
                    let path = format!("{path}{separator}{name}");
                    self.found.insert(path.clone());
                    self.inside(pattern, &path);
                }
            }
            "attribute" => {
                for name in names(pattern) {
                    self.found.insert(format!("{path}@{name}"));
                }
            }
            "ref" => {
                let name = pattern.attribute("name").unwrap_or_default();
                // A backing store, for example, contains another one.
                if self.stack.contains(&name) || !self.done.insert((path.into(), name)) {
                    return;
                }
                self.stack.push(name);
                let grammar = self.grammar;
                for define in grammar.defines.get(name).into_iter().flatten() {
                    self.inside(define, path);
                }
                self.stack.pop();
            }
            "name" | "value" | "data" | "text" | "param" => {}
            _ => self.inside(pattern, path),
        }
    }
}

fn names(pattern: &Element) -> Vec<&str> {
    if let Some(name) = pattern.attribute("name") {
        return vec![name];
    }
    // <choice><name>a</name><name>b</name></choice>
    let class = pattern.elements().next();
    let class = class.into_iter().flat_map(|class| match class.name() {
        "choice" => class.elements().collect(),
        _ => vec![class],
    });
    class
        .filter(|name| name.name() == "name")
        .map(|name| name.text().trim())
        .collect()
}

/// The full path of everything that has an accessor.
fn covered() -> BTreeSet<String> {
    let mut covered = BTreeSet::new();
    for coverage in COVERAGE {
        for path in coverage.paths {
            let separator = if path.starts_with('@') { "" } else { "/" };
            covered.insert(format!("{}{separator}{path}", coverage.at));
        }
    }
    covered
}

fn load(folder: &Path) -> Result<BTreeSet<String>, String> {
    let mut paths = BTreeSet::new();
    for file in FILES {
        paths.extend(Grammar::load(folder, file)?.paths());
    }
    Ok(paths)
}

/// The object or device that a path belongs to.
fn group(path: &str) -> String {
    let depth = if path.starts_with("domain/devices/") {
        3
    } else if path.starts_with("domain/") {
        2
    } else {
        1
    };
    let mut parts = path.splitn(depth + 1, '/');
    let group: Vec<_> = parts.by_ref().take(depth).collect();
    let group = group.join("/");
    group.split('@').next().unwrap_or_default().to_owned()
}

fn main() -> Result<(), String> {
    let mut arguments = std::env::args().skip(1);
    let prefix = arguments.next();
    let folder = arguments.next().unwrap_or_else(|| SCHEMAS.into());
    let schema = load(&PathBuf::from(folder))?;
    let covered = covered();
    if let Some(prefix) = prefix {
        for path in schema.iter().filter(|path| path.starts_with(&prefix)) {
            let mark = if covered.contains(path) { "x" } else { " " };
            println!("- [{mark}] {path}");
        }
        return Ok(());
    }
    let mut groups: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for path in &schema {
        let (done, all) = groups.entry(group(path)).or_default();
        *done += usize::from(covered.contains(path));
        *all += 1;
    }
    for (group, (done, all)) in &groups {
        println!("{done:4} of {all:5}  {group}");
    }
    let done = schema.intersection(&covered).count();
    println!("{done:4} of {:5}  in total", schema.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Finds misspelled paths. Needs the schemas, which come with libvirt's
    /// headers on Debian and Ubuntu.
    #[test]
    fn every_accessor_is_for_something_that_libvirt_knows() {
        let folder = Path::new(SCHEMAS);
        if !folder.exists() {
            eprintln!("skipped, because {SCHEMAS} does not exist");
            return;
        }
        let schema = load(folder).unwrap();
        let unknown: Vec<_> = covered().difference(&schema).cloned().collect();
        assert_eq!(unknown, [""; 0]);
    }
}
