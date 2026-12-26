"""Draws icon.ico: a dark tile with a load curve. Needs only the standard library."""
import math, struct, zlib, os

BG0, BG1, LINE = (30, 41, 59), (15, 22, 36), (96, 165, 250)
PTS = [(.15, .60), (.31, .60), (.41, .30), (.56, .76), (.67, .46), (.85, .46)]

def dist(px, py, a, b):
    (ax, ay), (bx, by) = a, b
    dx, dy = bx - ax, by - ay
    t = max(0, min(1, ((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)))
    return math.hypot(px - ax - t * dx, py - ay - t * dy)

def png(n):
    ss = 3 if n > 100 else 5
    width = .052 if n > 40 else .068
    rows = []
    for y in range(n):
        row = bytearray([0])
        for x in range(n):
            acc = [0.0] * 4
            for sy in range(ss):
                for sx in range(ss):
                    u, v = (x + (sx + .5) / ss) / n, (y + (sy + .5) / ss) / n
                    r = .22
                    qx, qy = max(abs(u - .5) - (.5 - r), 0), max(abs(v - .5) - (.5 - r), 0)
                    if math.hypot(qx, qy) > r:
                        continue
                    on = min(dist(u, v, PTS[i], PTS[i + 1]) for i in range(len(PTS) - 1)) < width
                    c = LINE if on else [a + (b - a) * v for a, b in zip(BG0, BG1)]
                    for k in range(3):
                        acc[k] += c[k]
                    acc[3] += 1
            a = acc[3]
            row += bytes([round(acc[k] / a) if a else 0 for k in range(3)] + [round(255 * a / ss / ss)])
        rows.append(bytes(row))
    chunk = lambda t, d: struct.pack('>I', len(d)) + t + d + struct.pack('>I', zlib.crc32(t + d))
    return (b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', n, n, 8, 6, 0, 0, 0))
            + chunk(b'IDAT', zlib.compress(b''.join(rows), 9)) + chunk(b'IEND', b''))

sizes = [16, 20, 24, 32, 40, 48, 64, 256]
data = [png(n) for n in sizes]
out, off = struct.pack('<HHH', 0, 1, len(sizes)), 6 + 16 * len(sizes)
for n, d in zip(sizes, data):
    out += struct.pack('<BBBBHHII', n % 256, n % 256, 0, 0, 1, 32, len(d), off)
    off += len(d)
here = os.path.dirname(os.path.abspath(__file__))
open(os.path.join(here, 'icon.ico'), 'wb').write(out + b''.join(data))
open(os.path.join(here, 'icon.png'), 'wb').write(data[-1])
