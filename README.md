# Pica

A fast photo browser and editor for large libraries on a Mac, and on Linux and Windows, built with Rust, wgpu and GPUI.

- **Browse** folders, drives, Amazon Photos, Google Photos and iCloud Photos in one place, from a single photo to 90,000 on screen
- **Know** where each photo is. The same one in several places, or in a smaller version, is shown once
- **Look** at them as squares, as whole photos in rows, or by event, which Pica finds by time and place
- **Travel** along a timeline that works like a map: from the best photos of each year down to every single minute
- **Look back**: what was there on this day in every year before, with a key for the days around it
- **See where** photos were taken, on a map that comes with Pica and asks nobody. Those of a camera that doesn't know are placed by the phone that was with it
- **Search** by anything that's in a photo, like "boat at sunset", see all dogs or beaches at once, and find more like this one. It all happens on your Mac
- **Cull** from the keyboard: picks, rejects, stars, similar shots in stacks or side by side
- **Clean up**: Pica points at duplicates, similar shots, blurry photos and old screenshots. You decide what goes
- **Collect**: albums for trips, special days and the best of each year are suggested, already narrowed down to the good shots
- **Edit** without touching the original: light, color, curves, film looks, crop, on one photo or hundreds
- **Watch** videos right where they are, between the photos of that day, and have Live Photos move
- **Look around** in 360° photos, even those straight from an Insta360 or a 360fly, or turn them into a tiny planet
- **Upscale** photos that are too small, two or four times as wide and high, with detail that plain scaling can't draw. It happens on your computer, and the original stays as it is
- **Play** an event, an album, the highlights or what's selected, videos included, with effects that suit each photo or any of 28 others: a book, prints on a clothesline, dominoes, liquid, glass. In 3D, you go past what's in a photo
- **Combine** several photos in one: a mosaic, one large photo with others around it, a grid, or prints on a table
- **Export** finished photos as new JPEG, HEIC or PNG files, with or without what they say about where they were taken, or copy them for any other app
- **Measure** it: how much was looked at, what came from the cloud at which size, and how long everything took

Pica only ever reads your original files.

## Install it

For Macs with Apple silicon and macOS 15 or later, and [an early preview for Linux and Windows](#linux-and-windows):

```bash
curl -fsSL https://raw.githubusercontent.com/zz85/pica/main/scripts/install.sh | bash
```

On a Mac, that puts the [latest release](https://github.com/zz85/pica/releases/latest) in your Applications folder. Pica asks whether it may look for newer versions, once a day at GitHub, and replaces itself with one when you say so. **Check for Updates…** in the menu looks right away, and running the line again works, too. A copy that you build yourself never does that. To remove Pica, move it to the Trash; your library stays in `~/Library/Application Support/Pica`.

Pica isn't signed by a developer that Apple knows, so nobody but this repository vouches for it. If you download the zip with a browser instead, macOS doesn't open it until you run `xattr -dr com.apple.quarantine Pica.app`. After each update, it asks once more for what's in the Keychain.

### Linux and Windows

These are early previews. They start and show photos, but not everything has been tried there, so keep a copy of photos that matter. Browsing, culling, albums, search and editing work as on a Mac, for JPEG, HEIC, AVIF, PNG, TIFF, WebP, and RAW with the JPEG that cameras put into it, or a DNG without one. Google Photos and iCloud Photos are there, too, and so are videos, and music for slideshows. Not there yet, and so not in the menus: Amazon Photos; [the whole list](docs/PARITY.md) has what each takes. Auto Picks, Clean Up and suggested albums first download a model of 690 MB there, after asking. Videos of iPhones are mostly HEVC, for which Windows may need an extension from the Microsoft Store; Pica says which. How smooth it is depends on your graphics card, and nobody has measured that yet.

- **Linux** has to be as new as Ubuntu 24.04, with an Intel or AMD processor and a graphics card that knows Vulkan. The line above puts Pica in `~/.local/opt`, and brings it up to date when you run it again. For HEIC and AVIF photos, it needs `libheif` with decoders, on Ubuntu and Debian: `sudo apt install libheif1 libheif-plugin-libde265 libheif-plugin-aomdec`. To export HEIC as well, add `libheif-plugin-x265`. Videos, music and saved slideshows take GStreamer with its plugins: `sudo apt install gstreamer1.0-plugins-{base,good,bad,ugly} gstreamer1.0-libav gstreamer1.0-pulseaudio`. To sign in to Google Photos or iCloud Photos, it needs a keyring, which GNOME and KDE have, and WebKitGTK shows the page if it's there: `sudo apt install libwebkit2gtk-4.1-0`. To see hidden photos, the system has to know once what Pica asks for: `sudo cp ~/.local/opt/pica/io.github.zz85.pica.policy /usr/share/polkit-1/actions`. Then it asks for your password each time. To remove Pica, delete `~/.local/opt/pica`, `~/.local/bin/pica` and `~/.local/share/applications/io.github.zz85.pica.desktop`. Your library is in `~/.local/share/pica`.
- **Windows** 10 or later, in PowerShell: `irm https://raw.githubusercontent.com/zz85/pica/main/scripts/install.ps1 | iex`. That puts Pica in `%LOCALAPPDATA%\Programs\Pica` and in the Start menu, and brings it up to date when you run it again. You can also unpack [Pica-windows-x86_64.zip](https://github.com/zz85/pica/releases/latest/download/Pica-windows-x86_64.zip) and open `pica.exe`. Windows then warns that it doesn't know who made it; **More info** has a button to run it anyway. Your library is in `%LOCALAPPDATA%\Pica`.

## Build it

With [Rust](https://rustup.rs) and, on a Mac, Xcode:

```bash
cargo run --release --bin pica                    # your library
cargo run --release --bin pica -- ~/Pictures/Trip # look at a folder
```

You can also drop a folder on the window. Looking at one leaves no trace unless you edit or mark something, or press **Keep in Library**. The library is in `~/Library/Application Support/Pica`; `--library <dir>` uses another. What it takes on Linux and Windows is in [build.yml](.github/workflows/build.yml).

**All Photos** has everything at once: your library, folders you only look at, and every cloud library, with each photo in it once.

Cloud libraries appear in the sidebar with their albums, people, places and favorites. You can mark favorites there, hide photos, fill albums, upload, and move photos to the service's trash and back. Cmd-`Z` undoes each of these. Pica can't delete anything there for good.

**Link…** copies a link to the selected photos, of two kinds. **Only You** opens them on the service's own site, once you've signed in there. **Anyone** is for others, who don't have to sign in, and only works with Amazon Photos so far. Pica asks before it makes one, because whoever has it can see the photos and may get the originals. They're listed under **Shared** until you click **Stop Sharing**.

- **Amazon Photos**: install its desktop app and sign in there, then click **Amazon Photos** in Pica. macOS asks whether Pica may use that sign-in.
- **Google Photos**: click **Google Photos** in Pica and sign in on Google's page, which opens there. Pica doesn't see your password. Passkeys and security keys don't work in there; for those, or if Google refuses, click **Use My Browser…** and follow the steps. Google has no official way in, so Pica talks to it like its Android app does, and Google can end that any day. Uploads count towards your storage. For more accounts, click **Another Google Account…**.
- **iCloud Photos**: click **iCloud Photos** in Pica, sign in on Apple's page, which opens there, and choose **Keep me signed in**. Pica doesn't see your password. Now and then, Apple wants you to sign in again. With [Advanced Data Protection](https://support.apple.com/108756), your iPhone or another device asks whether to allow it, which counts for about an hour, and **Access iCloud Data on the Web** has to be on. Apple has no official way in, so Pica does what icloud.com does, and Apple can end that any day. You can look at a Shared Library, but not change it, and accounts from mainland China don't work.
- **Google Photos, without signing in**: order an export at [Google Takeout](https://takeout.google.com), unpack it, and open the folder in Pica.

**What's in photos**: Pica can find things, similar photos and anything you describe, and write captions. That needs two models, which it only downloads after you click **Set Up…**: 690 MB from the page of things (`G`), and 1.5 GB more for captions (`D`). Photos never leave your Mac for it.

**Who's in photos**: the page of people (`⇧P`) offers a third model, 190 MB. Pica then finds faces and puts everyone's photos together. It doesn't know who they are: give them names with `⇧N`, and search for those. What it knows about faces stays on your Mac, too.

**3D Wall** (`⇧W`, or its button above the photos): all photos in three long rows that you fly along, with two fingers, by pulling them, or with the handle below. They swing into perspective the faster you go. A click opens one, `Esc` goes back. Slideshows have it, too.

**Photos in 3D**: in slideshows, **In Space → 3D Perspective** has a camera go around what's in each photo, which is a window that turns with it, and swing on to the next one. **3D** (`D`) gives the other effects a little of that: what's near moves further than what's far away. With both, the mouse looks around. That's one more model, 27 MB.

**Lens blur**: with the same model, **Edit ▸ Lens Blur** blurs what isn't in focus, as a large lens would. Press `⇧F` and click what should be sharp, or drag over the photo to see what each place does.

## Keys

On Linux and Windows, it's `Ctrl` instead of Cmd or `⌘`, and `Alt` instead of Option or `⌥`. `F10` or **Menu** in the corner has all of them.

| | |
|---|---|
| Scroll, pinch, arrows | In the grid: move and zoom |
| Scroll on an open photo | Go through photos, also over the strip of photos below it, which `V` shows or hides. While editing, up and down zooms over the photo and goes through photos beside it. With `⌘`, it always zooms. The settings can make it always zoom |
| Pinch a photo | Zoom. Then scrolling, dragging and the overview in the corner move it |
| Cmd-`0`, Cmd-`1` | All photos, or only your library |
| `Enter` or `Space` | Open a photo, or go back |
| Cmd-`F` or `/` | Search names, albums, people, places, cameras, dates and captions. Photos show while you type, `Enter` adds those with that in them, and `Esc` goes back to where you were |
| `G`, `N`, `D` | In the grid: things in photos, more like this one, describe the selected ones in words |
| `⇧P`, `⇧N` | People, and what somebody is called. The same name for two of them makes them one. `N` does it, too, on their page. `⇧N` also renames one of Pica's own albums |
| `I` | All about a photo: where it is, and its other versions. While editing, the settings can have it above the histogram instead of over the photo |
| `⇧H` | Hidden photos, once they're turned on in the settings. macOS, Windows Hello or your desktop asks who you are |
| `J`, right click | Show a photo where it is: with all photos, its event, its folder, its cloud library, an album, in Finder. The blue names next to a photo's own go to its cloud library, folder and albums with a click, and `Esc` comes back. `V` or a click on top of the list chooses whether it's shown there as a grid, a gallery, events, a timeline or a map |
| `W` | Show only photos in some places, or in no cloud |
| Cmd-`L` | The selected photos are the same shot |
| `V` | Grid, gallery, events, timeline or map. Click an event's heading to select it, twice to open it |
| `O` | Newest or oldest photos first |
| On the timeline | Scroll up or down to zoom, sideways or drag to move. `Y` leaves out the time between photos, or shows it again. Click an event's name or the number on a pile to go there. `Z` shows all of it, and then goes back. Arrows go through the photos, `Home` and `End` to the first and last |
| On the map | Scroll up or down to zoom, drag to move. A click selects all photos of a place, two clicks or `Enter` open them, and `Esc` leads back. `Z` shows all of it, and then goes back. Arrows go from place to place |
| `S`, `⇧S` | Unfold or fold a stack of similar shots, stacks on or off. The same while a photo is open or edited, where a click on a number in the strip or on **Unfold** in the corner does it, too. Its shots then rise from the strip, and `↑` and `↓` go through them |
| `P` `X` `U` | Pick, reject, undecided |
| `1`-`5`, `0` | Stars, none |
| Option with those keys, or `E` | Show only photos like that. Option-`0` shows all |
| `C` | Compare the selected photos, or similar shots |
| `⇧X` | Clean Up: what could go of the photos on screen. Each says why, such as Blurry, Smaller or Extra copy, and what stays instead says why, too. Open one for all of it, and `C` shows it next to what it was compared with. There, `⇧X` selects the next group, and then rejects what's marked in it |
| `⌥⇧P`, `⌥⇧X` | Auto Picks and Auto Rejects: show only what Pica would pick or reject, in any view, or everything again. They follow each of your decisions |
| Cmd-`⇧P`, Cmd-`⇧X` | The same, or only of the selected photos. Pressed again, it picks or rejects all of them. In Clean Up, Cmd-`⇧X` rejects all that's suggested |
| Mouse on a photo | If Pica would pick or reject it, it says so and why. A click on that agrees, and **Keep** says no. It's also there on the one that's selected. The settings can turn it off |
| `K` | In Clean Up and Auto Rejects: these stay and are never suggested again |
| `⇧B` | Suggested albums. `B` saves one, `⌫` says no to it |
| `L` | In Clean Up and Auto Rejects: look at everything, and not only at photos taken at the same time |
| `⇧T` | On This Day: what was taken on today's date in the years before. `Tab` and `⇧Tab` go to the next and the previous day that has something |
| `Tab` | The next list in Clean Up. In Auto Picks: the best photos, or one of each thing. In a suggested album: these, or all of them. `⇧` goes the other way |
| `E` | Adjustments |
| `A` | Auto: better brightness, contrast and color with one click. Again, and it's as it was. Works for all selected photos, too |
| `⌥B` `⌥C` `⌥O` | Only brightness, contrast or color |
| `R`, `[` `]`, `M` | Crop, rotate, mirror |
| `⇧F` | Choose what's in focus with a click. The rest gets blurred |
| `\`, `\|`, `Y` | Original, split, side by side |
| `Z` | In a photo: actual pixels |
| On a video | `Space` plays or pauses it, `⌥←` `⌥→` go 5 seconds back or on, `M` turns sound off or on. `Enter` or `Esc` goes back. **Videos** in the sidebar shows only those |
| `L` | On a Live Photo: have it move. So does **Live** in its corner |
| `O`, `⇧O` | In a 360° photo: look around, or see it as a tiny planet. Drag to look elsewhere or to turn the planet, and scroll or pinch to zoom. `⌥` with a drag makes it level. `Esc` goes back to the flat photo |
| `⇧E` | Upscale the open or selected photos, or go back to their own pixels. The menu **Photo ▸ Upscale** and the settings have three ways to do it. `\`, `\|` and `Y` show what has changed |
| Cmd-`C` | Copy photos, with their edits, for any other app |
| Cmd-`V`, Cmd-Shift-`V` | In Pica: paste the edits of the copied photo on others, or some of them |
| Cmd-`Z`, Cmd-Shift-`Z` | Undo, redo |
| Cmd-`S` | Save as a look |
| Cmd-Shift-`E` | Export, or copy in the same format and size |
| `Q`, `⇧Q` | Put photos in the tray, from anywhere, or take them out. Everything in it, as if it was an album. It's below the photos while there's something in it, and makes a collage, an album, files or a slideshow of them |
| `⇧C` | Collage of the selected photos. If none are selected, of those in the tray. With fewer than two, click those it should have: in any album, event or library. `Enter` makes it. **Collage…** in the sidebar and above an open photo do the same |
| `⇧⌘C` | Collages that were made, to go on with them. They're kept by themselves, and are in the sidebar, too. `Enter` or a click opens one, `N` starts another, `⌫` removes one, Cmd-`Z` puts it back, and `J` shows the folder it was saved in |
| In a collage | `S` shuffles, `V` is the next layout, `P` and `X` choose the page and turn it, `N` its size, `B` its color, `I` picks that from a photo, `T` writes a title, arrows change space and corners, `O` and `D` what's around photos, `W` what's below them, `A` adds others. `Enter` saves it as a new JPEG, `⇧` Cmd-`S` in another folder, `J` shows those that were saved, `Esc` ends it |
| With a photo on a collage | Drag it to swap or move it. Click it, or point at it: `⌫` takes it out, `G` makes it the background, `L` the large one. On a pile, its corner turns and resizes it, as do `[` `]` and `-` `=`, and `F` and `⇧F` put it above or below the others |
| `⇧W` | 3D Wall: of the selected photos, or else all on screen |
| Cmd-`Enter` | Slideshow: of the selected photos, or else all on screen |
| In a slideshow | `Space` pauses, arrows go on and back or change the time for each photo, `E` goes to the next effect and `⇧E` to the one before, `S` shuffles, `D` gives photos depth, `W` steps back to see all of them on a wall, where a click or arrows and `Enter` go to one, and `Home`, `End` and the page keys go along it, `F` full screen, `V` saves it as a video, `M` turns music on or off, `⇧M` chooses songs or a folder of them, `Enter` opens the photo, `Esc` ends it. Picks and stars work, too |
| Cmd-Shift-`Enter` | Save a slideshow as a video without playing it: of the selected photos, or else all on screen. While one is being saved, stops it, after asking |
| Cmd-`,` | Settings, such as how long a stack of similar shots may last |
| Cmd-Shift-`U` | Look for a newer version of Pica |
| `T`, `` ` `` | Statistics, and a console that tells what's happening |
| `B` | Add to an album, in Pica or in the cloud. `Tab` chooses which |
| `F`, `H` | In the cloud: favorite, hide |
| `⌫`, `⇧⌫` | Out of the album. On the page of albums: removes one of Pica's own, but not its photos. In the cloud: into the trash, back out of it. With people: the selected photos aren't of this person, or don't show somebody |
| Cmd-`U` | Upload to a cloud library, after asking |
| Cmd-Shift-`L` | Copy a link that opens the photo for you, on the service's site |
| Cmd-Option-`L` | Copy a link that anyone can open, after asking (Amazon Photos) |
| Cmd-Option-Shift-`L` | Stop sharing |
| `⇧M` | Open the place in Maps |
| Cmd-Shift-`⌫` | Move rejected photos to the Trash (on Windows, the Recycle Bin), or extra copies while Clean Up shows those, after asking |

The menus have the rest.

## Check it

```bash
cargo test --release --workspace --features pica/shot
```

`--features pica/shot` adds end-to-end tests that use the real app and look at pictures of its window. [AGENTS.md](AGENTS.md) lists the benchmarks.

## Layout

- `crates/pica-library`: catalog, thumbnails, drives, import, versions, search, export, videos
- `crates/pica-cloud`: talks to cloud libraries
- `crates/pica-models`: knows what and who is in photos and how near that is, and describes them
- `crates/pica-edit`: what an edit is, and the shader that applies it
- `crates/pica-grid`: draws up to a million photos
- `crates/pica`: the app. Only this one knows about GPUI
- `docs`: [requirements](docs/REQUIREMENTS.md), [decisions](docs/DECISIONS.md), and [lessons from v1](docs/LESSONS.md)
- `spikes`: measurements behind the decisions

## License

Pica is under the [MIT license](LICENSE). What it's built from has its own, which are in the app under `Contents/Resources/Licenses.txt`, or in `Licenses.txt` next to it. Windows comes with [libheif](https://github.com/strukturag/libheif) and [libde265](https://github.com/strukturag/libde265) as files of their own, under the LGPL, and with [aom](https://aomedia.googlesource.com/aom/) for AVIF and [kvazaar](https://github.com/ultravideo/kvazaar) to write HEIC.

## Credits

Names of places come from [GeoNames](https://www.geonames.org), licensed under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). `crates/pica-library/data/pack-places.py` shortens their list for Pica.

Eleven of the changes between photos in slideshows are from [GL Transitions](https://gl-transitions.com), by gre, hong and TimDonselaar, under the [MIT license](crates/pica-edit/LICENSE-gl-transitions). Seven others were written for Pica, after ideas in [WebGL Image Transitions](https://tympanus.net/Development/webGLImageTransitions/) by Yuriy Artyukh.

How to talk to Google Photos comes from [gotohp](https://github.com/xob0t/gotohp) and [google_photos_mobile_client](https://github.com/xob0t/google_photos_mobile_client) by xob0t, under the [MIT license](crates/pica-cloud/src/google/LICENSE-xob0t).

How to talk to iCloud Photos comes from [icloudpd](https://github.com/icloud-photos-downloader/icloud_photos_downloader), [pyicloud](https://github.com/timlaing/pyicloud), [kei](https://github.com/rhoopr/kei) and [rclone](https://github.com/rclone/rclone), under the [MIT license](crates/pica-cloud/src/icloud/LICENSE-others).

What's in photos is known by [SigLIP 2](https://huggingface.co/onnx-community/siglip2-base-patch16-224-ONNX) by Google, under the Apache License 2.0, and captions are written by [LFM3-VL-2B](https://huggingface.co/onnx-community/LFM3-VL-2B-ONNX) by Liquid AI, under the LFM Open License 1.0. Faces are found and told apart by [InsightFace](https://github.com/deepinsight/insightface)'s buffalo_l, in the form that [Immich](https://huggingface.co/immich-app/buffalo_l) uses. Its makers only allow research with it that isn't commercial. Photos are made larger by [NERVE](https://huggingface.co/Phips/NERVE) under the Apache License 2.0 and [PULSE](https://huggingface.co/Phips/PULSE) under the MIT license, both by Phips. How near things are is known by the small [Depth Anything V2](https://huggingface.co/onnx-community/depth-anything-v2-small) by Lihe Yang and others, under the Apache License 2.0. None of these is part of Pica. What ordinary photos have in common was measured on [COCO](https://cocodataset.org), and how well people are told apart on [Labeled Faces in the Wild](https://people.cs.umass.edu/~elm/papers/lfw.pdf).
