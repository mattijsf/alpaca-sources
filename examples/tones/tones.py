#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Tones: the smallest music source. Three tracks, each a steady tone of twenty seconds.

Copy this folder into the Sources folder beside Alpaca's settings and it shows in the main
menu under Play. Alpaca starts the program for each question and for each track:

    tones.py describe                  what it is
    tones.py ask <kind> <id> <page>    a page of what it has, a line each, tabs between parts
    tones.py audio <track> <ms>        the track's sound from there: 16-bit, two channels,
                                       44,100 a second, the low byte first
"""

import math
import struct
import sys

RATE = 44100
SECONDS = 20
TONES = {"a3": ("A below middle C", 220.0), "a4": ("Concert A", 440.0), "a5": ("A above", 880.0)}


def line(track):
    """A track as Alpaca reads it: after its length come its number on the album, the disc,
    the year, the genre and who the album is by. A source leaves off what it does not know."""
    title = TONES[track][0]
    number = str(list(TONES).index(track) + 1)
    parts = ["track", track, title, "Tones", "Steady Tones", str(SECONDS * 1000)]
    return "\t".join(parts + [number, "1", "2026", "Test Tones", "Tones"])


def ask(kind, group):
    if kind == "tracks" and group in ("", "all"):
        for track in TONES:
            print(line(track))
    elif kind == "albums":
        print("\t".join(["group", "all", "Steady Tones", "Tones"]))
    elif kind == "track" and group in TONES:
        print(line(group))


def audio(track, from_ms):
    hz = TONES[track][1]
    out = sys.stdout.buffer
    first = from_ms * RATE // 1000
    for start in range(first, SECONDS * RATE, 4096):
        block = bytearray()
        for i in range(start, min(start + 4096, SECONDS * RATE)):
            v = int(math.sin(2 * math.pi * hz * i / RATE) * 6000)
            block += struct.pack("<hh", v, v)
        out.write(block)
    out.flush()


def main(args):
    if args[:1] == ["describe"]:
        print("api\t1\nname\tTones")
    elif args[:1] == ["ask"] and len(args) >= 3:
        ask(args[1], args[2])
    elif args[:1] == ["audio"] and len(args) >= 3 and args[1] in TONES:
        audio(args[1], int(args[2]))
    else:
        return 1
    return 0


if __name__ == "__main__":
    try:
        sys.exit(main(sys.argv[1:]))
    except BrokenPipeError:
        # Alpaca closed the pipe: the track was stopped or another place in it asked for
        sys.exit(0)
