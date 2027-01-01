# SQLite, RocksDB or SlateDB?

**Date**: 2026-12-29
**Conclusion**: Stay with SQLite. No other engine would make Pica noticeably faster.
**Basis**: How the engines work and what Pica does with its data. The engines below were not benchmarked against each other. Figures marked "measured" come from [DECISIONS.md](DECISIONS.md), which also compares SQLite with DuckDB and Parquet.

## The engines

| Engine | Best at | For Pica |
|---|---|---|
| **SQLite** (B-tree, C) | Point reads, small transactions, indexes, SQL | Fits: about 1M rows, mostly reads, relational |
| **RocksDB** (LSM, C++) | Sustained heavy writes, data much larger than memory | Write throughput Pica doesn't need, in exchange for compaction, tuning and a slow C++ build |
| **fjall** (LSM, Rust) | The same kind of work as RocksDB, without C++ | Key-value only |
| **redb** (B-tree, Rust) | Key lookups without a SQL layer, where it can beat SQLite | Key-value only |
| **SlateDB** (LSM on object storage, Rust) | Cloud services that keep their state in S3 | Wrong fit: a durable write waits for object storage, typically tens of milliseconds or more on S3 |

## Why a faster engine wouldn't help

- **Scrolling**: the grid never reads the database. It uses arrays in memory and the memory-mapped tile file, so frame times would stay the same.
- **Imports**: decoding is the limit, at about 25 HEICs or 2,900 embedded previews per second (measured). SQLite typically inserts more than 100K small rows per second when they are batched in transactions.
- **Large values**: this is where an LSM engine might have helped, but tiles and thumbnails are already in flat files, which are simpler and need no compaction.

## What leaving SQLite would cost

- Secondary indexes, `UNIQUE` and foreign key checks, migrations and trigram search would all have to be written by hand.
- A second process, such as an MCP server, could no longer freely read and write while the app is open. SQLite in WAL mode allows it, with one writer at a time.

## When to look again

- A cloud backend for many users: SlateDB
- A sustained stream of writes far beyond photo imports: RocksDB or fjall
