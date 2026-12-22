// SPDX-License-Identifier: GPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Virtual Commando contributors

//! Definitions written by other programs come back byte for byte.
//!
//! `VC_XML_CORPUS` can name a folder with more files to check, such as the
//! source code of libvirt or virt-manager.

use std::fs;
use std::path::{Path, PathBuf};

use virtual_commando_xml::Document;

fn xml_files(folder: &Path, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_symlink() {
            continue;
        }
        if path.is_dir() {
            xml_files(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "xml") {
            found.push(path);
        }
    }
}

fn golden() -> Vec<PathBuf> {
    let mut files = Vec::new();
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    xml_files(&folder, &mut files);
    files
}

#[test]
fn every_golden_file_is_unchanged() {
    let files = golden();
    assert!(files.len() >= 10, "only {} golden files", files.len());
    for path in files {
        let xml = fs::read_to_string(&path).unwrap();
        let document = Document::parse(&xml).unwrap_or_else(|error| panic!("{path:?}: {error}"));
        assert!(document.to_string() == xml, "{path:?} changed");
    }
}

#[test]
fn every_file_of_the_corpus_is_unchanged() {
    let Some(folder) = std::env::var_os("VC_XML_CORPUS") else {
        return;
    };
    let mut files = Vec::new();
    xml_files(Path::new(&folder), &mut files);
    let mut refused = Vec::new();
    for path in &files {
        let Ok(xml) = fs::read_to_string(path) else {
            continue;
        };
        match Document::parse(&xml) {
            Ok(document) => assert!(document.to_string() == xml, "{path:?} changed"),
            Err(error) => refused.push(format!("{}: {error}", path.display())),
        }
    }
    println!("{} files, {} refused:", files.len(), refused.len());
    println!("{}", refused.join("\n"));
}
