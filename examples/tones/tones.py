#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Tones: a small music source. Every track is a steady tone of twenty seconds.

It is laid out as a music service is: three tones are the listener's, and are what the
Media Library files; six more can be played and are found by a search or through a
playlist.

Copy this folder into the Sources folder beside Alpaca's settings and it shows in the main
menu under Play and in the Media Library. Alpaca starts the program for each question and
for each track:

    tones.py describe                  what it is
    tones.py ask <kind> <id> <page>    a page of what it has, a line each, tabs between parts
    tones.py audio <track> <ms>        the track's sound from there: 16-bit, two channels,
                                       44,100 a second, the low byte first
    tones.py picture <track>           the cover of the track's album, a PNG file

Asked for its stamp (ask stamp), it says a text that stays the same while the listener's
tones are as they were: the Media Library then does not list them again at every start.
"""

import math
import struct
import sys
import zlib

RATE = 44100
SECONDS = 20
# what the listener has: an album of three
TONES = {"a3": ("A below middle C", 220.0), "a4": ("Concert A", 440.0), "a5": ("A above", 880.0)}
# what can be played besides: an album of the other notes of a scale
SCALE = {
    "c4": ("Middle C", 261.63),
    "d4": ("D above middle C", 293.66),
    "e4": ("E above middle C", 329.63),
    "f4": ("F above middle C", 349.23),
    "g4": ("G above middle C", 392.0),
    "b4": ("B above middle C", 493.88),
}
EVERY = {**TONES, **SCALE}
PLAYLISTS = {
    "octaves": ("Octaves of A", ["a3", "a4", "a5"]),
    "scale": ("A Scale of C", ["c4", "d4", "e4", "f4", "g4", "a4", "b4"]),
}


def line(track):
    """A track as Alpaca reads it: after its length come its number on the album, the disc,
    the year, the genre and who the album is by. A source leaves off what it does not know."""
    title = EVERY[track][0]
    album, tones = ("Steady Tones", TONES) if track in TONES else ("The Other Notes", SCALE)
    number = str(list(tones).index(track) + 1)
    parts = ["track", track, title, "Tones", album, str(SECONDS * 1000)]
    return "\t".join(parts + [number, "1", "2026", "Test Tones", "Tones"])


def ask(kind, group):
    if kind == "tracks" and group in ("", "all"):
        for track in TONES:
            print(line(track))
    elif kind == "tracks" and group in PLAYLISTS:
        for track in PLAYLISTS[group][1]:
            print(line(track))
    elif kind == "albums":
        print("\t".join(["group", "all", "Steady Tones", "Tones"]))
    elif kind == "playlists":
        for playlist, (name, tracks) in PLAYLISTS.items():
            print("\t".join(["group", playlist, name, f"{len(tracks)} tracks"]))
    elif kind == "search":
        # every word asked for has to be in the title, among all that can be played
        words = group.lower().split()
        for track, (title, _) in EVERY.items():
            if words and all(word in title.lower() for word in words):
                print(line(track))
    elif kind == "track" and group in EVERY:
        print(line(group))
    elif kind == "stamp":
        listed = "\n".join(line(track) for track in TONES)
        print(f"stamp\t{zlib.crc32(listed.encode()):08x}")


def picture(track):
    """The cover of the track's album as a PNG file: a disc on a ground of the album's color."""
    ground, disc = ((38, 70, 120), (240, 200, 90)) if track in TONES else ((120, 50, 70), (150, 220, 210))
    size, rows = 96, bytearray()
    for y in range(size):
        rows.append(0)
        for x in range(size):
            inside = (x - size / 2) ** 2 + (y - size / 2) ** 2 < (size / 3) ** 2
            rows += bytes(disc if inside else ground)

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))

    head = struct.pack(">IIBBBBB", size, size, 8, 2, 0, 0, 0)
    file = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", head) + chunk(b"IDAT", zlib.compress(bytes(rows))) + chunk(b"IEND", b"")
    sys.stdout.buffer.write(file)
    sys.stdout.buffer.flush()


def audio(track, from_ms):
    hz = EVERY[track][1]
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
    elif args[:1] == ["picture"] and len(args) >= 2 and args[1] in EVERY:
        picture(args[1])
    elif args[:1] == ["audio"] and len(args) >= 3 and args[1] in EVERY:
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
