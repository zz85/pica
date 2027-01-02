# What Linux and Windows don't have yet

The Mac comes first, and this is what the others are behind in. Whoever closes a gap takes its line out of here, and out of the README. Why things are as they are is in [DECISIONS.md](DECISIONS.md#technical-pica-on-linux-and-windows).

In the order they're worked on:

| What | Windows | Linux | On a Mac it's | What it takes |
|---|---|---|---|---|
| Hidden photos | there | missing | Touch ID | Something to ask that's the same on every desktop. Polkit needs a file that only an installer may write |
| RAW without a JPEG in it, as from a few phones | missing | missing | ImageIO | Something that develops what the sensor saw. rawler does, under the LGPL |
| Videos: in the library, playing, Live Photos | there | missing | AVFoundation | GStreamer or FFmpeg |
| Music in slideshows | there | missing | AVFoundation | The same |
| Slideshows saved as videos | there | missing | AVFoundation | The same, and its encoders |
| Google Photos and iCloud Photos | there | missing | WebKit, Keychain | On Linux, WebKitGTK and the Secret Service, or only the user's own browser |
| Amazon Photos | missing | missing | the sign-in of Amazon's app | Somebody has to look at where Amazon's app for Windows keeps it. There's none for Linux |
| Upscaling on the graphics card | there, but nobody has tried it yet | processor | Core ML | CUDA and ROCm each only know one maker's cards, and are large |
| The mouse goes away in slideshows | there, but nobody has seen it yet | missing | `NSCursor` | GPUI only hides it while somebody types. X11 and Wayland each have their own way |
| Colors beyond sRGB | there with a screen's profile, but nobody has seen it yet. Not with HDR | missing | Display P3 | For HDR on Windows, a surface with more bits that knows how bright white is. On Linux, the screen's profile, which X11 and Wayland each tell in their own way |

**Tests**: those of the core pass on Windows, and nearly all on Linux. Some of those with a window still fail there, mostly because they click where a Mac has its buttons. One may be more than that: a slideshow that's paused before its first photo is there stays black.
