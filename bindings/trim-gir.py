#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Virtual Commando contributors
"""Leaves only what the app uses in libmks' introspection data.

The rest needs libdex, GStreamer and VTE, and would bring their crates along.
"""
import sys
import xml.etree.ElementTree as ET

CORE = "http://www.gtk.org/introspection/core/1.0"
C = "http://www.gtk.org/introspection/c/1.0"
DOC = "http://www.gtk.org/introspection/doc/1.0"
GLIB = "http://www.gtk.org/introspection/glib/1.0"
KEEP = {
    "DBusTransport", "Device", "Keyboard", "KeyboardModifier", "Mouse",
    "MouseButton", "Screen", "ScreenAttributes", "ScreenKind", "Session",
    "Transport",
}
FOREIGN = ("Dex.", "Gst.", "GstApp.", "Vte.")


def tag(name):
    return f"{{{CORE}}}{name}"


def is_foreign(node):
    """Whether it has a type of another library, or of libmks that is gone."""
    for kind in node.iter(tag("type")):
        name = kind.get("name", "")
        if name.startswith(FOREIGN) or name in gone:
            return True
    return False


for prefix, uri in (("", CORE), ("c", C), ("doc", DOC), ("glib", GLIB)):
    ET.register_namespace(prefix, uri)
tree = ET.parse(sys.argv[1])
root = tree.getroot()
for include in root.findall(tag("include")):
    if include.get("name") in ("Dex", "Gst", "GstApp", "Vte"):
        root.remove(include)
space = root.find(tag("namespace"))
# The structs of the classes.
KEEP |= {
    item.get(f"{{{GLIB}}}type-struct") for item in space if item.get("name") in KEEP
}
gone = {item.get("name") for item in space} - KEEP
for item in list(space):
    name = item.get("name")
    if item.tag == tag("function"):
        # `mks_init` and the version.
        continue
    if name not in KEEP:
        space.remove(item)
        continue
    for part in list(item):
        if is_foreign(part):
            item.remove(part)
tree.write(sys.argv[2], encoding="utf-8", xml_declaration=True)
