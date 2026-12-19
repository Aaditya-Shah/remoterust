#!/usr/bin/env python3
"""Draws the made-up remote desktops used by the demo and the demo device cards.

Every name, address and file on them is invented. They are generic "Windows 11 style",
"Windows 10 style", "Ubuntu style" and "Kali style" desktops drawn from shapes, the app's
own fonts (Inter, JetBrains Mono) and Phosphor icons; no logos or real screenshots.

Usage: python3 scripts/make_demo_desktops.py   (writes assets/demo/*.png)
"""
import math
import os
import random

from PIL import Image, ImageDraw, ImageFilter, ImageFont

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
FONTS = os.path.join(ROOT, "assets", "fonts")
OUT = os.path.join(ROOT, "assets", "demo")
W, H = 1600, 900
S = 2  # draw at 2x, then scale down for smooth edges


def font(name, size):
    return ImageFont.truetype(os.path.join(FONTS, name), int(size * S))


def ui(size):
    return font("Inter-Regular.ttf", size)


def ui_b(size):
    return font("Inter-SemiBold.ttf", size)


def mono(size):
    return font("JetBrainsMono-Regular.ttf", size)


def icon_font(size):
    return font("Phosphor.ttf", size)


ICON = {
    "folder": "\ue256", "terminal": "\ueae8", "gear": "\ue270", "globe": "\ue288", "search": "\ue30c",
    "file": "\ue230", "file_text": "\ue23a", "download": "\ue20c", "desktop": "\ue560", "house": "\ue2c2",
    "chat": "\ue168", "code": "\ue1bc", "grid": "\ue464", "wifi": "\ue4ea", "power": "\ue3da",
    "cloud": "\ue1aa", "user": "\ue4c2", "shield": "\ue40c", "star": "\ue46a", "clock": "\ue19a",
    "monitor": "\ue32e", "cpu": "\ue610", "lock": "\ue308", "x": "\ue4f6", "plus": "\ue3d4",
}


def p(v):
    return int(v * S)


def canvas():
    return Image.new("RGB", (W * S, H * S))


def gradient(img, stops, angle=0.6):
    """Diagonal multi-stop gradient."""
    w, h = img.size
    base = Image.new("RGB", (w, h))
    px = base.load()
    for y in range(0, h, 2):
        for x in range(0, w, 2):
            t = (x / w) * angle + (y / h) * (1 - angle)
            for i in range(len(stops) - 1):
                if stops[i][0] <= t <= stops[i + 1][0]:
                    a, b = stops[i], stops[i + 1]
                    k = (t - a[0]) / max(1e-6, b[0] - a[0])
                    c = tuple(int(a[1][j] + (b[1][j] - a[1][j]) * k) for j in range(3))
                    break
            else:
                c = stops[-1][1]
            px[x, y] = c
            if x + 1 < w:
                px[x + 1, y] = c
            if y + 1 < h:
                px[x, y + 1] = c
                if x + 1 < w:
                    px[x + 1, y + 1] = c
    img.paste(base)


def glow(img, cx, cy, r, color, alpha):
    layer = Image.new("RGBA", img.size, (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)
    d.ellipse([p(cx - r), p(cy - r), p(cx + r), p(cy + r)], fill=color + (alpha,))
    layer = layer.filter(ImageFilter.GaussianBlur(p(r * 0.45)))
    img.paste(Image.alpha_composite(img.convert("RGBA"), layer).convert("RGB"))


def shadow(img, box, radius, strength=110, blur=26, dy=10):
    layer = Image.new("RGBA", img.size, (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)
    x0, y0, x1, y1 = box
    d.rounded_rectangle([p(x0), p(y0 + dy), p(x1), p(y1 + dy)], p(radius), fill=(0, 0, 0, strength))
    layer = layer.filter(ImageFilter.GaussianBlur(p(blur)))
    img.paste(Image.alpha_composite(img.convert("RGBA"), layer).convert("RGB"))


def rrect(d, box, r, fill, outline=None, width=1):
    x0, y0, x1, y1 = box
    d.rounded_rectangle([p(x0), p(y0), p(x1), p(y1)], p(r), fill=fill, outline=outline, width=p(width) if outline else 0)


def text(d, xy, s, f, fill, anchor="la"):
    d.text((p(xy[0]), p(xy[1])), s, font=f, fill=fill, anchor=anchor)


def ic(d, xy, name, size, fill, anchor="mm"):
    d.text((p(xy[0]), p(xy[1])), ICON[name], font=icon_font(size), fill=fill, anchor=anchor)


def finish(img, name):
    os.makedirs(OUT, exist_ok=True)
    img = img.resize((W, H), Image.LANCZOS)
    img = img.convert("P", palette=Image.ADAPTIVE, colors=256).convert("RGB") if False else img
    img.save(os.path.join(OUT, name + ".png"), optimize=True)
    print("wrote", name)


def terminal_window(img, d, box, title, lines, bg, fg, bar, title_fg, prompt_colors=None, radius=10, dots=None):
    x0, y0, x1, y1 = box
    shadow(img, box, radius)
    d = ImageDraw.Draw(img)
    rrect(d, box, radius, bg)
    d.rounded_rectangle([p(x0), p(y0), p(x1), p(y0 + 34)], p(radius), fill=bar)
    d.rectangle([p(x0), p(y0 + 20), p(x1), p(y0 + 34)], fill=bar)
    text(d, ((x0 + x1) / 2, y0 + 17), title, ui_b(13), title_fg, "mm")
    if dots:
        for i, c in enumerate(dots):
            d.ellipse([p(x0 + 14 + i * 20), p(y0 + 11), p(x0 + 26 + i * 20), p(y0 + 23)], fill=c)
    y = y0 + 48
    f = mono(14.5)
    for segs in lines:
        x = x0 + 16
        for s, c in segs:
            d.text((p(x), p(y)), s, font=f, fill=c or fg)
            x += d.textlength(s, font=f) / S
        y += 22
    return d


# ---------------------------------------------------------------- Windows 11 style

def windows11():
    img = canvas()
    gradient(img, [(0, (10, 40, 110)), (0.45, (24, 92, 200)), (1, (150, 200, 255))], 0.55)
    for cx, cy, r, c, a in [(1050, 420, 360, (120, 190, 255), 150), (1180, 520, 260, (210, 235, 255), 120), (900, 600, 300, (40, 110, 230), 140)]:
        glow(img, cx, cy, r, c, a)
    d = ImageDraw.Draw(img)
    # Desktop icons
    for i, (name, label) in enumerate([("folder", "Projects"), ("file_text", "Notes.txt"), ("globe", "Browser"), ("gear", "Settings")]):
        y = 30 + i * 96
        ic(d, (60, y + 30), name, 36, (255, 255, 255))
        text(d, (60, y + 64), label, ui(12.5), (255, 255, 255), "mm")
    # File Explorer style window
    box = (250, 90, 1070, 640)
    shadow(img, box, 10)
    d = ImageDraw.Draw(img)
    rrect(d, box, 10, (243, 245, 249))
    d.rectangle([p(250), p(130), p(1070), p(131)], fill=(224, 227, 233))
    text(d, (270, 110), "Projects", ui_b(13), (30, 30, 36), "lm")
    for i, c in enumerate(["\u2014", "\u25a1", "\u2715"]):
        text(d, (980 + i * 34, 110), c, ui(13), (60, 60, 70), "mm")
    rrect(d, (270, 142, 1050, 176), 6, (255, 255, 255), (222, 225, 232))
    ic(d, (290, 159), "search", 15, (110, 110, 120))
    text(d, (306, 159), "Search Projects", ui(12.5), (130, 130, 140), "lm")
    # sidebar
    for i, (name, label) in enumerate([("house", "Home"), ("desktop", "Desktop"), ("download", "Downloads"), ("file", "Documents"), ("folder", "Projects"), ("cloud", "Cloud drive")]):
        y = 200 + i * 34
        if label == "Projects":
            rrect(d, (262, y - 14, 450, y + 14), 6, (220, 230, 248))
        ic(d, (284, y), name, 16, (70, 110, 200) if label != "Projects" else (30, 90, 210))
        text(d, (304, y), label, ui(13), (40, 40, 48), "lm")
    d.rectangle([p(462), p(186), p(463), p(630)], fill=(228, 231, 236))
    # file list
    text(d, (484, 200), "Name", ui_b(12), (90, 90, 100), "lm")
    text(d, (790, 200), "Date modified", ui_b(12), (90, 90, 100), "lm")
    text(d, (950, 200), "Size", ui_b(12), (90, 90, 100), "lm")
    rows = [("folder", "website", "18 Dec 2026, 21:04", ""), ("folder", "mobile-app", "17 Dec 2026, 14:22", ""), ("folder", "design", "15 Dec 2026, 09:10", ""),
            ("file_text", "roadmap.md", "19 Dec 2026, 08:41", "6 KB"), ("file", "budget-2027.xlsx", "16 Dec 2026, 18:30", "48 KB"),
            ("file", "pitch-deck.pptx", "12 Dec 2026, 11:05", "3.2 MB"), ("file_text", "meeting-notes.txt", "19 Dec 2026, 10:15", "2 KB")]
    for i, (k, n, dt, sz) in enumerate(rows):
        y = 236 + i * 34
        if i == 3:
            rrect(d, (474, y - 15, 1050, y + 15), 5, (229, 238, 252))
        ic(d, (494, y), k, 17, (240, 180, 40) if k == "folder" else (90, 120, 190))
        text(d, (514, y), n, ui(13), (30, 30, 36), "lm")
        text(d, (790, y), dt, ui(12.5), (100, 100, 110), "lm")
        text(d, (950, y), sz, ui(12.5), (100, 100, 110), "lm")
    # Weather / widget card
    box2 = (1120, 90, 1540, 330)
    shadow(img, box2, 14)
    d = ImageDraw.Draw(img)
    rrect(d, box2, 14, (250, 251, 253))
    text(d, (1144, 120), "Today", ui_b(14), (30, 30, 36), "lm")
    text(d, (1144, 175), "21\u00b0", ui_b(44), (30, 30, 36), "lm")
    text(d, (1250, 168), "Mostly sunny", ui(13), (80, 80, 90), "lm")
    text(d, (1250, 190), "High 24\u00b0  Low 13\u00b0", ui(12), (120, 120, 130), "lm")
    for i, (t, v) in enumerate([("Calendar", "Team sync at 11:00"), ("To do", "Send the invoice"), ("Focus", "45 min session")]):
        y = 240 + i * 28
        d.ellipse([p(1144), p(y - 4), p(1152), p(y + 4)], fill=[(60, 130, 240), (60, 180, 120), (240, 140, 50)][i])
        text(d, (1162, y), t + ":  " + v, ui(12.5), (60, 60, 70), "lm")
    # Taskbar (centered)
    d.rectangle([p(0), p(852), p(W), p(H)], fill=(232, 236, 244))
    d.rectangle([p(0), p(852), p(W), p(853)], fill=(210, 214, 222))
    icons = [("grid", (0, 103, 192)), ("search", (60, 60, 70)), ("folder", (240, 180, 40)), ("globe", (30, 120, 220)), ("terminal", (40, 40, 48)), ("chat", (90, 90, 200)), ("gear", (80, 80, 90))]
    x0 = W / 2 - len(icons) * 46 / 2 + 23
    for i, (k, c) in enumerate(icons):
        cx = x0 + i * 46
        if i == 2:
            rrect(d, (cx - 20, 858, cx + 20, 894), 6, (250, 251, 253))
            d.rounded_rectangle([p(cx - 6), p(892), p(cx + 6), p(895)], p(2), fill=(0, 103, 192))
        ic(d, (cx, 876), k, 21, c)
    ic(d, (1430, 876), "wifi", 16, (50, 50, 60))
    text(d, (1520, 868), "10:42 AM", ui(12), (30, 30, 36), "mm")
    text(d, (1520, 886), "19/12/2026", ui(11), (30, 30, 36), "mm")
    finish(img, "windows11")


# ---------------------------------------------------------------- Windows 10 style

def windows10():
    img = canvas()
    gradient(img, [(0, (6, 20, 50)), (0.55, (16, 60, 130)), (1, (40, 130, 210))], 0.7)
    for cx, cy, r in [(1100, 380, 320), (500, 650, 260)]:
        glow(img, cx, cy, r, (70, 160, 255), 90)
    d = ImageDraw.Draw(img)
    for i, (name, label) in enumerate([("monitor", "This PC"), ("folder", "Reports"), ("file_text", "todo.txt")]):
        y = 30 + i * 96
        ic(d, (56, y + 30), name, 36, (255, 255, 255))
        text(d, (56, y + 64), label, ui(12.5), (255, 255, 255), "mm")
    # Notepad-like editor
    box = (220, 80, 900, 560)
    shadow(img, box, 2)
    d = ImageDraw.Draw(img)
    rrect(d, box, 2, (255, 255, 255))
    d.rectangle([p(220), p(80), p(900), p(112)], fill=(255, 255, 255))
    text(d, (240, 96), "todo.txt - Notepad", ui(12.5), (30, 30, 30), "lm")
    for i, c in enumerate(["\u2014", "\u25a1", "\u2715"]):
        text(d, (820 + i * 30, 96), c, ui(12.5), (40, 40, 40), "mm")
    for i, m in enumerate(["File", "Edit", "Format", "View", "Help"]):
        text(d, (240 + i * 56, 124), m, ui(12), (40, 40, 40), "lm")
    d.rectangle([p(220), p(138), p(900), p(139)], fill=(230, 230, 230))
    for i, line in enumerate(["Office PC: things to do", "", "- Back up the Reports folder", "- Update the printer driver",
                              "- Install the new VPN client", "- Clear out Downloads", "", "Remote access works from home now."]):
        text(d, (236, 160 + i * 24), line, mono(14), (20, 20, 20), "lm")
    # Settings-like window
    box2 = (960, 140, 1520, 640)
    shadow(img, box2, 2)
    d = ImageDraw.Draw(img)
    rrect(d, box2, 2, (243, 243, 243))
    text(d, (980, 160), "Settings", ui(12.5), (30, 30, 30), "lm")
    text(d, (990, 210), "System", ui_b(24), (20, 20, 20), "lm")
    for i, (k, t, s) in enumerate([("monitor", "Display", "Brightness, night light, resolution"), ("wifi", "Network", "Connected, secured"),
                                   ("shield", "Update & Security", "You're up to date"), ("power", "Power & sleep", "Screen off after 10 minutes"), ("cloud", "Storage", "182 GB free of 476 GB")]):
        y = 270 + i * 70
        ic(d, (1010, y), k, 22, (0, 103, 192))
        text(d, (1040, y - 10), t, ui(14), (20, 20, 20), "lm")
        text(d, (1040, y + 12), s, ui(12), (100, 100, 100), "lm")
    # Taskbar (left)
    d.rectangle([p(0), p(860), p(W), p(H)], fill=(24, 26, 32))
    ic(d, (24, 880), "grid", 20, (255, 255, 255))
    rrect(d, (48, 866, 380, 894), 2, (250, 250, 250))
    ic(d, (64, 880), "search", 15, (90, 90, 90))
    text(d, (80, 880), "Type here to search", ui(12), (110, 110, 110), "lm")
    for i, (k, c) in enumerate([("folder", (240, 180, 40)), ("globe", (60, 150, 240)), ("file_text", (230, 230, 230)), ("gear", (200, 200, 200))]):
        cx = 410 + i * 48
        if i == 2:
            d.rectangle([p(cx - 22), p(860), p(cx + 22), p(H)], fill=(52, 56, 66))
            d.rectangle([p(cx - 22), p(897), p(cx + 22), p(H)], fill=(90, 160, 240))
        ic(d, (cx, 880), k, 20, c)
    text(d, (1540, 872), "3:18 PM", ui(11.5), (240, 240, 240), "mm")
    text(d, (1540, 888), "19/12/2026", ui(11.5), (240, 240, 240), "mm")
    finish(img, "windows10")


# ---------------------------------------------------------------- Ubuntu style

def ubuntu():
    img = canvas()
    gradient(img, [(0, (44, 0, 30)), (0.5, (119, 33, 111)), (1, (233, 84, 32))], 0.55)
    glow(img, 1200, 300, 300, (255, 140, 60), 110)
    glow(img, 500, 700, 280, (90, 20, 90), 160)
    d = ImageDraw.Draw(img)
    # top bar
    d.rectangle([p(0), p(0), p(W), p(30)], fill=(16, 16, 18))
    rrect(d, (10, 6, 96, 24), 9, (60, 60, 66))
    text(d, (53, 15), "Activities", ui(12), (240, 240, 240), "mm")
    text(d, (W / 2, 15), "Fri 19 Dec  10:42", ui_b(12.5), (240, 240, 240), "mm")
    ic(d, (1520, 15), "wifi", 14, (230, 230, 230))
    ic(d, (1546, 15), "power", 14, (230, 230, 230))
    # dock
    d.rectangle([p(0), p(30), p(70), p(H)], fill=(28, 24, 30))
    for i, (k, c) in enumerate([("globe", (240, 120, 40)), ("folder", (180, 160, 150)), ("terminal", (60, 60, 60)), ("code", (40, 130, 220)), ("gear", (130, 130, 140)), ("grid", (200, 200, 200))]):
        cy = 72 + i * 62
        rrect(d, (13, cy - 22, 57, cy + 22), 12, c if k != "grid" else (28, 24, 30))
        ic(d, (35, cy), k, 22, (255, 255, 255))
        if k == "terminal":
            d.ellipse([p(4), p(cy - 3), p(10), p(cy + 3)], fill=(233, 84, 32))
    ic(d, (35, 860), "grid", 22, (230, 230, 230))
    # Terminal
    g = (138, 226, 52)
    b = (114, 159, 207)
    w = (238, 238, 236)
    lines = [
        [("dev@ubuntu-dev", g), (":", w), ("~/projects/api", b), ("$ git pull", w)],
        [("Already up to date.", w)],
        [("dev@ubuntu-dev", g), (":", w), ("~/projects/api", b), ("$ docker compose ps", w)],
        [("NAME        IMAGE            STATUS          PORTS", w)],
        [("api-web-1   api-web:latest   Up 3 hours      0.0.0.0:8000->8000/tcp", w)],
        [("api-db-1    postgres:16      Up 3 hours      5432/tcp", w)],
        [("api-cache   redis:7          Up 3 hours      6379/tcp", w)],
        [("dev@ubuntu-dev", g), (":", w), ("~/projects/api", b), ("$ uptime", w)],
        [(" 10:42:07 up 9 days,  4:12,  1 user,  load average: 0.21, 0.30, 0.27", w)],
        [("dev@ubuntu-dev", g), (":", w), ("~/projects/api", b), ("$ ", w), ("\u2588", w)],
    ]
    terminal_window(img, d, (140, 90, 1000, 400 + 22 * 4), "dev@ubuntu-dev: ~/projects/api", lines, (48, 10, 36), w, (36, 36, 40), (230, 230, 230), radius=12)
    # Files window
    box = (1040, 160, 1530, 600)
    shadow(img, box, 12)
    d = ImageDraw.Draw(img)
    rrect(d, box, 12, (250, 250, 250))
    d.rounded_rectangle([p(1040), p(160), p(1530), p(200)], p(12), fill=(235, 235, 235))
    d.rectangle([p(1040), p(186), p(1530), p(200)], fill=(235, 235, 235))
    text(d, (1285, 180), "Home", ui_b(13), (40, 40, 40), "mm")
    for i, (n, k) in enumerate([("Desktop", "desktop"), ("Documents", "file"), ("Downloads", "download"), ("Music", "folder"), ("Pictures", "folder"), ("projects", "folder"), ("Videos", "folder"), ("snap", "folder")]):
        cx = 1110 + (i % 4) * 110
        cy = 270 + (i // 4) * 130
        ic(d, (cx, cy), "folder", 48, (233, 120, 60))
        text(d, (cx, cy + 46), n, ui(12.5), (50, 50, 50), "mm")
    finish(img, "ubuntu")


# ---------------------------------------------------------------- Kali style

def kali():
    img = canvas()
    gradient(img, [(0, (4, 8, 20)), (0.6, (10, 28, 60)), (1, (20, 70, 130))], 0.65)
    d = ImageDraw.Draw(img)
    rnd = random.Random(7)
    # soft geometric lines
    layer = Image.new("RGBA", img.size, (0, 0, 0, 0))
    ld = ImageDraw.Draw(layer)
    for i in range(26):
        x = rnd.randint(-200, W)
        ld.line([(p(x), p(H)), (p(x + 700), p(0))], fill=(60, 140, 230, rnd.randint(18, 50)), width=p(rnd.choice([1, 1, 2])))
    img.paste(Image.alpha_composite(img.convert("RGBA"), layer).convert("RGB"))
    glow(img, 1150, 420, 330, (40, 120, 230), 90)
    d = ImageDraw.Draw(img)
    # top panel
    d.rectangle([p(0), p(0), p(W), p(28)], fill=(18, 20, 26))
    rrect(d, (6, 4, 30, 24), 5, (37, 125, 220))
    ic(d, (18, 14), "grid", 13, (255, 255, 255))
    for i, (k, c) in enumerate([("folder", (200, 200, 210)), ("terminal", (200, 200, 210)), ("globe", (200, 200, 210)), ("code", (200, 200, 210))]):
        ic(d, (52 + i * 30, 14), k, 15, c)
    for i, n in enumerate(["1", "2", "3", "4"]):
        rrect(d, (720 + i * 30, 6, 744 + i * 30, 22), 4, (37, 125, 220) if i == 0 else (40, 44, 54))
        text(d, (732 + i * 30, 14), n, ui(11), (255, 255, 255), "mm")
    text(d, (1540, 14), "10:42", ui_b(12), (220, 220, 230), "mm")
    ic(d, (1490, 14), "wifi", 13, (220, 220, 230))
    # Desktop icons
    for i, (name, label) in enumerate([("monitor", "File System"), ("house", "Home"), ("folder", "reports")]):
        y = 50 + i * 92
        ic(d, (50, y + 28), name, 34, (220, 230, 245))
        text(d, (50, y + 60), label, ui(12), (230, 235, 245), "mm")
    # Terminal (zsh style)
    c = (66, 190, 255)
    g = (80, 220, 120)
    w = (225, 230, 240)
    y = (240, 200, 80)
    lines = [
        [("\u250c\u2500\u2500(", c), ("kali@kali-lab", (60, 140, 255)), (")-[", c), ("~", w), ("]", c)],
        [("\u2514\u2500", c), ("$ ", (60, 140, 255)), ("sudo apt update && sudo apt full-upgrade -y", w)],
        [("Get:1 http://http.kali.org/kali kali-rolling InRelease [41.5 kB]", w)],
        [("Fetched 48.3 MB in 6s (8,012 kB/s)", w)],
        [("All packages are up to date.", g)],
        [("\u250c\u2500\u2500(", c), ("kali@kali-lab", (60, 140, 255)), (")-[", c), ("~/lab", w), ("]", c)],
        [("\u2514\u2500", c), ("$ ", (60, 140, 255)), ("ip -brief address", w)],
        [("lo        UNKNOWN   127.0.0.1/8", w)],
        [("eth0      UP        10.20.30.14/24", w)],
        [("tailscale0 UNKNOWN  100.110.8.77/32", y)],
        [("\u250c\u2500\u2500(", c), ("kali@kali-lab", (60, 140, 255)), (")-[", c), ("~/lab", w), ("]", c)],
        [("\u2514\u2500", c), ("$ ", (60, 140, 255)), ("\u2588", w)],
    ]
    terminal_window(img, d, (170, 80, 1060, 400 + 22 * 6), "kali@kali-lab: ~/lab", lines, (14, 18, 28), w, (30, 34, 44), (220, 225, 235), radius=8)
    # System monitor
    box = (1100, 140, 1530, 520)
    shadow(img, box, 8)
    d = ImageDraw.Draw(img)
    rrect(d, box, 8, (24, 28, 38))
    text(d, (1315, 160), "System monitor", ui_b(13), (220, 225, 235), "mm")
    for i, (lbl, val, col) in enumerate([("CPU", 0.23, (60, 140, 255)), ("Memory", 0.41, (80, 220, 120)), ("Disk", 0.58, (240, 200, 80)), ("Network", 0.12, (230, 90, 120))]):
        yy = 210 + i * 72
        text(d, (1124, yy), lbl, ui(13), (200, 205, 215), "lm")
        text(d, (1506, yy), f"{int(val * 100)}%", ui_b(13), (220, 225, 235), "rm")
        rrect(d, (1124, yy + 16, 1506, yy + 28), 6, (40, 46, 60))
        rrect(d, (1124, yy + 16, 1124 + (1506 - 1124) * val, yy + 28), 6, col)
    finish(img, "kali")


if __name__ == "__main__":
    windows11()
    windows10()
    ubuntu()
    kali()
