"""Makes photos to try Pica with: `python3 photos.py folder`"""
import math
import pathlib
import sys

from PIL import Image

folder = pathlib.Path(sys.argv[1])
folder.mkdir(parents=True, exist_ok=True)
for number in range(24):
    width, height = [(1500, 1000), (1000, 1500), (1600, 900)][number % 3]
    small = Image.new("RGB", (width // 10, height // 10))
    for x in range(small.width):
        for y in range(small.height):
            hill = small.height * (0.6 + 0.15 * math.sin(x / 17 + number))
            sky = (60 + number * 7, 120 + y // 2, 220 - y // 2)
            land = (40 + y // 2, 130 - number * 3, 50 + number * 4)
            small.putpixel((x, y), sky if y < hill else land)
    exif = Image.Exif()
    exif[0x010F], exif[0x0110] = "Pretend", "Camera 1"
    exif[0x8769] = {0x9003: f"2026:{1 + number // 4:02}:{1 + number:02} 10:00:00"}
    picture = small.resize((width, height), Image.BICUBIC)
    picture.save(folder / f"photo_{number:02}.jpg", quality=92, exif=exif)
