#!/usr/bin/env python3
# SPDX-License-Identifier: CC-BY-NC-SA-4.0
"""Render an explicitly labeled CI log excerpt; never render arbitrary log lines.

Optional --raw-log verifies every allowlisted line against a downloaded job log.
The provided manifest is a sanitized transcription of the actual GitHub job
output, preserving exact timestamps and output. No credential values,
credential files, CA paths, or native demo access commands are included.
"""
from __future__ import annotations
from pathlib import Path
import argparse
import json
import re
import textwrap
from PIL import Image, ImageDraw, ImageFont

BASE = Path(__file__).resolve().parent
WIDTH, HEIGHT = 1120, 690
BG = "#08151D"
CARD = "#0B202B"
CARD_TOP = "#102C39"
BORDER = "#244655"
TEXT = "#DBEEF2"
DIM = "#7D9BA7"
TEAL = "#36D9D0"
GREEN = "#8CE9B3"
AMBER = "#F3C879"
PALE = "#A6C6D1"
MONO = "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"
MONO_BOLD = "/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf"
SANS = "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"
SANS_BOLD = "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"


def font(path, size):
    return ImageFont.truetype(path, size)


def validate(manifest, raw):
    if manifest.get("conclusion") != "success":
        raise ValueError("Only the verified job outcome can be displayed")
    if raw is None:
        return
    text = re.sub(r"\x1b\[[0-9;]*[A-Za-z]", "", Path(raw).read_text(errors="replace"))
    lines = set(text.splitlines())
    for row in manifest["entries"]:
        needle = row["timestamp"] + " " + row["message"]
        if needle not in lines:
            raise ValueError(f"Allowlisted line not found in the original job: {row['timestamp']}")


def render(manifest):
    mono = font(MONO, 20)
    mono_bold = font(MONO_BOLD, 20)
    timefont = font(MONO, 15)
    small = font(SANS, 15)
    headerfont = font(SANS_BOLD, 28)
    subfont = font(SANS, 18)
    label = font(SANS_BOLD, 15)
    sourcefont = font(SANS, 13)
    rows = []
    frames = []
    stages = ["PLAN & BOOT", "AUTH & I/O", "DEGRADED QUORUM", "RESTORE & CLEANUP"]
    duration = []
    for index, entry in enumerate(manifest["entries"]):
        msg = entry["message"]
        timestamp = entry["timestamp"][11:19]
        phase = entry["phase"]
        if msg.startswith("PASS:"):
            style = "pass"
        elif msg.startswith("Observed Raft") or msg.startswith("Demo containers"):
            style = "system"
        elif msg.startswith("python3 "):
            style = "command"
        else:
            style = "normal"
        # Word wrap without altering exact output text. Wrapped lines have no
        # additional invented log content or continuation characters.
        prefix = "$ " if style == "command" else ""
        wrapped = textwrap.wrap(prefix + msg, width=75,
                                break_long_words=True, break_on_hyphens=False)
        for offset, line in enumerate(wrapped):
            rows.append((timestamp if offset == 0 else "", line, style))

        im = Image.new("RGB", (WIDTH, HEIGHT), BG)
        draw = ImageDraw.Draw(im)
        draw.rectangle((0, 0, WIDTH, 5), fill=TEAL)
        draw.text((28, 18), "KAGI", font=headerfont, fill=TEAL)
        draw.text((121, 20), "Object Store", font=headerfont, fill=TEXT)
        draw.text((28, 59), "Actual CI run · condensed replay", font=subfont, fill=PALE)
        draw.rounded_rectangle((872, 24, 1093, 56), radius=16, fill="#123D40", outline="#246566")
        draw.text((982, 40), "7-NODE LAB", font=label, fill=TEAL, anchor="mm")
        draw.text((1092, 68), f"main · {manifest['commit'][:7]}", font=small, fill=DIM, anchor="rm")
        draw.rounded_rectangle((24, 102, 1096, 633), radius=13, fill=CARD, outline=BORDER, width=2)
        draw.rounded_rectangle((24, 102, 1096, 146), radius=13, fill=CARD_TOP)
        draw.rectangle((25, 126, 1095, 145), fill=CARD_TOP)
        for x, c in [(47,"#3E6B78"), (67,"#3E6B78"), (87,TEAL)]:
            draw.ellipse((x-5,124-5,x+5,124+5),fill=c)
        draw.text((111,114), "GitHub Actions · docker-demo", font=small, fill=TEXT)
        draw.text((1080,124), phase, font=label, fill=TEAL if phase != "DEGRADED QUORUM" else AMBER, anchor="rm")
        draw.line((145,162,145,612), fill="#193744", width=1)

        # Keep complete recent log lines visible as the terminal scrolls.
        visible = rows[-18:]
        while visible and not visible[0][0]:
            visible = visible[1:]
        for i, (ts, line, kind) in enumerate(visible):
            y = 161 + i * 25
            if ts:
                draw.text((41, y+3), ts, font=timefont, fill=DIM)
            color = TEAL if kind in ("system","command") else TEXT
            f = mono_bold if kind == "pass" else mono
            # Bold only PASS label rather than shouting the full line.
            if kind == "pass" and line.startswith("PASS:"):
                draw.text((160, y), "PASS:", font=mono_bold, fill=GREEN)
                draw.text((160+mono_bold.getlength("PASS:"), y), line[5:], font=mono, fill=TEXT)
            else:
                draw.text((160, y), line, font=mono, fill=color)
        # Accurate selected-line progress, not invented workload metrics.
        barw = int(1044*(index+1)/len(manifest["entries"]))
        draw.rectangle((38,623,1082,626), fill="#173945")
        draw.rectangle((38,623,38+barw,626), fill=TEAL)
        draw.text((26,646), "Selected log lines · original timestamps · time compressed", font=small, fill=DIM)
        draw.text((26,667), f"github.com/ckcameron/kagi-object-store/actions/runs/{manifest['run_id']}/job/{manifest['job_id']}",
                  font=sourcefont, fill=PALE)
        if index == len(manifest["entries"])-1:
            draw.rounded_rectangle((932,641,1094,663), radius=11, fill="#194C3C")
            draw.text((1013,652), "JOB SUCCESS", font=sourcefont, fill=GREEN, anchor="mm")
        else:
            draw.text((1093,648), f"{index+1:02d}/{len(manifest['entries']):02d} lines", font=small, fill=DIM, anchor="rm")
        frames.append(im)
        # Original wall-clock timestamps are shown; pacing is intentionally
        # abbreviated so the 59-second sequence fits in a short loop.
        duration.append(1200 if index == 0 else 900)
    duration[-1] = 2900
    # A shared palette avoids frame-to-frame flicker and improves GIF size.
    palette_sample = Image.new("RGB", (WIDTH, HEIGHT*4))
    for n, frame in enumerate((frames[0], frames[7], frames[10], frames[-1])):
        palette_sample.paste(frame, (0, n*HEIGHT))
    palette = palette_sample.quantize(colors=128, method=Image.Quantize.MEDIANCUT)
    gif_frames = [frame.quantize(palette=palette, dither=Image.Dither.NONE) for frame in frames]
    return frames, gif_frames, duration


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--manifest", type=Path, default=BASE/"ci_excerpt.json")
    parser.add_argument("--raw-log", type=Path)
    parser.add_argument("--output", type=Path, default=BASE/"kagi-demo.gif")
    args = parser.parse_args()
    manifest = json.loads(args.manifest.read_text())
    validate(manifest, args.raw_log)
    frames, gif_frames, duration = render(manifest)
    gif_frames[0].save(args.output, save_all=True, append_images=gif_frames[1:], duration=duration,
                       loop=0, optimize=True, disposal=1)
    frames[len(frames)//2].save(args.output.with_name("preview.png"))
    frames[-1].save(args.output.with_name("final-preview.png"))
    print(f"{args.output} | {len(frames)} frames | {sum(duration)/1000:.1f}s | {WIDTH}x{HEIGHT}")


if __name__ == "__main__":
    main()
