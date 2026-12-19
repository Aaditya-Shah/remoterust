#!/usr/bin/env python3
"""Makes the demo's background music from scratch: an upbeat "product launch" track.

Everything is synthesised here (no samples, no loops from elsewhere), so the result is
original and free to use anywhere, LinkedIn included.

Usage: python3 scripts/make_demo_music.py seconds out.wav [events.json]
  events.json (written next to a demo recording) lines the whooshes up with the scene changes
  and the final chord with the closing title card.
"""
import json
import math
import sys
import wave

import numpy as np

SR = 48000
BPM = 120.0
BEAT = 60.0 / BPM
BAR = 4 * BEAT
# vi - IV - I - V in C major: Am, F, C, G (one bar each)
CHORDS = [[57, 60, 64], [53, 57, 60], [48, 52, 55], [55, 59, 62]]
ROOTS = [45, 41, 48, 43]


def hz(m):
    return 440.0 * 2 ** ((m - 69) / 12)


def fftconv(x, h):
    n = len(x) + len(h) - 1
    size = 1 << (n - 1).bit_length()
    return np.fft.irfft(np.fft.rfft(x, size) * np.fft.rfft(h, size), size)[: len(x)]


def lfilter_onepole(x, cutoff):
    """One-pole low-pass, done as a convolution with its (short) impulse response."""
    a = np.exp(-2 * np.pi * cutoff / SR)
    length = int(np.log(1e-5) / np.log(a)) + 1
    h = (1 - a) * a ** np.arange(length)
    return fftconv(np.asarray(x, dtype=np.float64), h)


def saw(f, t, harmonics=12):
    out = np.zeros_like(t)
    for k in range(1, harmonics + 1):
        if f * k > SR / 2.2:
            break
        out += np.sin(2 * np.pi * f * k * t) / k
    return out * 0.55


def env_adsr(n, a, d, s, r):
    e = np.full(n, s, dtype=np.float64)
    na, nd, nr = int(a * SR), int(d * SR), int(r * SR)
    na = min(na, n)
    e[:na] = np.linspace(0, 1, na, endpoint=False)
    nd2 = min(nd, max(0, n - na))
    e[na:na + nd2] = np.linspace(1, s, nd2, endpoint=False)
    nr = min(nr, n)
    e[n - nr:] *= np.linspace(1, 0, nr)
    return e


def add(track, sig, at):
    i = int(at * SR)
    if i >= len(track) or i + len(sig) <= 0:
        return
    if i < 0:
        sig = sig[-i:]
        i = 0
    j = min(len(track), i + len(sig))
    track[i:j] += sig[: j - i]


def pad_note(m, dur):
    n = int(dur * SR)
    t = np.arange(n) / SR
    f = hz(m)
    s = saw(f * 0.997, t, 10) + saw(f * 1.003, t, 10) + 0.5 * np.sin(2 * np.pi * f / 2 * t)
    return s * env_adsr(n, 0.35, 0.4, 0.8, 0.6)


def pluck(m, dur=0.32):
    n = int(dur * SR)
    t = np.arange(n) / SR
    f = hz(m)
    s = np.sign(np.sin(2 * np.pi * f * t)) * 0.4 + np.sin(2 * np.pi * f * t) * 0.6
    s = s * np.exp(-t * 11)
    return lfilter_onepole(s, 3200)


def bass_note(m, dur):
    n = int(dur * SR)
    t = np.arange(n) / SR
    f = hz(m)
    s = np.sin(2 * np.pi * f * t) + 0.35 * np.sin(2 * np.pi * 2 * f * t)
    s = np.tanh(s * 1.6) * env_adsr(n, 0.005, 0.12, 0.7, 0.05)
    return s


def kick():
    n = int(0.32 * SR)
    t = np.arange(n) / SR
    f = 45 + 95 * np.exp(-t * 28)
    ph = 2 * np.pi * np.cumsum(f) / SR
    return np.sin(ph) * np.exp(-t * 9) * 1.1


def clap(rng):
    n = int(0.22 * SR)
    t = np.arange(n) / SR
    noise = rng.standard_normal(n)
    band = noise - lfilter_onepole(noise, 900)
    band = lfilter_onepole(band, 5000)
    env = np.exp(-t * 18)
    for k in (0.0, 0.011, 0.022):
        env += 0.6 * np.exp(-np.maximum(t - k, 0) * 120) * (t >= k)
    return band * env * 0.32


def hat(rng, length=0.04):
    n = int(length * SR)
    t = np.arange(n) / SR
    noise = rng.standard_normal(n)
    hi = noise - lfilter_onepole(noise, 7000)
    return hi * np.exp(-t * (90 if length < 0.1 else 18)) * 0.14


def whoosh(rng, dur=0.9, rising=True):
    n = int(dur * SR)
    t = np.linspace(0, 1, n)
    noise = rng.standard_normal(n)
    # sweep the brightness up (or down)
    lo = lfilter_onepole(noise, 600)
    hi = noise - lfilter_onepole(noise, 2500)
    k = t if rising else 1 - t
    s = lo * (1 - k) + hi * k
    env = np.sin(np.pi * t) ** 2
    return s * env * 0.18


def impact(rng):
    n = int(1.6 * SR)
    t = np.arange(n) / SR
    boom = np.sin(2 * np.pi * (40 + 40 * np.exp(-t * 6)) * t) * np.exp(-t * 2.5)
    noise = lfilter_onepole(rng.standard_normal(n), 1800) * np.exp(-t * 4) * 0.4
    return (boom + noise) * 0.7


def delay(x, secs, fb, mix):
    d = int(secs * SR)
    y = x.copy()
    for k in range(1, 4):
        g = (fb ** k) * mix
        y[d * k:] += x[: len(x) - d * k] * g
    return y


def main():
    seconds = float(sys.argv[1])
    out = sys.argv[2]
    ev = json.load(open(sys.argv[3])) if len(sys.argv) > 3 else None
    intro = ev.get("intro", 4.6) if ev else 4.6
    scene_starts = [v["t"] - 0.15 for v in ev["voice"][1:]] if ev else []
    end_card = (ev["end"] - 5.0) if ev else seconds - 5.0
    n = int((seconds + 2) * SR)
    pad = np.zeros(n)
    arp = np.zeros(n)
    bass = np.zeros(n)
    drums = np.zeros(n)
    fx = np.zeros(n)
    rng = np.random.default_rng(5)
    k_s, c_s = kick(), clap(rng)
    h_s, oh_s = hat(rng), hat(rng, 0.18)

    # drums and bass come in after the first scenes (on a bar line)
    drop = ev.get("drop", intro + 4 * BAR) if ev else intro + 4 * BAR
    full_from = math.ceil(drop / BAR - 1e-6) * BAR
    bars = int(seconds / BAR) + 1
    for b in range(bars):
        t0 = b * BAR
        if t0 > end_card + 2 * BAR:
            break
        ci = b % 4
        chord = CHORDS[ci]
        outro = t0 >= end_card
        for m in chord + [chord[0] + 12]:
            add(pad, pad_note(m, BAR + 0.5), t0)
        if t0 >= intro - 0.2 and not outro:
            pattern = [0, 1, 2, 3, 2, 1, 2, 3]
            tones = chord + [chord[0] + 12]
            for s in range(16):
                m = tones[pattern[s % 8]] + 12 + (12 if s % 8 == 3 else 0)
                add(arp, pluck(m) * (0.9 if s % 4 == 0 else 0.6), t0 + s * BEAT / 4)
        if t0 >= full_from - 0.01 and not outro:
            for s in range(8):
                if s % 2 == 1 or s == 0:
                    add(bass, bass_note(ROOTS[ci], BEAT / 2 * 0.9), t0 + s * BEAT / 2)
            for beat in range(4):
                add(drums, k_s, t0 + beat * BEAT)
                if beat in (1, 3):
                    add(drums, c_s, t0 + beat * BEAT)
                add(drums, h_s * 0.8, t0 + beat * BEAT + BEAT / 2)
                add(drums, h_s * 0.45, t0 + beat * BEAT)
            add(drums, oh_s, t0 + 3.5 * BEAT)
        elif t0 >= intro - 0.2 and not outro:
            # lighter groove before the drop: kick on 1 and 3
            for beat in (0, 2):
                add(drums, k_s * 0.7, t0 + beat * BEAT)
            for beat in range(4):
                add(drums, h_s * 0.35, t0 + beat * BEAT + BEAT / 2)

    # riser into the first scene and into the drop, impacts on the big moments
    add(fx, whoosh(rng, 2.0, True) * 1.6, intro - 2.0)
    add(fx, impact(rng), intro)
    add(fx, whoosh(rng, 2.0, True) * 1.3, full_from - 2.0)
    add(fx, impact(rng) * 0.6, full_from)
    for s in scene_starts[1:]:
        add(fx, whoosh(rng, 0.7, True) * 0.7, s - 0.45)
    add(fx, whoosh(rng, 1.6, True) * 1.4, end_card - 1.6)
    add(fx, impact(rng), end_card)

    pad = lfilter_onepole(pad, 1600) * 0.16
    arp = delay(arp, BEAT * 0.75, 0.45, 0.5) * 0.11
    bass = bass * 0.22
    drums = drums * 0.36
    mix = pad + arp + bass + drums + fx

    # fade out over the closing card
    fade_start = int((seconds - 2.5) * SR)
    fade = np.ones(n)
    fade[fade_start:] = np.clip(np.linspace(1, 0, n - fade_start) * 1.0, 0, 1)
    mix *= fade
    fade_in = int(0.4 * SR)
    mix[:fade_in] *= np.linspace(0, 1, fade_in)
    mix = mix[: int(seconds * SR)]
    mix = mix / (np.max(np.abs(mix)) or 1)
    mix = np.tanh(mix * 0.9) / np.tanh(0.9)
    mix = mix / (np.max(np.abs(mix)) or 1) * 0.9
    # a little stereo width: the arp and pad slightly offset between channels
    left = mix
    right = np.roll(mix, int(0.008 * SR))
    stereo = np.stack([left, right], axis=1)
    with wave.open(out, "wb") as w:
        w.setnchannels(2)
        w.setsampwidth(2)
        w.setframerate(SR)
        w.writeframes((stereo * 32767).astype(np.int16).tobytes())
    print("wrote", out)


if __name__ == "__main__":
    main()
