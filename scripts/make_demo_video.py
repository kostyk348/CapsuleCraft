#!/usr/bin/env python3
"""CapsuleCraft demo reel — replaces the old screenshots/demo.gif.

Renders a ~27 s 1280x720 / 30 fps animation from the real app screenshots
(no external assets beyond that), pipes raw frames into ffmpeg (libx264),
then derives the README GIF and poster from the MP4.

Usage:  python scripts/make_demo_video.py [--stills DIR]
Outputs: screenshots/demo.mp4, screenshots/demo.gif, screenshots/demo-poster.png
Requires: Pillow, ffmpeg (libx264).  Deterministic — no random module.
"""
from __future__ import annotations

import math
import os
import subprocess
import sys

from PIL import Image, ImageDraw, ImageFilter, ImageFont

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
SHOTS = os.path.join(ROOT, "screenshots")
OUT_MP4 = os.path.join(SHOTS, "demo.mp4")
OUT_GIF = os.path.join(SHOTS, "demo.gif")
OUT_POSTER = os.path.join(SHOTS, "demo-poster.png")

W, H = 1280, 720
FPS = 30

FONT_DIR = "C:/Windows/Fonts"
F_BOLD = os.path.join(FONT_DIR, "segoeuib.ttf")
F_SEMI = os.path.join(FONT_DIR, "seguisb.ttf")
F_REG = os.path.join(FONT_DIR, "segoeui.ttf")
F_MONO = os.path.join(FONT_DIR, "consola.ttf")
F_MATH = os.path.join(FONT_DIR, "cambria.ttc")

INK = (242, 244, 250)
MUTED = (154, 162, 186)
DIM = (110, 118, 142)
ACC1 = (124, 92, 255)     # violet
ACC2 = (41, 211, 255)     # cyan
ACC3 = (255, 79, 154)     # pink
ACC4 = (110, 231, 163)    # mint
BG0 = (8, 10, 17)
BG1 = (15, 17, 30)

_font_cache: dict = {}


def font(path: str, size: int) -> ImageFont.FreeTypeFont:
    k = (path, size)
    if k not in _font_cache:
        _font_cache[k] = ImageFont.truetype(path, size)
    return _font_cache[k]


def clamp(x: float, a: float = 0.0, b: float = 1.0) -> float:
    return a if x < a else b if x > b else x


def ease_out(x: float) -> float:
    x = clamp(x)
    return 1.0 - (1.0 - x) ** 3


def ease_io(x: float) -> float:
    x = clamp(x)
    return x * x * (3.0 - 2.0 * x)


def smoothstep(x: float) -> float:
    return ease_io(clamp(x))


def mix(a, b, t):
    return tuple(int(round(a[i] + (b[i] - a[i]) * t)) for i in range(3))


# ----------------------------------------------------------------------------
# background (computed once)
# ----------------------------------------------------------------------------
def _radial(size: int, color, peak: float = 1.0) -> Image.Image:
    """RGBA radial glow, alpha falls off to zero at the edge."""
    small = 96
    m = Image.new("L", (small, small), 0)
    px = m.load()
    c = (small - 1) / 2.0
    for y in range(small):
        for x in range(small):
            d = math.hypot(x - c, y - c) / c
            if d < 1.0:
                px[x, y] = int(255 * peak * (1.0 - d) ** 2.2)
    m = m.resize((size, size), Image.BICUBIC)
    layer = Image.new("RGBA", (size, size), color + (0,))
    layer.putalpha(m)
    return layer


def make_bg() -> Image.Image:
    # 2x2 gradient upscaled — no per-pixel Python loop over 1M pixels
    g = Image.new("RGB", (2, 2))
    g.putpixel((0, 0), BG0)
    g.putpixel((1, 0), (10, 12, 22))
    g.putpixel((0, 1), (12, 13, 26))
    g.putpixel((1, 1), BG1)
    bg = g.resize((W, H), Image.BICUBIC).convert("RGBA")
    for color, size, at, peak in (
        (ACC1, 980, (-260, -420), 0.30),
        (ACC2, 860, (820, -330), 0.16),
        (ACC3, 760, (900, 420), 0.14),
        (ACC1, 600, (140, 470), 0.10),
    ):
        glow = _radial(size, color, peak)
        bg.paste(glow.convert("RGB"), at, glow.getchannel("A"))
    return bg.convert("RGB")


BASE_BG: Image.Image | None = None


def bg() -> Image.Image:
    global BASE_BG
    if BASE_BG is None:
        BASE_BG = make_bg()
    return BASE_BG.copy()


# ----------------------------------------------------------------------------
# image cache / masks
# ----------------------------------------------------------------------------
_shot_cache: dict = {}
_mask_cache: dict = {}
_shadow_cache: dict = {}


def shot(name: str) -> Image.Image:
    if name not in _shot_cache:
        im = Image.open(os.path.join(SHOTS, name)).convert("RGB")
        _shot_cache[name] = im
    return _shot_cache[name]


def rounded_mask(w: int, h: int, r: int) -> Image.Image:
    k = (w, h, r)
    if k not in _mask_cache:
        m = Image.new("L", (w, h), 0)
        ImageDraw.Draw(m).rounded_rectangle((0, 0, w - 1, h - 1), radius=r, fill=255)
        _mask_cache[k] = m
    return _mask_cache[k]


def rounded_rgba(im: Image.Image, r: int, border=(255, 255, 255, 38)) -> Image.Image:
    w, h = im.size
    out = im.convert("RGBA")
    out.putalpha(rounded_mask(w, h, r))
    if border:
        d = ImageDraw.Draw(out)
        d.rounded_rectangle((0, 0, w - 1, h - 1), radius=r, outline=border, width=1)
    return out


def shadow_for(w: int, h: int, r: int) -> Image.Image:
    k = (w, h, r)
    if k not in _shadow_cache:
        pad = 40
        m = Image.new("L", (w + 2 * pad, h + 2 * pad), 0)
        ImageDraw.Draw(m).rounded_rectangle((pad, pad, pad + w - 1, pad + h - 1), radius=r, fill=150)
        m = m.filter(ImageFilter.GaussianBlur(22))
        s = Image.new("RGBA", m.size, (0, 0, 0, 0))
        s.putalpha(m)
        _shadow_cache[k] = s
    return _shadow_cache[k]


def crop_cover(im: Image.Image, zoom: float, fx: float, fy: float, aspect: float) -> Image.Image:
    sw, sh = im.size
    cw = sw / zoom
    ch = cw / aspect
    if ch > sh / zoom:
        ch = sh / zoom
        cw = ch * aspect
    cx, cy = fx * sw, fy * sh
    l = clamp(cx - cw / 2, 0, sw - cw)
    t = clamp(cy - ch / 2, 0, sh - ch)
    return im.crop((int(l), int(t), int(l + cw), int(t + ch)))


def paste_card(
    dst: Image.Image,
    im: Image.Image,
    box: tuple[int, int, int, int],
    zoom: float = 1.0,
    focus: tuple[float, float] = (0.5, 0.5),
    radius: int = 16,
    with_shadow: bool = True,
) -> None:
    """Crop `im` to fill `box` (cover) with zoom/focus, rounded corners + soft shadow."""
    x, y, w, h = box
    crop = crop_cover(im, zoom, focus[0], focus[1], w / h).resize((w, h), Image.LANCZOS)
    if with_shadow:
        sh = shadow_for(w, h, radius)
        dst.paste(sh, (x - 40, y - 26), sh)
    card = rounded_rgba(crop, radius)
    dst.paste(card, (x, y), card)


# ----------------------------------------------------------------------------
# text helpers
# ----------------------------------------------------------------------------
def draw_spaced(layer: Image.Image, x: int, y: int, txt: str, fnt, fill, spacing: int = 2):
    d = ImageDraw.Draw(layer)
    cx = x
    for ch in txt:
        d.text((cx, y), ch, font=fnt, fill=fill)
        cx += int(d.textlength(ch, font=fnt)) + spacing
    return cx


def centered(dst: Image.Image, y: int, txt: str, fnt, fill, alpha: int = 255, dx: int = 0):
    d = ImageDraw.Draw(dst)
    w = d.textlength(txt, font=fnt)
    x = (W - w) / 2 + dx
    layer = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    ImageDraw.Draw(layer).text((x, y), txt, font=fnt, fill=fill + (alpha,))
    dst.paste(layer, (0, 0), layer)
    return w


def pill(dst: Image.Image, x: int, y: int, txt: str, fnt, fg, bg_rgba, pad_x: int = 16, pad_y: int = 8, outline=None):
    d = ImageDraw.Draw(dst)
    tw = d.textlength(txt, font=fnt)
    w = int(tw + 2 * pad_x)
    h = int(fnt.size + 2 * pad_y)
    layer = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    ld = ImageDraw.Draw(layer)
    ld.rounded_rectangle((x, y, x + w, y + h), radius=h // 2, fill=bg_rgba, outline=outline, width=1)
    ld.text((x + pad_x, y + pad_y - 1), txt, font=fnt, fill=fg)
    dst.paste(layer, (0, 0), layer)
    return w, h


def caption(dst: Image.Image, t: float, dur: float, eyebrow: str, title: str, sub: str = "", accent=ACC2, typed: bool = False, pills=None):
    """Bottom-left caption block with accent bar; fades in/out with the scene."""
    a = min(clamp((t - 0.18) / 0.38), clamp((dur - t) / 0.32))
    if a <= 0.01:
        return
    ai = int(255 * a)
    layer = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)
    # bottom scrim
    for i in range(150):
        yy = H - 150 + i
        d.line([(0, yy), (W, yy)], fill=(4, 5, 10, int(190 * a * (i / 150) ** 1.5)))
    x0 = 78
    # accent bar
    d.rounded_rectangle((x0 - 22, 556, x0 - 16, 648), radius=3, fill=accent + (ai,))
    draw_spaced(layer, x0, 548, eyebrow.upper(), font(F_SEMI, 15), accent + (ai,), 3)
    d.text((x0, 572), title, font=font(F_BOLD, 40), fill=INK + (ai,))
    if sub:
        shown = sub
        if typed:
            n = int(clamp((t - 0.55) / max(0.3, min(1.3, dur * 0.45))) * len(sub))
            shown = sub[:n] + ("▌" if n < len(sub) and int(t * 2.4) % 2 == 0 else "")
        d.text((x0, 626), shown, font=font(F_REG, 21), fill=MUTED + (ai,))
    dst.paste(layer, (0, 0), layer)
    if pills:
        px = x0 + 0
        py = 660
        for i, (label, col) in enumerate(pills):
            pa = clamp((t - 0.55 - i * 0.22) / 0.3)
            if pa <= 0:
                continue
            pl = Image.new("RGBA", (W, H), (0, 0, 0, 0))
            f = font(F_SEMI, 16)
            tw = ImageDraw.Draw(pl).textlength(label, font=f)
            pw, ph = int(tw + 26), 30
            ImageDraw.Draw(pl).rounded_rectangle((px, py, px + pw, py + ph), radius=15, fill=col + (int(46 * pa),), outline=col + (int(180 * pa),), width=1)
            ImageDraw.Draw(pl).text((px + 13, py + 5), label, font=f, fill=(236, 240, 252, int(235 * pa)))
            dst.paste(pl, (0, 0), pl)
            px += pw + 10


def top_chrome(dst: Image.Image, t: float, alpha: float = 1.0):
    """Small CapsuleCraft mark top-left + URL top-right for the feature scenes."""
    a = int(200 * alpha)
    layer = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)
    d.ellipse((56, 40, 70, 54), fill=ACC2 + (a,))
    d.text((80, 34), "CapsuleCraft", font=font(F_SEMI, 22), fill=INK + (a,))
    txt = "github.com/kostyk348/CapsuleCraft"
    f = font(F_REG, 16)
    tw = d.textlength(txt, font=f)
    d.text((W - 52 - tw, 40), txt, font=f, fill=DIM + (a,))
    dst.paste(layer, (0, 0), layer)


def particles(dst: Image.Image, t: float):
    layer = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)
    for i in range(26):
        # deterministic quasi-random placement
        px = (i * 397 + 113) % W
        py = (i * 211 + 57) % H
        tw = 0.5 + 0.5 * math.sin(t * (0.7 + (i % 5) * 0.17) + i * 1.7)
        a = int(26 + 48 * tw)
        r = 1 + (i % 3 == 0)
        d.ellipse((px - r, py - r, px + r, py + r), fill=(190, 205, 255, a))
    dst.paste(layer, (0, 0), layer)


def bottom_progress(dst: Image.Image, gt: float, total: float):
    layer = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)
    x0, x1, y = 64, W - 64, H - 22
    d.rounded_rectangle((x0, y, x1, y + 3), radius=1, fill=(255, 255, 255, 24))
    p = clamp(gt / total)
    xp = int(x0 + (x1 - x0) * p)
    if xp > x0 + 2:
        # gradient fill by slices
        segs = 40
        for k in range(segs):
            fa = k / segs
            fb = (k + 1) / segs
            if fa > p:
                break
            xa = int(x0 + (x1 - x0) * fa)
            xb = int(x0 + (x1 - x0) * min(fb, p))
            if xb <= xa:
                continue
            col = mix(ACC1, ACC2, fa) if fa < 0.5 else mix(ACC2, ACC3, (fa - 0.5) * 2)
            d.rectangle((xa, y, xb, y + 3), fill=col + (255,))
    dst.paste(layer, (0, 0), layer)


# ----------------------------------------------------------------------------
# scenes
# ----------------------------------------------------------------------------
THEMES = [
    ("themes/theme-catppuccin.png", "Catppuccin"),
    ("themes/theme-gruvbox.png", "Gruvbox"),
    ("themes/theme-nord.png", "Nord"),
    ("themes/theme-paper.png", "Paper"),
    ("themes/theme-rose.png", "Rosé Pine"),
]
_theme_cards = None


def theme_cards():
    global _theme_cards
    if _theme_cards is None:
        _theme_cards = [rounded_rgba(shot(p).resize((720, 450), Image.LANCZOS), 20) for p, _ in THEMES]
    return _theme_cards


def scene_hero(t: float, dur: float) -> Image.Image:
    img = bg()
    particles(img, t)
    # animated glows are baked; add a slow breathing halo behind the logo
    halo_alpha = 0.55 + 0.25 * math.sin(t * 1.9)
    halo = _radial(560, ACC1, 0.42 * halo_alpha)
    img.paste(halo, (W // 2 - 280, 20), halo)

    # logo pops in
    k = ease_out(clamp((t - 0.15) / 0.9))
    if k > 0:
        logo = shot("capsulecraft-nova.png").resize((360, 360), Image.LANCZOS)
        sz = int(132 + 28 * k)
        lg = logo.resize((sz, sz), Image.LANCZOS).convert("RGBA")
        m = Image.new("L", (sz, sz), 0)
        ImageDraw.Draw(m).ellipse((0, 0, sz - 1, sz - 1), fill=int(255 * k))
        lg.putalpha(Image.composite(lg.getchannel("A"), Image.new("L", (sz, sz), 0), m))
        ly = 96 + int(10 * math.sin(t * 1.6))
        img.paste(lg, (W // 2 - sz // 2, ly), lg)

    # title with a small slide-up
    kt = ease_out(clamp((t - 0.35) / 0.7))
    if kt > 0:
        centered(img, int(288 + 18 * (1 - kt)), "CapsuleCraft", font(F_BOLD, 96), INK, int(255 * kt))
    # accent underline grows
    ku = ease_out(clamp((t - 0.8) / 0.6))
    if ku > 0:
        layer = Image.new("RGBA", (W, H), (0, 0, 0, 0))
        d = ImageDraw.Draw(layer)
        half = int(110 * ku)
        cx = W // 2
        d.rounded_rectangle((cx - half, 408, cx + half, 412), radius=2, fill=ACC2 + (230,))
        d.rounded_rectangle((cx - 36, 408, cx + 36, 412), radius=2, fill=ACC3 + (255,))
        img.paste(layer, (0, 0), layer)

    k1 = ease_out(clamp((t - 0.85) / 0.6))
    if k1 > 0:
        centered(img, int(444 + 12 * (1 - k1)), "Your knowledge base is a folder of emails.", font(F_SEMI, 34), INK, int(255 * k1))
    k2 = ease_out(clamp((t - 1.15) / 0.6))
    if k2 > 0:
        centered(img, 506, "Local-first notes  ·  zero database  ·  every page is a plain .eml", font(F_REG, 21), MUTED, int(255 * k2))
    k3 = ease_out(clamp((t - 1.5) / 0.5))
    if k3 > 0:
        a = int(255 * k3)
        f = font(F_MONO, 17)
        tw = ImageDraw.Draw(img).textlength("native Rust + egui   · MITPA-1.1 ·   offline by design", font=f)
        pill(img, int((W - tw) / 2 - 22), 562, "native Rust + egui   · MITPA-1.1 ·   offline by design", f, ACC2 + (a,), (124, 92, 255, int(36 * k3)), outline=ACC2 + (int(110 * k3),))
    return img


def scene_themes(t: float, dur: float) -> Image.Image:
    img = bg()
    particles(img, t * 0.4)
    cards = theme_cards()
    n = len(cards)
    offset = 0.9 + t * 1.55  # continuous carousel
    active_float = offset % n
    order = []
    for i in range(n):
        d = (i - active_float + n / 2) % n - n / 2
        order.append((abs(d), i, d))
    order.sort(reverse=True)
    for _, i, d in order:
        if abs(d) > 2.4:
            continue
        sc = 1.0 / (1.0 + 0.42 * abs(d))
        w, h = int(720 * sc), int(450 * sc)
        cx = 640 + int(d * 205)
        cy = 392 + int(abs(d) * 12)
        if w < 40:
            continue
        card = cards[i].resize((w, h), Image.BILINEAR)
        alpha = clamp(1.0 - abs(d) * 0.36)
        if alpha < 0.97:
            a = card.getchannel("A").point(lambda v, k=alpha: int(v * k))
            card.putalpha(a)
        # soft shadow under each card
        sh = Image.new("RGBA", (w + 60, h + 60), (0, 0, 0, 0))
        ImageDraw.Draw(sh).rounded_rectangle((30, 34, 30 + w, 34 + h), radius=18, fill=(0, 0, 0, int(130 * alpha)))
        sh = sh.filter(ImageFilter.GaussianBlur(18))
        img.paste(sh, (cx - w // 2 - 30, cy - h // 2 - 26), sh)
        img.paste(card, (cx - w // 2, cy - h // 2), card)
    # label of the active theme
    idx = int(round(offset)) % n
    name = THEMES[idx][1]
    k = clamp(t / 0.35)
    layer = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)
    f = font(F_SEMI, 19)
    tw = d.textlength(name, font=f)
    bx = int(W / 2 - tw / 2 - 18)
    d.rounded_rectangle((bx, 44, bx + tw + 36, 78), radius=17, fill=(8, 10, 18, 190), outline=ACC2 + (130,), width=1)
    d.text((bx + 18, 49), name, font=f, fill=INK + (255,))
    img.paste(layer, (0, 0), layer)
    caption(img, t, dur, "Appearance", "Eight full themes on one canvas", "Own accent colour and an 80–140 % interface scale, saved to native-appearance.json")
    return img


def _feature_scene(t: float, dur: float, name: str, eyebrow: str, title: str, sub: str, accent, zoom_from: float, zoom_to: float, focus_from, focus_to, typed=False, pills=None) -> Image.Image:
    img = bg()
    top_chrome(img, t, alpha=clamp(t / 0.35))
    # gentle breathing glow behind the card
    z = zoom_from + (zoom_to - zoom_from) * ease_io(clamp(t / dur))
    fx = focus_from[0] + (focus_to[0] - focus_from[0]) * ease_io(clamp(t / dur))
    fy = focus_from[1] + (focus_to[1] - focus_from[1]) * ease_io(clamp(t / dur))
    # card rises in on entry
    kin = ease_out(clamp(t / 0.55))
    dy = int(26 * (1 - kin))
    w, h = 780, 487
    x = (W - w) // 2
    y = 68 + dy
    paste_card(img, shot(name), (x, y, w, h), zoom=z, focus=(fx, fy), radius=18)
    caption(img, t, dur, eyebrow, title, sub, accent=accent, typed=typed, pills=pills)
    return img


def scene_editor(t, dur):
    return _feature_scene(t, dur, "capsulecraft-native-page.png", "Block editor", "Pages that are real .eml files",
                          "Headings, tasks, callouts, code, CSV grids · [[wiki links]] · autosave & undo",
                          ACC2, 1.03, 1.13, (0.42, 0.46), (0.56, 0.50))


def scene_search(t, dur):
    return _feature_scene(t, dur, "capsulecraft-native-search.png", "Search", "Okapi BM25 across the whole vault",
                          'bm25("folder of emails") → scores, snippets, «Related by meaning»',
                          ACC3, 1.14, 1.04, (0.56, 0.30), (0.48, 0.42), typed=True)


def scene_planning(t, dur):
    return _feature_scene(t, dur, "capsulecraft-native-planning.png", "Planning", "Every task in the vault, on one board",
                          "Agenda · Kanban · Gantt · calendar · due-date reminders with ICS VALARM",
                          ACC1, 1.04, 1.12, (0.46, 0.52), (0.58, 0.48))


def scene_graph(t, dur):
    return _feature_scene(t, dur, "capsulecraft-native-graph.png", "Graph", "One canvas, three levels of detail",
                          "Cluster map → density bins → pages · Barnes–Hut in the background at 200k pages",
                          ACC4, 1.16, 1.0, (0.50, 0.48), (0.50, 0.50))


def scene_today(t, dur):
    return _feature_scene(t, dur, "capsulecraft-native-hobonichi-day.png", "Today", "Today's page in one chord — Ctrl+Shift+T",
                          "Hobonichi-style day / week / month / year templates · Ctrl+Alt+←/→ walks diary days",
                          ACC3, 1.03, 1.10, (0.50, 0.50), (0.46, 0.44))


def _arrow(layer: Image.Image, p0, p1, col, prog: float = 1.0, width: int = 2):
    if prog <= 0.02:
        return
    d = ImageDraw.Draw(layer)
    x0, y0 = p0
    x1, y1 = p1
    prog = clamp(prog)
    xe, ye = x0 + (x1 - x0) * prog, y0 + (y1 - y0) * prog
    d.line((x0, y0, xe, ye), fill=col, width=width)
    if prog > 0.85:
        ang = math.atan2(y1 - y0, x1 - x0)
        for da in (2.55, -2.55):
            ax = xe + 11 * math.cos(ang + da)
            ay = ye + 11 * math.sin(ang + da)
            d.line((xe, ye, ax, ay), fill=col, width=width)


def _panel(layer: Image.Image, box, r: int, alpha: int = 236):
    ImageDraw.Draw(layer).rounded_rectangle(box, radius=r, fill=(14, 17, 30, alpha), outline=(255, 255, 255, 34), width=1)


def _math_card(layer: Image.Image, x: int, y: int, w: int, h: int, a: float, accent):
    """A typeset quadratic formula + TeX source, drawn as a `math` block card."""
    if a <= 0.01:
        return
    ai = int(255 * a)
    d = ImageDraw.Draw(layer)
    _panel(layer, (x, y, x + w, y + h), 18, alpha=int(238 * a))
    d.ellipse((x + 26, y + 28, x + 37, y + 39), fill=accent + (ai,))
    d.text((x + 46, y + 20), "math block", font=font(F_SEMI, 18), fill=INK + (ai,))
    tag = "latex-rust"
    tf = font(F_MONO, 13)
    tw = d.textlength(tag, font=tf)
    d.text((x + w - 26 - tw, y + 25), tag, font=tf, fill=DIM + (ai,))
    # quadratic formula:  x = (−b ± √(b² − 4ac)) / 2a
    fm = font(F_MATH, 46)
    cx = x + w // 2
    cy = y + 160
    num = "\u2212b \u00b1 \u221a(b\u00b2 \u2212 4ac)"
    fnum = font(F_MATH, 40)
    wnum = d.textlength(num, font=fnum)
    wx = d.textlength("x =", font=fm)
    total = wx + 16 + wnum + 16
    sx = cx - total / 2
    d.text((sx, cy), "x =", font=fm, fill=INK + (ai,), anchor="lm")
    nx = sx + wx + 16
    d.text((nx + wnum / 2, cy - 32), num, font=fnum, fill=INK + (ai,), anchor="mm")
    d.rounded_rectangle((nx - 6, cy - 4, nx + wnum + 6, cy), radius=2, fill=INK + (int(230 * a),))
    d.text((nx + wnum / 2, cy + 34), "2a", font=fnum, fill=INK + (ai,), anchor="mm")
    # second, one-line formula
    f2 = font(F_MATH, 27)
    d.text((cx, cy + 100), "sin\u00b2\u03b8 + cos\u00b2\u03b8 = 1      E = mc\u00b2", font=f2, fill=MUTED + (ai,), anchor="mm")
    # TeX source strip at the bottom
    src = r"$x = \frac{-b \pm \sqrt{b^2 - 4ac}}{2a}$"
    fs = font(F_MONO, 16)
    sw = d.textlength(src, font=fs)
    d.rounded_rectangle((x + 26, y + h - 66, x + 26 + sw + 28, y + h - 24), radius=10, fill=(255, 255, 255, int(16 * a)))
    d.text((x + 40, y + h - 55), src, font=fs, fill=(186, 194, 218, ai))


def _diagram_card(layer: Image.Image, x: int, y: int, w: int, h: int, t: float, accent):
    """A small draw.io-style graph: boxes + labelled arrows appearing in sequence."""
    d = ImageDraw.Draw(layer)
    _panel(layer, (x, y, x + w, y + h), 18, 238)
    d.ellipse((x + 26, y + 28, x + 37, y + 39), fill=accent + (255,))
    d.text((x + 46, y + 20), "draw.io diagram", font=font(F_SEMI, 18), fill=INK + (255,))
    tag = "mxGraphModel"
    tf = font(F_MONO, 13)
    tw = d.textlength(tag, font=tf)
    d.text((x + w - 26 - tw, y + 25), tag, font=tf, fill=DIM + (255,))
    nodes = [
        (36, 92, 138, 46, "Vault .eml", ACC2),
        (198, 92, 130, 46, "BM25 index", ACC1),
        (356, 92, 130, 46, "Search", ACC3),
        (36, 214, 138, 46, "Blocks", ACC4),
        (198, 214, 130, 46, "Planning", ACC1),
        (356, 214, 130, 46, "draw.io", ACC2),
    ]
    # edge list between node indices (node-local boxes)
    edges = [(0, 1), (1, 2), (0, 3), (3, 4), (4, 5), (1, 4)]
    colors = [ACC2, ACC1, ACC4, ACC1, ACC2, ACC3]
    def edge_pts(i, j):
        ax, ay, aw, ah, _, _ = nodes[i]
        bx, by, bw, bh, _, _ = nodes[j]
        if abs(bx - ax) < 10:  # vertical
            return (x + ax + aw // 2, y + ay + ah), (x + bx + bw // 2, y + by)
        if abs(by - ay) < 10:  # horizontal
            if bx > ax:
                return (x + ax + aw, y + ay + ah // 2), (x + bx, y + by + bh // 2)
            return (x + ax, y + ay + ah // 2), (x + bx + bw, y + by + bh // 2)
        # diagonal between the two rows
        if by > ay:
            return (x + ax + aw // 2, y + ay + ah), (x + bx + bw // 2, y + by)
        return (x + ax + aw // 2, y + ay), (x + bx + bw // 2, y + by + bh)
    for k, (i, j) in enumerate(edges):
        p0, p1 = edge_pts(i, j)
        prog = ease_out(clamp((t - 0.38 - k * 0.10) / 0.42))
        _arrow(layer, p0, p1, colors[k] + (210,), prog, width=2)
    fbox = font(F_SEMI, 15)
    for i, (nx, ny, nw, nh, label, col) in enumerate(nodes):
        ka = ease_out(clamp((t - 0.16 - i * 0.09) / 0.30))
        if ka <= 0.01:
            continue
        ai = int(255 * ka)
        d.rounded_rectangle((x + nx, y + ny, x + nx + nw, y + ny + nh), radius=12,
                            fill=col + (int(30 * ka),), outline=col + (int(190 * ka),), width=2)
        d.text((x + nx + nw // 2, y + ny + nh // 2), label, font=fbox, fill=INK + (ai,), anchor="mm")
    foot = "arrows \u00b7 labels \u00b7 zoom \u00b7 raw-XML fallback"
    d.text((x + 26, y + h - 42), foot, font=font(F_REG, 16), fill=MUTED + (240,))


def scene_docs(t, dur):
    img = bg()
    top_chrome(img, t, alpha=clamp(t / 0.35))
    k = ease_out(clamp(t / 0.55))
    dx = int(44 * (1 - k))
    layer = Image.new("RGBA", (W, H), (0, 0, 0, 0))
    _math_card(layer, 106 - dx, 80, 520, 408, clamp(t / 0.45), ACC1)
    _diagram_card(layer, 654 + dx, 80, 520, 408, t, ACC2)
    img.paste(layer, (0, 0), layer)
    pills = [("LaTeX math", ACC1), ("Embedded PDF", ACC3), ("draw.io", ACC2), ("DOCX / XLSX", ACC4)]
    caption(img, t, dur, "v2.14 \u00b7 Documents & formulas", "LaTeX formulas and draw.io diagrams",
            "Rendered natively, offline \u2014 PDF page blocks, DOCX / XLSX import into editable tables",
            accent=ACC2, pills=pills)
    return img


def scene_outro(t, dur) -> Image.Image:
    img = bg()
    particles(img, t + 20)
    halo = _radial(700, ACC2, 0.20)
    img.paste(halo, (W // 2 - 350, 60), halo)
    k = ease_out(clamp(t / 0.7))
    logo = shot("capsulecraft-nova.png").resize((360, 360), Image.LANCZOS)
    sz = 150
    lg = logo.resize((sz, sz), Image.LANCZOS).convert("RGBA")
    m = Image.new("L", (sz, sz), 0)
    ImageDraw.Draw(m).ellipse((0, 0, sz - 1, sz - 1), fill=int(255 * k))
    lg.putalpha(Image.composite(lg.getchannel("A"), Image.new("L", (sz, sz), 0), m))
    img.paste(lg, (W // 2 - sz // 2, 120), lg)
    k1 = ease_out(clamp((t - 0.15) / 0.6))
    centered(img, 296, "CapsuleCraft", font(F_BOLD, 72), INK, int(255 * k1))
    k2 = ease_out(clamp((t - 0.4) / 0.6))
    centered(img, 390, "Your knowledge base is a folder of emails.", font(F_SEMI, 28), MUTED, int(255 * k2))
    k3 = ease_out(clamp((t - 0.65) / 0.5))
    if k3 > 0:
        a = int(255 * k3)
        f = font(F_MONO, 20)
        txt = "github.com/kostyk348/CapsuleCraft"
        tw = ImageDraw.Draw(img).textlength(txt, font=f)
        pill(img, int((W - tw) / 2 - 26), 462, txt, f, ACC2 + (a,), (124, 92, 255, int(42 * k3)), pad_x=26, pad_y=13, outline=ACC2 + (int(140 * k3),))
    k4 = ease_out(clamp((t - 0.9) / 0.5))
    centered(img, 556, "native Rust + egui  · MITPA-1.1 ·  8 themes  ·  offline by design", font(F_REG, 19), DIM, int(255 * k4))
    return img


SCENES = [
    ("hero", 3.0, scene_hero),
    ("themes", 3.3, scene_themes),
    ("editor", 2.8, scene_editor),
    ("search", 2.8, scene_search),
    ("planning", 3.0, scene_planning),
    ("graph", 2.9, scene_graph),
    ("today", 2.6, scene_today),
    ("docs", 3.4, scene_docs),
    ("outro", 3.0, scene_outro),
]
TOTAL = sum(d for _, d, _ in SCENES)
XFADE = 0.45


def scene_at(gt: float) -> Image.Image:
    # locate scene(s) — support overlapping crossfade tail
    pos = 0.0
    for i, (name, dur, fn) in enumerate(SCENES):
        if gt < pos + dur or i == len(SCENES) - 1:
            lt = clamp(gt - pos, 0.0, dur)
            cur = fn(lt, dur)
            # crossfade to next in the last XFADE seconds
            if i + 1 < len(SCENES) and gt > pos + dur - XFADE:
                k = smoothstep((gt - (pos + dur - XFADE)) / XFADE)
                nname, ndur, nfn = SCENES[i + 1]
                nxt = nfn(clamp(gt - (pos + dur), 0, ndur), ndur)
                cur = Image.blend(cur, nxt, k)
            # fade from black at the very beginning
            if i == 0 and gt < 0.45:
                dark = Image.new("RGB", (W, H), (4, 5, 9))
                cur = Image.blend(dark, cur, smoothstep(gt / 0.45))
            return cur
        pos += dur
    return bg()


def frame(gt: float) -> Image.Image:
    img = scene_at(gt)
    # global bottom progress bar + chrome for non-hero/outro handled per-scene
    bottom_progress(img, gt, TOTAL)
    return img


def render_to_mp4():
    cmd = [
        "ffmpeg", "-y", "-hide_banner", "-loglevel", "error",
        "-f", "rawvideo", "-pix_fmt", "rgb24", "-s", f"{W}x{H}", "-r", str(FPS), "-i", "-",
        "-c:v", "libx264", "-preset", "slow", "-crf", "20", "-pix_fmt", "yuv420p",
        "-movflags", "+faststart", "-an", OUT_MP4,
    ]
    proc = subprocess.Popen(cmd, stdin=subprocess.PIPE)
    n = int(round(TOTAL * FPS))
    poster_at = int(1.55 * FPS)      # hero title frame
    stills = {}
    for still_t in (1.55, 4.4, 7.4, 10.5, 13.6, 16.6, 19.7, 22.9, 25.4):
        stills[int(still_t * FPS)] = still_t
    for f in range(n):
        gt = f / FPS
        im = frame(gt)
        if f == poster_at:
            im.save(OUT_POSTER)
        if f in stills and STILLS_DIR:
            im.save(os.path.join(STILLS_DIR, f"still-{stills[f]:05.2f}.png"))
        proc.stdin.write(im.tobytes())
    proc.stdin.close()
    rc = proc.wait()
    if rc != 0:
        raise SystemExit(f"ffmpeg failed rc={rc}")
    print(f"wrote {OUT_MP4} ({os.path.getsize(OUT_MP4)//1024} KB), frames={n}, total={TOTAL:.1f}s")


def render_gif():
    vf = (
        "fps=10,scale=760:-1:flags=lanczos,split[s0][s1];"
        "[s0]palettegen=max_colors=96:stats_mode=diff[p];"
        "[s1][p]paletteuse=dither=none:diff_mode=rectangle"
    )
    cmd = ["ffmpeg", "-y", "-hide_banner", "-loglevel", "error", "-i", OUT_MP4,
           "-vf", vf, "-loop", "0", OUT_GIF]
    rc = subprocess.call(cmd)
    if rc != 0:
        raise SystemExit("gif encode failed")
    print(f"wrote {OUT_GIF} ({os.path.getsize(OUT_GIF)//1024} KB)")


if __name__ == "__main__":
    STILLS_DIR = ""
    if "--still-at" in sys.argv:
        k = sys.argv.index("--still-at")
        gt = float(sys.argv[k + 1])
        out = sys.argv[k + 2]
        frame(gt).save(out)
        print("wrote", out)
        sys.exit(0)
    if "--stills" in sys.argv:
        STILLS_DIR = sys.argv[sys.argv.index("--stills") + 1]
        os.makedirs(STILLS_DIR, exist_ok=True)
    render_to_mp4()
    render_gif()
