"""Puts a picture into notices on a run's page, where it can be read without signing in
to GitHub, in up to eight parts. `python3 show.py x11 picture.png`"""
import base64
import io
import sys

from PIL import Image

name, file = sys.argv[1:]
picture = Image.open(file).convert("RGB")
picture = picture.resize((1100, 1100 * picture.height // picture.width), Image.LANCZOS)
for quality in (60, 45, 30, 15):
    made = io.BytesIO()
    picture.save(made, "WEBP", quality=quality, method=6)
    text = base64.b64encode(made.getvalue()).decode()
    parts = [text[at : at + 4000] for at in range(0, len(text), 4000)]
    if len(parts) <= 8:
        break
else:
    sys.exit(f"{file} is too large")
for number, part in enumerate(parts, 1):
    print(f"::notice title={name} {number}/{len(parts)}::{part}")
