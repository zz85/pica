#!/usr/bin/env python3
"""Writes what the licenses of everything inside Pica ask for: who made it, and
their terms. scripts/bundle.sh and scripts/package.sh put that into the app.

scripts/licenses.py <file> [<target> [<name>=<file>]...]

Libraries that come with the app, and aren't from crates.io, have their terms in
files of their own.
"""
import json, pathlib, re, subprocess, sys

root = pathlib.Path(__file__).resolve().parent.parent
TARGET = sys.argv[2] if len(sys.argv) > 2 else "aarch64-apple-darwin"
NAMES = re.compile(r"^(licen[sc]e|copying|copyright|notice|unlicense)", re.I)


def cargo(*arguments):
    command = ["cargo", *arguments, "--locked"]
    return subprocess.run(command, cwd=root, check=True, capture_output=True,
                          encoding="utf-8").stdout


# Only what ends up in the app, and not what it takes to build it.
tree = cargo("tree", "-p", "pica", "--target", TARGET, "-e", "normal,no-proc-macro",
             "--prefix", "none", "-f", "{p}")
inside = {tuple(line.split()[:2]) for line in tree.splitlines() if line}
packages = json.loads(cargo("metadata", "--format-version", "1", "--filter-platform", TARGET))
packages = [p for p in packages["packages"]
            if p["source"] and (p["name"], "v" + p["version"]) in inside]
packages.sort(key=lambda p: (p["name"], p["version"]))

texts, bare = {(root / "LICENSE").read_text(encoding="utf-8").strip(): ["Pica"]}, []
for package in packages:
    folder = pathlib.Path(package["manifest_path"]).parent
    files = [f for f in sorted(folder.iterdir()) if f.is_file() and NAMES.match(f.name)]
    for file in files:
        text = file.read_text(encoding="utf-8", errors="replace").strip()
        texts.setdefault(text, []).append(f"{package['name']} {package['version']}")
    if not files:
        bare.append(package["name"])

for file, names in [("pica-cloud/src/google/LICENSE-xob0t", "gotohp, google_photos_mobile_client"),
                    ("pica-cloud/src/icloud/LICENSE-others", "icloudpd, pyicloud, kei, rclone"),
                    ("pica-edit/LICENSE-gl-transitions", "GL Transitions"),
                    ("pica-models/LICENSE-onnxruntime", "ONNX Runtime, whose own parts are in "
                     "https://github.com/microsoft/onnxruntime/blob/main/ThirdPartyNotices.txt"),
                    *([("pica/LICENSE-webview2", "Microsoft Edge WebView2 Loader")]
                      if "windows" in TARGET else [])]:
    own = root / "crates" / file
    texts.setdefault(own.read_text(encoding="utf-8").strip(), []).append(names)

for library in sys.argv[3:]:
    name, file = library.split("=", 1)
    texts.setdefault(pathlib.Path(file).read_text(encoding="utf-8").strip(), []).append(name)

line = "=" * 72
out = ["Pica has these in it. Thanks to everyone who made them.", "",
       "Names of places are from GeoNames, https://www.geonames.org, shortened for Pica,",
       "under CC BY 4.0, https://creativecommons.org/licenses/by/4.0/",
       "Maps are from Natural Earth, https://www.naturalearthdata.com", ""]
for package in packages:
    where = package["repository"] or f"https://crates.io/crates/{package['name']}"
    out.append(f"{package['name']} {package['version']}: {package['license']}, {where}")
for text, names in texts.items():
    out += ["", line, ", ".join(dict.fromkeys(names)), line, "", text]
pathlib.Path(sys.argv[1]).write_text("\n".join(out) + "\n", encoding="utf-8")
print(f"{len(packages)} packages, {len(texts)} texts, without one: {len(bare)}")
