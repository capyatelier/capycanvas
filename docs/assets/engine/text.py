import math

import numpy as np

from kit import Svg

WIDTH = 880
WORDS = [66, 58, 28, 54, 38, 62, 30, 88, 64, 96, 66, 28]
SPACE = 9


def used(first, last):
    return sum(WORDS[first:last]) + SPACE * (last - first - 1)


def greedy(room):
    lines, first = [], 0
    for last in range(1, len(WORDS) + 1):
        if last == len(WORDS) or used(first, last + 1) > room:
            lines.append((first, last))
            first = last
    return lines


def cost(lines, room):
    return sum((1 - used(*line) / room) ** 2 for line in lines)


def even(room):
    count = len(greedy(room))
    best = {(0, 0): (0, [])}
    for number in range(1, count + 1):
        for last in range(1, len(WORDS) + 1):
            found = [(best[number - 1, first][0] + (1 - used(first, last) / room) ** 2, best[number - 1, first][1] + [(first, last)])
                     for first in range(last) if (number - 1, first) in best and used(first, last) <= room]
            if found:
                best[number, last] = min(found, key=lambda one: one[0])
    return best[count, len(WORDS)][1]


def words(s, x, y, line, tone, height=20):
    for index in range(*line):
        s.rect(x, y, WORDS[index], height, tone, 7)
        x += WORDS[index] + SPACE


def lines():
    room, step = 250, 34
    first, second = greedy(room), even(room)
    s = Svg(WIDTH, 84 + step * len(first) + 34, 'Ordinary and even lines', 'The same words in a box, broken twice. First fit fills each line and leaves a short last one. Even lines have the same number of lines and nearly equal lengths, with a smaller sum of squared gaps.')
    height = 84 + step * len(first) + 34
    for x, name, chosen, tone in ((0, 'First fit', first, 'mid'), (448, 'Even', second, 'accent')):
        s.rect(x, 0, 432, height)
        s.head(x + 24, 34, name)
        left = x + (432 - room) / 2
        s.rect(left - 12, 56, room + 24, step * len(first) + 10, 'well', 14)
        for number, line in enumerate(chosen):
            words(s, left, 67 + number * step, line, tone)
        s.math(x + 216, height - 18, f'Σ (1 − used/room)² = {cost(chosen, room):.2f}', 15, 'middle')
    s.save('text-lines.svg')


def readings():
    s = Svg(WIDTH, 214, 'A reading longer than its word', 'Left, the excess of a reading is split between both sides. Right, it reaches over its neighbors by up to half a reading em, and what is left widens the word.')
    em, small = 60, 30
    for x, name in ((0, 'Excess'), (448, 'After spacing')):
        s.rect(x, 0, 432, 214)
        s.head(x + 24, 34, name)
    base, lane = 108, 64
    reading = 5 * small
    word = 60
    excess = (reading - word) / 2
    middle = 216
    letters = lambda left, count, tone: [s.rect(left + index * em + 2, base, em - 4, em, tone, 12) for index in range(count)]
    letters(middle - word / 2 - 2 * em, 2, 'pale')
    letters(middle - word / 2, 1, 'accent')
    letters(middle + word / 2, 2, 'pale')
    for index in range(5):
        s.rect(middle - reading / 2 + index * small + 1.5, lane, small - 3, small, 'hot', 7)
    for side in (-1, 1):
        a, b = middle + side * word / 2, middle + side * reading / 2
        s.path(f'M{min(a, b) + 2} 186H{max(a, b) - 2}', 'hot', width=4)
    middle += 448
    reach = min(small / 2, em / 2)
    wide = reading - 2 * reach
    letters(middle - wide / 2 - 2 * em, 2, 'pale')
    s.rect(middle - wide / 2 + 2, base, wide - 4, em, 'select', 12)
    letters(middle - word / 2, 1, 'accent')
    letters(middle + wide / 2, 2, 'pale')
    for index in range(5):
        s.rect(middle - reading / 2 + index * small + 1.5, lane, small - 3, small, 'hot', 7)
    for side in (-1, 1):
        a, b = middle + side * wide / 2, middle + side * reading / 2
        s.path(f'M{min(a, b) + 1} 186H{max(a, b) - 1}', 'hot', width=4)
    s.save('text-readings.svg')


def oval(y, center, radii):
    inside = 1 - ((y - center[1]) / radii[1]) ** 2
    return center[0] + np.array([-1, 1]) * radii[0] * math.sqrt(max(0, inside))


def fill(center, radii, top, row, widths, space):
    result, index, y = [], 0, top
    while index < len(widths) and y + row < center[1] + radii[1]:
        left, right = (max(a, b) if side == 0 else min(a, b) for side, (a, b) in enumerate(zip(oval(y, center, radii), oval(y + row, center, radii))))
        if y < center[1] - radii[1] or right - left < widths[index]:
            y += row / 4
            continue
        line, length = [], 0
        while index < len(widths) and length + widths[index] + (space if line else 0) <= right - left:
            length += widths[index] + (space if line else 0)
            line.append(widths[index])
            index += 1
        result.append((y, left, right, line, length))
        y += row
    return result, index == len(widths)


def shapes():
    s = Svg(WIDTH, 300, 'Rows inside an outline', 'Left, a row of a given height in an oval. The stretch left open is the one that fits at both the top and the bottom of the row, narrower than the oval at the baseline. Right, words laid out from the top of an oval, and again lower so that they are centered.')
    s.rect(0, 0, 280, 300)
    s.head(20, 34, 'Row')
    center, radii = (140, 168), (112, 108)
    ellipse = lambda cx, cy, rx, ry: f'M{cx - rx} {cy}A{rx} {ry} 0 1 1 {cx + rx} {cy}A{rx} {ry} 0 1 1 {cx - rx} {cy}Z'
    s.path(ellipse(*center, *radii), 'none', 'well', 0)
    top, row = 76, 44
    ends = [oval(y, center, radii) for y in (top, top + row)]
    left, right = max(ends[0][0], ends[1][0]), min(ends[0][1], ends[1][1])
    s.rect(left, top, right - left, row, 'accent', 8)
    base = oval(top + row * .78, center, radii)
    for a, b in ((base[0], left), (right, base[1])):
        s.path(f'M{a + 1:.1f} {top + row * .78:.1f}H{b - 1:.1f}', 'hot', width=4)
    s.text(140, top + row + 26, 'open', 14, 'ink', 600, 'middle')

    widths = [46, 62, 38, 70, 44, 56, 66, 40, 52]
    radii, row, space = (118, 100), 27, 8
    top = 172 - radii[1]
    rounds = [top]
    for _ in range(4):
        laid, whole = fill((0, 172), radii, rounds[-1], row, widths, space)
        middle = (laid[0][0] + laid[-1][0] + row) / 2
        rounds.append(rounds[-1] + 172 - middle)
    for index, (name, start) in enumerate((('First round', rounds[0]), ('Centered', rounds[-1]))):
        x = 296 + index * 300
        s.rect(x, 0, 284, 300)
        s.head(x + 20, 34, name)
        cx = x + 142
        s.path(ellipse(cx, 172, *radii), 'none', 'well', 0)
        laid, whole = fill((cx, 172), radii, start, row, widths, space)
        assert whole
        for y, a, b, line, length in laid:
            at = (a + b - length) / 2
            for width in line:
                s.rect(at, y + 4, width, row - 8, 'mid' if index == 0 else 'accent', 7)
                at += width + space
        s.path(f'M{cx - radii[0] - 10} 172H{cx + radii[0] + 10}', 'hot', width=1.5, dash='2 5')
    s.save('text-shapes.svg')


def fitting():
    s = Svg(WIDTH, 218, 'Searching for a size', 'Each row halves the interval between a size that fits and one that does not. The interval closes on the largest size at which the words fit.')
    s.rect(0, 0, WIDTH, 218)
    s.head(24, 36, 'Shrink')
    best, low, high = .713, .4, 1
    x = lambda size: 190 + (size - .4) / .6 * 620
    s.path(f'M{x(best):.1f} 52V178', 'hot', width=1.5, dash='2 5')
    for number in range(6):
        y = 66 + number * 20
        s.rect(x(.4), y - 5, 620, 10, 'well', 5)
        s.rect(x(low), y - 5, x(high) - x(low), 10, 'select', 5)
        middle = (low + high) / 2
        fits = middle <= best
        s.dot(x(middle), y, 7, 'accent' if fits else 'mid')
        low, high = (middle, high) if fits else (low, middle)
    s.text(x(.4), 202, '0.4', 14, 'soft', 400, 'middle')
    s.text(x(1), 202, '1', 14, 'soft', 400, 'middle')
    s.text(x(best), 202, 'fits', 14, 'ink', 600, 'middle')
    s.text(24, 92, 'words fit', 14)
    s.dot(110, 87, 7, 'accent')
    s.text(24, 118, 'too large', 14)
    s.dot(110, 113, 7, 'mid')
    s.save('text-fitting.svg')


if __name__ == '__main__':
    lines()
    readings()
    shapes()
    fitting()
