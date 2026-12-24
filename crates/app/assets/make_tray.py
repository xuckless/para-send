"""Draws tray.rgba, the 44 x 44 tray icon: the app icon's laptop, half full. A Mac uses its alpha only."""
from pathlib import Path

SIZE, FINE = 44, 8
GREEN = bytes((18, 163, 124))


def box(x, y, left, top, right, bottom, radius):
    dx = max(left + radius - x, 0, x - right + radius)
    dy = max(top + radius - y, 0, y - bottom + radius)
    return left <= x <= right and top <= y <= bottom and dx * dx + dy * dy <= radius * radius


def inked(x, y):
    screen = box(x, y, 7, 8, 37, 29, 4) and not box(x, y, 10, 11, 34, 26, 1.5)
    return screen or box(x, y, 12, 18, 32, 24, 1) or box(x, y, 3, 32, 41, 36, 2)


steps = [(i + 0.5) / FINE for i in range(FINE)]
alpha = (sum(inked(x + i, y + j) for i in steps for j in steps) for y in range(SIZE) for x in range(SIZE))
image = b"".join(GREEN + bytes((round(255 * a / FINE**2),)) for a in alpha)
Path(__file__).with_name("tray.rgba").write_bytes(image)
