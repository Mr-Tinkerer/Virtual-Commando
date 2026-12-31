from base import *

APP = "Virtual Commando"

VMS_SYS = [
    # name, os, state, subtitle, folder
    ("win11-dev", "win", "running", "Running · 23% CPU", "Work"),
    ("fedora-43-ws", "fedora", "running", "Running · 8% CPU", "Work"),
    ("ubuntu-srv", "ubuntu", "off", "Shut off", "Work"),
    ("debian-13", "debian", "saved", "Suspended", "Lab"),
    ("arch-test", "arch", "paused", "Paused", "Lab"),
    ("legacy-app", "name:legacy-app", "off", "Shut off", None),
]

RENAMING = {"on": False}
GEAR = '<span style="display:inline-flex;color:var(--accent-text)">' + ic("emblem-system", 16) + '</span>'

def vm_row(name, os_, state, sub, indent="indent1", sel=False, spark_seed=None):
    right = ""
    if RENAMING["on"] and name == "fedora-43-ws":
        return (f'<div class="srow tall {indent}"><span style="opacity:.4;display:flex">{oslogo(os_, 24)}</span>'
                f'<span class="sname" style="opacity:.5">fedora-dev<span class="s2">Renaming…</span></span>{GEAR}</div>')
    if state == "running":
        right = spark(38, 16, series(spark_seed or name, 24, 0.35, 0.3), "var(--success)", stroke=1.3)
    else:
        right = dot(state)
    return (f'<div class="srow tall {indent} {"sel" if sel else ""}">{oslogo(os_, 24)}'
            f'<span class="sname">{name}<span class="s2">{sub}</span></span>{right}</div>')

def _guides(vert, elbow=None, half_last=None, top_from=None):
    """vert: x positions of full-height dotted lines; elbow: (x0,x1) horizontal at mid;
    half_last: x of a line that stops at the middle (last child); top_from: x of a line starting at mid (parent row)."""
    out = ""
    for x in vert:
        out += f'<i class="tg v" style="left:{x}px;top:0;bottom:0"></i>'
    if half_last is not None:
        out += f'<i class="tg v" style="left:{half_last}px;top:0;height:50%"></i>'
    if top_from is not None:
        out += f'<i class="tg v" style="left:{top_from}px;top:calc(50% + 9px);bottom:0"></i>'
    if elbow:
        out += f'<i class="tg h" style="left:{elbow[0]}px;width:{elbow[1]-elbow[0]}px;top:50%"></i>'
    return out

def _g(row_html, guides):
    i = row_html.index(">") + 1
    return row_html[:i] + guides + row_html[i:]

def sidebar(sel="home", collapsed_remote=True, jobs=True, empty=False):
    L1, L2 = 15, 29
    h = f'''<div class="headerbar">{btn(icon="list-add", cls="flat", dd=True)}<span class="htitle">{APP}</span><span class="spacer"></span>{btn(icon="open-menu", cls="flat")}</div>
    <div style="padding:4px 12px 8px">{entry(placeholder="Search VMs, networks, storage", icon="system-search", style="width:100%")}</div>
    <div class="side-scroll">
      <div class="srow {"sel" if sel=="home" else ""}">{ic("go-home")}<span class="sname">Home</span></div>'''
    _cs = "background:var(--sel);border-radius:7px;" if sel == "conn" else ""
    h += _g(f'<div class="ssection" style="position:relative;{_cs}">{ic("pan-down",14,"dim")}{ic("computer",16)}<span>This Computer</span><span class="lbl caption" style="font-weight:400;margin-left:auto">system</span>{dot("running")}</div>',
            f'<i class="tg v" style="left:{L1}px;top:calc(50% + 12px);bottom:0"></i>')
    vms = [] if empty else VMS_SYS
    if empty:
        h += _g('<div class="srow indent1 dim" style="font-size:13.5px">No virtual machines</div>', _guides([L1]))
    def folder(name):
        return _g(f'<div class="srow indent1" style="height:30px">{ic("pan-down",14,"dim")}{ic("folder",16,"dim")}<span class="sname" style="font-size:13.5px;opacity:.75">{name}</span></div>',
                  _guides([L1], (L1, 21), top_from=L2))
    for fname in ([] if empty else ["Work", "Lab"]):
        h += folder(fname)
        kids = [v for v in vms if v[4] == fname]
        for i, (n, o, st, sub, f) in enumerate(kids):
            last = i == len(kids) - 1
            h += _g(vm_row(n, o, st, sub, "indent2", sel == n),
                    _guides([L1] + ([] if last else [L2]), (L2, 37), half_last=L2 if last else None))
    for n, o, st, sub, f in vms:
        if f is None:
            h += _g(vm_row(n, o, st, sub, "indent1", sel == n), _guides([L1], (L1, 21)))
    h += _g(f'<div class="srow indent1 {"sel" if sel=="networks" else ""}">{ic("network-workgroup")}<span class="sname">Networks</span><span class="dim caption">{1 if empty else 4}</span></div>', _guides([L1], (L1, 21)))
    h += _g(f'<div class="srow indent1 {"sel" if sel=="storage" else ""}">{ic("drive-multidisk")}<span class="sname">Storage</span><span class="dim caption">{1 if empty else 3}</span></div>', _guides([], (L1, 21), half_last=L1))
    h += f'''
      <div class="ssection" style="{"background:var(--sel);border-radius:7px" if sel=="conn_user" else ""}">{ic("pan-end",14,"dim")}{ic("avatar-default",16)}<span>User VMs</span><span class="lbl caption" style="font-weight:400;margin-left:auto">session</span>{dot("running")}</div>
      {"" if empty else f'<div class="ssection">{ic("pan-end",14,"dim")}{ic("network-server",16)}<span>homelab</span><span class="lbl caption" style="font-weight:400;margin-left:auto">ssh</span>{dot("running")}</div>'}
    </div>'''
    if jobs and not empty:
        h += f'''<div style="margin:0 10px 10px;padding:10px 12px;border-radius:10px;background:var(--sel);font-size:13px">
          <div style="display:flex;align-items:center;gap:8px;margin-bottom:7px">{ic("emblem-synchronizing",14)}<b>{"Renaming fedora-43-ws" if RENAMING["on"] else "Exporting ubuntu-srv"}</b><span class="dim" style="margin-left:auto">{"55%" if RENAMING["on"] else "62%"}</span></div>
          {levelbar(0.55 if RENAMING["on"] else 0.62)}<div class="dim caption" style="margin-top:6px">{"Step 4 of 6 · 1 more job" if RENAMING["on"] else "OVA · 2 min left · 1 more job"}</div></div>'''
    return f'<div class="sidebar">{h}</div>'

def tabs(active="home", extra=None):
    t = [("home", None, None), ("win11-dev", "win", "running"), ("fedora-43-ws", "fedora", "running")]
    if extra:
        t.append(extra)
    out = '<div class="tabbar">'
    for name, os_, st in t:
        a = "active" if name == active else ""
        if name == "home":
            out += f'<div class="tab pinned {a}">{ic("go-home")}</div>'
        else:
            if RENAMING["on"] and name == "fedora-43-ws":
                out += (f'<div class="tab {a}"><span style="opacity:.4;display:flex">{oslogo(os_,16)}</span><span class="tname" style="opacity:.5">fedora-dev</span>'
                        f'{GEAR}{ic("window-close",14,"tclose")}</div>')
                continue
            out += (f'<div class="tab {a}">{oslogo(os_,16)}<span class="tname">{name}</span>'
                    f'{dot(st)}{ic("window-close",14,"tclose")}</div>')
    out += "</div>"
    return out

def vm_header(view="Console", running=True, extra_left=""):
    power = linked(btn(icon="media-playback-pause" if running else "media-playback-start", cls="", style=""),
                   btn(icon="system-shutdown", dd=True))
    views = "".join(f'<span class="v {"on" if v==view else ""}">{ic(i)}{v}</span>' for v, i in
                    [("Console", "video-display"), ("Details", "dialog-information"), ("Snapshots", "camera-photo")])
    return f'''<div class="headerbar">{power}{btn(icon="camera-photo", cls="flat")}{btn(icon="document-revert", cls="flat")}{extra_left}
      <span class="spacer"></span><span class="vswitch">{views}</span><span class="spacer"></span>
      {btn(icon="input-keyboard", cls="flat", dd=True)}{btn(icon="media-removable", cls="flat")}{btn(icon="view-fullscreen", cls="flat")}
      {btn(icon="preferences-system", cls="flat")}{btn(icon="view-more", cls="flat")}{window_controls()}</div>'''

def shell(side, main, dark=False, overlay="", w=1440, h=900):
    return page(f'<div class="window">{side}<div class="main">{main}</div></div>{overlay}', w, h, dark)

# ------------------------------------------------------------------ 01 home
def vm_card(n, o, s, g, sub):
    cards = ''
    if RENAMING["on"] and n == "fedora-43-ws":
        return (f'<div class="card" style="overflow:hidden;position:relative">'
                f'<div style="position:relative">{screen("", 252, 141.75, 0)}'
                f'<span style="position:absolute;left:50%;top:50%;transform:translate(-50%,-50%);width:52px;height:52px;border-radius:50%;background:rgba(0,0,0,.55);color:#fff;display:flex;align-items:center;justify-content:center">{ic("emblem-system",26)}</span>'
                f'<span style="position:absolute;left:8px;top:8px">{pill("Renaming…","solid")}</span></div>'
                f'<div style="padding:10px 12px 12px;display:flex;gap:10px;align-items:center;opacity:.5">{oslogo(o,28)}'
                f'<div style="flex:1;min-width:0"><div class="heading">fedora-dev</div><div class="caption" style="font-size:12.5px">was fedora-43-ws</div></div></div></div>')
    stl = {"running": ("Running", "running"), "saved": ("Suspended", "saved"), "off": ("Shut off", ""), "paused": ("Paused", "paused")}
    if True:
        lab, k = stl[s]
        dim = "filter:grayscale(.85) brightness(.6);" if s in ("off",) else ("filter:saturate(.5) brightness(.8);" if s in ("saved", "paused") else "")
        overlay_icon = ""
        if s != "running":
            overlay_icon = f'<span style="position:absolute;left:50%;top:50%;transform:translate(-50%,-50%);width:52px;height:52px;border-radius:50%;background:rgba(0,0,0,.55);color:#fff;display:flex;align-items:center;justify-content:center">{ic("media-playback-start",22)}</span>'
        cards += (f'<div class="card" style="overflow:hidden">'
                  f'<div style="position:relative">{screen(g, 252, 141.75, 0, dim)}{overlay_icon}<span style="position:absolute;left:8px;top:8px">{pill(lab,k+" solid")}</span></div>'
                  f'<div style="padding:10px 12px 12px;display:flex;gap:10px;align-items:center">{oslogo(o,28)}'
                  f'<div style="flex:1;min-width:0"><div class="heading" style="white-space:nowrap">{n}</div>'
                  f'<div class="dim caption" style="font-size:12.5px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis">{sub}</div></div>'
                  f'</div></div>')
    return cards

def home(dark=False, empty=False):
    hdr = f'<div class="headerbar"><span class="htitle">Home</span><span class="spacer"></span>{btn(icon="view-more", cls="flat")}{window_controls()}</div>'
    tiles = ""
    for icn, t, s, k in [("list-add", "Create a Virtual Machine", "From an ISO, cloud image, network install or existing disk", "Ctrl+N"),
                         ("document-open", "Import a VM", "OVA, OVF, VMware .vmx, disk images or a native bundle", "Ctrl+O"),
                         ("network-server", "Connect to a Host", "Manage VMs on another machine over SSH", "")]:
        tiles += (f'<div class="card" style="flex:1;padding:18px;display:flex;gap:14px;align-items:flex-start">'
                  f'<span style="width:44px;height:44px;border-radius:12px;background:var(--accent-weak);color:var(--accent-text);display:flex;align-items:center;justify-content:center;flex:none">{ic(icn,22)}</span>'
                  f'<div><div class="heading">{t}</div><div class="dim caption" style="margin-top:3px;font-size:13px">{s}</div>'
                  f'{f"<div style=margin-top:8px><span class=kbd>{k}</span></div>" if k else ""}</div></div>')
    cards = ""
    data = [("win11-dev", "win", "running", "win11", "4 vCPU · 8 GiB · Windows 11 Pro"),
            ("fedora-43-ws", "fedora", "running", "gnome", "4 vCPU · 8 GiB · Fedora 43"),
            ("debian-13", "debian", "saved", "debian", "2 vCPU · 4 GiB · Debian 13"),
            ("ubuntu-srv", "ubuntu", "off", "text", "2 vCPU · 2 GiB · Ubuntu 24.04 LTS"),
            ("arch-test", "arch", "paused", "arch", "2 vCPU · 4 GiB · Arch Linux"),
            ("legacy-app", "name:legacy-app", "off", "", "2 vCPU · 4 GiB · OS not detected")]
    cards = "".join(vm_card(*d) for d in data)
    host = f'''<div class="card" style="padding:16px 18px">
       <div style="display:flex;align-items:center;gap:10px;margin-bottom:14px">{ic("computer",20)}<span class="heading">This Computer</span><span class="dim caption" style="margin-left:auto">qemu:///system</span></div>
       {"".join(f'<div style="margin-bottom:12px"><div style="display:flex;font-size:13px;margin-bottom:5px"><span>{a}</span><span class="dim" style="margin-left:auto">{b}</span></div>{levelbar(c, kind=d)}</div>' for a,b,c,d in [("CPU","23% of 16 threads",.23,""),("Memory","22.4 of 64 GiB",.35,""),("Storage · default","612 of 1000 GiB",.61,"warn")])}
       <div style="display:flex;gap:16px;font-size:13px;margin-top:4px" class="dim"><span>2 running · 2 idle · 2 off</span><span style="margin-left:auto">KVM ✓</span></div>
     </div>'''
    activity = f'''<div class="card" style="padding:6px 0">
       {"".join(f'<div style="display:flex;gap:10px;align-items:center;padding:8px 16px;font-size:13px">{ic(i,16,"dim")}<span style="flex:1">{t}</span><span class="dim">{w}</span></div>' for i,t,w in [("media-playback-start","win11-dev started","21:02"),("camera-photo","Snapshot “Drivers installed” taken on win11-dev","20:47"),("document-save","debian-13 suspended to disk","19:30"),("dialog-warning","Storage pool “default” is 61% full","18:05"),("emblem-ok","Backup of fedora-43-ws finished","17:12")])}
     </div>'''
    body = f'''<div style="flex:1;overflow:hidden;padding:28px 36px;background:var(--window-bg)">
      <div style="display:flex;gap:28px">
        <div style="flex:1;min-width:0">
          <div style="display:flex;align-items:center;margin-bottom:12px"><span class="heading">Virtual Machines</span><span class="spacer"></span>
            <span class="toggle-group"><span class="on">{ic("view-grid")}</span><span>{ic("view-list")}</span></span></div>
          <div style="display:grid;grid-template-columns:repeat(3,1fr);gap:16px">{cards}</div>
        </div>
        <div style="width:300px;flex:none">
          <div class="heading" style="margin-bottom:12px;height:34px;display:flex;align-items:center">Host</div>{host}
          <div class="heading" style="margin:22px 0 12px">Recent Activity</div>{activity}
        </div>
      </div></div>'''
    if empty:
        body = f'''<div style="flex:1;overflow:hidden;background:var(--window-bg);display:flex;flex-direction:column;align-items:center;justify-content:center;padding-bottom:40px">
          <div style="width:112px;height:112px;border-radius:50%;background:var(--btn);display:flex;align-items:center;justify-content:center;opacity:.8">{ic("computer",56,"dim")}</div>
          <div class="title-1" style="margin-top:22px">No Virtual Machines Yet</div>
          <div class="dim" style="margin:8px 0 30px;font-size:15px">Create one, import an existing VM, or connect to another host</div>
          <div style="display:flex;gap:16px;width:960px">{tiles}</div>
          <div class="dim caption" style="margin-top:22px;font-size:13px">You can also drop an .iso, .ova, .vmx or disk image anywhere on this window.</div>
        </div>'''
        return shell(sidebar("home", empty=True), hdr + '<div class="tabbar"><div class="tab pinned active">' + ic("go-home") + '</div></div>' + body, dark)
    return shell(sidebar("home"), hdr + tabs("home") + body, dark)

def connection_view(dark=False):
    hdr = f'''<div class="headerbar">{btn("New VM", "list-add")}<span class="htitle">This Computer<span class="sub">qemu:///system · 6 VMs · 2 running</span></span><span class="spacer"></span>
      <span class="toggle-group"><span class="on">{ic("view-grid")}</span><span>{ic("view-list")}</span></span>{btn(icon="view-more", cls="flat")}{window_controls()}</div>'''
    allvm = {"win11-dev": ("win", "running", "win11", "4 vCPU · 8 GiB · Windows 11 Pro"),
             "fedora-43-ws": ("fedora", "running", "gnome", "4 vCPU · 8 GiB · Fedora 43"),
             "ubuntu-srv": ("ubuntu", "off", "text", "2 vCPU · 2 GiB · Ubuntu 24.04 LTS"),
             "debian-13": ("debian", "saved", "debian", "2 vCPU · 4 GiB · Debian 13"),
             "arch-test": ("arch", "paused", "arch", "2 vCPU · 4 GiB · Arch Linux"),
             "legacy-app": ("name:legacy-app", "off", "", "2 vCPU · 4 GiB · OS not detected")}
    groups = [("Work", ["win11-dev", "fedora-43-ws", "ubuntu-srv"]), ("Lab", ["debian-13", "arch-test"]), ("Not in a folder", ["legacy-app"])]
    g = ""
    for name, vms in groups:
        icon = ic("folder", 16, "dim") if name != "Not in a folder" else ""
        g += (f'<div style="display:flex;align-items:center;gap:8px;margin:0 0 12px">{ic("pan-down",14,"dim")}{icon}<span class="heading">{name}</span>'
              f'<span class="dim caption">{len(vms)}</span><span style="flex:1;height:1px;background:var(--border);margin-left:8px"></span></div>'
              f'<div style="display:grid;grid-template-columns:repeat(3,1fr);gap:16px;margin-bottom:26px">'
              + "".join(vm_card(v, *allvm[v]) for v in vms) + '</div>')
    host = f'''<div class="card" style="padding:16px 18px">
       {"".join(f'<div style="margin-bottom:12px"><div style="display:flex;font-size:13px;margin-bottom:5px"><span>{a}</span><span class="dim" style="margin-left:auto">{b}</span></div>{levelbar(c, kind=d)}</div>' for a,b,c,d in [("CPU","23% of 16 threads",.23,""),("Memory","22.4 of 64 GiB",.35,""),("Storage · default","612 of 1000 GiB",.61,"warn")])}
       <div style="display:flex;gap:16px;font-size:13px;margin-top:4px" class="dim"><span>libvirt 12.1 · QEMU 10.2</span><span style="margin-left:auto">KVM ✓</span></div></div>'''
    activity = f'''<div class="card" style="padding:6px 0">
       {"".join(f'<div style="display:flex;gap:10px;align-items:center;padding:8px 16px;font-size:13px">{ic(i,16,"dim")}<span style="flex:1">{t}</span><span class="dim">{w}</span></div>' for i,t,w in [("media-playback-start","win11-dev started","21:02"),("camera-photo","Snapshot taken on win11-dev","20:47"),("document-save","debian-13 suspended to disk","19:30")])}</div>'''
    body = f'''<div style="flex:1;display:flex;min-height:0;background:var(--window-bg)">
      <div style="flex:1;min-width:0;position:relative;overflow:hidden">
        <div style="padding:24px 36px 0">{g}</div>
      </div>
      <div style="width:300px;flex:none;padding:24px 28px 0 0">
        <div class="heading" style="margin-bottom:12px">Host</div>{host}
        <div class="heading" style="margin:22px 0 12px">Recent Activity</div>{activity}
      </div></div>'''
    return shell(sidebar("conn"), hdr + net_tabs("This Computer", "computer") + body, dark)

def connection_empty(dark=False):
    hdr = f'''<div class="headerbar">{btn("New VM", "list-add")}<span class="htitle">User VMs<span class="sub">qemu:///session · no VMs</span></span><span class="spacer"></span>{btn(icon="view-more", cls="flat")}{window_controls()}</div>'''
    tiles = ""
    for icn, t, sub, k in [("list-add", "Create a Virtual Machine", "On User VMs, from an ISO, cloud image or existing disk", "Ctrl+N"),
                           ("document-open", "Import a VM", "Into User VMs, from OVA, OVF, VMware .vmx, disk images or a native bundle", "Ctrl+O")]:
        tiles += (f'<div class="card" style="flex:1;padding:18px;display:flex;gap:14px;align-items:flex-start">'
                  f'<span style="width:44px;height:44px;border-radius:12px;background:var(--accent-weak);color:var(--accent-text);display:flex;align-items:center;justify-content:center;flex:none">{ic(icn,22)}</span>'
                  f'<div><div class="heading">{t}</div><div class="dim caption" style="margin-top:3px;font-size:13px">{sub}</div>'
                  f'<div style="margin-top:8px"><span class="kbd">{k}</span></div></div></div>')
    body = f'''<div style="flex:1;overflow:hidden;background:var(--window-bg);display:flex;flex-direction:column;align-items:center;justify-content:center;padding-bottom:40px">
      <div style="width:112px;height:112px;border-radius:50%;background:var(--btn);display:flex;align-items:center;justify-content:center;opacity:.8">{ic("avatar-default",56,"dim")}</div>
      <div class="title-1" style="margin-top:22px">User VMs</div>
      <div class="dim mono" style="margin-top:6px">qemu:///session</div>
      <div style="margin:14px 0 30px;font-size:15px" class="dim">No virtual machines on this connection yet</div>
      <div style="display:flex;gap:16px;width:680px">{tiles}</div>
      <div class="dim caption" style="margin-top:22px;font-size:13px">User VMs run as your user without a password prompt, but can't use bridged networking.</div>
    </div>'''
    return shell(sidebar("conn_user"), hdr + net_tabs("User VMs", "avatar-default") + body, dark)

# ------------------------------------------------------------------ 02 console
def console(dark=False):
    w = 1120 - 290 + 0  # placeholder
    area_w, area_h = 1400 - 290 - 40, 852 - 47 - 42 - 32
    sw = area_w - 40
    sh = sw * 9 / 16
    if sh > area_h - 30:
        sh = area_h - 30; sw = sh * 16 / 9
    body = f'''<div style="flex:1;background:#101012;display:flex;align-items:center;justify-content:center;position:relative">
        {screen("win11", sw, sh, 0, "box-shadow:0 0 0 1px rgba(255,255,255,.06)")}
      </div>
      <div class="statusbar"><span class="dim">{ic("input-mouse",14)} Click inside or press <span class="kbd">Ctrl</span><span class="kbd">G</span> to capture input · release with <span class="kbd">Ctrl</span><span class="kbd">Alt</span></span>
        <span class="spacer"></span>
        <span class="dim">1920×1080 · resize with window</span>
        <span style="display:flex;gap:12px;align-items:center">{ic("drive-harddisk",15)}{ic("media-optical",15,"dim")}{ic("network-wired",15)}{ic("media-removable",15,"dim")}{ic("audio-speakers",15)}
        <span style="color:var(--success-text);display:flex;gap:5px;align-items:center;font-weight:600">{ic("emblem-ok",14)}Guest agent</span></span></div>'''
    return shell(sidebar("win11-dev"), vm_header("Console") + tabs("win11-dev") + body, dark)

# ------------------------------------------------------------------ 03 details
def details(dark=False):
    graphs = ""
    for t, val, sub, seed, col, s2 in [("CPU", "8%", "4 vCPUs · host-passthrough", "c", "var(--accent)", None),
                                       ("Memory", "5.1 GiB", "of 8 GiB · balloon active", "m", "#9141ac", None),
                                       ("Disk I/O", "12 MB/s", "<span style=color:#26a269>━</span> read  <span style=color:#1c71d8>━</span> write", "d", "#26a269", "d2"),
                                       ("Network", "1.4 Mb/s", "<span style=color:#e66100>━</span> in  <span style=color:#813d9c>━</span> out", "n", "#e66100", "n2")]:
        d2 = series(s2, 60, 0.15, 0.12) if s2 else None
        graphs += (f'<div class="card" style="padding:14px 16px">'
                   f'<div style="display:flex;align-items:baseline;gap:8px"><span class="heading">{t}</span><span class="spacer"></span><span class="title-4" style="font-variant-numeric:tabular-nums">{val}</span></div>'
                   f'<div class="dim caption" style="margin:2px 0 10px">{sub}</div>'
                   f'{spark(277, 70, series(seed, 60, 0.35 if seed!="m" else 0.62, 0.25 if seed!="m" else 0.05), col, data2=d2, color2="#813d9c" if s2=="n2" else "#1c71d8")}</div>')
    hw = [("Processor", "4 vCPUs · host-passthrough", "applications-engineering"),
          ("Memory", "8 GiB (max 12 GiB)", "media-flash"),
          ("Hard disk", "64 GiB · VirtIO · qcow2", "drive-harddisk"),
          ("CD/DVD", "Empty · SATA", "media-optical"),
          ("Network", "NAT · default · virtio", "network-wired"),
          ("Display", "Local console · virtio-gpu 3D", "video-display"),
          ("TPM", "2.0 · emulated (CRB)", "channel-secure"),
          ("Shared folder", "~/Projects · virtiofs", "folder-remote")]
    hwrows = [row(t, s, ic(i, 18), "") for t, s, i in hw]
    left = f'''<div style="width:380px;flex:none">
      <div style="position:relative;border-radius:12px;overflow:hidden;box-shadow:0 2px 8px rgba(0,0,0,.2)">{screen("gnome", 380, 213.75)}
        <span class="osd" style="position:absolute;right:10px;bottom:10px;padding:6px 12px;font-size:12.5px;font-weight:700;display:flex;gap:6px;align-items:center">{ic("video-display",14)}Open Console</span></div>
      <div style="display:flex;gap:6px;margin:14px 0 18px;flex-wrap:wrap">{pill("Running · 2 h 14 min","running")}{pill("Autostart")}{pill("UEFI · Secure Boot")}{pill("dev")}</div>
      {group("", [row("fedora-43-ws", "Name", ic("insert-text",18), btn("Rename", cls="small flat hl")),
                  row("Fedora Linux 43", "Operating system · Workstation", oslogo("fedora",28), btn("Change Icon", cls="small flat hl")),
                  row("192.168.122.48", "IP address · from guest agent · +1 IPv6", ic("network-wired",18), btn(icon="edit-copy", cls="flat small")),
                  row("Connected", "Guest agent · spice-vdagent", ic("emblem-ok",18,"",'color:var(--success)')),
                  row("Drivers installed → current", "Current snapshot", ic("camera-photo",18), btn("Manage", cls="small"))])}
      {group("Notes", [f'<div style="padding:12px 14px;font-size:13.5px;line-height:1.45">Dev box for the Rust UI work. Shares ~/Projects with the host. Do not upgrade to Fedora 44 until gtk4-rs 0.11 lands.</div>'], suffix=btn(icon="document-edit", cls="flat small"))}
    </div>'''
    mid = f'''<div style="flex:1;min-width:0">
      {group("Hardware", hwrows, suffix=btn("Edit Hardware…", "preferences-system", cls="small"))}
    </div>'''
    right = f'<div style="flex:1;min-width:0"><div class="ghead"><div class="gtitle">Performance</div><div class="dim caption">last 60 s</div></div><div style="display:flex;flex-direction:column;gap:12px">{graphs}</div></div>'
    body = f'<div style="flex:1;overflow:hidden;padding:24px 28px;display:flex;gap:28px;background:var(--window-bg)">{left}{mid}{right}</div>'
    return shell(sidebar("fedora-43-ws"), vm_header("Details") + tabs("fedora-43-ws") + body, dark)

# ------------------------------------------------------------------ dialogs on top of home
def with_dialog(dlg_html, x, y, w, h, dark=False, base=None):
    base = base or home
    html = base(dark)
    ov = f'<div class="dialog-scrim"></div><div class="dialog" style="left:{x}px;top:{y}px;width:{w}px;height:{h}px">{dlg_html}</div>'
    return html.replace("</body>", ov + "</body>")

def steps(cur):
    names = ["Install source", "Operating system", "Resources", "Summary"]
    out = '<div style="display:flex;align-items:center;gap:10px;justify-content:center;padding:4px 0 18px">'
    for i, n in enumerate(names):
        st = "on" if i == cur else ("done" if i < cur else "")
        circle_bg = "var(--accent)" if st else "var(--btn)"
        circle_fg = "#fff" if st else "inherit"
        inner = ic("object-select", 14) if st == "done" else str(i + 1)
        out += (f'<span style="display:flex;align-items:center;gap:8px;{"font-weight:700" if st=="on" else "opacity:.7"}">'
                f'<span style="width:24px;height:24px;border-radius:50%;background:{circle_bg};color:{circle_fg};display:flex;align-items:center;justify-content:center;font-size:12.5px;font-weight:700">{inner}</span>{n}</span>')
        if i < 3:
            out += '<span style="width:36px;height:2px;background:var(--border);border-radius:1px"></span>'
    return out + "</div>"

def wizard_source(dark=False):
    opts = [("media-optical", "Local install media", "ISO image on this computer", True),
            ("folder-download", "Download an operating system", "Fedora, Ubuntu, Debian, openSUSE and more", False),
            ("weather-overcast", "Cloud image", "Ready-made disk image with cloud-init setup", False),
            ("drive-harddisk", "Existing disk image", "qcow2, raw, vmdk, vdi or vhdx", False),
            ("network-server", "Network install", "HTTP/FTP install tree or PXE boot", False)]
    rows = []
    for icn, t, s, on in opts:
        rows.append(row(t, s, f'<span style="display:flex;gap:14px;align-items:center">{radio(on)}{ic(icn,22)}</span>', "", "sel" if on else ""))
    iso = f'''<div class="card" style="padding:14px 16px;margin-top:18px">
      <div class="dim caption" style="margin-bottom:8px;font-weight:700">ISO IMAGE</div>
      <div style="display:flex;gap:8px">{entry("~/Downloads/Fedora-Workstation-Live-x86_64-43-1.6.iso", style="flex:1", cls="focus")}{btn("Browse…")}</div>
      <div style="display:flex;gap:12px;align-items:center;margin-top:12px;padding:10px 12px;border-radius:10px;background:var(--accent-weak)">
        {oslogo("fedora",32)}<div style="flex:1"><div class="heading">Detected: Fedora Workstation 43</div>
        <div class="caption dim" style="font-size:13px">Recommended: 2 vCPUs · 4 GiB memory · 20 GiB disk · UEFI</div></div>{btn("Change", cls="small flat")}</div>
    </div>'''
    dlg = f'''<div class="headerbar">{btn("Cancel")}<span class="htitle">New Virtual Machine<span class="sub">on This Computer (system)</span></span><span class="spacer"></span>{btn("Next", cls="suggested")}</div>
      <div style="flex:1;padding:8px 36px 24px;overflow:hidden">{steps(0)}
        <div class="title-4" style="margin-bottom:12px">How do you want to install the guest?</div>
        <div class="boxed">{"".join(rows)}</div>{iso}
      </div>
'''
    return with_dialog(dlg, 330, 60, 780, 780, dark)

def wizard_resources(dark=False):
    rows1 = [row("Name", "", "", entry("win11-dev", style="width:280px")),
             row("Processors", "Host has 16 threads", "", spin(4, "vCPUs")),
             row("Memory", "Recommended for Windows 11: 4 GiB or more", "",
                 f'<span style="display:flex;align-items:center;gap:12px"><span style="width:200px;position:relative;height:20px;display:inline-block"><span class="level" style="width:200px;position:absolute;top:6px;height:6px"><i style="width:33%"></i></span><span style="position:absolute;left:58px;top:0;width:20px;height:20px;border-radius:50%;background:#fff;box-shadow:0 1px 3px rgba(0,0,0,.35)"></span></span>{spin(8, "GiB")}</span>'),
             row("Disk", "New qcow2 volume, thin-provisioned", "", spin(128, "GiB")),
             row("Storage pool", "612 GiB free", "", dropdown("default")),]
    rows2 = [row("Network", "", "", f'<span class="toggle-group"><span class="on">NAT</span><span>Bridged</span><span>Host-only</span><span>Custom</span></span>'),
             row("Firmware", "Secure Boot keys enrolled", "", dropdown("UEFI + Secure Boot")),
             row("TPM 2.0", "Required by Windows 11", "", switch(True)),
             row("Install VirtIO drivers automatically", "Attaches virtio-win.iso and loads storage + network drivers during Setup", "", switch(True))]
    rows3 = [row("Customize hardware before install", "Opens the full hardware editor before first boot", "", switch(False))]
    dlg = f'''<div class="headerbar">{btn("Back")}<span class="htitle">New Virtual Machine<span class="sub">on This Computer (system)</span></span><span class="spacer"></span>{btn("Next", cls="suggested")}</div>
      <div style="flex:1;padding:8px 36px 20px;overflow:hidden">{steps(2)}
        <div style="display:flex;gap:12px;align-items:center;margin-bottom:16px">{oslogo("win",36)}<div><div class="title-4">Windows 11 Pro 25H2</div><div class="dim caption" style="font-size:13px">Win11_25H2_English_x64.iso · detected by libosinfo</div></div></div>
        {group("", rows1)}{group("", rows2)}{group("", rows3)}
      </div>'''
    return with_dialog(dlg, 330, 40, 780, 820, dark)

def wizard_os(dark=False):
    det = f'''<div class="card" style="padding:14px 16px;display:flex;gap:14px;align-items:center;margin-bottom:22px">
        {oslogo("win",40)}<div style="flex:1"><div class="title-4">Windows 11 Pro 25H2</div>
        <div class="dim" style="font-size:13px">Detected from Win11_25H2_English_x64.iso by libosinfo · x86_64</div></div>{dropdown("Windows 11", "")}</div>'''
    acct = [row("Install automatically", "Answers Windows Setup for you, so the install needs no clicks", "", switch(True)),
            row("User name", "", "", entry("dev", style="width:240px")),
            row("Password", "Leave empty for no password", "", entry("••••••••••", style="width:240px")),
            row("Computer name", "Defaults to the VM name", "", entry("win11-dev", style="width:240px"))]
    region = [row("Language", "", "", dropdown("English (United States)")),
              row("Keyboard layout", "Taken from this computer", "", dropdown("US")),
              row("Time zone", "Taken from this computer", "", dropdown("Europe/London")),
              row("Product key", "Optional · Windows runs unactivated without one", "", entry(placeholder="XXXXX-XXXXX-XXXXX-XXXXX-XXXXX", style="width:300px"))]
    dlg = f'''<div class="headerbar">{btn("Back")}<span class="htitle">New Virtual Machine<span class="sub">on This Computer (system)</span></span><span class="spacer"></span>{btn("Next", cls="suggested")}</div>
      <div style="flex:1;padding:8px 36px 20px;overflow:hidden">{steps(1)}{det}
        {group("Account", acct)}{group("Region", region)}
      </div>'''
    return with_dialog(dlg, 330, 40, 780, 820, dark)

def wizard_os_linux(dark=False, supported=False):
    if supported:
        logo, title, sub, dd = "ubuntu", "Ubuntu Server 24.04.3 LTS", "Detected from ubuntu-24.04.3-live-server-amd64.iso by libosinfo · x86_64 · uses autoinstall", "Ubuntu 24.04"
    else:
        logo, title, sub, dd = "fedora", "Fedora Workstation 43", "Detected from Fedora-Workstation-Live-x86_64-43-1.6.iso by libosinfo · x86_64", "Fedora 43"
    det = f'''<div class="card" style="padding:14px 16px;display:flex;gap:14px;align-items:center;margin-bottom:22px">
        {oslogo(logo,40)}<div style="flex:1;min-width:0"><div class="title-4">{title}</div>
        <div class="dim" style="font-size:13px">{sub}</div></div>{dropdown(dd)}</div>'''
    fields = [row("User name", "", "", entry("dev", style="width:240px")),
              row("Password", "Also used for sudo", "", entry("••••••••••", style="width:240px")),
              row("Hostname", "Defaults to the VM name", "", entry("ubuntu-srv" if supported else "fedora-43-ws", style="width:240px")),
              row("SSH public key", "Added to the user’s authorized_keys", "", entry("~/.ssh/id_ed25519.pub", style="width:240px") + btn("Browse…", cls="small")),
              row("Time zone and keyboard", "Taken from this computer", "", '<span class="dim">Europe/London · us</span>')]
    if supported:
        top = row("Install automatically", "Answers the installer for you and installs qemu-guest-agent", "", switch(True))
        acct = group("Unattended Install", [top] + fields)
        note = ""
    else:
        top = row("Install automatically", "Not available for this ISO", "", switch(False))
        acct = (f'<div class="pgroup"><div class="ghead"><div><div class="gtitle">Unattended Install</div></div></div>'
                f'<div class="boxed" style="opacity:.45;pointer-events:none">{top}{"".join(fields)}</div></div>')
        note = (f'<div style="display:flex;gap:12px;align-items:flex-start;padding:12px 14px;border-radius:10px;background:var(--accent-weak);margin:-8px 0 18px">'
                f'{ic("dialog-information",18,"","margin-top:1px")}<div style="font-size:13.5px;line-height:1.45">Live ISOs don’t support unattended installs, so you’ll go through the Fedora installer yourself in the console. '
                f'For a hands-off install, use the Fedora Server or Everything ISO, or pick “Cloud image” on step 1.</div></div>')
    dlg = f'''<div class="headerbar">{btn("Back")}<span class="htitle">New Virtual Machine<span class="sub">on This Computer (system)</span></span><span class="spacer"></span>{btn("Next", cls="suggested")}</div>
      <div style="flex:1;padding:8px 36px 20px;overflow:hidden">{steps(1)}{det}{note}{acct}</div>'''
    return with_dialog(dlg, 330, 40, 780, 820, dark)

def wizard_summary(dark=False):
    def sec(title, rows_):
        return group(title, [row(a, b, "", "") for a, b in rows_], suffix=btn("Edit", cls="small flat hl"))
    body = (sec("Operating System", [("Windows 11 Pro 25H2", "Win11_25H2_English_x64.iso"), ("Unattended install", "User dev · en-US · Europe/London · VirtIO drivers loaded during Setup")]) +
            sec("Resources", [("win11-dev", "4 vCPUs · 8 GiB memory · 128 GiB disk in pool “default” (thin)")]) +
            sec("Devices", [("UEFI + Secure Boot · TPM 2.0 (emulated)", "Firmware and security"), ("NAT · default network · virtio", "Network"), ("Compatible console (SPICE) · virtio-gpu", "Display")]) +
            group("", [row("Customize hardware before install", "Opens the full hardware editor before first boot", "", switch(False))]))
    dlg = f'''<div class="headerbar">{btn("Back")}<span class="htitle">New Virtual Machine<span class="sub">on This Computer (system)</span></span><span class="spacer"></span>{btn("Create", cls="suggested")}</div>
      <div style="flex:1;padding:8px 36px 0;overflow:hidden">{steps(3)}
        <div style="display:flex;gap:14px;align-items:center;margin-bottom:18px">{oslogo("win",36)}<div><div class="title-4">Ready to create win11-dev</div><div class="dim caption" style="font-size:13px">Check the settings below. Setup starts as soon as the VM is created.</div></div></div>
        {body}
      </div>
      <div style="display:flex;flex-direction:column;gap:10px;padding:12px 24px 14px;box-shadow:inset 0 1px var(--border)">
        <div style="display:flex;align-items:center;gap:10px">{switch(True)}<span style="flex:1">Start the VM and open its console</span></div></div>'''
    return with_dialog(dlg, 330, 40, 780, 820, dark)

# ------------------------------------------------------------------ hardware editor
def hw_editor(dark=False, xml=False, display=False, multi=False):
    selname = "Display" if display else "Disk 1"
    devs = [("Overview", "Name, OS, description", "dialog-information"),
            ("Boot", "UEFI · disk, CD", "system-run"),
            ("CPU", "4 vCPUs · host-passthrough", "applications-engineering"),
            ("Memory", "8 GiB", "media-flash"),
            ("Disk 1", "VirtIO · 128 GiB", "drive-harddisk"),
            ("CD/DVD", "SATA · virtio-win.iso", "media-optical"),
            ("Network", "NAT · virtio", "network-wired"),
            ("Display", "Local console", "video-display"),
            ("Video", "virtio-gpu", "video-single-display"),
            ("Sound", "ICH9", "audio-speakers"),
            ("TPM", "2.0 · CRB", "channel-secure"),
            ("USB controller", "qemu-xhci", "media-removable"),
            ("Guest agent channel", "org.qemu.guest_agent.0", "utilities-terminal"),
            ("RNG", "virtio · /dev/urandom", "emblem-synchronizing")]
    dl = ""
    for t, s, i in devs:
        sel = "sel" if t == selname else ""
        if display and t == "Display":
            s = "Fast · libmks (Beta)"
        dl += f'<div class="srow tall {sel}" style="height:46px">{ic(i,18)}<span class="sname" style="font-size:14px">{t}<span class="s2">{s}</span></span>{"<span class=sdot style=background:var(--warning)></span>" if (t==selname or (multi and t in ("CPU","Video"))) else ""}</div>'
    left = f'''<div class="sidebar" style="width:270px;box-shadow:inset -1px 0 var(--border)">
      <div class="headerbar"><span class="htitle">win11-dev</span></div>
      <div class="side-scroll" style="padding-top:2px">{dl}</div>
      <div style="padding:10px 12px;box-shadow:inset 0 1px var(--border)">{btn("Add Device…", "list-add", style="width:100%")}</div></div>'''
    if not xml:
        form = f'''
        {group("Source", [row("Volume", "default / win11-dev.qcow2", ic("drive-harddisk",18), btn("Change…", cls="small")),
                          row("Capacity", "Allocated 41.2 GiB on disk", "", spin(128,"GiB") + btn("Resize", cls="small")),
                          row("Format", "", "", '<span class="dim">qcow2</span>'),
                          row("Backing chain", "2 layers · base image is read-only", "", btn("View Chain", cls="small"))])}
        {group("Device", [row("Bus", "VirtIO is fastest; SATA needs no drivers", "", dropdown("VirtIO")),
                          row("Boot order", "", "", dropdown("1st")),
                          row("Read-only", "", "", switch(False)),
                          row("Shareable", "Allow attaching to several VMs at once", "", switch(False))])}
        {group("Performance", [row("Cache mode", "Changed · applies after shutdown", f'<span class="sdot" style="background:var(--warning);margin-right:2px"></span>', dropdown("none")),
                               row("I/O mode", "", "", dropdown("io_uring")),
                               row("Discard", "Pass TRIM through to the image", "", dropdown("unmap")),
                               row("Detect zeroes", "", "", dropdown("unmap"))])}
        {group("", [row("Advanced", "Serial, WWN, I/O throttling, I/O threads, encryption", "", ic("pan-end",16))])}'''
        if display:
            cmp = ""
            for feat, fast, compat in [("Stability", "Beta", "Stable"), ("Speed on this computer", "Fastest", "Good"), ("Clipboard, audio, multi-monitor", "✓", "✓"),
                                       ("USB redirection from the console", "Use USB passthrough", "✓"),
                                       ("Drag-and-drop files into the guest", "—", "✓"),
                                       ("Smartcard passthrough", "—", "✓"), ("Works over remote connections", "—", "✓")]:
                cmp += f'<tr><td>{feat}</td><td style="font-weight:600">{fast}</td><td>{compat}</td></tr>'
            form = f'''
        {group("Console", [row("Console type", "App default: Compatible (SPICE) · change it in Preferences › Console", "", dropdown("Fast · libmks (Beta)")),
                           row("Changed · takes effect the next time the VM starts", "Switches the graphics device from SPICE to D-Bus", f'<span class="sdot" style="background:var(--warning);margin-right:2px"></span>', "")],
               desc="Overrides the app default for this VM. Remote VMs always use SPICE, so this is greyed out for them.")}
        <div class="card" style="overflow:hidden;margin-bottom:24px"><table class="tbl"><tr><th></th><th>Fast · libmks (Beta)</th><th>Compatible (SPICE)</th></tr>{cmp}</table></div>
        {group("SPICE Server", [row("Listen on", "Local only is safest", "", dropdown("Local only")),
                                row("Password", "", "", entry(placeholder="None", style="width:200px")),
                                row("Advanced", "Port, TLS, image compression, streaming mode", "", ic("pan-end",16))])}'''
        body = f'<div style="flex:1;overflow:hidden;padding:20px 32px">{form}</div>'
        sw = '<span class="toggle-group"><span class="on">Settings</span><span>XML</span></span>'
    else:
        xmllines = [
            ('<span style="color:#1c71d8">&lt;disk</span> <span style="color:#a347ba">type</span>=<span style="color:#26a269">"volume"</span> <span style="color:#a347ba">device</span>=<span style="color:#26a269">"disk"</span><span style="color:#1c71d8">&gt;</span>', ""),
            ('  <span style="color:#1c71d8">&lt;driver</span> <span style="color:#a347ba">name</span>=<span style="color:#26a269">"qemu"</span> <span style="color:#a347ba">type</span>=<span style="color:#26a269">"qcow2"</span> <span style="color:#a347ba">cache</span>=<span style="color:#26a269">"writeback"</span> <span style="color:#a347ba">io</span>=<span style="color:#26a269">"io_uring"</span> <span style="color:#a347ba">discard</span>=<span style="color:#26a269">"unmap"</span><span style="color:#1c71d8">/&gt;</span>', "del"),
            ('  <span style="color:#1c71d8">&lt;driver</span> <span style="color:#a347ba">name</span>=<span style="color:#26a269">"qemu"</span> <span style="color:#a347ba">type</span>=<span style="color:#26a269">"qcow2"</span> <span style="color:#a347ba">cache</span>=<span style="color:#26a269">"none"</span> <span style="color:#a347ba">io</span>=<span style="color:#26a269">"io_uring"</span> <span style="color:#a347ba">discard</span>=<span style="color:#26a269">"unmap"</span><span style="color:#1c71d8">/&gt;</span>', "add"),
            ('  <span style="color:#1c71d8">&lt;source</span> <span style="color:#a347ba">pool</span>=<span style="color:#26a269">"default"</span> <span style="color:#a347ba">volume</span>=<span style="color:#26a269">"win11-dev.qcow2"</span><span style="color:#1c71d8">/&gt;</span>', ""),
            ('  <span style="color:#1c71d8">&lt;backingStore</span> <span style="color:#a347ba">type</span>=<span style="color:#26a269">"file"</span><span style="color:#1c71d8">&gt;</span>', ""),
            ('    <span style="color:#1c71d8">&lt;format</span> <span style="color:#a347ba">type</span>=<span style="color:#26a269">"qcow2"</span><span style="color:#1c71d8">/&gt;</span>', ""),
            ('    <span style="color:#1c71d8">&lt;source</span> <span style="color:#a347ba">file</span>=<span style="color:#26a269">"/var/lib/libvirt/images/win11-base.qcow2"</span><span style="color:#1c71d8">/&gt;</span>', ""),
            ('  <span style="color:#1c71d8">&lt;/backingStore&gt;</span>', ""),
            ('  <span style="color:#1c71d8">&lt;target</span> <span style="color:#a347ba">dev</span>=<span style="color:#26a269">"vda"</span> <span style="color:#a347ba">bus</span>=<span style="color:#26a269">"virtio"</span><span style="color:#1c71d8">/&gt;</span>', ""),
            ('  <span style="color:#1c71d8">&lt;boot</span> <span style="color:#a347ba">order</span>=<span style="color:#26a269">"1"</span><span style="color:#1c71d8">/&gt;</span>', ""),
            ('  <span style="color:#1c71d8">&lt;address</span> <span style="color:#a347ba">type</span>=<span style="color:#26a269">"pci"</span> <span style="color:#a347ba">domain</span>=<span style="color:#26a269">"0x0000"</span> <span style="color:#a347ba">bus</span>=<span style="color:#26a269">"0x04"</span> <span style="color:#a347ba">slot</span>=<span style="color:#26a269">"0x00"</span> <span style="color:#a347ba">function</span>=<span style="color:#26a269">"0x0"</span><span style="color:#1c71d8">/&gt;</span>', ""),
            ('<span style="color:#1c71d8">&lt;/disk&gt;</span>', ""),
        ]
        code = ""
        for i, (l, k) in enumerate(xmllines):
            bg = {"del": "rgba(224,27,36,.13)", "add": "rgba(38,162,105,.16)"}.get(k, "transparent")
            mark = {"del": "−", "add": "+"}.get(k, " ")
            code += f'<div style="display:flex;background:{bg};padding:0 12px"><span style="width:30px;opacity:.4;text-align:right;margin-right:8px">{i+1}</span><span style="width:16px;opacity:.6">{mark}</span><span style="white-space:pre">{l}</span></div>'
        body = f'''<div style="flex:1;overflow:hidden;padding:20px 24px;display:flex;flex-direction:column;gap:12px">
          <div style="display:flex;align-items:center;gap:10px">{ic("emblem-ok",16,"",'color:var(--success)')}<span style="font-size:13px">Valid against libvirt schema · 1 pending change</span><span class="spacer"></span>
            <span class="toggle-group"><span>Edit</span><span class="on">Diff</span></span>{btn(icon="edit-copy", cls="small flat")}</div>
          <div class="card mono" style="flex:1;padding:12px 0;line-height:24px;background:var(--code-bg)">{code}</div>
          <div class="dim caption" style="font-size:12.5px">Edits here and in the Settings view stay in sync. Elements the forms don't know yet are kept as they are.</div></div>'''
        sw = '<span class="toggle-group"><span>Settings</span><span class="on">XML</span></span>'
    right = f'''<div style="flex:1;display:flex;flex-direction:column;min-width:0">
      <div class="headerbar" style="box-shadow:none;background:var(--dialog-bg)"><span class="htitle">{selname}</span><span style="margin-left:8px">{sw}</span><span class="spacer"></span>{btn("Revert")}{btn("Apply &amp; Reboot", "system-reboot")}{btn("Apply", cls="suggested")}</div>
      {f'<div class="banner warn">{ic("dialog-warning")}<span style="flex:1">win11-dev is running. 4 changes will apply after it shuts down.</span>{btn("Review", cls="small flat hl")}{btn("Shut Down Now", cls="small")}</div>' if multi else f'<div class="banner warn">{ic("dialog-warning")}<span style="flex:1">win11-dev is running. {"The console type will change the next time it starts" if display else "Cache mode will change after the VM shuts down"}.</span>{btn("Shut Down Now", cls="small")}</div>'}
      {body}</div>'''
    dlg = f'<div style="display:flex;height:100%">{left}{right}</div>'
    return with_dialog(dlg, 190, 50, 1060, 800, dark, base=console)

# ------------------------------------------------------------------ snapshots
def snapshots(dark=False):
    # node positions in canvas
    nodes = {
        "root": (0, 150, "Fresh install", "Dec 2, 10:14", "win11", False),
        "drv": (165, 150, "Drivers installed", "Dec 2, 11:02", "win11", False),
        "vs": (330, 60, "Visual Studio 2026", "Dec 9, 16:40", "win11", False),
        "here": (495, 60, "You are here", "", None, True),
        "kb": (330, 250, "Before KB5049", "Dec 14, 09:12", "win11", False),
        "broken": (495, 250, "Update broke audio", "Dec 14, 10:30", "win11", False),
        "clean": (495, 400, "Clean test baseline", "Dec 18, 13:05", "win11", False),
    }
    edges = [("root", "drv"), ("drv", "vs"), ("vs", "here"), ("drv", "kb"), ("kb", "broken"), ("kb", "clean")]
    NW, NH = 140, 88
    svg = '<svg width="900" height="560" style="position:absolute;left:0;top:0">'
    for a, b in edges:
        x1, y1 = nodes[a][0] + NW, nodes[a][1] + NH / 2
        x2, y2 = nodes[b][0], nodes[b][1] + NH / 2
        mx = (x1 + x2) / 2
        dash = 'stroke-dasharray="5 4"' if b == "here" else ""
        col = "var(--accent)" if (a, b) in [("root", "drv"), ("drv", "vs"), ("vs", "here")] else "var(--dimfg)"
        svg += f'<path d="M{x1},{y1} C{mx},{y1} {mx},{y2} {x2},{y2}" fill="none" stroke="{col}" stroke-width="2" {dash}/>'
    svg += "</svg>"
    ns = ""
    for k, (x, y, t, d, g, here) in nodes.items():
        sel = k == "kb"
        if here:
            ns += (f'<div style="position:absolute;left:{x}px;top:{y+18}px;width:{NW}px;height:60px;border-radius:30px;border:2px dashed var(--accent);display:flex;align-items:center;justify-content:center;gap:8px;color:var(--accent-text);font-weight:700">'
                   f'{ic("mark-location",18)}You are here</div>')
            continue
        border = "box-shadow:0 0 0 3px var(--accent);" if sel else ""
        ns += (f'<div class="card" style="position:absolute;left:{x}px;top:{y}px;width:{NW}px;overflow:hidden;{border}">'
               f'{screen(g, NW, NW*9/16)}<div style="padding:6px 9px 7px"><div style="font-weight:700;font-size:13px;white-space:nowrap;overflow:hidden;text-overflow:ellipsis">{t}</div>'
               f'<div class="dim" style="font-size:11.5px">{d}</div></div></div>')
    canvas = f'''<div style="flex:1;position:relative;overflow:hidden;background:var(--view-bg);background-image:radial-gradient(var(--border) 1px, transparent 1px);background-size:20px 20px">
       <div style="position:absolute;left:30px;top:90px;width:700px;height:560px">{svg}{ns}</div>
       <div style="position:absolute;left:24px;top:18px;display:flex;gap:8px;align-items:center">{btn("Take Snapshot", "camera-photo", cls="suggested")}{btn("Revert", "document-revert")}
         <span class="toggle-group" style="margin-left:8px"><span class="on">{ic("view-continuous")} Tree</span><span>{ic("view-list")} List</span></span></div>
       <div style="position:absolute;right:20px;bottom:18px;display:flex;gap:6px">{linked(btn(icon="zoom-out", cls="small"), btn("100%", cls="small"), btn(icon="zoom-in", cls="small"))}{btn(icon="zoom-fit-best", cls="small")}</div>
       <div class="dim caption" style="position:absolute;left:24px;bottom:22px;font-size:12.5px;display:flex;gap:16px;align-items:center">
         <span style="display:flex;gap:6px;align-items:center"><i style="width:18px;height:2px;background:var(--accent)"></i>Current branch</span>
         <span style="display:flex;gap:6px;align-items:center"><i style="width:18px;height:2px;background:var(--dimfg)"></i>Other branches</span>
         <span>6 snapshots · 2 branches · internal (qcow2)</span></div>
    </div>'''
    panel = f'''<div style="width:360px;flex:none;background:var(--window-bg);box-shadow:inset 1px 0 var(--border);padding:20px;overflow:hidden">
      <div style="border-radius:10px;overflow:hidden;margin-bottom:14px">{screen("win11", 320, 180)}</div>
      <div class="title-4">Before KB5049</div>
      <div class="dim" style="font-size:13px;margin:3px 0 14px">Dec 14, 2026 at 09:12 · 5.8 GiB</div>
      <div style="display:flex;gap:6px;margin-bottom:16px">{pill("Includes memory")}{pill("Internal")}{pill("2 children")}</div>
      {group("", [row("Description", "Clean state right before the December cumulative update. Revert here if audio breaks again.", "", btn(icon="document-edit", cls="flat small"), "prop")])}
      <div style="display:flex;flex-direction:column;gap:8px">
        {btn("Revert to This Snapshot", "document-revert", cls="suggested", style="width:100%")}
        {btn("Clone to New VM…", "edit-copy", style="width:100%")}
        {btn("Export…", "document-send", style="width:100%")}
        {btn("Delete…", "user-trash", cls="destructive-text", style="width:100%")}
      </div>
      <div class="dim caption" style="font-size:12.5px;margin-top:14px;line-height:1.45">Reverting keeps every branch. If the current state has unsaved changes you'll be asked to snapshot it first.</div>
    </div>'''
    body = f'<div style="flex:1;display:flex;min-height:0">{canvas}{panel}</div>'
    return shell(sidebar("win11-dev"), vm_header("Snapshots") + tabs("win11-dev") + body, dark)

# ------------------------------------------------------------------ networks
def networks(dark=False):
    hdr = f'''<div class="headerbar">{btn("Add Network", "list-add")}<span class="htitle">Virtual Networks<span class="sub">This Computer</span></span><span class="spacer"></span>{btn(icon="view-more", cls="flat")}{window_controls()}</div>'''
    nets = [("default", "NAT", "virbr0", "192.168.122.0/24", "On", "running", True, True),
            ("host-only", "Isolated", "virbr1", "10.0.50.0/24", "On", "running", True, False),
            ("lan-bridge", "Bridged", "br0 → enp5s0", "from LAN router", "—", "running", True, False),
            ("lab-routed", "Routed", "virbr2", "172.20.0.0/24", "On", "off", False, False)]
    rows = ""
    for n, mode, dev, sub, dhcp, st, auto, sel in nets:
        rows += (f'<tr class="{"sel" if sel else ""}"><td><span style="display:flex;align-items:center;gap:10px">{dot(st)}<b>{n}</b></span></td>'
                 f'<td>{pill(mode)}</td><td class="mono">{dev}</td><td class="mono">{sub}</td><td>{dhcp}</td>'
                 f'<td>{switch(auto)}</td><td style="text-align:right">{btn(icon="media-playback-stop" if st=="running" else "media-playback-start", cls="flat small")}{btn(icon="view-more", cls="flat small")}</td></tr>')
    table = f'''<div class="card" style="overflow:hidden"><table class="tbl"><tr><th>Name</th><th>Mode</th><th>Device</th><th>Subnet</th><th>DHCP</th><th>Autostart</th><th></th></tr>{rows}</table></div>'''
    leases = ""
    for vm, os_, ip, mac, exp in [("win11-dev", "win", "192.168.122.31", "52:54:00:8a:1f:20", "52 min"),
                                  ("fedora-43-ws", "fedora", "192.168.122.48", "52:54:00:3a:91:c2", "58 min"),
                                  ("debian-13", "debian", "192.168.122.60", "52:54:00:11:7e:04", "static"),
                                  ("(unknown)", "generic", "192.168.122.144", "52:54:00:c0:ff:ee", "12 min")]:
        leases += f'<tr><td><span style="display:flex;gap:10px;align-items:center">{oslogo(os_,20)}{vm}</span></td><td class="mono">{ip}</td><td class="mono">{mac}</td><td>{exp}</td></tr>'
    detail_tabs = "".join(f'<span class="v {"on" if t=="DHCP" else ""}">{t}</span>' for t in ["Overview", "IPv4", "IPv6", "DHCP", "DNS", "Port Forwarding", "XML"])
    detail = f'''<div style="display:flex;align-items:center;gap:12px;margin:26px 0 14px"><span class="title-4">default</span>{pill("NAT")}<span class="dim" style="font-size:13px">Forwarding to any physical device · nftables</span><span class="spacer"></span></div>
      <div class="vswitch" style="margin-bottom:16px">{detail_tabs}</div>
      <div style="display:flex;gap:24px">
        <div style="width:380px;flex:none">{group("Address Range", [row("Start", "", "", entry("192.168.122.2", style="width:170px")), row("End", "", "", entry("192.168.122.254", style="width:170px")), row("Lease time", "", "", spin(1, "hour"))])}
          {group("Static Leases", [row("debian-13", "52:54:00:11:7e:04 → 192.168.122.60", oslogo("debian",22), btn(icon="user-trash", cls="flat small")), row("Add static lease", "", ic("list-add",18), "", "", "color:var(--accent-text);font-weight:600")])}</div>
        <div style="flex:1;min-width:0"><div class="ghead"><div class="gtitle">Active Leases</div><div>{btn(icon="view-refresh", cls="flat small")}</div></div>
          <div class="card" style="overflow:hidden"><table class="tbl"><tr><th>Guest</th><th>IP address</th><th>MAC</th><th>Expires</th></tr>{leases}</table></div></div>
      </div>'''
    body = f'<div style="flex:1;overflow:hidden;padding:24px 32px;background:var(--window-bg)">{table}{detail}</div>'
    return shell(sidebar("networks"), hdr + net_tabs() + body, dark)

def net_tabs(label="Networks", icon="network-workgroup"):
    t = tabs("x")
    return t[:-6] + f'<div class="tab active">{ic(icon,16)}<span class="tname">{label}</span>{ic("window-close",14,"tclose")}</div></div>'

# ------------------------------------------------------------------ storage
def storage(dark=False):
    hdr = f'''<div class="headerbar">{btn("Add Pool", "list-add")}<span class="htitle">Storage<span class="sub">This Computer</span></span><span class="spacer"></span>{btn(icon="view-refresh", cls="flat")}{btn(icon="view-more", cls="flat")}{window_controls()}</div>'''
    pools = ""
    for n, t, used, cap, frac, sel, kind in [("default", "Directory · /var/lib/libvirt/…", "612", "1000", .61, True, "warn"),
                                             ("isos", "Directory · ~/ISOs", "48", "1000", .05, False, ""),
                                             ("nvme-vg", "LVM volume group · vg_nvme", "220", "512", .43, False, "")]:
        pools += (f'<div class="row {"sel" if sel else ""}" style="flex-direction:column;align-items:stretch;gap:8px;padding:12px 14px">'
                  f'<div style="display:flex;gap:10px;align-items:center">{ic("drive-multidisk",18)}<b>{n}</b><span class="spacer"></span>{dot("running")}</div>'
                  f'<div class="dim" style="font-size:12.5px">{t}</div>{levelbar(frac, kind=kind)}'
                  f'<div style="font-size:12.5px" class="dim">{used} of {cap} GiB used</div></div>')
    vols = ""
    for n, typ, f, cap, alloc, used, orphan, sel in [
            ("win11-dev.qcow2", ("Disk", "drive-harddisk"), "qcow2", "128 GiB", "41.2 GiB", ("win11-dev", "win"), False, True),
            ("win11-base.qcow2", ("Base image", "changes-prevent"), "qcow2", "128 GiB", "22.8 GiB", ("2 VMs", None), False, False),
            ("fedora-43-ws.qcow2", ("Disk", "drive-harddisk"), "qcow2", "64 GiB", "18.4 GiB", ("fedora-43-ws", "fedora"), False, False),
            ("fedora-43-ws.before-f44", ("Snapshot disk", "camera-photo"), "qcow2", "64 GiB", "3.1 GiB", ("fedora-43-ws", "fedora"), False, False),
            ("fedora-43-ws.before-f44.mem", ("Snapshot memory", "media-flash"), "raw", "8 GiB", "5.2 GiB", ("fedora-43-ws", "fedora"), False, False),
            ("ubuntu-srv.qcow2", ("Disk", "drive-harddisk"), "qcow2", "40 GiB", "9.6 GiB", ("ubuntu-srv", "ubuntu"), False, False),
            ("debian-13.qcow2", ("Disk", "drive-harddisk"), "qcow2", "32 GiB", "7.9 GiB", ("debian-13", "debian"), False, False),
            ("debian-13.save", ("Saved state", "document-save"), "raw", "4.1 GiB", "4.1 GiB", ("debian-13", "debian"), False, False),
            ("win11-dev_VARS.fd", ("NVRAM", "application-x-firmware"), "raw", "528 KiB", "528 KiB", ("win11-dev", "win"), False, False),
            ("old-centos7.qcow2", ("Disk", "drive-harddisk"), "qcow2", "20 GiB", "11.3 GiB", None, True, False),
            ("test-scratch.raw", ("Disk", "drive-harddisk"), "raw", "8 GiB", "8 GiB", None, True, False)]:
        u = f'<span style="display:flex;gap:8px;align-items:center">{oslogo(used[1],18) if used and used[1] else ""}{used[0]}</span>' if used else pill("Not used by any VM", "paused")
        vols += (f'<tr class="{"sel" if sel else ""}"><td><span style="display:flex;gap:10px;align-items:center">{ic(typ[1],16,"dim")}{n}</span></td>'
                 f'<td>{typ[0]}</td><td class="mono">{f}</td><td style="text-align:right">{cap}</td><td style="text-align:right">{alloc}</td><td>{u}</td></tr>')
    left = f'<div style="width:230px;flex:none"><div class="ghead"><div class="gtitle">Pools</div></div><div class="boxed">{pools}</div></div>'
    right = f'''<div style="flex:1;min-width:0"><div class="ghead" style="align-items:center"><div><div class="gtitle">Volumes in “default”</div><div class="gdesc">11 volumes · 2 not used by any VM</div></div>
        <div style="display:flex;gap:6px">{btn("New Volume", "list-add", cls="small")}{btn("Upload…", "go-up", cls="small")}{btn("Clean Up Unused…", "edit-clear-all", cls="small")}</div></div>
        <div class="card" style="overflow:hidden"><table class="tbl"><tr><th>Name</th><th>Type</th><th>Format</th><th style="text-align:right">Capacity</th><th style="text-align:right">On disk</th><th>Used by</th></tr>{vols}</table></div></div>'''
    body = f'<div style="flex:1;overflow:hidden;padding:24px 32px;background:var(--window-bg);display:flex;gap:24px">{left}{right}</div>'
    return shell(sidebar("storage"), hdr + net_tabs("Storage", "drive-multidisk") + body, dark)

# ------------------------------------------------------------------ fullscreen
def fullscreen(dark=True):
    W, H = 1440, 810
    bar = f'''<div class="osd" style="position:absolute;left:50%;top:10px;transform:translateX(-50%);display:flex;align-items:center;gap:4px;padding:5px 6px 5px 16px;font-weight:700;z-index:5;box-shadow:0 4px 16px rgba(0,0,0,.4)">
       {oslogo("fedora",18)}<span style="margin:0 10px 0 6px">fedora-43-ws</span>
       {btn(icon="media-playback-pause", cls="flat")}{btn(icon="system-shutdown", cls="flat", dd=True)}{btn(icon="camera-photo", cls="flat")}
       <span style="width:1px;height:20px;background:rgba(255,255,255,.2);margin:0 4px"></span>
       {btn(icon="input-keyboard", cls="flat", dd=True)}{btn(icon="media-removable", cls="flat")}{btn(icon="zoom-fit-best", cls="flat")}
       <span style="width:1px;height:20px;background:rgba(255,255,255,.2);margin:0 4px"></span>
       <span style="display:flex;gap:6px;align-items:center;font-size:12.5px;font-weight:600;padding:0 8px;color:#8ff0a4">{ic("input-mouse",14)}Input captured · <span class="kbd" style="background:rgba(255,255,255,.15)">Ctrl</span><span class="kbd" style="background:rgba(255,255,255,.15)">Alt</span></span>
       {btn(icon="view-restore", cls="flat")}</div>'''
    pop = f'''<div class="popover" style="left:640px;top:60px;width:270px;color:#fff;background:#36363a">
      <div class="mi hl">Ctrl+Alt+Del</div><div class="mi">Ctrl+Alt+Backspace</div><div class="mi">Ctrl+Alt+F1 … F12 {ic("pan-end",14,"","margin-left:auto")}</div>
      <div class="mi">SysRq {ic("pan-end",14,"","margin-left:auto")}</div><div class="sep"></div><div class="mi">Print Screen</div><div class="mi">Custom Key Combo…</div>
      <div class="sep"></div><div class="mi">Paste Clipboard as Keystrokes</div></div>'''
    body = f'<div style="position:absolute;inset:0;background:#000">{screen("gnome", W, H)}{bar}{pop}</div>'
    return page(body, W, H, True)

# ------------------------------------------------------------------ first run
def firstrun(dark=False):
    hdr = f'<div class="headerbar"><span class="spacer"></span>{btn(icon="open-menu", cls="flat")}{window_controls()}</div>'
    checks = [row("KVM hardware acceleration", "/dev/kvm is available · Intel VT-x", ic("emblem-ok",20,"",'color:var(--success)')),
              row("libvirt daemon", "virtqemud.socket is active · libvirt 12.1.0, QEMU 10.2", ic("emblem-ok",20,"",'color:var(--success)')),
              row("Permission to manage system VMs", "Your user isn't in the “libvirt” group, so every action will ask for your password.", ic("dialog-warning",20,"",'color:var(--warning)'), btn("Fix…", cls="small suggested")),
              row("Nested virtualization", "Off · only needed to run hypervisors inside VMs", ic("dialog-information",20,"dim"), btn("Learn More", cls="small flat")),
              row("Optional tools", "virt-v2v not found · needed to convert VMware and VirtualBox VMs", ic("dialog-information",20,"dim"), btn("Install…", cls="small")),
              row("OS logos", "Show each system’s real logo on its VMs. Downloaded from Dashboard Icons and a few of the projects’ own sites.", ic("insert-image",20,"dim"), btn("Download", cls="small suggested"))]
    body = f'''<div style="flex:1;display:flex;flex-direction:column;align-items:center;padding:40px 0;background:var(--window-bg)">
      <div style="width:128px;height:128px;border-radius:28px;background:linear-gradient(160deg,#62a0ea,#1a5fb4);display:flex;align-items:center;justify-content:center;color:#fff;box-shadow:0 6px 20px rgba(26,95,180,.35)">{ic("computer",72)}</div>
      <div class="title-1" style="margin-top:24px">Welcome to {APP}</div>
      <div class="dim" style="margin:8px 0 28px;font-size:15px">Checking that this computer is ready to run virtual machines</div>
      <div style="width:620px">{group("", checks)}</div>
      <div style="display:flex;gap:12px;margin-top:4px">{btn("Continue", cls="suggested pillb")}</div>
      <div class="dim caption" style="margin-top:14px;font-size:13px">“Fix…” runs <span class="mono">usermod -aG libvirt $USER</span> through polkit. You'll need to log out and back in.</div>
    </div>'''
    return page(f'<div class="window"><div class="main">{hdr}{body}</div></div>', 1440, 900, dark)

# ------------------------------------------------------------------ import wizard
def import_wizard(dark=False):
    maprows = ""
    for a, b, warn in [("4 vCPUs, 8 GiB memory", "4 vCPUs, 8 GiB memory", False),
                       ("EFI firmware", "UEFI (OVMF), Secure Boot off", False),
                       ("LSI Logic SAS controller", "virtio-scsi", False),
                       ("Disk 1 · 80 GiB stream-optimized VMDK", "qcow2 in pool “default” (convert)", False),
                       ("vmxnet3 · “VM Network”", "virtio-net · NAT “default”", False),
                       ("SVGA II, 128 MB", "virtio-gpu", False),
                       ("vTPM", "TPM 2.0 (emulated) · keys not carried over", True),
                       ("VMware Tools 12.4", "Removed by virt-v2v · virtio drivers installed", False)]:
        maprows += (f'<tr><td>{a}</td><td style="width:30px">{ic("go-next",14,"dim")}</td>'
                    f'<td><span style="display:flex;gap:8px;align-items:center">{ic("dialog-warning",16,"",'color:var(--warning)') if warn else ""}{b}</span></td>'
                    f'<td style="text-align:right">{btn(icon="document-edit", cls="flat small")}</td></tr>')
    dlg = f'''<div class="headerbar">{btn("Back")}<span class="htitle">Import Virtual Machine<span class="sub">build-agent.ova · 9.4 GB</span></span><span class="spacer"></span>{btn("Import", cls="suggested")}</div>
      <div style="flex:1;padding:12px 32px 20px;overflow:hidden">
        <div style="display:flex;gap:14px;align-items:center;margin-bottom:18px">{oslogo("win",44)}<div style="flex:1"><div class="title-4">Windows Server 2025</div>
          <div class="dim" style="font-size:13px">OVA from VMware Workstation 17 · manifest verified ✓</div></div></div>
        {group("", [row("Name", "", "", entry("build-agent", style="width:260px")),
                    row("Storage pool", "Needs ~34 GiB · 388 GiB free", "", dropdown("default")),
                    row("Convert with virt-v2v", "Installs virtio drivers and removes VMware Tools so the guest boots on KVM", "", switch(True))])}
        <div class="ghead"><div><div class="gtitle">Hardware Mapping</div><div class="gdesc">How each device will be set up. You can change any of them now or later.</div></div></div>
        <div class="card" style="overflow:hidden"><table class="tbl"><tr><th>In the OVA</th><th></th><th>In {APP}</th><th></th></tr>{maprows}</table></div>
      </div>'''
    return with_dialog(dlg, 300, 50, 840, 800, dark)

# ------------------------------------------------------------------ power menu popover on console
def power_menu(dark=False):
    html = console(dark)
    pop = f'''<div class="popover" style="left:350px;top:64px;width:300px">
      <div class="mi">{ic("system-shutdown")}Shut Down<span class="acc">Ctrl+Shift+Q</span></div>
      <div class="mi">{ic("system-reboot")}Reboot<span class="acc">Ctrl+Shift+R</span></div>
      <div class="mi hl">{ic("document-save")}Suspend to Disk<span class="acc">Ctrl+Shift+S</span></div>
      <div class="sep"></div>
      <div class="mi">{ic("process-stop")}Force Off</div>
      <div class="mi">{ic("view-refresh")}Force Reset</div>
      <div class="sep"></div>
      <div class="mi">Shutdown Method {ic("pan-end",14,"","margin-left:auto")}</div>
      <div class="mi">Start Options {ic("pan-end",14,"","margin-left:auto")}</div>
    </div>'''
    return html.replace("</body>", pop + "</body>")

def change_icon(dark=False):
    html = details(dark)
    logos = [("fedora", True), ("ubuntu", False), ("debian", False), ("arch", False), ("win", False), ("kali", False), ("alpine", False), ("name:fedora-43-ws", False)]
    cells = "".join(f'<span style="width:52px;height:52px;border-radius:10px;display:flex;align-items:center;justify-content:center;{"box-shadow:inset 0 0 0 2px var(--accent);background:var(--accent-weak)" if on else ""}">{oslogo(o,32)}</span>' for o, on in logos)
    pop = f'''<div class="popover" style="left:505px;top:535px;width:300px;padding:14px">
      <div style="position:absolute;left:143px;top:-7px;width:14px;height:14px;background:var(--popover-bg);transform:rotate(45deg);box-shadow:-1px -1px 0 rgba(0,0,6,.08)"></div>
      <div class="heading" style="margin-bottom:2px">VM Icon</div>
      <div class="dim caption" style="font-size:12.5px;margin-bottom:12px">Detected: Fedora Linux 43</div>
      <div style="display:grid;grid-template-columns:repeat(4,52px);gap:8px;justify-content:space-between;margin-bottom:12px">{cells}</div>
      <div style="display:flex;flex-direction:column;gap:6px">{btn("Choose Image…", "insert-image", style="width:100%")}{btn("Use Detected Icon", "edit-undo", cls="flat", style="width:100%")}</div>
      <div class="dim caption" style="font-size:12px;margin-top:10px;line-height:1.4">PNG or SVG. Saved in the VM's metadata, so it follows the VM to other hosts.</div>
    </div>'''
    return html.replace("</body>", pop + "</body>")

def rename_dialog(dark=False):
    def frow(icon, old, new, sub, on=True, warn=False, info=False):
        pre = f'<span style="display:flex;gap:12px;align-items:center">{check(on) if not info else "<span style=width:20px></span>"}{ic(icon,18,"dim")}</span>'
        title = (f'<span class="mono" style="font-size:13px">{old}</span>' + (f' {ic("go-next",12,"dim")} <span class="mono" style="font-size:13px;font-weight:700">{new}</span>' if new else ""))
        subt = (f'<span style="color:var(--warning-text)">{ic("dialog-warning",12)} {sub}</span>' if warn else sub)
        return row(title, subt, pre, "")
    files = [frow("drive-harddisk", "fedora-43-ws.qcow2", "fedora-dev.qcow2", "Disk 1 · pool default · 18.4 GiB"),
             frow("drive-harddisk", "fedora-43-ws-data.qcow2", "fedora-dev-data.qcow2", "Also attached to build-runner, so it's left as is", on=False, warn=True),
             frow("application-x-firmware", "fedora-43-ws_VARS.fd", "fedora-dev_VARS.fd", "UEFI NVRAM")]
    snaps = [frow("camera-photo", "fedora-43-ws-clean", "fedora-dev-clean", "Snapshot · Dec 3"),
             frow("camera-photo", "fedora-43-ws-before-f44", "fedora-dev-before-f44", "Snapshot · Dec 19")]
    dlg = f'''<div class="headerbar">{btn("Cancel")}<span class="htitle">Rename VM</span><span class="spacer"></span>{btn("Rename", cls="suggested")}</div>
      <div class="banner">{ic("dialog-information")}<span style="flex:1;font-size:13.5px">fedora-43-ws is running. The new name shows right away. The VM and its files are renamed the next time it shuts down.</span></div>
      <div style="flex:1;padding:18px 28px;overflow:hidden">
        {group("", [row("Name", "Letters, numbers, dots, dashes and underscores", "", entry("fedora-dev", style="width:260px", cls="focus"))])}
        {group("Rename Related Files", files, desc="These contain “fedora-43-ws” in their names")}
        {group("Rename Snapshots", snaps)}
      </div>'''
    return with_dialog(dlg, 380, 80, 680, 730, dark, base=details)

def rename_progress(dark=False):
    RENAMING["on"] = True
    try:
        html = home(dark)
    finally:
        RENAMING["on"] = False
    steps_ = [("ok", "VM definition", "fedora-43-ws → fedora-dev"),
              ("ok", "fedora-43-ws.qcow2", "→ fedora-dev.qcow2"),
              ("ok", "fedora-43-ws_VARS.fd", "→ fedora-dev_VARS.fd"),
              ("run", "Snapshot fedora-43-ws-clean", "→ fedora-dev-clean"),
              ("wait", "Snapshot fedora-43-ws-before-f44", "→ fedora-dev-before-f44"),
              ("wait", "Backing-file references", "")]
    lines = ""
    for st, t, sub in steps_:
        if st == "ok": p = ic("emblem-ok", 16, "", "color:var(--success)")
        elif st == "run": p = '<span style="width:16px;height:16px;border-radius:50%;border:2.5px solid var(--accent-weak);border-top-color:var(--accent);display:inline-block;flex:none"></span>'
        else: p = '<span style="width:16px;height:16px;border-radius:50%;border:2px solid var(--border);display:inline-block;flex:none"></span>'
        lines += (f'<div style="display:flex;gap:10px;align-items:center;padding:5px 4px;font-size:13px;{"opacity:.55" if st=="wait" else ""}">{p}'
                  f'<span style="flex:1;min-width:0">{t}<span class="dim" style="display:block;font-size:12px">{sub}</span></span></div>')
    pop = f'''<div class="popover" style="left:306px;top:398px;width:360px;padding:12px">
      <div class="heading" style="padding:2px 4px 10px">Jobs</div>
      <div style="padding:10px;border-radius:10px;background:var(--sel)">
        <div style="display:flex;align-items:center;gap:8px;margin-bottom:6px;font-size:13.5px">{ic("emblem-system",16)}<b style="flex:1">Renaming fedora-43-ws → fedora-dev</b>{btn(icon="process-stop", cls="flat small")}</div>
        {levelbar(0.55)}<div style="margin-top:6px">{lines}</div>
        <div class="dim" style="font-size:12px;line-height:1.4;padding:4px 4px 0">If a step fails, everything is moved back and the VM keeps its old name.</div>
      </div>
      <div style="display:flex;align-items:center;gap:8px;padding:12px 6px 2px;font-size:13.5px">{ic("emblem-synchronizing",16)}<b style="flex:1">Exporting ubuntu-srv</b><span class="dim">62%</span></div>
      <div style="padding:6px 6px 4px">{levelbar(0.62)}</div>
      <div style="position:absolute;left:-7px;bottom:28px;width:14px;height:14px;background:var(--popover-bg);transform:rotate(45deg)"></div>
    </div>'''
    return html.replace("</body>", pop + "</body>")

def pending_changes(dark=False):
    html = hw_editor(dark, multi=True)
    items = [("Disk 1", "drive-harddisk", [("Cache mode", "writeback → none")]),
             ("CPU", "applications-engineering", [("vCPUs", "4 → 6"), ("CPU mode", "host-model → host-passthrough")]),
             ("Video", "video-single-display", [("3D acceleration", "Off → On")])]
    body = ""
    for dev, icn, ch in items:
        body += f'<div style="display:flex;align-items:center;gap:8px;padding:8px 6px 4px;font-weight:700;font-size:13px">{ic(icn,16)}<span style="flex:1">{dev}</span><span class="dim" style="font-weight:400;font-size:12px">Go to {ic("go-next",12)}</span></div>'
        for a, b in ch:
            body += (f'<div class="mi" style="height:auto;padding:6px 10px 6px 30px"><span style="flex:1"><span style="display:block">{a}</span>'
                     f'<span class="dim mono" style="font-size:12px">{b}</span></span>{btn(icon="edit-undo", cls="flat small")}</div>')
    pop = f'''<div class="popover" style="left:850px;top:150px;width:330px;padding:10px">
      <div style="position:absolute;left:236px;top:-7px;width:14px;height:14px;background:var(--popover-bg);transform:rotate(45deg)"></div>
      <div class="heading" style="padding:4px 6px 2px">Waiting for shutdown</div>
      <div class="dim" style="font-size:12.5px;padding:0 6px 6px">These can’t change while win11-dev runs, so they wait for shutdown. Everything else applies live.</div>
      <div class="sep"></div>{body}<div class="sep"></div>
      <div class="mi">{ic("edit-undo",16)}Undo All 4 Changes</div>
    </div>'''
    return html.replace("</body>", pop + "</body>")


# ------------------------------------------------------------------ preferences
def _keys(*ks):
    return "".join(f'<span class="kbd" style="font-size:12.5px;padding:3px 8px">{k}</span>' for k in ks)

def _shortcut(*ks):
    return f'<span style="display:inline-flex;align-items:center;gap:6px">{_keys(*ks)}{btn(icon="edit-clear", cls="small flat icon-only")}</span>'

def preferences(dark=False, page_="general"):
    tabs_ = [("general", "General", "preferences-system"), ("console", "Console", "video-display"),
             ("newvm", "New VMs", "list-add"), ("monitor", "Monitoring", "preferences-system-details")]
    vs = "".join(f'<span class="v {"on" if k == page_ else ""}">{ic(i,16)}{t}</span>' for k, t, i in tabs_)
    hdr = f'<div class="headerbar"><span class="spacer"></span><span class="vswitch">{vs}</span><span class="spacer"></span>{btn(icon="window-close", cls="flat circular icon-only")}</div>'
    if page_ == "general":
        form = f"""
        {group("Appearance", [row("Style", "", "", '<span class="toggle-group"><span class="on">System</span><span>Light</span><span>Dark</span></span>'),
                              row("Use system title bar", "For desktops and tiling window managers that draw their own window borders", "", switch(False)),
                              row("OS logos", "Downloaded · Debian, Arch Linux, Ubuntu, Kali Linux, Fedora", "", btn("Check for Updates", cls="small") + btn("Remove", cls="small flat"))])}
        {group("Startup", [row("Reopen tabs from last time", "", "", switch(True)),
                           row("Connect to saved connections automatically", "Remote connections may ask for a password or key", "", switch(True)),
                           row("Keep running in the background", "Close the window but keep jobs and notifications going", "", switch(False))])}
        {group("Ask Before", [row("Forcing a VM off", "", "", switch(True)),
                              row("Reverting to a snapshot", "", "", switch(True)),
                              row("Discarding a saved state", "", "", switch(True)),
                              row("Closing the window while jobs are running", "", "", switch(True))],
               desc="Deleting a VM or storage always asks.")}"""
    elif page_ == "console":
        form = f"""
        {group("Console Type", [row("Compatible", "SPICE · works everywhere, with USB redirection, drag-and-drop files and smartcards", radio(True), ""),
                                row("Fast · libmks (Beta)", "Best performance for VMs on this computer, but still in beta", radio(False), "")],
               desc="Default for VMs on this computer. Each VM can override it in its Display settings, and remote VMs always use Compatible. A change takes effect the next time a VM starts.")}
        {group("Input Capture", [row("Capture when clicking inside the console", "", "", switch(True)),
                                 row("Capture shortcut", "Workstation style", "", _shortcut("Ctrl", "G")),
                                 row("Capture and release shortcut", "virt-manager style · press again to release", "", _shortcut("Ctrl", "Alt")),
                                 row("Send system shortcuts to the VM", "Alt+Tab, Super and similar keys go to the guest while captured", "", switch(True))],
               desc="Clear a shortcut to turn it off. At least one way to release must stay set.")}
        {group("Display", [row("Scaling", "", "", dropdown("Fit to window")),
                           row("Resize guest to match the window", "Needs guest tools in the VM", "", switch(True)),
                           row("Keep the fullscreen toolbar visible", "Otherwise it hides after 2 seconds", "", switch(False))])}"""
    elif page_ == "newvm":
        form = f"""
        {group("Defaults", [row("Connection", "", "", dropdown("This Computer")),
                            row("Storage pool", "612 GiB free", "", dropdown("default")),
                            row("Network", "", "", dropdown("default (NAT)")),
                            row("Firmware", "UEFI with Secure Boot when the OS supports it", "", dropdown("UEFI")),
                            row("Disk format", "qcow2 supports snapshots", "", dropdown("qcow2"))],
               desc="Used when the New VM wizard opens. You can still change each one there.")}
        {group("Unattended Install", [row("Username", "Pre-filled for new VMs", "", entry("alex", style="width:200px")),
                                      row("Copy time zone and keyboard layout from this computer", "", "", switch(True))])}
        {group("Installation Media", [row("Download folder", "~/Downloads/ISOs", "", btn("Change…", cls="small")),
                                      row("Keep downloaded ISOs after install", "", "", switch(True))])}"""
    else:
        form = f"""
        {group("Live Stats", [row("Update every", "Lower is smoother but uses more CPU", "", spin(1, "s")),
                              row("Collect disk and network activity", "", "", switch(True)),
                              row("Collect guest memory usage", "Needs the balloon driver in the guest", "", switch(True)),
                              row("Keep history for", "Used by the Performance graphs", "", dropdown("1 hour"))])}
        {group("Thumbnails", [row("Refresh running VM thumbnails", "", "", dropdown("Every 5 seconds")),
                              row("Pause updates for remote connections", "Saves bandwidth on slow links", "", switch(True))])}
        {group("Notifications", [row("When a background job finishes", "", "", switch(True)),
                                 row("When a VM stops unexpectedly", "", "", switch(True)),
                                 row("When a storage pool is almost full", "", "", dropdown("Above 90%"))])}"""
    body = f'<div style="flex:1;overflow:hidden;padding:24px 48px">{form}</div>'
    dlg = f'{hdr}{body}'
    return with_dialog(dlg, 330, 50, 780, 800, dark)

# ------------------------------------------------------------------ 14 logs
def _log_step(time, n, icon, text, result="", kind="", kids=None, vm=None):
    """One step of the user, or something that happened by itself (n is None)."""
    colors = {"error": "var(--error-text)", "warn": "var(--warning-text)", "ok": "var(--success-text)"}
    col = colors.get(kind, "inherit")
    num = f'<span class="dim mono" style="width:30px;flex:none;text-align:right">{"#" + str(n) if n else ""}</span>'
    arrow = ic("pan-down" if kids else "pan-end", 14, "dim") if n or kids else '<span style="width:14px;flex:none"></span>'
    tag = f'<span class="pill">{vm}</span>' if vm else ""
    bg = "background:rgba(224,27,36,.07);" if kind == "error" else ""
    out = (f'<div style="display:flex;align-items:center;gap:12px;min-height:40px;padding:0 14px;{bg}box-shadow:inset 0 1px var(--border)">'
           f'<span class="mono dim" style="flex:none">{time}</span>{num}{arrow}<span style="color:{col};display:flex">{ic(icon, 16)}</span>'
           f'<span style="{"font-weight:600" if n else ""}">{text}</span>{tag}<span class="spacer"></span>'
           f'<span class="caption" style="color:{col};{"" if kind else "opacity:.55"}">{result}</span></div>')
    for t, level, line in kids or []:
        c = "color:var(--error-text)" if level == "ERROR" else "opacity:.7"
        out += (f'<div class="mono" style="display:flex;gap:12px;padding:3px 14px 3px 154px;font-size:12px;line-height:18px;{bg}{c}">'
                f'<span style="flex:none">{t}</span><span style="flex:none;width:42px">{level}</span><span>{line}</span></div>')
    if kids:
        out += f'<div style="height:8px;{bg}"></div>'
    return out

def logs(dark=False, unlocked=False):
    hdr = f'''<div class="headerbar">{dropdown("This session · since 21:02")}<span class="htitle">Logs</span><span class="spacer"></span>{btn("Save Report…", "document-save")}{btn(icon="view-more", cls="flat")}{window_controls()}</div>'''
    views = "".join(f'<span class="{"on" if v == "Steps" else ""}">{v}</span>' for v in ["Steps", "Problems", "Everything"])
    bar = f'''<div style="display:flex;align-items:center;gap:10px;margin-bottom:14px"><span class="toggle-group">{views}</span>
      {dropdown("All VMs")}<span class="spacer"></span>{entry(placeholder="Search the log", icon="system-search", style="width:260px")}</div>'''
    red = "background:rgba(224,27,36,.07);"
    crash = _log_step("21:05:58", None, "dialog-warning", "Running → Crashed", "reported by libvirt", "error", vm="debian-13")
    if unlocked:
        ql = [("starting up libvirt version: 12.0.0, qemu version: 10.2.0", 0), ("char device redirected to /dev/pts/3 (label charserial0)", 0),
              ("qemu-system-x86_64: virtio: zero sized buffers are not allowed", 1), ("shutting down, reason=crashed", 1)]
        inner = "".join(f'<div class="mono" style="font-size:12px;line-height:20px;{"color:var(--error-text)" if b else "opacity:.7"}">{t}</div>' for t, b in ql)
        box = f'''<div style="display:flex;align-items:center;gap:8px;margin-bottom:6px">{ic("changes-allow", 14)}<b style="font-size:13px">QEMU log</b><span class="dim caption">4 of 61 lines</span><span class="spacer"></span>{btn("Show All", cls="small")}{btn(icon="edit-copy", cls="flat small")}</div>{inner}'''
    else:
        box = f'''<div style="display:flex;align-items:center;gap:10px">{ic("changes-prevent", 16)}<div style="flex:1"><b style="font-size:13px">QEMU log is locked</b><div class="dim caption">Only the administrator can read what QEMU wrote about this crash.</div></div>{btn("Unlock All…", cls="small")}</div>'''
    qemu = crash + f'<div style="{red}padding:4px 14px 12px 154px"><div class="card" style="padding:10px 12px">{box}</div></div>'
    lines = [
        _log_step("21:02:11", None, "computer", "Virtual Commando 0.1.0 started", "Arch Linux · KDE · Wayland"),
        _log_step("21:02:11", None, "network-transmit-receive", "Connected to This Computer", "libvirt 12.0.0 · 6 VMs · 0.1 s"),
        _log_step("21:04:37", 1, "tab-new", "Opened the tab", "", vm="win11-dev"),
        _log_step("21:04:52", 2, "preferences-system", "Opened the settings", "", vm="win11-dev"),
        _log_step("21:05:30", 3, "object-select", "Applied 2 changes", "Done · 0.2 s", "ok", [
            ("21:05:30.114", "#3.1", "Network card 1: network lan-bridge → default"),
            ("21:05:30.114", "#3.2", "Memory: 8 GiB → 12 GiB"),
            ("21:05:30.301", "DEBUG", "virDomainDefineXMLFlags took 187 ms"),
        ], vm="win11-dev"),
        _log_step("21:05:41", 4, "media-playback-start", "Start", "Failed · 0.4 s", "error", [
            ("21:05:41.020", "DEBUG", "virDomainCreateWithFlags flags=0"),
            ("21:05:41.433", "ERROR", "Failed: The virtual network “default” is turned off."),
            ("21:05:41.433", "ERROR", "libvirt: Network Driver, 55 VIR_ERR_OPERATION_INVALID<br>Requested operation is not valid: network 'default' is not active"),
        ], vm="win11-dev"),
        _log_step("21:05:41", None, "dialog-error", "Showed the error “Could Not Start win11-dev”", "after step #4", "error"),
        qemu,
        _log_step("21:06:20", 5, "media-playback-start", "Start", "Done · 1.1 s", "ok", vm="fedora-43-ws"),
    ]
    lst = f'<div class="card" style="overflow:hidden">{"".join(lines)}</div>'
    foot = f'''<div style="display:flex;align-items:center;gap:8px;margin-top:14px" class="caption"><span class="dim">Logs stay on this computer. Passwords and what you type into a VM are never logged.</span></div>'''
    body = f'<div style="flex:1;overflow:hidden;padding:20px 32px;background:var(--window-bg)">{bar}{lst}{foot}</div>'
    return shell(sidebar("logs"), hdr + net_tabs("Logs", "text-x-generic") + body, dark)

def log_error(dark=False):
    def st(n, t, text, bad=False):
        return (f'<div style="display:flex;gap:10px;padding:5px 12px;font-size:13px;{"color:var(--error-text);font-weight:600" if bad else ""}">'
                f'<span class="mono dim" style="width:24px">#{n}</span><span style="flex:1">{text}</span><span class="mono dim">{t}</span></div>')
    d = f'''<div style="padding:28px 24px 20px;display:flex;flex-direction:column;gap:12px">
      <div class="title-4" style="text-align:center">Could Not Start “win11-dev”</div>
      <div style="text-align:center;line-height:1.45">The virtual network “default” is turned off.<br><br>Turn it on, or choose another network for this VM.</div>
      <div style="display:flex;align-items:center;gap:6px;font-weight:600;margin-top:4px">{ic("pan-down",14)}Details</div>
      <div class="card mono" style="padding:10px 12px;font-size:12px;line-height:18px">Requested operation is not valid: network 'default' is not active</div>
      <div style="font-size:13px;font-weight:700;margin-top:2px">What happened before</div>
      <div class="card" style="padding:5px 0">{st(2,"21:04:52","Opened the settings of win11-dev")}{st(3,"21:05:30","Applied 2 changes to win11-dev")}{st(4,"21:05:41","Start win11-dev", True)}</div>
      <div style="display:flex;gap:10px">{btn("Copy Details", style="flex:1")}{btn("Show in Logs", style="flex:1")}</div>
      <div style="height:1px;background:var(--border);margin:4px 0"></div>
      <div style="display:flex;gap:10px">{btn("Close", style="flex:1;height:40px")}{btn("Open Settings", cls="suggested", style="flex:1;height:40px")}</div>
    </div>'''
    return with_dialog(d, 490, 165, 460, 510, dark)

def log_report(dark=False):
    lines = ["Virtual Commando report", "Version    0.1.0 (Arch package)", "System     Arch Linux, Linux 6.18, KDE Plasma, Wayland",
             "Libraries  GTK 4.22, libadwaita 1.9, libvirt 12.0.0, QEMU 10.2", "", "Steps before the last problem",
             "  #2  21:04:52  Opened the settings of win11-1", "  #3  21:05:30  Applied 2 changes to win11-1",
             "        #3.1  Network card 1: network bridge-1 → nat-1", "        #3.2  Memory: 8 GiB → 12 GiB",
             "  #4  21:05:41  Start win11-1", "        FAILED  network 'nat-1' is not active", "", "Full log", "  21:02:11.402  INFO   started pid=4121"]
    prev = "<br>".join(l.replace(" ", "&nbsp;") for l in lines)
    d = f'''<div class="headerbar" style="height:50px">{btn("Cancel")}<span class="htitle">Save Report</span><span class="spacer"></span>{btn("Copy")}{btn("Save…", cls="suggested")}</div>
      <div style="padding:14px 24px;overflow:hidden">
      {group("", [row("Session", "The report has everything that was logged in it", "", dropdown("This session · since 21:02")),
                  row("1 QEMU log is still locked", "Unlock it to have it in the report", ic("changes-prevent"), btn("Unlock All…", cls="small")),
                  row("Hide private details", "Replaces names of VMs, users, hosts and files, and IP and MAC addresses, with stand-ins that keep the type, such as win11-1", "", switch(True))], style="margin-bottom:16px")}
      <div class="ghead"><div class="gtitle">Preview</div><div class="dim caption">report.txt · 38 KB</div></div>
      <div class="card mono" style="padding:12px 14px;font-size:12px;line-height:19px;height:262px;overflow:hidden">{prev}</div>
      <div class="dim caption" style="margin-top:12px">Read it before you share it. A name inside a message of another program can be missed.</div></div>'''
    return with_dialog(d, 400, 120, 640, 620, dark, logs)

def logs_menu(dark=False):
    html = home(dark)
    pop = f'''<div class="popover" style="left:200px;top:64px;width:280px">
      <div class="mi">Check This Computer</div>
      <div class="mi hl">Logs<span class="acc">Ctrl+Shift+L</span></div>
      <div class="sep"></div>
      <div class="mi">Preferences<span class="acc">Ctrl+,</span></div>
      <div class="mi">Keyboard Shortcuts<span class="acc">Ctrl+?</span></div>
      <div class="mi">Credits</div>
      <div class="mi">About Virtual Commando</div>
    </div>'''
    return html.replace("</body>", pop + "</body>")

# ------------------------------------------------------------------ credits
def credits(dark=False):
    def c(name, use, lic):
        return row(name, use, "", f'<span class="dim" style="font-size:13px">{lic}</span>{ic("go-next",16,"dim")}')
    d = f'''<div class="headerbar"><span class="spacer"></span><span style="font-weight:700">Credits</span><span class="spacer"></span>{btn(icon="window-close", cls="flat circular icon-only")}</div>
      <div style="padding:14px 28px;height:640px;overflow:hidden">
      <div class="dim" style="margin-bottom:14px;text-align:center">Virtual Commando is built on the work of these projects. Thank you!</div>
      {entry(placeholder="Search names and licenses", icon="system-search", style="width:100%;margin-bottom:18px")}
      {group("Libraries", [c("GTK", "The user interface", "LGPL-2.1-or-later"),
                           c("libadwaita", "The look and the adaptive layout", "LGPL-2.1-or-later"),
                           c("libvirt", "Managing the virtual machines", "LGPL-2.1-or-later"),
                           c("spice-gtk", "The console", "LGPL-2.1-or-later")])}
      {group("Artwork", [c("Dashboard Icons", "The OS logos, if you download them", "Apache-2.0")],
             desc="OS logos are trademarks of their owners. They only show which system a VM runs, and don’t mean that anyone endorses this app.")}
      {group("Rust Crates", [c("async-channel", "Messages between threads", "Apache-2.0 OR MIT"),
                             c("quick-xml", "Reading and writing XML", "MIT")])}
      </div>'''
    return with_dialog(d, 400, 90, 640, 720, dark)

PAGES = {
    "01-home": (home, False),
    "01-home-dark": (home, True),
    "01c-connection-view": (connection_view, False),
    "01d-connection-empty": (connection_empty, False),
    "01b-home-empty": (lambda d: home(d, True), False),
    "02-vm-console": (console, False),
    "02b-power-menu": (power_menu, False),
    "03-vm-details": (details, False),
    "03-vm-details-dark": (details, True),
    "03b-change-icon": (change_icon, False),
    "03c-rename-dialog": (rename_dialog, False),
    "03d-rename-progress": (rename_progress, False),
    "04-new-vm-source": (wizard_source, False),
    "04b-new-vm-os": (wizard_os, False),
    "04c-new-vm-os-linux-unsupported": (wizard_os_linux, False),
    "04d-new-vm-os-linux-unattended": (lambda d: wizard_os_linux(d, True), False),
    "05-new-vm-resources": (wizard_resources, False),
    "05b-new-vm-summary": (wizard_summary, False),
    "06-hardware-editor": (hw_editor, False),
    "06d-pending-changes": (pending_changes, False),
    "06c-console-type": (lambda d: hw_editor(d, display=True), False),
    "06b-hardware-editor-xml": (lambda d: hw_editor(d, True), False),
    "07-snapshot-manager": (snapshots, False),
    "07-snapshot-manager-dark": (snapshots, True),
    "08-virtual-networks": (networks, False),
    "09-storage": (storage, False),
    "10-fullscreen-console": (fullscreen, True),
    "11-first-run": (firstrun, False),
    "12-import-wizard": (import_wizard, False),
    "13-preferences-general": (preferences, False),
    "13b-preferences-console": (lambda d: preferences(d, "console"), False),
    "13c-preferences-new-vms": (lambda d: preferences(d, "newvm"), False),
    "13d-preferences-monitoring": (lambda d: preferences(d, "monitor"), False),
    "13e-preferences-console-dark": (lambda d: preferences(d, "console"), True),
    "14-logs": (logs, False),
    "14-logs-dark": (logs, True),
    "14b-error-with-steps": (log_error, False),
    "14c-save-report": (log_report, False),
    "14d-open-logs": (logs_menu, False),
    "14e-qemu-log-unlocked": (lambda d: logs(d, True), False),
    "15-credits": (credits, False),
}
