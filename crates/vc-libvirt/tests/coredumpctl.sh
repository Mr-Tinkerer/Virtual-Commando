#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
# SPDX-FileCopyrightText: 2026 Virtual Commando contributors

# Stands in for systemd's coredumpctl in the tests. The number of the process
# picks what happens. The texts are those of systemd 259, with other names.

last=
for argument; do
    last=$argument
    case $argument in
        info | dump) verb=$argument ;;
        COREDUMP_PID=*) pid=${argument#*=} ;;
        COREDUMP_EXE=/usr/bin/virtual-commando) has_program=1 ;;
        _BOOT_ID=b0eb5a5e52e04821b64e010fd9d9d5ae) has_boot=1 ;;
    esac
done
: "${pid:=$last}"
crashed="Thu 2026-12-24 10:00:05"
[ "$pid" = 4002 ] && crashed="Thu 2026-12-24 11:00:05"

# print_info DATE PROGRAM
print_info() {
    file=/var/lib/systemd/coredump/core.virtual-command.1000.b0eb5a5e52e04821b64e010fd9d9d5ae.$pid.1766570405000000.zst
    case $pid in
        4002) storage="$file (missing)" ;;
        4007) storage=none ;;
        *) storage="$file (present)
  Size on Disk: 20.3M" ;;
    esac
    cat <<END
           PID: $pid (virtual-command)
           UID: 1000 (sam)
           GID: 1000 (sam)
        Signal: 11 (SEGV)
     Timestamp: $1 UTC (2h 3min ago)
  Command Line: $2 /home/sam/secret.xml
    Executable: $2
 Control Group: /user.slice/user-1000.slice/session-2.scope
          Unit: session-2.scope
         Slice: user-1000.slice
       Session: 2
     Owner UID: 1000 (sam)
       Boot ID: b0eb5a5e52e04821b64e010fd9d9d5ae
    Machine ID: aae193b5124d444f8de006c700a052be
      Hostname: sams-laptop
       Storage: $storage
END
    if [ "$pid" = 4007 ]; then
        echo "       Message: Process $pid (virtual-command) of user 1000 terminated abnormally without generating a coredump."
        return
    fi
    cat <<END
       Package: virtual-commando/0.1.0-1
      build-id: 69f7782329fbc8b0b40717f6b50e512318d17d3e
       Message: Process $pid (virtual-command) of user 1000 dumped core.
                
                Module /home/sam/lib/libodd.so without build-id.
                Module libgtk-4.so.1 from rpm gtk4-4.22.1-1.fc44.x86_64
                Stack trace of thread $pid:
                #0  0x00007ffff7db4601 n/a (libgtk-4.so.1 + 0x2a601)
                #1  0x000055555555528f main (virtual-commando + 0x128f)
                
                Stack trace of thread 5983:
                #0  0x00007ffff7e36922 n/a (libc.so.6 + 0xac922)
                ELF object binary architecture: AMD x86-64
END
}

case $pid in
    4001)
        echo "No coredumps found." >&2
        exit 1
        ;;
    4003) exec sleep 60 ;;
    4005)
        echo "No journal files were opened due to insufficient permissions." >&2
        exit 1
        ;;
esac

if [ "$verb" = info ]; then
    # The number of the process belonged to others before.
    print_info "Tue 2026-12-22 08:00:00" /usr/bin/virtual-commando
    echo
    print_info "Thu 2026-12-24 10:00:01" /usr/bin/something-else
    echo
    print_info "$crashed" /usr/bin/virtual-commando
    exit
fi

[ -n "$has_program" ] && [ -n "$has_boot" ] || exit 9
print_info "$crashed" /usr/bin/virtual-commando >&2
case $pid in
    4002)
        echo "Cannot access \"$file\": No such file or directory" >&2
        exit 1
        ;;
    4004)
        # Stops in the middle.
        head -c 1000000 /dev/zero
        exec sleep 60
        ;;
    4006)
        head -c 1000000 /dev/zero
        echo "Failed to decompress $file: Bad message" >&2
        exit 1
        ;;
    4008) exec cat /dev/urandom ;;
    *)
        head -c 1000000 /dev/zero
        echo "the end"
        ;;
esac
