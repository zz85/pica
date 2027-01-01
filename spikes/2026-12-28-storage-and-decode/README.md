# Spike: catalog storage and image decode

M4 Pro (14 cores), macOS 26. Synthetic data: 1M catalog rows; 12 and 24 MP images upscaled from sample photos with noise added. The image files are smaller than real camera files, so treat decode rates as optimistic. Repeat on the real library.

## Catalog, 1M photos

| | SQLite | DuckDB | Parquet | Arrays in memory |
|---|---|---|---|---|
| Load whole grid | 466 ms | 17 ms | 17 ms | already there |
| Filter on 3 columns | 6.6 ms | 1.0 ms | | 0.44 ms |
| Look up one photo | 0.0025 ms | 0.159 ms | | |
| Save one rating | 0.007 ms | 0.20 ms | | |
| Size | 170 MB with indexes | 35 MB | 22 MB | 40 MB |

SQLite trigram search over 1M paths: 3-18 ms. SQLite load time includes Python's per-row overhead, which DuckDB's bulk fetch avoids.

## Decode with ImageIO

| | One at a time | All cores |
|---|---|---|
| 12 MP JPEG to 512 px | 15 ms | 681/s |
| 24 MP JPEG to 512 px | 18 ms | 555/s |
| 12 MP HEIC to 512 px | 80-110 ms | about 25/s, flat from 3 at once |
| HEIC embedded 320 px preview | 2.6 ms | 2,949/s |

## Thumbnail formats

| | Size | Encode | Decode, all cores |
|---|---|---|---|
| JPEG 512 px | 48 KB | 1.2 ms | 2,328/s |
| HEIC 512 px | 23 KB | 26 ms | 549/s |
| ASTC 512 px | 197 KB | 0.85 ms | none needed, GPU reads it |
| ASTC 64 px | 3.1 KB | 0.40 ms | none needed, GPU reads it |
| BC7 64 px, square (chosen) | 4.1 KB | 0.06 ms | none needed, GPU reads it |

## Run
```
uv venv venv && uv pip install --python venv/bin/python duckdb numpy && venv/bin/python db.py
swiftc -O img.swift -o img && mkdir set && ./img gen <folder of jpgs> set && ./img bench set
swiftc -O heic.swift -o heic && ./heic set
```
