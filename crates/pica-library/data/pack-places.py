"""Packs the list of places that photos are named after into places.bin.

Get cities1000.txt, countryInfo.txt and admin1CodesASCII.txt from
https://download.geonames.org/export/dump/ and run:

    python3 pack-places.py <folder with those files> places.bin

See `src/places.rs` for the format.
"""

import math
import struct
import sys
from pathlib import Path

source, target = Path(sys.argv[1]), Path(sys.argv[2])


def rows(name):
    for line in (source / name).read_text(encoding="utf-8").split("\n"):
        if line and not line.startswith("#"):
            yield line.split("\t")


def text(value):
    data = value.encode("utf-8")
    while len(data) > 255:
        value = value[:-1]
        data = value.encode("utf-8")
    return bytes([len(data)]) + data


countries = {row[0]: (i, row[4]) for i, row in enumerate(rows("countryInfo.txt"))}
regions = {}
for code, name, *_ in rows("admin1CodesASCII.txt"):
    if code.split(".")[0] in countries:
        regions[code] = (len(regions), name)

# Parts of a town, and places nobody lives in any more.
SKIP = {"PPLX", "PPLQ", "PPLH", "PPLW", "PPLCH"}
NO_REGION = 0xFFFF
places = []
for row in rows("cities1000.txt"):
    name, latitude, longitude, kind, country, region = (
        row[1], float(row[4]), float(row[5]), row[7], row[8], row[10])
    if kind in SKIP or country not in countries:
        continue
    people = max(int(row[14] or 0), 1)
    y = round(latitude / 90 * 32767)
    x = round(longitude / 180 * 32767)
    region = regions.get(f"{country}.{region}", (NO_REGION, ""))[0]
    size = round(10 * math.log10(people))
    places.append((y, x, countries[country][0], region, size, name))
places.sort()

out = bytearray(b"PICAPLC1")
out += struct.pack("<H", len(countries))
for _, name in countries.values():
    out += text(name)
out += struct.pack("<H", len(regions))
for _, name in regions.values():
    out += text(name)
out += struct.pack("<I", len(places))
for y, x, country, region, size, name in places:
    out += struct.pack("<hhBHB", y, x, country, region, size) + text(name)
target.write_bytes(out)
print(f"{len(places)} places, {len(regions)} regions, {len(countries)} countries, {len(out)} bytes")
