#!/usr/bin/env python3
"""Adds the soundtrack to a recorded RemoteRust demo: a narrator, mouse clicks and typing.

The app writes `<video>.events.json` next to the recording (RR_RECORD). This script reads it,
makes the narrator's lines with the flite voice built into ffmpeg, synthesises the click and
key sounds (no sound files are used), mixes everything and muxes it into the video. It also
writes subtitles (.srt) and the narration script with timings (.txt) for recording your own voice.

Usage: python3 scripts/make_demo_audio.py demo.mp4 out.mp4 [--no-voice] [--voice-dir DIR] [--music music.wav]
  --music: a background track (scripts/make_demo_music.py makes one).
  --voice-dir: use your own recordings instead of flite: 00.wav, 01.wav ... one per line,
               in the order of the script file.
"""
import json
import os
import subprocess
import sys
import tempfile
import wave

import numpy as np

SR = 48000


def run(*args):
    subprocess.run(args, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)


def read_wav(path):
    """Any audio file -> mono float32 at SR, through ffmpeg."""
    out = subprocess.run(["ffmpeg", "-v", "error", "-i", path, "-ac", "1", "-ar", str(SR), "-f", "f32le", "-"],
                         check=True, stdout=subprocess.PIPE).stdout
    return np.frombuffer(out, dtype=np.float32).copy()


def flite_line(text, path):
    with tempfile.NamedTemporaryFile("w", suffix=".txt", delete=False) as f:
        f.write(text)
        tf = f.name
    # A touch of warmth: cut rumble, gentle compression, a very short room.
    run("ffmpeg", "-v", "error", "-y", "-f", "lavfi", "-i", f"flite=textfile={tf}:voice=slt",
        "-af", "highpass=f=90,lowpass=f=7600,acompressor=threshold=-18dB:ratio=2.5:attack=5:release=80,"
               "aecho=0.8:0.5:28:0.12,volume=1.6",
        "-ar", str(SR), path)
    os.unlink(tf)


def click_sound(rng):
    """A mouse click: a sharp press and a softer release about 70 ms later."""
    n = int(0.12 * SR)
    out = np.zeros(n, dtype=np.float32)

    def tick(start, amp, tone):
        m = int(0.018 * SR)
        t = np.arange(m) / SR
        noise = rng.standard_normal(m).astype(np.float32)
        # high-passed noise burst plus a short resonant body
        noise = np.diff(noise, prepend=0.0)
        body = np.sin(2 * np.pi * tone * t) * 0.6
        env = np.exp(-t * 420)
        out[start:start + m] += (noise * 0.35 + body) * env * amp

    tick(0, 0.55, rng.uniform(2600, 3200))
    tick(int(0.068 * SR), 0.28, rng.uniform(2100, 2600))
    return out


def key_sound(rng):
    """One key press on a quiet keyboard."""
    m = int(0.05 * SR)
    t = np.arange(m) / SR
    noise = rng.standard_normal(m).astype(np.float32)
    noise = np.convolve(noise, np.ones(3) / 3, mode="same")
    thock = np.sin(2 * np.pi * rng.uniform(180, 260) * t) * np.exp(-t * 90) * 0.5
    clack = noise * np.exp(-t * 260) * 0.6
    return ((thock + clack) * rng.uniform(0.18, 0.3)).astype(np.float32)


def place(track, sound, at):
    i = int(at * SR)
    if i >= len(track):
        return
    j = min(len(track), i + len(sound))
    track[i:j] += sound[: j - i]


def srt_time(t):
    ms = int(round(t * 1000))
    return f"{ms // 3600000:02}:{ms // 60000 % 60:02}:{ms // 1000 % 60:02},{ms % 1000:03}"


def main():
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    no_voice = "--no-voice" in sys.argv
    voice_dir = None
    music = None
    if "--music" in sys.argv:
        music = sys.argv[sys.argv.index("--music") + 1]
        args = [a for a in args if a != music]
    if "--voice-dir" in sys.argv:
        voice_dir = sys.argv[sys.argv.index("--voice-dir") + 1]
        args = [a for a in args if a != voice_dir]
    video, out = args[0], args[1]
    ev = json.load(open(video + ".events.json"))
    dur = float(subprocess.run(["ffprobe", "-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", video],
                               check=True, stdout=subprocess.PIPE, text=True).stdout.strip())
    n = int((dur + 1) * SR)
    sfx = np.zeros(n, dtype=np.float32)
    voice = np.zeros(n, dtype=np.float32)
    rng = np.random.default_rng(11)

    for at in ev["clicks"]:
        place(sfx, click_sound(rng), at)
    for ty in ev["typing"]:
        k = max(1, ty["chars"])
        step = ty["secs"] / k
        for i in range(k):
            place(sfx, key_sound(rng), ty["t"] + i * step + rng.uniform(-0.012, 0.012))

    base = os.path.splitext(out)[0]
    srt, script = [], []
    tmp = tempfile.mkdtemp()
    for i, line in enumerate(ev["voice"]):
        if voice_dir:
            path = os.path.join(voice_dir, f"{i:02}.wav")
        else:
            path = os.path.join(tmp, f"{i:02}.wav")
            flite_line(line["say"], path)
        audio = read_wav(path)
        length = len(audio) / SR
        nxt = ev["voice"][i + 1]["t"] if i + 1 < len(ev["voice"]) else ev["end"]
        if line["t"] + length > nxt + 0.05:
            print(f"warning: line {i} runs {line['t'] + length - nxt:.2f}s into the next one", file=sys.stderr)
        if not no_voice:
            place(voice, audio, line["t"])
        srt.append(f"{i + 1}\n{srt_time(line['t'])} --> {srt_time(line['t'] + length)}\n{line['say']}\n")
        script.append(f"{i:02}  at {line['t']:6.2f}s  (room for {nxt - line['t']:.1f}s)  {line['say']}")

    # Duck the clicks a little under the voice so the words stay clear.
    env = np.convolve(np.abs(voice), np.ones(int(0.2 * SR)) / int(0.2 * SR), mode="same")
    duck = 1.0 - np.clip(env * 6, 0, 0.45)
    mix = voice * 0.9 + sfx * duck * (1.1 if music and no_voice else 0.8)
    if music:
        bed = read_wav(music)[: len(mix)]
        bed = np.pad(bed, (0, len(mix) - len(bed)))
        # Music sits under the voice when there is one, and up front when there isn't.
        mix = mix + bed * (0.35 * duck if not no_voice else 0.55)
    peak = np.max(np.abs(mix)) or 1.0
    mix = (mix / peak * 0.89).astype(np.float32)
    stereo = np.stack([mix, mix], axis=1)
    wav_path = os.path.join(tmp, "mix.wav")
    with wave.open(wav_path, "wb") as w:
        w.setnchannels(2)
        w.setsampwidth(2)
        w.setframerate(SR)
        w.writeframes((stereo * 32767).astype(np.int16).tobytes())
    run("ffmpeg", "-v", "error", "-y", "-i", video, "-i", wav_path,
        "-filter:a", "loudnorm=I=-14:TP=-1.5:LRA=11", "-c:v", "copy", "-c:a", "aac", "-b:a", "192k", "-ar", "48000",
        "-shortest", "-movflags", "+faststart", out)
    open(base + ".srt", "w").write("\n".join(srt))
    open(base + "-narration.txt", "w").write(
        "RemoteRust demo: narration script with timings\n"
        "Record each line as its own file (00.wav, 01.wav, ...) and run:\n"
        "  python3 scripts/make_demo_audio.py demo.mp4 out.mp4 --voice-dir your-folder\n\n" + "\n".join(script) + "\n")
    print("wrote", out, base + ".srt", base + "-narration.txt")


if __name__ == "__main__":
    main()
