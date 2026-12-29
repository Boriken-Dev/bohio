"""Paints a picture on an X display that every VNC encoding has work with, and echoes its clipboard.

Speaks X11 itself, so that a bare Xvnc is enough: x11_scene.py DISPLAY. Runs until it is stopped.
"""

import random
import select
import socket
import struct
import sys


class Display:
    def __init__(self, number: str) -> None:
        self.stream = socket.socket(socket.AF_UNIX)
        self.stream.connect("\0/tmp/.X11-unix/X" + number)
        self.stream.sendall(struct.pack("<BxHHHHxx", 0x6C, 11, 0, 0, 0))
        head = self.read(8)
        body = self.read(struct.unpack("<H", head[6:8])[0] * 4)
        if head[0] != 1:
            raise SystemExit(f"display {number} refused: {body!r}")
        (self.next_id,) = struct.unpack("<I", body[4:8])
        (vendor,) = struct.unpack("<H", body[16:18])
        screen = body[32 + (vendor + 3) // 4 * 4 + body[21] * 8 :]
        (self.root,) = struct.unpack("<I", screen[:4])
        self.width, self.height = struct.unpack("<HH", screen[20:24])
        self.events: list[bytes] = []

    def read(self, size: int) -> bytes:
        data = b""
        while len(data) < size:
            more = self.stream.recv(size - len(data))
            if not more:
                raise SystemExit("the display is gone")
            data += more
        return data

    def new_id(self) -> int:
        self.next_id += 1
        return self.next_id

    def send(self, code: int, detail: int, body: bytes) -> None:
        body = body.ljust((len(body) + 3) // 4 * 4, b"\0")
        self.stream.sendall(struct.pack("<BBH", code, detail, 1 + len(body) // 4) + body)

    def answer(self) -> tuple[bytes, bytes]:
        while True:
            head = self.read(32)
            if head[0] == 1:
                return head, self.read(struct.unpack("<I", head[4:8])[0] * 4)
            if head[0] == 0:
                raise SystemExit(f"X error {head[1]}")
            self.events.append(head)

    def atom(self, name: str) -> int:
        self.send(16, 0, struct.pack("<Hxx", len(name)) + name.encode())
        return struct.unpack("<I", self.answer()[0][8:12])[0]

    def event(self, seconds: float) -> bytes | None:
        if self.events:
            return self.events.pop(0)
        ready = select.select([self.stream], [], [], seconds)[0]
        return self.read(32) if ready else None


def pixel(x: int, y: int, width: int, height: int, noise: random.Random) -> int:
    """Four bands: large areas, a pattern of few colours, a gradient, and noise."""
    band = 4 * y // height
    if band == 0:
        return (0x336699, 0xCC2211, 0xFFFFFF, 0x000000)[4 * x // width]
    if band == 1:
        return 0x202020 if (x * 7 + y * 3) % 11 < 3 else (0xE0E0D0 if (x // 40) % 2 else 0xD0E0E0)
    if band == 2:
        return (255 * x // width) << 16 | (255 * (4 * y % height) // height) << 8 | 0x80
    return noise.getrandbits(24)


def paint(display: Display) -> None:
    """Makes the picture the root window's background, so that it comes back whatever covers it."""
    width, height, noise = display.width, display.height, random.Random(1)
    picture, context = display.new_id(), display.new_id()
    display.send(53, 24, struct.pack("<IIHH", picture, display.root, width, height))
    display.send(55, 0, struct.pack("<III", context, picture, 0))
    for y in range(height):
        row = struct.pack(f"<{width}I", *(pixel(x, y, width, height, noise) for x in range(width)))
        place = struct.pack("<IIHHhhBBxx", picture, context, width, 1, 0, y, 0, 24)
        display.send(72, 2, place + row)
    display.send(2, 0, struct.pack("<III", display.root, 1, picture))
    display.send(61, 0, struct.pack("<IhhHH", display.root, 0, 0, 0, 0))


def echo(display: Display) -> None:
    """Takes every text another program puts on the clipboard, and offers it with "echo: " in front."""
    names = ("CLIPBOARD", "UTF8_STRING", "TARGETS", "ECHO")
    clipboard, utf8, targets, place = map(display.atom, names)
    window, text = display.new_id(), b""
    display.send(1, 0, struct.pack("<IIhhHHHHII", window, display.root, 0, 0, 1, 1, 0, 2, 0, 0))
    while True:
        display.send(23, 0, struct.pack("<I", clipboard))
        (owner,) = struct.unpack("<I", display.answer()[0][8:12])
        if owner not in (0, window):
            display.send(24, 0, struct.pack("<IIIII", window, clipboard, utf8, place, 0))
        event = display.event(0.2)
        if event is None:
            continue
        kind = event[0] & 127
        if kind == 31 and struct.unpack("<I", event[20:24])[0]:
            display.send(20, 1, struct.pack("<IIIII", window, place, 0, 0, 1 << 20))
            head, data = display.answer()
            text = b"echo: " + data[: struct.unpack("<I", head[16:20])[0]]
            print(text.decode(), flush=True)
            display.send(22, 0, struct.pack("<III", window, clipboard, 0))
        elif kind == 30:
            time, _, client, selection, target, target_place = struct.unpack("<6I", event[4:28])
            if target == targets:
                given, unit, data = 4, 32, struct.pack("<II", targets, utf8)
            else:
                given, unit, data = target, 8, text
            size = len(data) * 8 // unit
            display.send(18, 0, struct.pack("<IIIBxxxI", client, target_place, given, unit, size) + data)
            done = struct.pack("<BxHIIIII", 31, 0, time, client, selection, target, target_place)
            display.send(25, 0, struct.pack("<II", client, 0) + done.ljust(32, b"\0"))


if __name__ == "__main__":
    shown = Display(sys.argv[1])
    paint(shown)
    echo(shown)
