#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Virtual Commando contributors
#
# Moves the files of a VM, for rename.rs and move_volume.rs. It may run as root, so it only does
# what its arguments say. Afterwards it waits for "keep", and undoes everything
# if anything else comes, also when the app is gone.
#
# It is also installed as "rename-files", because polkit can only show a text of
# our own for a program that is installed.
#
# Seven arguments for each file:
# 1 old path, 2 new path (or the same), 3 "optional" if it may be missing,
# 4 its format, 5 its backing file from now on, or nothing if that stays,
# 6 its backing file until now, 7 the format of the backing file
#
# What is left after that is only for the password dialog.

export LC_ALL=C
trap '' HUP INT TERM PIPE

each() {
    action=$1
    shift
    while [ $# -ge 7 ]; do
        "$action" "$@" || return 1
        shift 7
    done
}

check() {
    if [ ! -e "$1" ] && [ "$3" != optional ]; then
        echo "$1 is missing" >&2
        return 1
    fi
    if [ "$1" != "$2" ] && { [ -e "$2" ] || [ -L "$2" ]; }; then
        echo "$2 already exists" >&2
        return 1
    fi
}

# How many files got as far as this script wanted. Only those are its own to
# undo, because another copy of the app may be moving the same files.
moved=0

move() {
    if [ "$1" != "$2" ] && [ -e "$1" ] && ! mv -T -- "$1" "$2"; then
        # Part of a copy on another file system.
        [ ! -e "$1" ] || rm -f -- "$2"
        return 1
    fi
    moved=$((moved + 1))
}

link() {
    [ -z "$5" ] || qemu-img rebase -u -f "$4" -F "$7" -b "$5" "$2" >&2
}

unlink() {
    [ -z "$5" ] || [ ! -e "$2" ] || qemu-img rebase -u -f "$4" -F "$7" -b "$6" "$2" >&2
    return 0
}

move_back() {
    [ "$moved" -gt 0 ] || return 0
    moved=$((moved - 1))
    [ "$1" = "$2" ] || [ -e "$1" ] || [ ! -e "$2" ] || mv -T -- "$2" "$1"
    return 0
}

each check "$@" || exit 1
if each move "$@"; then
    if each link "$@"; then
        echo moved
        read -r answer
        [ "$answer" = keep ] && exit 0
    fi
    each unlink "$@"
fi
each move_back "$@"
exit 1
