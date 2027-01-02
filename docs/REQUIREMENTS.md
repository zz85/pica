# Pica v2 requirements

Sources: what v1 was meant to be, its lists of bugs and ideas, and mockups.

Priorities, in order: browsing and culling, then filters and curves, then AI and MCP.

**The image is the hero. Everything else should fade away.** Built for one person on their own computer, which is a Mac first.

## Carried forward

**Browse**
- One continuous timeline with pinch zoom from years down to a single photo (v1 settled on 10 steps)
- Photos come from folders, drives and cloud libraries: Amazon Photos, Google Photos, iCloud. Some are only looked at while sorting, others stay in the library; a whole disk can be scanned
- Layouts: square grid, gallery of whole photos in rows, classic Picasa (uncropped prints on grey)
- Events found by time and place, without sorting anything by hand
- Photos from a camera that doesn't know where it was are put between those from the phone that was with it, and it's always clear which are a guess
- Newest or oldest first, the same in every arrangement
- Hidden photos aren't mentioned unless the user wants that, and only shown after Touch ID, Windows Hello or a password
- From any photo to every place it is in: all photos, event, folder, cloud library, albums
- A timeline like a map: closer shows more photos and finer dates, further away the best of each month or year. The photo below the mouse grows, and says more. The others make room for it, or stay where they are if that is turned off
- Folder tree, albums, tray for collecting a selection, date scrubber, Picasa-style velocity scroller
- Look through each cloud library by itself: its favorites, albums, people, places and things
- Several accounts at one service, and one view of everything there is, wherever it is
- Change it from here: favorites, hidden photos, albums, uploads, its trash. Always undoable, never deleted for good
- Copy links to photos: one that opens them for me, and one that I can share, which I can stop
- One photo stays one photo wherever it is, also as a smaller version. See what's where, and what's in no cloud
- Full-screen viewer with instant next/previous, a strip of photos below to scroll through, zoom by scrolling over a photo while editing and go on beside it, an overview to move around in, metadata over the photo or beside it. Photos in the cloud open in full, too
- Videos between the photos, with their length on them. Open, they play with sound, and any moment is a click away. Live Photos move with a key or a click
- Look around in 360° photos, also those straight from the camera, or see them as a tiny planet
- Make photos larger with a model that draws detail, on this computer and only when asked. It can be seen next to the original, which stays as it is
- On this day: what was taken on the same date in the years before, from everywhere at once
- Slideshows of an event, an album, the highlights or selected photos: fade, Ken Burns, or whatever suits each photo, 3D effects such as cover flow or a wall with all photos that leans with the mouse or that one flies along, which the grid has, too, and playful ones such as the pages of a book or dominoes, by themselves or another one each time. Photos can have depth, so that what's near moves further than what's far away, or a camera goes around what's in them. Videos play in them. Any of them can be saved as a video, for a wide screen, a square or a phone. Both can have music, from files of your own, or the sound of the videos in them

**Cull and organise**
- Stars, pick/reject, favourites, tags, all from the keyboard
- Stacks of similar shots, compare side by side
- Say what could go: extra copies, duplicates in another size, the weaker of similar shots, blurry photos, screenshots. It suggests; you decide, and what you keep never comes up again
- Show only what Pica would pick or reject, in any view, and say it on the photo itself. One click agrees
- Suggest albums: trips, special days, the best of each year, already narrowed down. Own albums need no cloud
- Rejecting only marks a photo. A separate command moves the rejects to the Trash, or Windows' Recycle Bin, after asking
- Move files between folders; survive files moved outside the app

**Find**
- One search box over filename, folder, date, camera, place, tags, text inside photos, and content
- Things in photos as albums, similar photos, and captions, all found out on the Mac
- People by their faces, found on the Mac, too. The user gives them names and puts mistakes right, and names from cloud libraries count as well
- Map with clustering, which tells nobody where the photos were taken

**Edit (non-destructive)**
- Crop, straighten, rotate; exposure, contrast, highlights, shadows, whites, blacks, white balance, vibrance, clarity
- Curves (combined and per channel) over a live histogram, HSL, split toning, grain, vignette, fade
- Lens blur: what isn't in focus gets blurred, and a click says what is
- Film presets with hover preview and an intensity slider. The 24 from v1:
  - Film: Portra 400, Portra 800, Ektar 100, Fuji Pro 400H, Cinestill 800T, Superia 400
  - Black and white: Tri-X 400, HP5 Plus, Delta 3200, T-Max 100, Film Noir, Sepia Tone
  - Cinematic: Teal & Orange, Blockbuster, Muted Cinema, Vintage Cinema, Matrix, Blade Runner
  - Creative: Cross Process, Lomo, Faded Glory, Infrared, Dreamy, Punch
- Fill Light and one-click auto-enhance, as in Picasa: everything, or only brightness, contrast or color
- One change to many photos at once, each keeping its own crop
- Unlimited undo, before/after, copy and paste settings, batch export
- Collages of up to 100 photos as new pictures: mosaic, one large, a frame around one, grid, pile or contact sheet. On any page, with a title, borders, captions, and a color or a photo as background. Each is kept, to go on with it later

**Import**
- Folders on the laptop and on removable drives, mostly downloaded from Amazon Photos
- Browse cloud libraries directly, and download only what's wanted
- Read a Google Takeout with all it says about the photos
- Everything except full-size viewing and export works with the drive unplugged
- JPEG and HEIC first; RAW is rare
- Watched folders, pause and resume, visible errors, never redo finished work

**See how it's doing**
- Statistics from real use: how much was looked at and loaded, what came from the cloud at which size, and how long it all took
- A small console with what's happening right now

**Stay up to date**
- Notice a newer version, if the user wants that, and replace itself after they say so. Nothing about them or their photos is sent for it

**Linux and Windows**
- The same app, for browsing, culling and editing JPEG and HEIC. Google Photos and iCloud, too, and videos. What isn't there yet isn't offered, and is in [PARITY.md](PARITY.md)
- The Mac app doesn't change or get slower for it

## Targets

| | v1 target | v2 target |
|---|---|---|
| Library size | 100K (notes also say 10M) | 1M designed and tested, 100K typical |
| Scroll and zoom | 60 fps | 120 fps (8.3 ms), never a grey box |
| Slider to pixels | 16 ms | 8 ms |
| Search | 100 ms | 30 ms |
| Launch to first photos | 2 s | 0.5 s |
| Memory at 100K | 500 MB | 500 MB |
| Browsable after adding 100K photos | 10 min for the full index | 2 min; sharp thumbnails fill in behind |

## Dropped from v1
- HTTP server mode, and the rule that every feature works in two modes
- Settings for thumbnail backend, storage location, and worker counts. The app should pick.

## Out of scope
Cloud sync, sharing, multi-user, mobile, video editing. Videos still show and play, between the photos of their time, and Live Photos move.

## Later: AI and MCP
- Culling help: closed eyes
- Search by text in photos, QR codes
- An MCP server for searching, organising and editing
- Runs on the Mac by default
