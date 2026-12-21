import base64, glob, os, random, math

ICON_DIR = "/usr/share/icons/Adwaita/symbolic"
_icon_cache = {}

def _icon_uri(name):
    if name not in _icon_cache:
        hits = glob.glob(f"{ICON_DIR}/*/{name}-symbolic.svg")
        if not hits:
            raise SystemExit(f"missing icon {name}")
        data = open(hits[0], "rb").read()
        _icon_cache[name] = "data:image/svg+xml;base64," + base64.b64encode(data).decode()
    return _icon_cache[name]

def ic(name, size=16, cls="", style=""):
    uri = _icon_uri(name)
    return (f'<span class="ic {cls}" style="width:{size}px;height:{size}px;'
            f'-webkit-mask-image:url({uri});{style}"></span>')

# ---------- OS logos (simple, generic marks) ----------
REAL_LOGOS = os.environ.get("REAL_LOGOS", "1") == "1"
_REAL = {"fedora": ("fedora", "#51A2DA"), "ubuntu": ("ubuntu", "#E95420"), "debian": ("debian", "#A81D33"),
         "arch": ("archlinux", "#1793D1"), "kali": ("kalilinux", "#367BF0"), "alpine": ("alpinelinux", "#0D597F")}

def _real_logo(os_, s):
    import re
    if os_ == "win":
        # Microsoft doesn't allow its logo as an app icon, so draw a neutral "window" tile instead
        return (f'<span class="oslogo" style="width:{s}px;height:{s}px;background:#1c71d8;border-radius:{s*0.22}px;color:#fff;display:inline-flex;align-items:center;justify-content:center">'
                + f'<i style="display:block;width:{s*0.56}px;height:{s*0.46}px;border:{max(1.5,s*0.07)}px solid #fff;border-top-width:{max(3,s*0.15)}px;border-radius:{s*0.06}px"></i></span>')
    slug, col = _REAL[os_]
    svg = open(os.path.join(os.path.dirname(__file__), "logos", slug + ".svg")).read()
    d = re.search(r'<path d="([^"]+)"', svg).group(1)
    return (f'<span class="oslogo" style="width:{s}px;height:{s}px"><svg viewBox="0 0 24 24" width="{s}" height="{s}" style="display:block">'
            f'<path d="{d}" fill="{col}"/></svg></span>')

def oslogo(os_, size=32):
    s = size
    if REAL_LOGOS and (os_ == "win" or os_ in _REAL):
        return _real_logo(os_, s)
    if os_ == "win":
        g = s * 0.11
        q = (s - 2 * g - g) / 2
        return (f'<span class="oslogo" style="width:{s}px;height:{s}px;background:#0078d4;border-radius:{s*0.22}px;position:relative">'
                + "".join(f'<i style="position:absolute;left:{g+(q+g)*(i%2)}px;top:{g+(q+g)*(i//2)}px;width:{q}px;height:{q}px;background:#fff;border-radius:1px"></i>' for i in range(4))
                + '</span>')
    if os_.startswith("name:"):
        nm = os_[5:]
        pal = ["#3584e4", "#2ec27e", "#e66100", "#9141ac", "#c64600", "#1c71d8", "#865e3c", "#e01b24"]
        c = pal[sum(map(ord, nm)) % len(pal)]
        return (f'<span class="oslogo" style="width:{s}px;height:{s}px;background:{c};border-radius:{s*0.22}px;'
                f'color:#fff;font-weight:800;font-size:{s*0.6}px;line-height:{s}px;text-align:center">{nm[0].upper()}</span>')
    colors = {"fedora": ("#51a2da", "f"), "ubuntu": ("#e95420", "u"), "debian": ("#d70a53", "d"),
              "arch": ("#1793d1", "a"), "kali": ("#367bf0", "k"), "alpine": ("#0d597f", "α"),
              "generic": ("#77767b", "?"), "rhel": ("#ee0000", "r"), "nixos": ("#5277c3", "n")}
    c, l = colors.get(os_, colors["generic"])
    return (f'<span class="oslogo" style="width:{s}px;height:{s}px;background:{c};border-radius:{s*0.22}px;'
            f'color:#fff;font-weight:800;font-size:{s*0.6}px;line-height:{s}px;text-align:center">{l}</span>')

# ---------- charts ----------
def series(seed, n=60, base=0.3, var=0.25, smooth=0.75):
    r = random.Random(seed)
    v = base
    out = []
    for _ in range(n):
        target = min(0.97, max(0.03, base + (r.random() - 0.5) * 2 * var))
        v = v * smooth + target * (1 - smooth)
        out.append(v)
    return out

def spark(w, h, data, color="var(--accent)", fill=True, stroke=1.5, data2=None, color2=None):
    n = len(data)
    pts = [(i * w / (n - 1), h - d * h) for i, d in enumerate(data)]
    line = " ".join(f"{x:.1f},{y:.1f}" for x, y in pts)
    svg = f'<svg width="{w}" height="{h}" viewBox="0 0 {w} {h}" style="display:block;overflow:visible">'
    if fill:
        svg += f'<polygon points="0,{h} {line} {w},{h}" fill="{color}" fill-opacity="0.16"/>'
    svg += f'<polyline points="{line}" fill="none" stroke="{color}" stroke-width="{stroke}" stroke-linejoin="round"/>'
    if data2:
        pts2 = [(i * w / (n - 1), h - d * h) for i, d in enumerate(data2)]
        line2 = " ".join(f"{x:.1f},{y:.1f}" for x, y in pts2)
        svg += f'<polyline points="{line2}" fill="none" stroke="{color2}" stroke-width="{stroke}" stroke-linejoin="round"/>'
    svg += "</svg>"
    return svg

# ---------- guest screens (drawn in 1920x1080 space, then scaled) ----------
def guest_win11(extra=""):
    icons = "".join(f'<i style="display:inline-block;width:40px;height:40px;margin:0 6px;border-radius:8px;background:{c}"></i>'
                    for c in ["#fff", "#2b88d8", "#f2c94c", "#0f7b0f", "#c239b3", "#e8eaed", "#5c2d91"])
    return f'''<div class="guest" style="background:radial-gradient(ellipse 60% 70% at 55% 55%, #5fb4ff 0%, #1a6ad6 35%, #0a3a8c 65%, #061c4a 100%);">
      <div style="position:absolute;left:600px;top:250px;width:720px;height:520px;border-radius:300px 300px 40px 300px;
           background:radial-gradient(circle at 40% 40%, rgba(255,255,255,.55), rgba(140,200,255,.15) 60%, transparent 70%);filter:blur(4px);transform:rotate(-20deg)"></div>
      <div style="position:absolute;left:260px;top:150px;width:1080px;height:680px;background:#f3f3f3;border-radius:10px;box-shadow:0 20px 60px rgba(0,0,0,.45);overflow:hidden">
        <div style="height:44px;background:#e9e9e9;display:flex;align-items:center;padding:0 16px;font:15px 'Inter';color:#222">
          <span style="width:16px;height:16px;background:#f2c94c;border-radius:3px;margin-right:10px"></span>File Explorer
          <span style="margin-left:auto;letter-spacing:28px;color:#333">– ▢ ✕</span></div>
        <div style="height:46px;background:#fafafa;border-bottom:1px solid #ddd;display:flex;align-items:center;padding:0 16px;gap:14px;font:14px 'Inter';color:#333">
          <span>New ▾</span><span style="color:#999">|</span><span>✂</span><span>⧉</span><span>Sort ▾</span><span>View ▾</span>
          <span style="margin-left:auto;width:300px;height:28px;background:#fff;border:1px solid #ccc;border-radius:4px"></span></div>
        <div style="display:flex;height:590px;font:14px 'Inter';color:#222">
          <div style="width:220px;background:#f7f7f7;padding:14px;line-height:34px">🏠 Home<br>🖼 Gallery<br>☁ OneDrive<br><br>🖥 Desktop<br>⬇ Downloads<br>📄 Documents<br>💻 This PC<br>🌐 Network</div>
          <div style="flex:1;background:#fff;padding:24px;display:grid;grid-template-columns:repeat(5,1fr);gap:24px;align-content:start">
            {''.join(f'<div style="text-align:center"><div style="height:70px;margin:0 20px;background:linear-gradient(#ffd75e,#f2b32c);border-radius:6px"></div><div style="margin-top:8px">{n}</div></div>' for n in ["Projects","source","Downloads","Pictures","Music","Videos","Desktop","Documents","repos","tools"])}
          </div></div></div>
      {extra}
      <div style="position:absolute;left:0;right:0;bottom:0;height:56px;background:rgba(32,32,40,.78);backdrop-filter:blur(20px);display:flex;align-items:center;justify-content:center">{icons}
        <span style="position:absolute;right:24px;color:#fff;font:14px 'Inter';text-align:right;line-height:20px">21:34<br>21/12/2026</span></div>
    </div>'''

def guest_gnome(terminal=True):
    lines = ["[dev@fedora ~]$ cargo build --release",
             "   Compiling libvirt-core v0.4.0",
             "   Compiling vm-manager-ui v0.4.0",
             "    Finished `release` profile [optimized] in 38.21s",
             "[dev@fedora ~]$ virsh -c qemu:///system list",
             " Id   Name           State",
             "----------------------------",
             " 1    win11-dev      running",
             " 2    fedora-43-ws   running",
             "[dev@fedora ~]$ ▌"]
    term = ""
    if terminal:
        term = f'''<div style="position:absolute;left:330px;top:170px;width:1100px;height:640px;background:#1e1e1e;border-radius:14px;box-shadow:0 20px 60px rgba(0,0,0,.5);overflow:hidden">
          <div style="height:52px;background:#2e2e2e;display:flex;align-items:center;justify-content:center;color:#fff;font:600 17px 'Inter'">dev@fedora:~</div>
          <div style="padding:20px 24px;font:20px 'JetBrains Mono';color:#d0d0d0;line-height:34px;white-space:pre">{"<br>".join(lines)}</div></div>'''
    return f'''<div class="guest" style="background:linear-gradient(135deg,#1c3b6e 0%,#2d5ca8 40%,#6a3fa0 75%,#2a1a4a 100%)">
      <div style="position:absolute;inset:0;background:radial-gradient(circle at 75% 30%, rgba(255,255,255,.18), transparent 40%), radial-gradient(circle at 20% 80%, rgba(80,180,255,.25), transparent 45%)"></div>
      <div style="position:absolute;left:0;right:0;top:0;height:34px;background:#000;color:#fff;font:600 16px 'Inter';display:flex;align-items:center;justify-content:center">
        <span style="position:absolute;left:18px;display:flex;gap:6px"><i style="width:28px;height:10px;border-radius:5px;background:#fff"></i><i style="width:10px;height:10px;border-radius:5px;background:#888"></i><i style="width:10px;height:10px;border-radius:5px;background:#888"></i></span>
        Dec 21  21:34<span style="position:absolute;right:18px">⏻</span></div>
      {term}
    </div>'''

def guest_text_boot():
    return '''<div class="guest" style="background:#000;color:#ccc;font:22px 'JetBrains Mono';padding:40px;line-height:34px;white-space:pre">Ubuntu 24.04.3 LTS ubuntu-srv tty1

ubuntu-srv login: <span style="background:#ccc">&nbsp;</span></div>'''

def guest_debian():
    return '''<div class="guest" style="background:linear-gradient(160deg,#2b0f1e,#7a1236 55%,#d70a53)"><div style="position:absolute;left:0;right:0;top:0;height:34px;background:rgba(0,0,0,.85)"></div>
      <div style="position:absolute;left:780px;top:360px;width:360px;height:360px;border-radius:50%;border:40px solid rgba(255,255,255,.22);border-right-color:transparent"></div></div>'''

def guest_arch():
    return '''<div class="guest" style="background:#0f1419"><div style="position:absolute;left:0;right:0;top:0;height:30px;background:#1793d1"></div>
     <div style="position:absolute;left:40px;top:80px;font:22px 'JetBrains Mono';color:#9fd;line-height:34px;white-space:pre">[root@archiso ~]# pacstrap -K /mnt base linux
:: Synchronizing package databases...
 core downloading...</div></div>'''

def guest_off(label="Powered off"):
    return f'''<div class="guest" style="background:#1d1d20;display:flex;align-items:center;justify-content:center;color:#666;font:600 64px 'Inter'">{label}</div>'''

GUESTS = {"win11": guest_win11, "gnome": guest_gnome, "text": guest_text_boot, "debian": guest_debian, "arch": guest_arch}

def screen(kind, w, h=None, radius=0, extra_style=""):
    """Render a guest screen scaled into w x h (16:9 default)."""
    if h is None:
        h = w * 9 / 16
    s = w / 1920
    inner = GUESTS[kind]() if kind in GUESTS else guest_off(kind)
    return (f'<div class="screenbox" style="width:{w}px;height:{h}px;border-radius:{radius}px;{extra_style}">'
            f'<div style="width:1920px;height:1080px;transform:scale({s});transform-origin:0 0">{inner}</div></div>')

# ---------- widgets ----------
def btn(label="", icon=None, cls="", style="", dd=False, isize=16):
    inner = ""
    if icon:
        inner += ic(icon, isize)
    if label:
        inner += f'<span>{label}</span>'
    if dd:
        inner += ic("pan-down", 16, "dd")
    only = " icon-only" if icon and not label and not dd else ""
    return f'<span class="btn {cls}{only}" style="{style}">{inner}</span>'

def linked(*btns):
    return '<span class="linked">' + "".join(btns) + "</span>"

def switch(on=True):
    return f'<span class="switch {"on" if on else ""}"><i></i></span>'

def check(on=True):
    return f'<span class="check {"on" if on else ""}">{ic("object-select", 14) if on else ""}</span>'

def radio(on=True):
    return f'<span class="radio {"on" if on else ""}"><i></i></span>'

def entry(text="", placeholder="", icon=None, style="", cls=""):
    t = f'<span>{text}</span>' if text else f'<span class="dim">{placeholder}</span>'
    i = ic(icon, 16, "dim") if icon else ""
    return f'<span class="entry {cls}" style="{style}">{i}{t}</span>'

def dropdown(text, style=""):
    return f'<span class="dropdown" style="{style}"><span>{text}</span>{ic("pan-down", 16)}</span>'

def spin(val, unit=""):
    return (f'<span class="spin"><span class="val">{val}</span>{f"<span class=dim>{unit}</span>" if unit else ""}'
            f'<span class="sb">{ic("value-decrease",16)}</span><span class="sb">{ic("value-increase",16)}</span></span>')

def row(title, subtitle="", prefix="", suffix="", cls="", style=""):
    sub = f'<div class="subtitle">{subtitle}</div>' if subtitle else ""
    pre = f'<div class="prefix">{prefix}</div>' if prefix else ""
    suf = f'<div class="suffix">{suffix}</div>' if suffix else ""
    return f'<div class="row {cls}" style="{style}">{pre}<div class="rtext"><div class="title">{title}</div>{sub}</div>{suf}</div>'

def group(title, rows, desc="", suffix="", style=""):
    hdr = ""
    if title or suffix:
        hdr = (f'<div class="ghead"><div><div class="gtitle">{title}</div>'
               f'{f"<div class=gdesc>{desc}</div>" if desc else ""}</div><div>{suffix}</div></div>')
    return f'<div class="pgroup" style="{style}">{hdr}<div class="boxed">{"".join(rows)}</div></div>'

def pill(text, kind=""):
    return f'<span class="pill {kind}">{text}</span>'

def dot(state):
    return f'<span class="sdot {state}"></span>'

def levelbar(frac, w="100%", kind=""):
    return f'<span class="level {kind}" style="width:{w}"><i style="width:{frac*100:.1f}%"></i></span>'

def window_controls():
    return f'<span class="wctl">{ic("window-close", 16)}</span>'

CSS = r"""
@font-face{font-family:'Inter';src:local('Inter')}
*{box-sizing:border-box;margin:0;padding:0}
:root{
 --window-bg:#fafafb; --view-bg:#ffffff; --header-bg:#ffffff; --sidebar-bg:#ebebed; --sidebar-hdr:#ebebed;
 --card-bg:#ffffff; --fg:rgba(0,0,6,.8); --fg-solid:#2e2e33; --dimfg:rgba(0,0,6,.5); --border:rgba(0,0,6,.08);
 --shade:rgba(0,0,6,.12); --btn:rgba(0,0,6,.08); --btn-hover:rgba(0,0,6,.12); --sel:rgba(0,0,6,.1);
 --accent:#3584e4; --accent-text:#0461be; --accent-weak:rgba(53,132,228,.14);
 --success:#26a269; --success-text:#1b8553; --warning:#e5a50a; --warning-text:#9c6e03; --error:#e01b24; --error-text:#c30000;
 --dialog-bg:#fafafb; --popover-bg:#ffffff; --code-bg:#ffffff; --backdrop:#c0bfbc;
}
.dark{
 --window-bg:#222226; --view-bg:#1d1d20; --header-bg:#2e2e32; --sidebar-bg:#2e2e32; --sidebar-hdr:#2e2e32;
 --card-bg:rgba(255,255,255,.08); --fg:#ffffff; --fg-solid:#fff; --dimfg:rgba(255,255,255,.55); --border:rgba(255,255,255,.08);
 --shade:rgba(0,0,6,.36); --btn:rgba(255,255,255,.1); --btn-hover:rgba(255,255,255,.15); --sel:rgba(255,255,255,.1);
 --accent:#3584e4; --accent-text:#78aeed; --accent-weak:rgba(53,132,228,.25);
 --success:#26a269; --success-text:#8ff0a4; --warning:#cd9309; --warning-text:#f8e45c; --error:#c01c28; --error-text:#ff7b63;
 --dialog-bg:#36363a; --popover-bg:#36363a; --code-bg:#1d1d20; --backdrop:#1a1a1c;
}
html,body{width:WIDTHpx;height:HEIGHTpx;overflow:hidden}
body{font-family:'Inter',sans-serif;font-size:14.5px;color:var(--fg);background:var(--backdrop);
     font-feature-settings:"tnum" 0;-webkit-font-smoothing:antialiased;position:relative}
body.dark{background:#141416}
.ic{display:inline-block;flex:none;background:currentColor;-webkit-mask-size:contain;-webkit-mask-repeat:no-repeat;-webkit-mask-position:center;vertical-align:middle}
.dim{opacity:.55}
.caption{font-size:12.5px}
.heading{font-weight:700}
.title-1{font-size:30px;font-weight:800}
.title-2{font-size:25px;font-weight:800}
.title-3{font-size:21px;font-weight:700}
.title-4{font-size:17.5px;font-weight:700}
.mono{font-family:'JetBrains Mono',monospace;font-size:13px}
.oslogo{display:inline-block;flex:none}
.window{position:absolute;left:20px;top:20px;right:20px;bottom:20px;background:var(--window-bg);border-radius:13px;overflow:hidden;
  box-shadow:0 0 0 1px rgba(0,0,0,.18),0 4px 12px rgba(0,0,0,.18),0 18px 48px rgba(0,0,0,.25);display:flex}
.dark .window{box-shadow:0 0 0 1px rgba(0,0,0,.7),0 4px 12px rgba(0,0,0,.4),0 18px 48px rgba(0,0,0,.5)}
.sidebar{width:290px;flex:none;background:var(--sidebar-bg);display:flex;flex-direction:column;box-shadow:inset -1px 0 var(--border);position:relative}
.main{flex:1;display:flex;flex-direction:column;min-width:0;background:var(--view-bg)}
.headerbar{height:47px;flex:none;display:flex;align-items:center;gap:6px;padding:0 7px;background:var(--header-bg);box-shadow:inset 0 -1px var(--shade);position:relative;z-index:2}
.sidebar .headerbar{background:var(--sidebar-hdr);box-shadow:none}
.headerbar .htitle{position:absolute;left:0;right:0;text-align:center;font-weight:700;pointer-events:none}
.headerbar .htitle .sub{display:block;font-weight:400;font-size:12.5px;opacity:.55;margin-top:-1px}
.spacer{flex:1}
.btn{display:inline-flex;align-items:center;justify-content:center;gap:6px;height:34px;min-width:34px;padding:0 12px;border-radius:6px;background:var(--btn);font-weight:600;white-space:nowrap;flex:none}
.btn.icon-only{padding:0;width:34px}
.btn.flat{background:transparent}
.btn.flat.hl{background:var(--btn)}
.btn.suggested{background:var(--accent);color:#fff}
.btn.destructive{background:var(--error);color:#fff}
.btn.destructive-text{color:var(--error-text)}
.btn.pillb{border-radius:999px;height:44px;padding:0 32px}
.btn.circular{border-radius:50%;padding:0;width:34px}
.btn.small{height:28px;min-width:28px;padding:0 9px;font-size:13.5px}
.btn.small.icon-only{width:28px;padding:0}
.btn .dd{margin-right:-4px;opacity:.9}
.linked{display:inline-flex;flex:none}
.linked .btn{border-radius:0;margin-right:1px}
.linked .btn:first-child{border-radius:6px 0 0 6px}
.linked .btn:last-child{border-radius:0 6px 6px 0;margin-right:0}
.wctl{width:24px;height:24px;border-radius:50%;background:var(--btn);display:inline-flex;align-items:center;justify-content:center;margin:0 5px 0 6px;flex:none}
.wctl .ic{width:14px!important;height:14px!important}
.switch{display:inline-block;width:48px;height:26px;border-radius:13px;background:rgba(0,0,6,.15);position:relative;flex:none;vertical-align:middle}
.dark .switch{background:rgba(255,255,255,.15)}
.switch i{position:absolute;top:3px;left:3px;width:20px;height:20px;border-radius:50%;background:#fff;box-shadow:0 2px 4px rgba(0,0,0,.2)}
.switch.on{background:var(--accent)} .switch.on i{left:25px}
.check{display:inline-flex;align-items:center;justify-content:center;width:20px;height:20px;border-radius:6px;box-shadow:inset 0 0 0 2px rgba(0,0,6,.2);flex:none;color:#fff}
.dark .check{box-shadow:inset 0 0 0 2px rgba(255,255,255,.25)}
.check.on{background:var(--accent);box-shadow:none}
.radio{display:inline-block;width:20px;height:20px;border-radius:50%;box-shadow:inset 0 0 0 2px rgba(0,0,6,.2);position:relative;flex:none}
.radio.on{background:var(--accent);box-shadow:none} .radio.on i{position:absolute;left:6px;top:6px;width:8px;height:8px;border-radius:50%;background:#fff}
.entry{display:inline-flex;align-items:center;gap:8px;height:34px;padding:0 10px;border-radius:6px;background:var(--btn);min-width:0}
.entry.focus{box-shadow:0 0 0 2px var(--accent) inset}
.dropdown{display:inline-flex;align-items:center;gap:8px;height:34px;padding:0 8px 0 12px;border-radius:6px;background:var(--btn);font-weight:600;white-space:nowrap}
.dropdown.flat{background:transparent}
.spin{display:inline-flex;align-items:center;height:34px;border-radius:6px;background:var(--btn);overflow:hidden}
.spin .val{padding:0 6px 0 12px;min-width:44px;text-align:right;font-variant-numeric:tabular-nums}
.spin .dim{padding-right:8px}
.spin .sb{width:34px;height:34px;display:inline-flex;align-items:center;justify-content:center;box-shadow:inset 1px 0 var(--border)}
/* tab bar */
.tabbar{height:42px;flex:none;display:flex;align-items:center;gap:4px;padding:0 6px;background:var(--header-bg);box-shadow:inset 0 -1px var(--shade);position:relative;z-index:1}
.tab{height:32px;display:flex;align-items:center;gap:8px;padding:0 8px 0 10px;border-radius:6px;flex:1;max-width:240px;min-width:0;font-weight:400;position:relative}
.tab.active{background:var(--sel)}
.tab.pinned{flex:none;width:42px;justify-content:center;padding:0}
.tab .tname{flex:1;text-align:center;overflow:hidden;white-space:nowrap;text-overflow:ellipsis}
.tab .tclose{opacity:.6}
.tab+.tab:not(.active)::before{content:"";position:absolute;left:-3px;top:9px;bottom:9px;width:1px;background:var(--shade)}
.tab.active+.tab::before{display:none}
/* sidebar list */
.side-scroll{flex:1;overflow:hidden;padding:0 8px 8px}
.srow{position:relative;display:flex;align-items:center;gap:10px;height:38px;padding:0 8px;border-radius:7px;white-space:nowrap}
.srow.sel{background:var(--sel)}
.srow .sname{flex:1;overflow:hidden;text-overflow:ellipsis}
.srow.tall{height:48px}
.srow .s2{display:block;font-size:12px;opacity:.55;margin-top:1px}
.ssection{display:flex;align-items:center;gap:8px;padding:14px 8px 6px;font-size:13px;font-weight:700;opacity:1}
.ssection .lbl{opacity:.6}
.indent1{padding-left:22px} .indent2{padding-left:40px}
.sdot{display:inline-block;width:9px;height:9px;border-radius:50%;flex:none}
.sdot.running{background:var(--success)} .sdot.paused{background:var(--warning)} .sdot.saved{background:var(--accent)}
.sdot.off{box-shadow:inset 0 0 0 1.5px var(--dimfg)} .sdot.error{background:var(--error)}
.sdot.big{width:11px;height:11px}
/* boxed lists */
.pgroup{margin-bottom:24px}
.ghead{display:flex;align-items:flex-end;justify-content:space-between;margin:0 2px 10px}
.gtitle{font-weight:700}
.gdesc{font-size:13px;opacity:.55;margin-top:2px}
.boxed{background:var(--card-bg);border-radius:12px;box-shadow:0 0 0 1px rgba(0,0,6,.03),0 1px 3px 1px rgba(0,0,6,.07),0 2px 6px 2px rgba(0,0,6,.03);overflow:hidden}
.dark .boxed{box-shadow:0 0 0 1px rgba(0,0,6,.03),0 1px 3px 1px rgba(0,0,6,.07),0 2px 6px 2px rgba(0,0,6,.03)}
.row{display:flex;align-items:center;gap:12px;min-height:52px;padding:8px 12px 8px 14px}
.row+.row{box-shadow:inset 0 1px var(--border)}
.row .rtext{flex:1;min-width:0}
.row .title{line-height:1.3}
.row .subtitle{font-size:13px;opacity:.55;line-height:1.35;margin-top:1px}
.row .suffix{display:flex;align-items:center;gap:8px;flex:none}
.row .prefix{display:flex;align-items:center;flex:none}
.row.sel{background:var(--accent-weak)}
.row.prop .title{font-size:13px;opacity:.55}
.row.prop .subtitle{font-size:14.5px;opacity:1;margin-top:2px}
.card{background:var(--card-bg);border-radius:12px;box-shadow:0 0 0 1px rgba(0,0,6,.03),0 1px 3px 1px rgba(0,0,6,.07),0 2px 6px 2px rgba(0,0,6,.03)}
.pill{display:inline-flex;align-items:center;height:22px;padding:0 9px;border-radius:11px;font-size:12px;font-weight:700;background:var(--btn);white-space:nowrap}
.pill.running{background:rgba(38,162,105,.16);color:var(--success-text)}
.pill.paused{background:rgba(229,165,10,.2);color:var(--warning-text)}
.pill.saved{background:var(--accent-weak);color:var(--accent-text)}
.pill.error{background:rgba(224,27,36,.15);color:var(--error-text)}
.pill.solid{background:rgba(30,30,34,.78);color:#fff}.pill.running.solid{background:#26a269;color:#fff}.pill.paused.solid{background:#e5a50a;color:#fff}.pill.saved.solid{background:#3584e4;color:#fff}
.pill.accent{background:var(--accent);color:#fff}
.level{display:inline-block;height:8px;border-radius:4px;background:rgba(0,0,6,.1);overflow:hidden;vertical-align:middle}
.dark .level{background:rgba(255,255,255,.12)}
.level i{display:block;height:100%;background:var(--accent);border-radius:4px}
.level.warn i{background:var(--warning)} .level.ok i{background:var(--success)}
.banner{display:flex;align-items:center;gap:12px;min-height:46px;padding:6px 8px 6px 16px;background:var(--accent-weak);font-weight:400}
.banner.warn{background:rgba(229,165,10,.22)}
.screenbox{position:relative;overflow:hidden;flex:none;background:#000}
.guest{position:absolute;left:0;top:0;width:1920px;height:1080px;overflow:hidden}
.toast{position:absolute;left:50%;transform:translateX(-50%);bottom:24px;background:#353538;color:#fff;border-radius:999px;display:flex;align-items:center;gap:12px;padding:6px 6px 6px 20px;box-shadow:0 2px 8px rgba(0,0,0,.3);z-index:20;font-weight:400}
.toast .btn{background:rgba(255,255,255,.1);color:#fff}
.osd{background:rgba(0,0,0,.72);color:#fff;border-radius:999px}
.dialog-scrim{position:absolute;inset:20px;border-radius:13px;background:rgba(0,0,0,.32);z-index:10}
.dialog{position:absolute;z-index:11;background:var(--dialog-bg);border-radius:14px;overflow:hidden;display:flex;flex-direction:column;
  box-shadow:0 0 0 1px rgba(0,0,6,.1),0 10px 30px rgba(0,0,0,.25),0 30px 80px rgba(0,0,0,.3)}
.dialog .headerbar{background:var(--dialog-bg);box-shadow:none}
.dark .dialog .headerbar{background:var(--dialog-bg)}
.popover{position:absolute;z-index:30;background:var(--popover-bg);border-radius:12px;padding:6px;box-shadow:0 0 0 1px rgba(0,0,6,.1),0 6px 18px rgba(0,0,0,.22)}
.popover .mi{display:flex;align-items:center;gap:12px;height:34px;padding:0 12px;border-radius:6px;white-space:nowrap}
.popover .mi.hl{background:var(--sel)}
.popover .mi .acc{margin-left:auto;padding-left:24px;opacity:.55;font-size:13px}
.popover .sep{height:1px;background:var(--border);margin:6px 0}
.vswitch{display:inline-flex;gap:2px;height:34px;align-items:stretch}
.vswitch span.v{display:inline-flex;align-items:center;gap:7px;padding:0 14px;border-radius:6px;font-weight:700}
.vswitch span.v.on{background:var(--sel)}
.toggle-group{display:inline-flex;padding:3px;gap:3px;border-radius:9px;background:var(--btn)}
.toggle-group span{display:inline-flex;align-items:center;gap:6px;height:28px;padding:0 12px;border-radius:6px;font-weight:600}
.toggle-group span.on{background:var(--view-bg);box-shadow:0 1px 3px rgba(0,0,0,.15)}
.dark .toggle-group span.on{background:rgba(255,255,255,.18)}
.tbl{width:100%;border-collapse:collapse}
.tbl th{text-align:left;font-size:12.5px;font-weight:700;opacity:.6;padding:8px 12px;border-bottom:1px solid var(--border);white-space:nowrap}
.tbl td{padding:0 12px;height:44px;border-bottom:1px solid var(--border);white-space:nowrap}
.tbl tr.sel td{background:var(--accent-weak)}
.tbl tr:last-child td{border-bottom:none}
.kbd{display:inline-block;font-size:11.5px;font-weight:700;padding:1px 6px;border-radius:5px;background:var(--btn);margin-left:2px}
.statusbar{height:32px;flex:none;display:flex;align-items:center;gap:14px;padding:0 12px;background:var(--header-bg);box-shadow:inset 0 1px var(--shade);font-size:12.5px}
.annot{position:absolute;z-index:50;background:#ff7800;color:#fff;font:700 12px 'Inter';border-radius:11px;min-width:22px;height:22px;padding:0 7px;display:flex;align-items:center;justify-content:center;box-shadow:0 0 0 2px #fff,0 2px 6px rgba(0,0,0,.3)}
"""

def page(body, w=1440, h=900, dark=False, extra_css=""):
    css = CSS.replace("WIDTH", str(w)).replace("HEIGHT", str(h))
    return (f'<!DOCTYPE html><html><head><meta charset="utf-8"><style>{css}{extra_css}</style></head>'
            f'<body class="{"dark" if dark else ""}">{body}</body></html>')

CSS += ".tg{position:absolute;display:block;pointer-events:none}.tg.v{width:0;border-left:1.5px dotted rgba(0,0,6,.32)}.tg.h{height:0;border-top:1.5px dotted rgba(0,0,6,.32)}.dark .tg.v{border-left-color:rgba(255,255,255,.3)}.dark .tg.h{border-top-color:rgba(255,255,255,.3)}"
