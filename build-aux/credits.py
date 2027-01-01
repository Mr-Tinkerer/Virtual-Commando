#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Virtual Commando contributors
"""Writes the Rust crates for the Credits dialog, with their license texts.

Only the crates that end up in the app count, not those that are only used to
build it or to test it. The result is committed, because packages are built
without a network. Run it after a change of Cargo.lock. With --check, it only
tells whether the file is up to date.
"""

import json
import re
import subprocess
import sys
from pathlib import Path
from xml.sax.saxutils import escape, quoteattr

ROOT = Path(__file__).resolve().parent.parent
OUTPUT = ROOT / "crates/vc-app/resources/credits-crates.xml"
TEXTS = ROOT / "crates/vc-app/resources/credits.xml"
# Versions of a license with the same text.
SAME_TEXT = {"LGPL-2.1": "LGPL-2.1-or-later"}
APP = "virtual-commando"
TARGETS = ["x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"]
NOTICES = re.compile(r"(?i)^(licen[sc]e|copying|copyright|notice|unlicense)")
# What XML 1.0 does not allow, such as the form feeds of old license files.
CONTROL = re.compile(r"[\x00-\x08\x0b\x0c\x0e-\x1f]")


def crates():
    """All crates in the app, on any architecture."""
    found = {}
    for target in TARGETS:
        command = ["cargo", "metadata", "--locked", "--format-version=1"]
        command.append(f"--filter-platform={target}")
        result = subprocess.run(command, cwd=ROOT, check=True, stdout=subprocess.PIPE)
        metadata = json.loads(result.stdout)
        packages = {package["id"]: package for package in metadata["packages"]}
        nodes = {node["id"]: node for node in metadata["resolve"]["nodes"]}
        waiting = [id for id, package in packages.items() if package["name"] == APP]
        seen = set(waiting)
        while waiting:
            for dependency in nodes[waiting.pop()]["deps"]:
                id = dependency["pkg"]
                is_linked = any(kind["kind"] is None for kind in dependency["dep_kinds"])
                is_macro = any("proc-macro" in it["kind"] for it in packages[id]["targets"])
                if is_linked and not is_macro and id not in seen:
                    seen.add(id)
                    waiting.append(id)
        # Without our own.
        found |= {id: packages[id] for id in seen if packages[id]["source"]}
    return sorted(found.values(), key=lambda it: (it["name"], it["version"]))


def clean(text):
    lines = CONTROL.sub("", text.replace("\r\n", "\n")).split("\n")
    return "\n".join(line.rstrip() for line in lines).strip("\n")


def texts_of(package):
    """The license and notice files in the source code of a crate."""
    folder = Path(package["manifest_path"]).parent
    files = [path for path in folder.iterdir() if path.is_file() and NOTICES.match(path.name)]
    if package["license_file"]:
        files.append(folder / package["license_file"])
    files = sorted(set(path.resolve() for path in files), key=lambda path: path.name)
    texts = [clean(path.read_text(encoding="utf-8", errors="replace")) for path in files]
    return [text for text in dict.fromkeys(texts) if text]


def ids_in(license):
    return re.findall(r"[A-Za-z0-9.+-]+", re.sub(r"\b(OR|AND|WITH)\b|/", " ", license))


def generate():
    shared = set(re.findall(r'<text id="([^"]+)"', TEXTS.read_text(encoding="utf-8")))
    numbers, items = {}, []
    for package in crates():
        name = package["name"]
        license = (package["license"] or "").replace("/", " OR ")
        if not license:
            sys.exit(f"{name} does not say what its license is")
        texts = []
        for text in texts_of(package):
            texts.append(numbers.setdefault(text, f"crate-{len(numbers) + 1}"))
        notice = ""
        if not texts:
            # Its source code has none, so this is the standard text.
            texts = [SAME_TEXT.get(id, id) for id in ids_in(license)]
            missing = [id for id in texts if id not in shared]
            if missing:
                sys.exit(f"{name} needs the text of {', '.join(missing)} in {TEXTS.name}")
            authors = [re.sub(r"\s*<[^>]*>", "", author) for author in package["authors"]]
            notice = ", ".join(authors) or f"The {name} developers"
        link = package["repository"] or package["homepage"]
        link = link or f"https://crates.io/crates/{name}"
        about = " ".join((package["description"] or "").split())
        fields = {
            "name": name,
            "version": package["version"],
            "license": license,
            "link": link,
            "notice": notice,
            "texts": " ".join(texts),
        }
        attributes = " ".join(f"{key}={quoteattr(it)}" for key, it in fields.items() if it)
        items.append(f"  <item {attributes}>{escape(about)}</item>")
    lines = [
        '<?xml version="1.0" encoding="UTF-8"?>',
        "<!-- Written by build-aux/credits.py. Do not change it by hand. The license",
        "     texts belong to the projects that they come from. -->",
        "<credits>",
        *items,
        *(f'  <text id="{id}">{escape(text)}</text>' for text, id in numbers.items()),
        "</credits>",
    ]
    return "\n".join(lines) + "\n"


def main():
    new = generate()
    if "--check" in sys.argv[1:]:
        old = OUTPUT.read_text(encoding="utf-8") if OUTPUT.exists() else ""
        if old != new:
            sys.exit("The credits do not match Cargo.lock. Run build-aux/credits.py.")
        return
    OUTPUT.write_text(new, encoding="utf-8")


if __name__ == "__main__":
    main()
