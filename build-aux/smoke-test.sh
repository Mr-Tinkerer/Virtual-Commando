#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Virtual Commando contributors
#
# Checks the installed app on a virtual X display: it starts through D-Bus
# activation, opens one window, stays a single instance, remembers settings,
# quits cleanly and notes in its log when the display goes away. Needs Xvfb,
# dbus, xwininfo and the gapplication, gdbus and gsettings tools.
# Usage: smoke-test.sh
set -euo pipefail

app_id=io.github.Mr_Tinkerer.VirtualCommando

if [[ -z ${SMOKE_TEST_INNER:-} ]]; then
    home=$(mktemp -d)
    trap 'rm -rf "$home"; kill "${xvfb:-}" 2>/dev/null || true' EXIT
    # Xvfb picks a free display number and writes it to file descriptor 3.
    exec 3<> "$home/display"
    Xvfb -displayfd 3 -screen 0 1600x1000x24 -nolisten tcp 2> /dev/null &
    xvfb=$!
    for _ in {1..50}; do [[ -s $home/display ]] && break; sleep 0.1; done
    mkdir -m 700 "$home/runtime"
    env -u WAYLAND_DISPLAY \
        SMOKE_TEST_INNER=1 SMOKE_TEST_XVFB=$xvfb HOME="$home" XDG_RUNTIME_DIR="$home/runtime" \
        XDG_CONFIG_HOME="$home/config" XDG_CACHE_HOME="$home/cache" \
        XDG_STATE_HOME="$home/state" \
        DISPLAY=":$(< "$home/display")" GDK_BACKEND=x11 GSK_RENDERER=cairo \
        timeout 90 dbus-run-session -- "$0"
    exit
fi

windows() { xwininfo -root -tree | grep -c '"Virtual Commando"' || true; }
running() {
    gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
        --method org.freedesktop.DBus.NameHasOwner "$app_id" | grep -q true
}
wait_for() { # DESCRIPTION COMMAND...
    local what=$1; shift
    for _ in {1..100}; do "$@" && { echo "ok: $what"; return; }; sleep 0.2; done
    echo "FAILED: $what" >&2
    xwininfo -root -tree >&2
    exit 1
}
one_window() { [[ $(windows) == 1 ]]; }
stopped() { ! running; }

virtual-commando --version
gapplication launch "$app_id"
wait_for "D-Bus activation opens a window" one_window

timeout 20 virtual-commando
sleep 1
one_window || { echo "FAILED: a second launch opened another window" >&2; exit 1; }
echo "ok: a second launch reuses the window"

if [[ -n ${SMOKE_TEST_SCREENSHOT:-} ]]; then import -window root "$SMOKE_TEST_SCREENSHOT"; fi

gapplication action "$app_id" quit
wait_for "the app quits" stopped

ended_log() { tail -qn 1 "$XDG_STATE_HOME"/virtual-commando/logs/*.log | grep -q ' app: session ended'; }
wait_for "the log has everything up to the end" ended_log

gsettings set "$app_id" window-width 1111
[[ $(gsettings get "$app_id" window-width) == 1111 ]]
[[ -s $XDG_CONFIG_HOME/dconf/user ]] || { echo "FAILED: settings are not saved by dconf" >&2; exit 1; }
echo "ok: settings are saved"

# Logging out can end the display before the app.
gapplication launch "$app_id"
wait_for "it starts again" one_window
kill "$SMOKE_TEST_XVFB"
lost_log() { tail -qn 1 "$XDG_STATE_HOME"/virtual-commando/logs/*.log | grep -q ' app: session ended by="X server"'; }
wait_for "the log says that the display went away" lost_log
