import sys, subprocess, os
sys.path.insert(0, os.path.dirname(__file__))
from pages import PAGES
out = sys.argv[1]; os.makedirs(out, exist_ok=True)
only = sys.argv[2:] 
os.makedirs("/home/user/mock/html", exist_ok=True)
for name, (fn, dark) in PAGES.items():
    if only and name not in only: continue
    html = fn(dark)
    w, h = (1440, 810) if name.startswith("10-") else (1440, 900)
    p = f"/home/user/mock/html/{name}.html"
    open(p, "w").write(html)
    subprocess.run(["google-chrome", "--headless=new", "--no-sandbox", "--disable-gpu", "--hide-scrollbars",
                    f"--window-size={w},{h}", "--force-device-scale-factor=1", f"--screenshot={out}/{name}.png", "file://" + p],
                   check=True, capture_output=True, timeout=60)
    print("ok", name)
