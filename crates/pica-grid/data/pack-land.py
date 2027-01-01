"""Packs the outlines of the world into land.bin, for the map.

Get these from https://github.com/nvkelso/natural-earth-vector (geojson, v5.1.2),
which are in the public domain: ne_10m_land, ne_10m_minor_islands, ne_10m_lakes,
ne_10m_urban_areas, ne_10m_roads, ne_10m_admin_0_boundary_lines_land,
ne_10m_admin_1_states_provinces_lines and ne_50m_admin_0_countries. Then run:

    python3 pack-land.py <folder with those files> land.bin

See `src/land.rs` for the format.
"""

import json
import struct
import sys
from pathlib import Path

source, target = Path(sys.argv[1]), Path(sys.argv[2])
# Parts of a degree, which is about 110 m.
UNIT = 1000


def simpler(points, reach):
    """Leaves out what's closer than that to the line between its neighbors."""
    keep = [False] * len(points)
    keep[0] = keep[-1] = True
    todo = [(0, len(points) - 1)]
    while todo:
        first, last = todo.pop()
        (x, y), (to_x, to_y) = points[first], points[last]
        dx, dy = to_x - x, to_y - y
        long = dx * dx + dy * dy
        most, at = reach * reach, None
        for i in range(first + 1, last):
            px, py = points[i][0] - x, points[i][1] - y
            part = max(0, min(1, (px * dx + py * dy) / long)) if long else 0
            far = (px - part * dx) ** 2 + (py - part * dy) ** 2
            if far > most:
                most, at = far, i
        if at is not None:
            keep[at] = True
            todo += [(first, at), (at, last)]
    return [point for point, kept in zip(points, keep) if kept]


def number(value):
    out = bytearray()
    while value >= 128:
        out.append(value & 127 | 128)
        value >>= 7
    out.append(value)
    return out


def signed(value):
    return number(value << 1 if value >= 0 else (-value << 1) - 1)


def features(name, wanted=lambda facts: True):
    data = json.loads((source / f"{name}.geojson").read_text(encoding="utf-8"))
    for feature in data["features"]:
        if feature["geometry"] and wanted(feature["properties"]):
            yield feature


def shapes(name, wanted=lambda facts: True):
    """Each shape is a list of lines. Of an area, the first is around all others."""
    for feature in features(name, wanted):
        kind, points = feature["geometry"]["type"], feature["geometry"]["coordinates"]
        if kind == "Polygon":
            yield points
        elif kind == "MultiPolygon":
            yield from points
        elif kind == "LineString":
            yield [points]
        elif kind == "MultiLineString":
            yield from ([line] for line in points)


def layer(reach, least, *all_shapes):
    out, count, points = bytearray(), 0, 0
    for shape in (shape for each in all_shapes for shape in each):
        lines = []
        for line in shape:
            line = simpler([(p[0], p[1]) for p in line], reach)
            line = [(round(x * UNIT), round(y * UNIT)) for x, y in line]
            line = [p for i, p in enumerate(line) if i == 0 or p != line[i - 1]]
            if len(line) >= least:
                lines.append(line)
            elif not lines:
                break
        if not lines:
            continue
        count += 1
        out += number(len(lines))
        x = y = 0
        for line in lines:
            points += len(line)
            out += number(len(line))
            for to_x, to_y in line:
                out += signed(to_x - x) + signed(to_y - y)
                x, y = to_x, to_y
    print(f"{count} shapes, {points} points, {len(out)} bytes")
    return struct.pack("<I", count) + out


def joined(shapes):
    """Puts lines together that go on where another one ends."""
    lines = [[tuple(p[:2]) for p in line] for shape in shapes for line in shape]
    ends = {}
    for i, line in enumerate(lines):
        for end in (line[0], line[-1]):
            ends.setdefault(end, []).append(i)
    used = [False] * len(lines)
    for i, line in enumerate(lines):
        if used[i]:
            continue
        used[i] = True
        for _ in range(2):
            while True:
                others = [j for j in ends[line[-1]] if not used[j]]
                if len(ends[line[-1]]) != 2 or not others:
                    break
                other = lines[others[0]]
                used[others[0]] = True
                line = line + (other[1:] if other[0] == line[-1] else other[-2::-1])
            line = line[::-1]
        yield [line]


def road(*ranks):
    ferries = ("Ferry Route", "Ferry, seasonal")
    return lambda facts: facts["scalerank"] in ranks and facts["type"] not in ferries


out = bytearray(b"PICALND1")
out += layer(0.002, 4, shapes("ne_10m_land"), shapes("ne_10m_minor_islands"))
out += layer(0.003, 4, shapes("ne_10m_lakes"))
out += layer(0.004, 4, shapes("ne_10m_urban_areas"))
out += layer(0.005, 2, joined(shapes("ne_10m_roads", road(3, 4, 5))))
out += layer(0.005, 2, joined(shapes("ne_10m_roads", road(6, 7))))
states = lambda facts: (facts["MIN_ZOOM"] or 0) <= 7
out += layer(0.006, 2, joined(shapes("ne_10m_admin_1_states_provinces_lines", states)))
out += layer(0.003, 2, joined(shapes("ne_10m_admin_0_boundary_lines_land")))

# Where the names of countries go, those that are named first at the beginning.
names = [feature["properties"] for feature in features("ne_50m_admin_0_countries")]
names.sort(key=lambda facts: (facts["MIN_LABEL"], facts["LABELRANK"], facts["NAME"]))
out += struct.pack("<H", len(names))
for facts in names:
    # What people say, but not "Dem. Rep. Congo".
    short, long = facts["NAME"], facts["NAME_LONG"]
    name = (long if "." in short else min(short, long, key=len)).encode("utf-8")
    x, y = (round(facts[key] * 100) for key in ("LABEL_X", "LABEL_Y"))
    out += struct.pack("<hhBB", x, y, round(facts["MIN_LABEL"] * 10), len(name)) + name
target.write_bytes(out)
print(f"{len(names)} names, {len(out)} bytes")
