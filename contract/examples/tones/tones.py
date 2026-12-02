#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Tones: a small music source. Every track is a steady tone of twenty seconds.

It is laid out as a music service is: three tones are the listener's, and are what the
Media Library files; six more can be played and are found by a search or through a
playlist. A search also finds their album and who plays them, as groups whose tracks
are asked for by the group's id. The listener keeps two artists there, as one follows
artists at a service: Tones, whose tones they have, and The Scale, of whom they have
none; asked for an artist's albums by the artist's id, it lists them. And as a service
has, it has an account: until the listener signs in, in Alpaca's Preferences under
Sources, it lists and plays nothing.

Copy this folder into the Sources folder beside Alpaca's settings and it shows in the main
menu under Play and in the Media Library. Alpaca starts the program for each question and
for each track:

    tones.py describe                  what it is
    tones.py ask <kind> <id> <page>    a page of what it has, a line each, tabs between parts
    tones.py audio <track> <ms>        the track's sound from there: 16-bit, two channels,
                                       44,100 a second, the low byte first
    tones.py picture <track>           the cover of the track's album, a PNG file;
                                       also by an album's id
    tones.py account                   who is signed in: account<TAB>in<TAB>who, or
                                       account<TAB>out
    tones.py account in                signs the listener in, and ends when that is done
    tones.py account out               forgets who was signed in
    tones.py settings                  what the listener can set: a line each
    tones.py set <id> <value>          sets it

It files its tones under one genre (ask genres), and has no folders: asked for them, or for
any kind of question it does not know, it answers "unknown".

Asked for its stamp (ask stamp), it says a text that stays the same while the listener's
tones are as they were: the Media Library then does not list them again at every start.

The sign-in is a pretend one, done the way a real one is. The program serves a page on
this computer and asks Alpaca to open it in the browser (open<TAB>address), says what it
waits for (say<TAB>text), and ends once the listener has said on that page who they are.
Who is signed in is kept in a file in the folder Alpaca names in ALPACA_SOURCE_DATA,
which stays when this folder is replaced by a newer copy.

It has two settings, which Alpaca shows with it under Preferences > Sources: the wave the
tones are (a sine or a square) and whether they play softly. A third line says something
that is only read. What was set is kept beside who is signed in.

What it cannot do it says on its standard error and ends with a failure: Alpaca shows
the last line to the listener.
"""

import html
import http.server
import math
import os
import struct
import sys
import time
import urllib.parse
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
# the albums and the artists a search finds: id, name, a word more, kind, tracks
GROUPS = [
    ("all", "Steady Tones", "Tones", "album", TONES),
    ("other", "The Other Notes", "The Scale", "album", SCALE),
    ("tones", "Tones", "", "artist", TONES),
    ("the-scale", "The Scale", "", "artist", SCALE),
]
# the one genre the listener's tones have: id, name
GENRE = ("genre-test-tones", "Test Tones")
PLAYLISTS = {
    "octaves": ("Octaves of A", ["a3", "a4", "a5"]),
    "scale": ("A Scale of C", ["c4", "d4", "e4", "f4", "g4", "a4", "b4"]),
}


def line(track):
    """A track as Alpaca reads it: after its length come its number on the album, the disc,
    the year, the genre and who the album is by. A source leaves off what it does not know."""
    title = EVERY[track][0]
    if track in TONES:
        by, album, tones = "Tones", "Steady Tones", TONES
    else:
        by, album, tones = "The Scale", "The Other Notes", SCALE
    number = str(list(tones).index(track) + 1)
    parts = ["track", track, title, by, album, str(SECONDS * 1000)]
    return "\t".join(parts + [number, "1", "2026", "Test Tones", by])


def ask(kind, group):
    if kind == "tracks" and group in ("", "all"):
        for track in TONES:
            print(line(track))
    elif kind == "tracks" and group == GENRE[0]:
        for track in TONES:
            print(line(track))
    elif kind == "tracks" and group in PLAYLISTS:
        for track in PLAYLISTS[group][1]:
            print(line(track))
    elif kind == "tracks":
        # an album's or an artist's, as a search found it
        for found in GROUPS:
            if found[0] == group:
                for track in found[4]:
                    print(line(track))
    elif kind == "albums" and group == "":
        print("\t".join(["group", "all", "Steady Tones", "Tones"]))
    elif kind == "albums":
        # an artist's, by the artist's id
        by = [name for found, name, _, what, _ in GROUPS if found == group and what == "artist"]
        for found, name, detail, what, _ in GROUPS:
            if what == "album" and detail in by:
                print("\t".join(["group", found, name, detail, what]))
    elif kind == "artists":
        # the artists the listener keeps here
        for found, name, detail, what, _ in GROUPS:
            if what == "artist":
                print("\t".join(["group", found, name, detail, what]))
    elif kind == "playlists":
        for playlist, (name, tracks) in PLAYLISTS.items():
            print("\t".join(["group", playlist, name, f"{len(tracks)} tracks"]))
    elif kind == "search":
        # every word asked for has to be in the title, among all that can be played;
        # albums and artists are found by their names, and say their kind last
        words = group.lower().split()
        for track, (title, _) in EVERY.items():
            if words and all(word in title.lower() for word in words):
                print(line(track))
        for found, name, detail, what, _ in GROUPS:
            if words and all(word in name.lower() for word in words):
                print("\t".join(["group", found, name, detail, what]))
    elif kind == "track" and group in EVERY:
        print(line(group))
    elif kind == "stamp":
        listed = "\n".join(line(track) for track in TONES)
        print(f"stamp\t{zlib.crc32(listed.encode()):08x}")
    elif kind == "genres":
        print("\t".join(["group", GENRE[0], GENRE[1], f"{len(TONES)} tracks"]))
    else:
        # folders, and any kind newer than this program
        print("unknown")


def picture(track):
    """The cover of the track's album as a PNG file: a disc on a ground of the album's color."""
    own = track in TONES or track == "all"
    ground, disc = ((38, 70, 120), (240, 200, 90)) if own else ((120, 50, 70), (150, 220, 210))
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
    was_set = settings()
    loud = 2000 if was_set["soft"] == "1" else 6000
    out = sys.stdout.buffer
    first = from_ms * RATE // 1000
    for start in range(first, SECONDS * RATE, 4096):
        block = bytearray()
        for i in range(start, min(start + 4096, SECONDS * RATE)):
            wave = math.sin(2 * math.pi * hz * i / RATE)
            if was_set["wave"] == "square":
                wave = 0.5 if wave >= 0 else -0.5
            v = int(wave * loud)
            block += struct.pack("<hh", v, v)
        out.write(block)
    out.flush()


def kept(name="account.txt"):
    """The file that says who is signed in, or another the source keeps beside it."""
    folder = os.environ.get("ALPACA_SOURCE_DATA") or os.path.dirname(os.path.abspath(__file__))
    return os.path.join(folder, name)


# what the listener can set, each with the value it has until it is set: the wave is one
# of two, softly is a switch
WAVES = {"sine": "Sine", "square": "Square"}
UNSET = {"wave": "sine", "soft": "0"}


def settings():
    """What was set, by the setting's id; what never was has the value it starts with."""
    was_set = dict(UNSET)
    try:
        with open(kept("settings.txt"), encoding="utf-8") as file:
            for line in file:
                name, _, value = line.rstrip("\n").partition("\t")
                if name in was_set:
                    was_set[name] = value
    except (OSError, ValueError):
        # no file yet, or one that is not text: nothing was set
        pass
    return was_set


def say_settings():
    was_set = settings()
    waves = [f"{value}={name}" for value, name in WAVES.items()]
    print("\t".join(["setting", "wave", "Wave", "choice", was_set["wave"]] + waves))
    print("\t".join(["setting", "soft", "Play softly", "toggle", was_set["soft"]]))
    print("\t".join(["setting", "made", "Every tone lasts", "text", f"{SECONDS} seconds"]))


def set_setting(name, value):
    takes = {"wave": WAVES, "soft": ("0", "1")}
    if name not in takes:
        sys.exit(f"there is no setting {name}")
    if value not in takes[name]:
        sys.exit(f"{name} cannot be {value}")
    was_set = settings()
    was_set[name] = value
    # written beside its place and moved there: a track that starts meanwhile reads the
    # file whole, as it was or as it is now
    part = kept("settings.part")
    with open(part, "w", encoding="utf-8") as file:
        for name, value in was_set.items():
            file.write(f"{name}\t{value}\n")
    os.replace(part, kept("settings.txt"))


def who():
    """Who is signed in; nothing when nobody is."""
    try:
        with open(kept(), encoding="utf-8") as file:
            return file.read().strip()
    except OSError:
        return ""


PAGE = """<!doctype html><meta charset="utf-8"><title>Tones</title>
<body style="font: 16px system-ui; margin: 3em auto; max-width: 24em">
<h1>Sign in to Tones</h1>
<form action="/in"><p>Who is listening? <input name="who" value="A Listener" autofocus></p>
<p><button>Sign In</button></p></form>"""
DONE = """<!doctype html><meta charset="utf-8"><title>Tones</title>
<body style="font: 16px system-ui; margin: 3em auto; max-width: 24em">
<h1>Signed in as %s</h1><p>This page can be closed. Alpaca has the tones now.</p>"""


def sign_in():
    """Serves the page the listener signs in on, and ends once they did, or after five
    minutes."""
    signed = []

    class Page(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            asked = urllib.parse.urlparse(self.path)
            name = urllib.parse.parse_qs(asked.query).get("who", [""])[0].strip()
            if asked.path == "/in" and name:
                signed.append(" ".join(name.split()))
                page = DONE % html.escape(signed[0])
            else:
                page = PAGE
            self.send_response(200)
            self.send_header("Content-Type", "text/html; charset=utf-8")
            self.end_headers()
            self.wfile.write(page.encode())

        def log_message(self, *args):
            pass

    # any free port, reached from this computer alone
    server = http.server.HTTPServer(("127.0.0.1", 0), Page)
    server.timeout = 1
    print(f"open\thttp://127.0.0.1:{server.server_port}/", flush=True)
    print("say\tWaiting for you on the page that opened in the browser", flush=True)
    until = time.monotonic() + 300
    while not signed:
        if time.monotonic() > until:
            sys.exit("nobody signed in within five minutes")
        server.handle_request()
    with open(kept(), "w", encoding="utf-8") as file:
        file.write(signed[0])


def main(args):
    if args[:1] == ["describe"]:
        print("api\t1.1\nname\tTones")
    elif args == ["account"]:
        print(f"account\tin\t{who()}" if who() else "account\tout")
    elif args == ["account", "in"]:
        sign_in()
    elif args == ["account", "out"]:
        if who():
            os.remove(kept())
    elif args == ["settings"]:
        say_settings()
    elif args[:1] == ["set"] and len(args) == 3:
        set_setting(args[1], args[2])
    elif not who():
        sys.exit("sign in first")
    elif args[:1] == ["ask"] and len(args) >= 3:
        ask(args[1], args[2])
    elif args[:1] == ["picture"] and len(args) >= 2 and args[1] in (*EVERY, "all", "other"):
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
