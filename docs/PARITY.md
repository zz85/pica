# What Linux and Windows don't have yet

The Mac comes first, and this is what the others are behind in. Whoever closes a gap takes its line out of here, and out of the README. Why things are as they are is in [DECISIONS.md](DECISIONS.md#technical-pica-on-linux-and-windows).

In the order they're worked on:

| What | Windows | Linux | On a Mac it's | What it takes |
|---|---|---|---|---|
| Moving rejects to the trash | missing | there | `NSFileManager` | `IFileOperation`, which says where in the Recycle Bin a file went, so it can come back |
| Hidden photos | missing | missing | Touch ID | Windows Hello (`UserConsentVerifier`). Nothing on Linux is the same everywhere |
| RAW | missing | missing | ImageIO | The JPEG that cameras put into these files, which is also what Pica shows on a Mac |
| AVIF | missing | missing | ImageIO | A decoder for AV1 with a license that fits |
| Videos: in the library, playing, Live Photos, and those in cloud libraries | missing | missing | AVFoundation | Media Foundation on Windows. GStreamer or FFmpeg on Linux |
| Music in slideshows | missing | missing | AVFoundation | The same |
| Slideshows saved as videos | missing | missing | AVFoundation | The same, and its encoders |
| Pica replacing itself with a newer version | missing | missing | its own code | A program that runs can be renamed on Windows, but not replaced |
| Google Photos and iCloud Photos | there | missing | WebKit, Keychain | On Linux, WebKitGTK and the Secret Service, or only the user's own browser |
| Amazon Photos | missing | missing | the sign-in of Amazon's app | Somebody has to look at where Amazon's app for Windows keeps it. There's none for Linux |
| Upscaling on the graphics card | processor | processor | Core ML | DirectML on Windows |
| HEIC as a format to export | missing | missing | ImageIO | An encoder that isn't under the GPL |
| The mouse goes away in slideshows | missing | missing | `NSCursor` | GPUI or the system's own call |
| Colors beyond sRGB | missing | missing | Display P3 | The screen's profile, and a surface with more bits |

**Tests**: those of the core pass on Windows, and nearly all on Linux. Some of those with a window still fail there, mostly because they click where a Mac has its buttons. One may be more than that: a slideshow that's paused before its first photo is there stays black.
