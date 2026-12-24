#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Virtual Commando contributors
#
# Prints the logs that QEMU wrote for some VMs, for the Logs page. It runs as
# root, so it takes names and not paths, follows no links, and never writes.
#
# For each VM: a line "vm NAME", then every line of its log after a space, from
# the oldest file to the newest.
# Usage: read-qemu-log NAME...
set -eu
export LC_ALL=C

folder=/var/log/libvirt/qemu
# Of each VM. The end is what matters.
bytes=8000000
newline='
'

[ $# -gt 0 ] || { echo "No names" >&2; exit 2; }
for name; do
    case $name in
        '' | .* | */* | *"$newline"*)
            echo "Not the name of a VM: $name" >&2
            exit 2
            ;;
    esac
done

# "nofollow" is checked by the kernel when it opens the file, so nobody can put
# a link there in between.
show() {
    if [ -f "$1" ] && [ ! -L "$1" ]; then
        dd "if=$1" iflag=nofollow bs=1M status=none
    fi
}

for name; do
    printf 'vm %s\n' "$name"
    {
        for old in 9 8 7 6 5 4 3 2 1 0; do
            show "$folder/$name.log.$old"
        done
        show "$folder/$name.log"
        echo
    } | tail -c "$bytes" | sed 's/^/ /'
done
