#!/usr/bin/env python3
"""Turns a clean demo recording into launch-style videos.

Input: a recording made with RR_RECORD_CLEAN=1 (no captions or title cards), plus the
`.events.json` and `.track.json` the app writes next to it. Output, 1920x1080 at 30 fps:

  <out>-sfx.mp4    sound effects only
  <out>-music.mp4  sound effects and music
  <out>-voice.mp4  sound effects, music and the narrator (flite voice)
  <out>-30s.mp4    a 30-second launch cut with sound effects and music

The edit puts the app in a framed window on an animated background, follows the cursor with
smooth zooms, adds kinetic titles, arrows with labels and transitions, and a branded intro and
outro. Everything (graphics, music, sounds) is made here; no stock media is used.

Usage: python3 scripts/edit_launch_video.py clean.mp4 out_prefix
"""
import json
import math
import os
import subprocess
import sys
import wave

import numpy as np
from PIL import Image, ImageDraw, ImageFilter, ImageFont

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(HERE)
sys.path.insert(0, HERE)
import make_demo_audio as mda  # noqa: E402
import make_demo_music as mdm  # noqa: E402

OW, OH, FPS = 1920, 1080, 30
FONTS = os.path.join(ROOT, "assets", "fonts")
ACCENT = (255, 107, 53)
ACCENT2 = (124, 92, 255)
WIN_W, WIN_H = 1520, 855
WIN_CX, WIN_CY = OW // 2, 610
RADIUS = 18


def font(name, size):
    return ImageFont.truetype(os.path.join(FONTS, name), int(size))


F_TITLE = font("Inter-SemiBold.ttf", 52)
F_SUB = font("Inter-Regular.ttf", 23)
F_LABEL = font("Inter-SemiBold.ttf", 22)
F_BIG = font("Inter-SemiBold.ttf", 96)
F_HUGE = font("Inter-SemiBold.ttf", 120)
F_TAG = font("Inter-Regular.ttf", 34)
F_SMALL = font("Inter-Regular.ttf", 22)
F_BRAND = font("Inter-SemiBold.ttf", 22)
F_PUNCH = font("Inter-SemiBold.ttf", 84)


def ease_out(x):
    x = min(1.0, max(0.0, x))
    return 1 - (1 - x) ** 3


def ease_in_out(x):
    x = min(1.0, max(0.0, x))
    return 4 * x ** 3 if x < 0.5 else 1 - (-2 * x + 2) ** 3 / 2


def back_out(x):
    x = min(1.0, max(0.0, x))
    c = 1.70158
    return 1 + (c + 1) * (x - 1) ** 3 + c * (x - 1) ** 2


def clamp(v, a, b):
    return max(a, min(b, v))


# ---------------------------------------------------------------- static layers

def make_background():
    """A dark brand gradient with soft glows, larger than the frame so it can drift."""
    w, h = OW + 240, OH + 160
    y, x = np.mgrid[0:h, 0:w].astype(np.float32)
    base = np.zeros((h, w, 3), np.float32)
    top = np.array([12, 10, 28], np.float32)
    bot = np.array([22, 12, 40], np.float32)
    k = (y / h)[..., None]
    base[:] = top * (1 - k) + bot * k
    for cx, cy, r, col, a in [(0.18, 0.2, 520, (124, 92, 255), 0.55), (0.85, 0.85, 560, (255, 107, 53), 0.42), (0.75, 0.1, 380, (60, 120, 255), 0.30)]:
        d = np.sqrt((x - cx * w) ** 2 + (y - cy * h) ** 2) / r
        g = np.exp(-d * d * 1.6)[..., None] * a
        base += g * np.array(col, np.float32)
    # faint grid
    grid = ((x % 64 < 1) | (y % 64 < 1)).astype(np.float32)[..., None] * 6
    base += grid
    return Image.fromarray(np.clip(base, 0, 255).astype(np.uint8))


def rounded_mask(w, h, r):
    m = Image.new("L", (w * 2, h * 2), 0)
    ImageDraw.Draw(m).rounded_rectangle([0, 0, w * 2 - 1, h * 2 - 1], r * 2, fill=255)
    return m.resize((w, h), Image.LANCZOS)


def make_shadow(w, h, r):
    pad = 90
    s = Image.new("L", (w + pad * 2, h + pad * 2), 0)
    ImageDraw.Draw(s).rounded_rectangle([pad, pad + 24, pad + w, pad + h + 24], r, fill=200)
    return s.filter(ImageFilter.GaussianBlur(38)), pad


# ---------------------------------------------------------------- camera

class Camera:
    """Smooth zoom and pan inside the app window, following the cursor."""

    def __init__(self, track, scenes, zooms, src_w, src_h, focus=None):
        self.focus = focus or {}
        self.t = np.array([p[0] for p in track])
        self.x = np.array([p[1] for p in track])
        self.y = np.array([p[2] for p in track])
        self.scenes = scenes
        self.zooms = zooms
        self.sw, self.sh = src_w, src_h
        self.cache = {}
        self._precompute()

    def cursor(self, t):
        return float(np.interp(t, self.t, self.x)), float(np.interp(t, self.t, self.y))

    def scene_at(self, t):
        idx = -1
        for i, s in enumerate(self.scenes):
            if s <= t:
                idx = i
        return idx

    def target_zoom(self, t):
        z = 1.0
        for i, s in enumerate(self.scenes):
            if s <= t:
                z = self.zooms[i]
                since = t - s
                if since < 0.9:  # start each scene wide, then move in
                    z = 1.0
        return z

    def _precompute(self):
        dt = 1.0 / FPS
        n = int((self.t[-1] + 10) * FPS)
        z, fx, fy = 1.0, self.sw / 2, self.sh / 2
        self.zs, self.fxs, self.fys = [], [], []
        for i in range(n):
            t = i * dt
            cx, cy = self.cursor(t)
            si = self.scene_at(t)
            if si in self.focus and t - self.scenes[si] >= 0.9:
                cx, cy = self.focus[si][0] * self.sw, self.focus[si][1] * self.sh
            tz = self.target_zoom(t)
            z += (tz - z) * (1 - math.exp(-dt / 0.45))
            fx += (cx - fx) * (1 - math.exp(-dt / 0.38))
            fy += (cy - fy) * (1 - math.exp(-dt / 0.38))
            self.zs.append(z)
            self.fxs.append(fx)
            self.fys.append(fy)

    def at(self, t):
        i = clamp(int(round(t * FPS)), 0, len(self.zs) - 1)
        z = self.zs[i]
        cw, ch = self.sw / z, self.sh / z
        cx = clamp(self.fxs[i], cw / 2, self.sw - cw / 2)
        cy = clamp(self.fys[i], ch / 2, self.sh - ch / 2)
        return z, (cx - cw / 2, cy - ch / 2, cx + cw / 2, cy + ch / 2)

    def to_screen(self, t, px, py, win_box):
        """A point in the recording -> a point on the output frame."""
        _, (x0, y0, x1, y1) = self.at(t)
        wx0, wy0, wx1, wy1 = win_box
        return wx0 + (px - x0) / (x1 - x0) * (wx1 - wx0), wy0 + (py - y0) / (y1 - y0) * (wy1 - wy0)


# ---------------------------------------------------------------- drawing helpers

def text_size(d, s, f):
    b = d.textbbox((0, 0), s, font=f)
    return b[2] - b[0], b[3] - b[1]


def kinetic_words(d, x, y, words, f, t0, t, color, stagger=0.06, rise=26, out_at=None):
    """Words slide up and fade in one after another (and fade out at out_at)."""
    cx = x
    for i, w in enumerate(words):
        k = ease_out((t - t0 - i * stagger) / 0.45)
        if out_at is not None:
            k *= 1 - ease_in_out((t - out_at) / 0.3)
        if k > 0.01:
            a = int(255 * k)
            d.text((cx, y + (1 - k) * rise), w, font=f, fill=color + (a,))
        cx += d.textlength(w + " ", font=f)
    return cx - x


def arrow(d, p0, p1, k, color, width=5):
    """A curved arrow from p0 to p1, drawn on as k goes 0 -> 1."""
    (x0, y0), (x1, y1) = p0, p1
    mx, my = (x0 + x1) / 2, (y0 + y1) / 2
    nx, ny = -(y1 - y0), (x1 - x0)
    ln = math.hypot(nx, ny) or 1
    bend = 0.22 * math.hypot(x1 - x0, y1 - y0)
    cxp, cyp = mx + nx / ln * bend, my + ny / ln * bend
    steps = 40
    m = max(2, int(steps * k))
    pts = []
    for i in range(m + 1):
        u = i / steps
        if u > k:
            u = k
        bx = (1 - u) ** 2 * x0 + 2 * (1 - u) * u * cxp + u * u * x1
        by = (1 - u) ** 2 * y0 + 2 * (1 - u) * u * cyp + u * u * y1
        pts.append((bx, by))
    if len(pts) >= 2:
        d.line(pts, fill=color, width=width, joint="curve")
    if k > 0.95 and len(pts) >= 2:
        (ax, ay), (bx, by) = pts[-2], pts[-1]
        ang = math.atan2(by - ay, bx - ax)
        size = 18
        left = (bx - size * math.cos(ang - 0.45), by - size * math.sin(ang - 0.45))
        right = (bx - size * math.cos(ang + 0.45), by - size * math.sin(ang + 0.45))
        d.polygon([(bx, by), left, right], fill=color)


def label_pill(d, x, y, s, k, anchor_right=False):
    if k <= 0.01:
        return (x, y, x, y)
    tw, th = text_size(d, s, F_LABEL)
    pw, ph = tw + 40, 50
    sc = back_out(k)
    pw2, ph2 = pw * sc, ph * sc
    x0 = x - pw2 if anchor_right else x
    box = (x0, y - ph2 / 2, x0 + pw2, y + ph2 / 2)
    a = int(255 * min(1, k * 1.4))
    d.rounded_rectangle(box, radius=ph2 / 2, fill=(20, 16, 36, int(235 * min(1, k * 1.4))), outline=ACCENT + (a,), width=2)
    if sc > 0.6:
        d.text(((box[0] + box[2]) / 2, (box[1] + box[3]) / 2), s, font=F_LABEL, fill=(255, 255, 255, a), anchor="mm")
    return box


def glow_dot(d, x, y, k):
    r = 10 + 30 * k
    a = int(200 * (1 - k))
    d.ellipse([x - r, y - r, x + r, y + r], outline=ACCENT + (a,), width=4)
    d.ellipse([x - 7, y - 7, x + 7, y + 7], fill=ACCENT + (int(220 * (1 - k * 0.5)),))


# ---------------------------------------------------------------- the edit

# Labels with arrows, for targets that stay on screen after the cursor reaches them.
CALLOUTS = {
    "card:studio-win11": "Live picture of the last session",
    "card:iphone-15": "Phones connect to this PC",
    "ed:autosudo": "Auto sudo",
    "rdp:start": "Windows key goes to the remote PC",
    "tunnel:Pi-hole admin": "Tunnels in one click",
    "share:start": "Share this PC",
    "share:chat": "Built-in chat",
}
ZOOMS = [1.22, 1.35, 1.55, 1.55, 1.75, 1.3, 1.12, 1.12, 1.75, 1.4, 1.3, 1.3, 1.2, 1.0]
# Terminal scenes look at the text (top left), not at the idle cursor.
FOCUS = {4: (0.25, 0.2), 8: (0.25, 0.2)}


class Edit:
    def __init__(self, video, ev, track):
        self.video = video
        self.ev = ev
        probe = subprocess.run(["ffprobe", "-v", "error", "-select_streams", "v:0", "-show_entries", "stream=width,height", "-of", "csv=p=0", video],
                               check=True, stdout=subprocess.PIPE, text=True).stdout.strip().split(",")
        self.sw, self.sh = int(probe[0]), int(probe[1])
        self.scenes = [v["t"] - 0.15 for v in ev["voice"][1:]]
        self.script_end = ev["end"] - 5.0
        self.intro = 4.6
        self.cam = Camera(track, self.scenes, ZOOMS, self.sw, self.sh, FOCUS)
        self.bg = make_background()
        self.mask = rounded_mask(WIN_W, WIN_H, RADIUS)
        self.shadow, self.spad = make_shadow(WIN_W, WIN_H, RADIUS)
        logo = Image.open(os.path.join(ROOT, "assets", "icon", "remoterust-512.png")).convert("RGBA")
        self.logo = logo
        self.logo_cache = {}
        self.callouts = [(m["t"] + m["secs"], m["key"], CALLOUTS[m["key"]]) for m in ev["moves"] if m["key"] in CALLOUTS]
        self.captions = ev["captions"]

    def logo_at(self, size):
        size = int(size)
        if size not in self.logo_cache:
            self.logo_cache[size] = self.logo.resize((size, size), Image.LANCZOS)
        return self.logo_cache[size]

    def background(self, t):
        ox = int(120 + 100 * math.sin(t * 0.12))
        oy = int(80 + 60 * math.cos(t * 0.09))
        return self.bg.crop((ox, oy, ox + OW, oy + OH)).copy()

    def window_box(self, t, scale_extra=1.0, dy=0.0):
        w, h = WIN_W * scale_extra, WIN_H * scale_extra
        return (WIN_CX - w / 2, WIN_CY - h / 2 + dy, WIN_CX + w / 2, WIN_CY + h / 2 + dy)

    def transition(self, t):
        """0..1 bump around each scene change."""
        best = 0.0
        for s in self.scenes[1:]:
            d = abs(t - s)
            if d < 0.35:
                best = max(best, 1 - d / 0.35)
        return best

    def compose(self, frame, t, show_titles=True, title_for=None, window_k=None):
        """frame: PIL RGB recording frame at time t (recording time)."""
        out = self.background(t)
        # window entrance / exit
        if window_k is None:
            enter = ease_out((t - (self.intro - 1.1)) / 1.1)
            leave = ease_in_out((t - self.script_end) / 0.9)
            window_k = enter * (1 - leave)
        if window_k > 0.001:
            bump = self.transition(t)
            sc = (0.86 + 0.14 * window_k) * (1 - 0.025 * bump)
            dy = (1 - window_k) * 260
            box = self.window_box(t, sc, dy)
            bw, bh = int(box[2] - box[0]), int(box[3] - box[1])
            z, crop = self.cam.at(t)
            view = frame.crop(tuple(int(round(c)) for c in crop)).resize((bw, bh), Image.BILINEAR)
            mask = self.mask if (bw, bh) == (WIN_W, WIN_H) else self.mask.resize((bw, bh), Image.BILINEAR)
            if window_k < 1:
                mask = mask.point(lambda v: int(v * window_k))
            sh = self.shadow if (bw, bh) == (WIN_W, WIN_H) else self.shadow.resize((bw + self.spad * 2, bh + self.spad * 2))
            black = Image.new("RGB", sh.size, (0, 0, 0))
            out.paste(black, (int(box[0]) - self.spad, int(box[1]) - self.spad), sh.point(lambda v: int(v * 0.85 * window_k)))
            out.paste(view, (int(box[0]), int(box[1])), mask)
            if bump > 0:
                # a quick light sweep across the window at scene changes
                ov = Image.new("RGBA", (OW, OH), (0, 0, 0, 0))
                od = ImageDraw.Draw(ov)
                sx = box[0] + (box[2] - box[0]) * (1 - bump)
                od.polygon([(sx - 140, box[1]), (sx + 40, box[1]), (sx - 60, box[3]), (sx - 240, box[3])], fill=(255, 255, 255, int(40 * bump)))
                out = Image.alpha_composite(out.convert("RGBA"), ov).convert("RGB")
            self.box = box
        ov = Image.new("RGBA", (OW, OH), (0, 0, 0, 0))
        d = ImageDraw.Draw(ov)
        if window_k > 0.3 and show_titles:
            self.draw_titles(d, t, title_for)
            self.draw_callouts(d, t)
        # brand mark and progress
        d.text((OW - 60, 52), "RemoteRust", font=F_BRAND, fill=(255, 255, 255, 170), anchor="rm")
        lg = self.logo_at(34)
        ov.alpha_composite(lg, (OW - 60 - int(d.textlength("RemoteRust", font=F_BRAND)) - 44, 35))
        return out, ov

    def draw_titles(self, d, t, title_for):
        caps = title_for if title_for is not None else self.captions
        cur = None
        for i, c in enumerate(caps):
            nxt = caps[i + 1]["t"] if i + 1 < len(caps) else self.script_end
            if c["t"] <= t < nxt:
                cur = (c, nxt)
        if not cur:
            return
        c, nxt = cur
        words = c["title"].split()
        x, y = 200, 44
        k = ease_out((t - c["t"]) / 0.5) * (1 - ease_in_out((t - (nxt - 0.35)) / 0.3))
        if k > 0.01:
            d.rounded_rectangle([x - 26, y + 8, x - 18, y + 8 + 52 * k], radius=4, fill=ACCENT + (int(255 * k),))
        kinetic_words(d, x, y, words, F_TITLE, c["t"], t, (255, 255, 255), out_at=nxt - 0.35)
        sub_k = ease_out((t - c["t"] - 0.35) / 0.5) * (1 - ease_in_out((t - (nxt - 0.35)) / 0.3))
        if sub_k > 0.01 and c.get("sub"):
            d.text((x, y + 72 + (1 - sub_k) * 10), c["sub"], font=F_SUB, fill=(200, 196, 220, int(255 * sub_k)))

    def draw_callouts(self, d, t):
        for at, key, text in self.callouts:
            life = t - at
            if not (0 <= life < 2.1):
                continue
            px, py = self.cam.cursor(at)
            sx, sy = self.cam.to_screen(t, px, py, self.box)
            if not (self.box[0] < sx < self.box[2] and self.box[1] < sy < self.box[3]):
                continue
            k_in = ease_out(life / 0.45)
            k_out = 1 - ease_in_out((life - 1.7) / 0.35)
            k = k_in * k_out
            # put the label on the emptier side
            left = sx > OW * 0.55
            up = sy > OH * 0.55
            lx = sx + (-260 if left else 260)
            ly = sy + (-140 if up else 140)
            lx = clamp(lx, 80, OW - 80)
            ly = clamp(ly, 200, OH - 60)
            col = (255, 255, 255, int(235 * k))
            arrow(d, (lx + (-10 if left else 10), ly), (sx + (16 if left else -16), sy + (14 if up else -14)), ease_out(life / 0.5) * k_out, col, 4)
            label_pill(d, lx, ly, text, k, anchor_right=left)
            glow_dot(d, sx, sy, min(1, life / 0.8))

    # ------------------------------------------------ intro and outro (drawn over the background)

    def intro_overlay(self, d, ov, t, total):
        k = ease_out(t / 0.9)
        out_k = 1 - ease_in_out((t - (total - 0.6)) / 0.5)
        size = 150 + 30 * back_out(t / 0.8)
        if k * out_k > 0.01:
            lg = self.logo_at(size)
            a = lg.copy()
            a.putalpha(a.getchannel("A").point(lambda v: int(v * k * out_k)))
            ov.alpha_composite(a, (int(OW / 2 - size / 2), int(OH / 2 - 190 - size / 2 + 60)))
        letters = "RemoteRust"
        x = OW / 2 - d.textlength(letters, font=F_HUGE) / 2
        for i, ch in enumerate(letters):
            lk = ease_out((t - 0.35 - i * 0.045) / 0.4) * out_k
            if lk > 0.01:
                d.text((x, OH / 2 + 20 + (1 - lk) * 40), ch, font=F_HUGE, fill=(255, 255, 255, int(255 * lk)))
            x += d.textlength(ch, font=F_HUGE)
        tag = "Every device you own. One click away."
        tk = ease_out((t - 1.1) / 0.6) * out_k
        if tk > 0.01:
            d.text((OW / 2, OH / 2 + 190), tag, font=F_TAG, fill=(210, 205, 230, int(255 * tk)), anchor="mm")
            w = 340 * ease_out((t - 1.3) / 0.6)
            d.rounded_rectangle([OW / 2 - w / 2, OH / 2 + 232, OW / 2 + w / 2, OH / 2 + 236], radius=2, fill=ACCENT + (int(255 * tk),))

    def outro_overlay(self, d, ov, t, lines=None):
        k = ease_out(t / 0.8)
        size = 170 * (0.8 + 0.2 * back_out(t / 0.7))
        lg = self.logo_at(size)
        a = lg.copy()
        a.putalpha(a.getchannel("A").point(lambda v: int(v * k)))
        ov.alpha_composite(a, (int(OW / 2 - size / 2), int(OH / 2 - 250)))
        d.text((OW / 2, OH / 2 + 10 + (1 - k) * 30), "RemoteRust", font=F_BIG, fill=(255, 255, 255, int(255 * k)), anchor="mm")
        lines = lines or ["Free. Every feature.", "Windows \u00b7 Linux \u00b7 Written in Rust"]
        for i, s in enumerate(lines):
            lk = ease_out((t - 0.4 - i * 0.25) / 0.5)
            d.text((OW / 2, OH / 2 + 100 + i * 50 + (1 - lk) * 16), s, font=F_TAG if i == 0 else F_SMALL, fill=(220, 215, 240, int(255 * lk)), anchor="mm")
        bk = ease_out((t - 1.2) / 0.6)
        d.text((OW / 2, OH - 90), "by Aaditya Shah  \u00b7  github.com/Aaditya-Shah", font=F_SMALL, fill=(190, 185, 210, int(220 * bk)), anchor="mm")


def frames(video, w, h):
    p = subprocess.Popen(["ffmpeg", "-v", "error", "-i", video, "-f", "rawvideo", "-pix_fmt", "rgb24", "-"], stdout=subprocess.PIPE)
    size = w * h * 3
    while True:
        buf = p.stdout.read(size)
        if len(buf) < size:
            break
        yield Image.frombuffer("RGB", (w, h), buf, "raw", "RGB", 0, 1)
    p.wait()


def encoder(path):
    return subprocess.Popen(["ffmpeg", "-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{OW}x{OH}", "-r", str(FPS), "-i", "-",
                             "-c:v", "libx264", "-preset", "medium", "-crf", "18", "-pix_fmt", "yuv420p", "-movflags", "+faststart", path], stdin=subprocess.PIPE)


def render_long(ed, path):
    enc = encoder(path)
    total = ed.ev["end"]
    for i, fr in enumerate(frames(ed.video, ed.sw, ed.sh)):
        t = i / FPS
        out, ov = ed.compose(fr, t)
        d = ImageDraw.Draw(ov)
        if t < ed.intro + 0.2:
            ed.intro_overlay(d, ov, t, ed.intro)
        if t >= ed.script_end + 0.4:
            ed.outro_overlay(d, ov, t - ed.script_end - 0.4)
        # progress line
        d.rectangle([0, OH - 5, OW * min(1, t / total), OH], fill=ACCENT + (230,))
        out = Image.alpha_composite(out.convert("RGBA"), ov).convert("RGB")
        enc.stdin.write(out.tobytes())
        if i % 300 == 0:
            print(f"long: {t:.0f}s", flush=True)
    enc.stdin.close()
    enc.wait()


# 30-second cut: (source start, source end) and the big words shown over each part
SHORT = [
    (4.75, 9.4, "Every device. One screen."),
    (30.2, 34.4, "Auto sudo."),
    (35.6, 41.2, "Instant SSH."),
    (49.4, 54.6, "Remote desktop in a tab."),
    (58.2, 60.6, "Linux desktops too."),
    (82.2, 88.6, "Share safely. You approve."),
    (91.9, 95.0, "Connect by ID, from anywhere."),
]
SHORT_INTRO, SHORT_OUTRO, SHORT_TOTAL = 2.4, 4.6, 30.0


def short_plan():
    body = SHORT_TOTAL - SHORT_INTRO - SHORT_OUTRO
    src = sum(b - a for a, b, _ in SHORT)
    speed = src / body
    plan, u = [], SHORT_INTRO
    for a, b, words in SHORT:
        dur = (b - a) / speed
        plan.append((u, u + dur, a, b, words))
        u += dur
    return plan, speed


def short_src_time(plan, u):
    for u0, u1, a, b, _ in plan:
        if u0 <= u < u1:
            return a + (u - u0) / (u1 - u0) * (b - a)
    return None


def render_short(ed, path):
    plan, speed = short_plan()
    # Decode the needed source frames once, keyed by source frame index.
    needed = set()
    n_out = int(SHORT_TOTAL * FPS)
    for i in range(n_out):
        s = short_src_time(plan, i / FPS)
        if s is not None:
            needed.add(int(round(s * FPS)))
    keep = {}
    for j, fr in enumerate(frames(ed.video, ed.sw, ed.sh)):
        if j in needed:
            keep[j] = fr.copy()
    enc = encoder(path)
    first_frame = keep[min(keep)]
    for i in range(n_out):
        u = i / FPS
        s = short_src_time(plan, u)
        ov_words = None
        if s is not None:
            fr = keep.get(int(round(s * FPS)), first_frame)
            # window in for the first part, out at the end
            wk = ease_out((u - (SHORT_INTRO - 0.6)) / 0.6) * (1 - ease_in_out((u - (SHORT_TOTAL - SHORT_OUTRO - 0.45)) / 0.45))
            out, ov = ed.compose(fr, s, show_titles=False, window_k=wk)
            for u0, u1, a, b, words in plan:
                if u0 <= u < u1:
                    ov_words = (u0, u1, words)
            ed.draw_callouts(ImageDraw.Draw(ov), s)
        else:
            out, ov = ed.compose(first_frame, 0, show_titles=False, window_k=0.0)
        d = ImageDraw.Draw(ov)
        if ov_words:
            u0, u1, words = ov_words
            ws = words.split()
            tw = d.textlength(words, font=F_PUNCH)
            k_out = 1 - ease_in_out((u - (u1 - 0.25)) / 0.22)
            bar_k = ease_out((u - u0) / 0.3) * k_out
            # punchy headline across the top
            kinetic_words(d, OW / 2 - tw / 2, 50, ws, F_PUNCH, u0, u, (255, 255, 255), stagger=0.07, rise=34, out_at=u1 - 0.25)
            d.rounded_rectangle([OW / 2 - tw / 2 * bar_k, 150, OW / 2 + tw / 2 * bar_k, 156], radius=3, fill=ACCENT + (int(255 * bar_k),))
        if u < SHORT_INTRO + 0.2:
            ed.intro_overlay(d, ov, u * (4.6 / SHORT_INTRO) * 0.75, 4.6 * 0.75 + 0.01)
        if u >= SHORT_TOTAL - SHORT_OUTRO - 0.15:
            ed.outro_overlay(d, ov, u - (SHORT_TOTAL - SHORT_OUTRO - 0.15), ["Free. Every feature.", "Remote desktop and SSH for every device"])
        d.rectangle([0, OH - 5, OW * min(1, u / SHORT_TOTAL), OH], fill=ACCENT + (230,))
        out = Image.alpha_composite(out.convert("RGBA"), ov).convert("RGB")
        enc.stdin.write(out.tobytes())
    enc.stdin.close()
    enc.wait()
    return plan, speed


# ---------------------------------------------------------------- sound

SR = mda.SR


def pop_sound(rng):
    n = int(0.12 * SR)
    t = np.arange(n) / SR
    f = 900 + 700 * np.exp(-t * 40)
    s = np.sin(2 * np.pi * np.cumsum(f) / SR) * np.exp(-t * 32) * 0.35
    return s.astype(np.float32)


def sfx_track(ed, length, clicks, typing, transitions, pops, impacts, risers):
    rng = np.random.default_rng(3)
    tr = np.zeros(int((length + 1) * SR), np.float32)
    for at in clicks:
        mda.place(tr, mda.click_sound(rng), at)
    for t0, secs, chars in typing:
        k = max(1, chars)
        for i in range(k):
            mda.place(tr, mda.key_sound(rng), t0 + i * secs / k + rng.uniform(-0.01, 0.01))
    for at in transitions:
        mda.place(tr, mdm.whoosh(rng, 0.6, True).astype(np.float32) * 1.6, at - 0.4)
    for at in pops:
        mda.place(tr, pop_sound(rng), at)
    for at in impacts:
        mda.place(tr, mdm.impact(rng).astype(np.float32) * 0.9, at)
    for at, dur in risers:
        mda.place(tr, mdm.whoosh(rng, dur, True).astype(np.float32) * 2.2, at - dur)
    return tr[: int(length * SR)]


def write_wav(path, mono):
    st = np.stack([mono, mono], axis=1)
    with wave.open(path, "wb") as w:
        w.setnchannels(2)
        w.setsampwidth(2)
        w.setframerate(SR)
        w.writeframes((np.clip(st, -1, 1) * 32767).astype(np.int16).tobytes())


def mux(video, audio, out):
    subprocess.run(["ffmpeg", "-v", "error", "-y", "-i", video, "-i", audio, "-filter:a", "loudnorm=I=-14:TP=-1.5:LRA=11", "-ar", "48000",
                    "-c:v", "copy", "-c:a", "aac", "-b:a", "192k", "-shortest", "-movflags", "+faststart", out], check=True)


def make_music(seconds, path, intro, drop, scene_starts, end_card):
    ev = {"voice": [{"t": 0.5}] + [{"t": s + 0.15} for s in scene_starts], "end": end_card + 5.0, "intro": intro, "drop": drop}
    tmp = path + ".json"
    json.dump(ev, open(tmp, "w"))
    subprocess.run([sys.executable, os.path.join(HERE, "make_demo_music.py"), str(seconds), path, tmp], check=True, stdout=subprocess.DEVNULL)
    os.unlink(tmp)


def normalize(x, peak=0.89):
    m = np.max(np.abs(x)) or 1.0
    return x / m * peak


def main():
    video, prefix = sys.argv[1], sys.argv[2]
    ev = json.load(open(video + ".events.json"))
    track = json.load(open(video + ".track.json"))
    ed = Edit(video, ev, track)
    only = os.environ.get("ONLY", "long,short")
    length = float(subprocess.run(["ffprobe", "-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", video],
                                  check=True, stdout=subprocess.PIPE, text=True).stdout.strip())
    work = prefix + "-work"
    os.makedirs(work, exist_ok=True)

    if os.environ.get("PREVIEW"):
        want = [float(x) for x in os.environ["PREVIEW"].split(",")]
        for i, fr in enumerate(frames(video, ed.sw, ed.sh)):
            t = i / FPS
            if any(abs(t - w) < 0.5 / FPS for w in want):
                out, ov = ed.compose(fr, t)
                d = ImageDraw.Draw(ov)
                if t < ed.intro + 0.2:
                    ed.intro_overlay(d, ov, t, ed.intro)
                if t >= ed.script_end + 0.4:
                    ed.outro_overlay(d, ov, t - ed.script_end - 0.4)
                Image.alpha_composite(out.convert("RGBA"), ov).convert("RGB").save(f"{prefix}-prev-{t:06.2f}.png")
            if t > max(want) + 1:
                break
        return

    if "long" in only:
        silent = os.path.join(work, "long-silent.mp4")
        if not os.path.exists(silent):
            render_long(ed, silent)
        clicks = ev["clicks"]
        typing = [(x["t"], x["secs"], x["chars"]) for x in ev["typing"]]
        pops = [at + 0.05 for at, _, _ in ed.callouts]
        sfx = sfx_track(ed, length, clicks, typing, ed.scenes[1:], pops, [ed.intro, ed.script_end + 0.4], [(ed.intro, 2.0), (ed.script_end + 0.4, 1.6)])
        music_path = os.path.join(work, "long-music.wav")
        make_music(length, music_path, ed.intro, ed.scenes[2], ed.scenes, ed.script_end + 0.4)
        music = mda.read_wav(music_path)
        music = np.pad(music, (0, max(0, len(sfx) - len(music))))[: len(sfx)]
        # voice
        voice = np.zeros_like(sfx)
        for i, line in enumerate(ev["voice"]):
            p = os.path.join(work, f"voice{i:02}.wav")
            mda.flite_line(line["say"], p)
            mda.place(voice, mda.read_wav(p), line["t"])
        env = np.convolve(np.abs(voice), np.ones(int(0.25 * SR)) / int(0.25 * SR), mode="same")
        duck = 1.0 - np.clip(env * 7, 0, 0.6)
        mixes = {
            "sfx": normalize(sfx * 1.0),
            "music": normalize(sfx * 1.0 + music * 0.5),
            "voice": normalize(voice * 1.0 + sfx * 0.7 * duck + music * 0.42 * duck),
        }
        for name, mix in mixes.items():
            wav = os.path.join(work, f"long-{name}.wav")
            write_wav(wav, mix)
            mux(silent, wav, f"{prefix}-{name}.mp4")
            print("wrote", f"{prefix}-{name}.mp4", flush=True)

    if "short" in only:
        silent = os.path.join(work, "short-silent.mp4")
        plan, speed = short_plan()
        if not os.path.exists(silent):
            render_short(ed, silent)
        # map source events into the short timeline

        def to_u(s):
            for u0, u1, a, b, _ in plan:
                if a <= s < b:
                    return u0 + (s - a) / (b - a) * (u1 - u0)
            return None

        clicks = [u for u in (to_u(c) for c in ev["clicks"]) if u is not None]
        typing = []
        for x in ev["typing"]:
            u = to_u(x["t"])
            if u is not None:
                typing.append((u, x["secs"] / speed, x["chars"]))
        pops = [u + 0.05 for u in (to_u(at) for at, _, _ in ed.callouts) if u is not None]
        starts = [p[0] for p in plan]
        end_card = SHORT_TOTAL - SHORT_OUTRO - 0.15
        sfx = sfx_track(ed, SHORT_TOTAL, clicks, typing, starts[1:], pops, [SHORT_INTRO, end_card], [(SHORT_INTRO, 1.4), (end_card, 1.2)])
        music_path = os.path.join(work, "short-music.wav")
        make_music(SHORT_TOTAL, music_path, SHORT_INTRO, SHORT_INTRO, starts, end_card)
        music = mda.read_wav(music_path)
        music = np.pad(music, (0, max(0, len(sfx) - len(music))))[: len(sfx)]
        wav = os.path.join(work, "short.wav")
        write_wav(wav, normalize(sfx + music * 0.55))
        mux(silent, wav, f"{prefix}-30s.mp4")
        print("wrote", f"{prefix}-30s.mp4", flush=True)


if __name__ == "__main__":
    main()
