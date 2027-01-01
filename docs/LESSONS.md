# Lessons from v1

v1 was built with Tauri and SolidJS: 528 commits in under three weeks, about 66K lines. It isn't in this repository. What follows was checked against its code.

## 1. "Done" was never checked
- All 92 user stories were marked as passing. The browser tests ran 1,116 `grep`s over source files, and almost none of the 84 scripts clicked or typed anything.
- The screenshots saved as evidence for "click map marker" and "exposure slider" are both the same library page.
- **v2:** tests run the code. Golden images for edits, real import runs, and frame-time limits that fail the build.

## 2. It never met a real library
- It was only ever used with a small folder of files, hardly any of them from a camera. 100K was never tried.
- `taken_at` is empty for every photo, so the timeline was sorted by file creation date.
- **v2:** a real library plus synthetic 100K and 1M catalogs from the first milestone.

## 3. The web view was the bottleneck
- WebGPU was not available inside Tauri's web view, so edits were rendered in Rust, encoded to JPEG, sent as base64, and debounced by 50 ms. That cost 30-80 ms per change against a 16 ms target.
- The final commits were a run of fixes for getting thumbnails through JavaScript to the GPU.
- **v2:** one process, with decoded pixels going straight to the GPU.

## 4. Everything was built several times
- 7 grid implementations, 3 edit renderers, 9 thumbnail files (4,700 lines), and 110 Tauri commands mirrored by 102 HTTP routes.
- **v2:** one grid with pluggable layouts, one edit pipeline for preview and export, no API layer.

## 5. Colour was limited to 8-bit sRGB
- Thumbnails and edits dropped colour profiles, so wide-gamut photos came out wrong. HEIC went through the `sips` command and a temp file. RAW was not decoded.
- **v2:** 16-bit float, wide gamut and HDR throughout.

## 6. The path was the photo's identity
- Moves were followed only while the app was running. Move a file with the app closed and the next scan saw one deletion and one new photo, leaving ratings and edits on the deleted entry.
- **v2:** identity is the content. A path is just where a copy lives.

## Worth keeping
- Zoom levels, the Picasa look, the velocity scroller, film presets, and the keyboard map
- Loading from the centre outward, cancelling off-screen work, evicting by last use
- Register a folder before indexing it; soft-delete so ratings and edits survive
- Use embedded previews first. v1 found this, and it matters even more for HEIC (see the spike)
- Apply EXIF orientation once, at import
