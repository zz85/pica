# Patched copies

GPUI draws its panels with one of these on Linux and Windows. Neither has a way to show something else below them, as `NativeView` does on macOS, so they're copies of version 0.3.0 with that added. They're only built for their own system; the Mac app uses neither.

| Crate | System | What Pica changed |
| --- | --- | --- |
| `gpui_renderer_wgpu` | Linux | `src/backdrop.rs`, and the few lines in `wgpu_context.rs` and `wgpu_renderer.rs` that mention it: an app can ask for features of the graphics card before the first window opens, draw on the same connection, and show its picture behind everything else. With `test-support`, a picture of the window can be read back, which tests look at |
| `gpui_renderer_d3d11` | Windows | `DirectComposition::new` takes the upper of the two layers that a window has, which leaves the lower one to the app |

Benchmarks aren't included, and `Cargo.toml` no longer mentions them. Both are from https://github.com/zed-industries/gpui and under the Apache License 2.0, in each folder's `LICENSE-APACHE`.

When GPUI is updated, copy the new versions here and make these changes again: `git log -p vendor` has them on their own.
