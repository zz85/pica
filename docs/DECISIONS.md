# Pica v2 decisions

Newest direction first. "Decided" means built or confirmed; "Proposed" still needs a look when we get there.

## [Technical] Rust, wgpu and GPUI

**Date**: 2026-12-28
**Status**: Decided, working
**Context**: v1's web view sat between the photos and the GPU and missed every latency target.
**Decision**: One Rust process. GPUI 0.3 draws panels, menus and text. Photos are drawn by our own wgpu 31 renderer in a native view that GPUI composites underneath its content.
**Rationale**: GPUI has no hook for custom shaders, but its `NativeView` gives us a layer of our own. That also leaves room for HDR and wide gamut there, whatever GPUI does.
**Alternatives Considered**:
- Everything in GPUI: its image elements can't draw 90K photos in a frame
- GPUI's `surface` element: accepts video frames only
- Swift and Metal: also skips the web view, but ties everything to Apple
**Consequences**:
- (+) UI and photo rendering can't slow each other's design down
- (-) `NativeView` works only on macOS, so Linux and Windows have another way in, see [Pica on Linux and Windows](#technical-pica-on-linux-and-windows)
- (-) Needs Rust 1.100, pinned in `rust-toolchain.toml`

## [Performance] The grid

**Date**: 2026-12-28
**Status**: Decided, measured
**Context**: v1 had seven grids and an atlas that thrashed. Could one renderer handle a million photos?
**Decision**:
- Visible photos are always one contiguous run, so a photo's texture slot is `position % capacity`. No eviction, no lookup table.
- Three tile sizes (16, 32, 64 px) in one memory-mapped file, in BC7, which the GPU reads without decoding. 5.4 KB per photo.
- The 16 px tiles stay in memory (26 MB per 100K photos) and always cover the screen. Larger tiles and sharp thumbnails load in the background and replace them.
- Zooming cross-fades two column layouts that agree on the photo under the cursor.
**Measured**: 1,048,576 photos at 3024x1964 on an M4 Pro, tiles not cached. Last run 2026-12-31.
- 93,000 photos on screen while flicking: 0.8 ms per frame
- 99th percentile at or below 7.2 ms in all 21 scenarios, which include the gallery. The budget at 120 fps is 8.3 ms, and no frame was late: the worst took 7.9 ms. With other programs busy, five earlier runs had 6.9-8.2 ms, and up to 0.5% late frames in three scenarios.
- That counts what happens between frames, too: another list, or another arrangement of a million photos
- Everything on screen is sharp 12-86 ms after a jump
- The timeline has scenarios of its own, see below
- In a live window, before the editor was added: 118-120 fps, with 0.6-1.7% of frames late and one unexplained 36 ms frame
**Alternatives Considered**:
- ASTC tiles through ImageIO: same size, but 0.4 ms to encode against 0.06 ms for BC7, and no use on most Windows and Linux GPUs
- Least-recently-used atlas, as in v1: more code, and thrashes when full
**Consequences**:
- (+) A filtered or sorted view is just another list of positions
- (-) Layouts must keep photos in reading order. Justified and classic Picasa do

**Changed since**
- Tiles grow by segments of 16K photos, and space from removed photos is given back to the disk. A photo's number is its place in the file, so nothing moves when others come and go.
- Sharp thumbnails are found by photo instead of by position. They stay when photos are added around them, so the picture doesn't flicker during an import.
- Stars, picks, rejects and edits are drawn on photos by the same shader, from one byte per photo
- The squares have no section headers, but a dated strip beside them. The gallery has headings. They take up space between photos without being in the list, so there's still a single run of photos.
- The grid also draws text, see the gallery below

**Known gaps**
- Late frames in the window come from GPUI's frame timing, not from drawing. Give the grid its own thread, synced to the display.
- Memory passes the 500 MB target while something moves. With 100K photos in a 2880x1800 window it's 311 MB when nothing does, about 530 MB while scrolling and 610-650 MB while photos are open and edited. 200 MB of the last two is the graphics driver's own. It's there with an empty library too, a tiny test program got most of it as well, and macOS takes it back when drawing stops. Tiles and sharp thumbnails take 128 MB, and the window itself 100-120 MB.
- Smoothness of a live window during an import isn't measured. Drawing during one is.

## [Technical] Words are searched in memory

**Date**: 2026-12-31
**Status**: Decided, working
**Context**: A search took 310 ms in a library of more than 200,000 photos, where the target is 30 ms. Most of that went into reading from SQLite which photos there are to see, and a fifth into looking through their names.
**Decision**: Names of files, captions and cameras are in memory in lowercase, 9 MB for that library, each kind in one piece. A word is looked for in all of it at once. They're read before the first search, which takes 40 ms and begins when the field is clicked. SQLite says when something in the catalog has changed, and then the next search reads them again. Which photos can be seen was in the columns already, now also for each cloud library by itself.

So photos show **while the user types**, by name, place, date and who's on them. `Enter` adds the rest: what's in photos, and what services know. `Esc` goes back to where they were, and after `Enter` it does so, too, rather than to all photos.

| In that library | Before | Now |
|---|---|---|
| A word | 310 ms | 1.5 ms |
| A year | 310 ms | 4 ms |
| `img`, which is in half of them | 330 ms | 14 ms |
| Three words, with what's in photos | 430 ms | 24 ms |
| A single letter, which is in most of them | | 44 ms |

Opening one cloud library is faster as well, as that asked SQLite the same.

**Alternatives Considered**:
- SQLite's trigram index: has to be kept up to date with every change, takes more room than the names themselves, and finds nothing for one or two letters
- Looking through the names in SQLite: 20 ms for each word, and that again for cameras
- Asking services while the user types: a request to Amazon for each letter

**Consequences**:
- (-) While a library is being read for the first time, the catalog changes all the time, so each search takes 40 ms more

## [Technical] SQLite on disk, columns in memory

**Date**: 2026-12-28
**Status**: Decided, working
**Context**: SQLite, DuckDB or Parquet for the catalog?
**Decision**: SQLite is the only source of truth. At launch the fields the grid needs load into plain arrays: so far the date, whether the photo is in the library, where its thumbnail is, and its stars and flags. Sorting and filtering use the arrays and produce the list of photos the grid draws. [Searching](#technical-words-are-searched-in-memory) uses arrays, too.
**Rationale**: At 1M photos SQLite was 64x faster than DuckDB for one lookup and 28x for one save, which is most of what the app does. DuckDB is far better at scans, but the arrays beat it there too (0.44 ms against 1.0 ms).
**Alternatives Considered**:
- DuckDB as the main store: slower at the common operations, and no second process can write while the app has it open, which would get in the way of an MCP server
- Parquet: can't update one photo in place. Good as an export format
**Consequences**:
- (+) One file to back up
- (-) Arrays and database must change together, so all writes go through one place

## [Feature] Looking at photos, and keeping them

**Date**: 2026-12-28
**Status**: Decided, working
**Context**: Photos come from Amazon Photos and sit on the laptop or a removable drive. Some folders are only opened to sort through them, others stay for good, and sometimes it's a whole disk.
**Decision**:
- Opening a folder or drive only looks at it. **Keep** makes it part of the library. **Close** forgets it, apart from edits, stars and flags.
- A photo is a picture, identified by its content. A file is one copy of it. So the same picture on the laptop, a drive and Amazon is one photo.
- A file is a volume ID plus a path on that volume, so a drive is recognised wherever it mounts
- An unplugged drive is offline, not deleted. Files only count as missing when their drive is present.
- The catalog and all thumbnails stay on the laptop. With the drive unplugged you can still browse and edit; only a full-size view and export need the original.
- Photos are sorted by the clock on the wall where they were taken, so an evening abroad stays an evening
**Alternatives Considered**:
- Paths as identity, as in v1. Unplugging a drive would look like deleting everything on it.
- A separate "import" step that copies files: one more thing to decide, and it doubles the space
**Consequences**:
- (+) Moves, duplicates and backups all work the same way
- (+) Looking at a whole disk doesn't fill the library with screenshots and icons
- (-) 512 px is the sharpest an offline photo gets, unless we also keep larger previews for picked photos

## [Feature] One photo, many places

**Date**: 2026-12-29
**Status**: Decided, working. Tested with pretend cloud libraries
**Context**: A photo can be on the laptop, a drive, Amazon Photos, Google Photos and iCloud at once, sometimes as a smaller version. Marking or editing it in one place should count everywhere, and it should be easy to see what's where.
**Decision**: Two kinds of link, because they aren't equally certain.
- **The same bytes are one photo** with several files. A file in the cloud is matched by the checksum the service gives. `digest` has one row per kind of checksum, so the next service can bring its own.
- **The same shot in other bytes stays a photo of its own**, and `twin` says that they belong together. They share stars, flags and edits, and only the best is shown: most pixels first, then the one on a drive.
- Twins are found among photos of the same second, if one is in a cloud library that the other isn't in: by name and shape, or by what they look like. If something else would fit as well, neither is linked.
- What the user says always wins: "Not the Same" in the card about a photo (`I`), or `⌘L` for the selected ones. It's never guessed again.
- Among rejected photos all versions are shown. They're about to go to the Trash, so nobody should have to trust a guess.
- Every cloud library is a volume with an owner, like a drive with a name. So two accounts at one service don't get mixed up.
**Measured**: By looks, 98.3% of the photos in a real library are recognised in a smaller version, and 0.4% of neighbours in the same second would be taken for one. A smaller version differs by up to 2.5 of 255 levels.
**Alternatives Considered**:
- Merging versions into one photo. A wrong guess couldn't be taken back, and which file opens would be a matter of luck.
- One table of links between services: with four places that's six kinds of link, and none of them would know about a fifth
- Perceptual hashes: they confuse shots of a burst, which are exactly the photos that sit close together
**Consequences**:
- (+) `W` answers "what is in no cloud?", "what is only in the cloud?" and "what is at Amazon, but not at Google?"
- (+) Another service needs no change to the catalog
- (-) A smaller version without a time isn't found. Link it with `⌘L`.

## [Feature] Every cloud library can be looked through by itself

**Date**: 2026-12-29
**Status**: Decided, working. On real accounts, signing in and reading the list work at Amazon and Google
**Context**: Services know more than which photos there are: favorites, albums, people, places, things. And no two let others in the same way.
**Decision**:
- A service is a trait in `pica-cloud`: list, groups, members, search, pictures, downloads. What can be changed is in [the next decision](#feature-cloud-libraries-can-be-changed-and-changed-back).
- In the sidebar, each cloud library has its favorites, albums, people, places, things and hidden photos. The library has them, too, for all clouds together.
- Albums appear like events, one photo each. Hidden photos stay out of the timeline until somebody opens them.
- Search looks through names, folders, albums, people, cameras, towns and dates, and then asks the service, if that can search. What only the service thinks fits comes after the rest.
- **Nobody waits for a service to see what a search finds here** (2026-12-31). Until then, nothing showed before Amazon had answered, which took 5 to 10 s on a real account. Now what's known here is [there at once](#technical-words-are-searched-in-memory), and the service's answers follow below it, page by page. Nothing on screen moves, and the heading says who is still looking. Going elsewhere ends it, and coming back goes on with it. The statistics have a line for each of the two.
- What was listed stays visible without a connection. Trouble is shown next to the library's name.

| Service | How | Why |
|---|---|---|
| Amazon Photos | Directly, as the desktop app does it | It gives checksums and originals. The code comes from an earlier project |
| Google Photos | [As its Android app does it](#technical-google-photos-as-the-android-app-sees-it), or from a Google Takeout: open the folder, and what's in the JSON files becomes a library | Since March 2025 the official API only shows what an app has uploaded itself |
| iCloud Photos | [As icloud.com does it](#feature-icloud-photos-as-icloudcom-sees-it) | It works without the Photos app, with several accounts, and can be tested against a pretend server |

**The sign-in** at Amazon is the one of its desktop app, from the Keychain. macOS asks before Pica gets it. Pica keeps a copy with its other sign-ins (see below), sends it to Amazon's sign-in service only, and writes it nowhere else. That replaces the `photo-takeout` program, which kept Pica away from it, but had to be installed and only knew photos, not albums or people.
**Alternatives Considered**:
- Keeping `photo-takeout` as a separate program. Every service would have needed one.
- Google's Picker API. It's official and works with all photos, but only hands over those the user picks by hand in a browser. The MCP servers for Google Photos use it, and Google's own command line (`gwscli`) leaves out Photos.
- `icloud-s3` isn't about photos: it hides other files in pictures, in shared albums
**Consequences**:
- (+) A Takeout says what is in Google Photos even after the folder has gone
- (-) It's as old as the export. A new one brings what's new, but nothing says what was deleted. So a Takeout and the library itself are two libraries in the sidebar, and photos in both are still one photo.
- (-) After an update of Pica, macOS asks for the Keychain once more, because the build isn't signed. It's once for all sign-ins together
**Measured**: A real listing took 1.6 s to record, about 40,000 photos a second. The notes of 12,000 photos in a Takeout add less than a second to an import.

## [Feature] Cloud libraries can be changed, and changed back

**Date**: 2026-12-30
**Status**: Decided, working. Tested with pretend libraries, and against servers that behave like the real ones. No change has been tried on a real account yet
**Context**: The project that this comes from can do more than look: favorites, hidden photos, albums, the trash, uploads. Until now Pica could change nothing at all.
**Decision**: Everything its viewer can do is in Pica now, for any service.
- **Only what the user does** changes anything, and each of it can be undone with `⌘Z`. An undone upload goes to the service's trash.
- **Nothing is deleted for good.** The requests for that exist, but aren't in the code. The same goes for links that anyone can open.
- **It's about one library**: the one on screen, or the only connected one. The trash works only while that library is on screen, so `⌫` in the timeline can't surprise anyone.
- Uploads send the original, never an edit, and ask first. A photo that's only in one cloud goes to another by way of this Mac. A photo that's there already isn't sent, only taken out of the trash if it's in there.
- The catalog changes once the service has agreed. If the list was being read meanwhile, it's read again.
- `⌫` and `⇧⌫` for the trash, `F` `H` `B` for favorites, hiding and albums.

| | Amazon Photos | Google Photos | iCloud Photos |
|---|---|---|---|
| Favorite, hide or archive, trash | Yes | Yes | Yes |
| Make an album, add to it | Yes | Yes | Yes |
| Take out of an album | Yes | No. Nobody has found out how the app does it, and a wrong guess could delete photos | Yes. An album's entry is a record of its own, and only that goes |
| Upload a Live Photo | Only the still, and Pica says so | Both parts | Only the still, and Pica says so |
| Download a Live Photo | Both parts | Both. If the clip isn't there, Pica says so | Both parts |
| People and things | Yes | No, only places | No. None of the projects knows how |

**Alternatives Considered**: a switch that allows changes. Undo and the trash protect better than a question that's always answered with yes.
**Consequences**:
- (+) Sorting out a library no longer needs the service's website
- (-) Not brought over from that project, because its viewer doesn't have it either: renaming albums, naming people, signing in with a browser's cookies, archives of a whole library, and its MCP server. Its viewer's own tags are still missing here.

## [Performance] Lists only tell what's new

**Date**: 2027-01-01
**Status**: Decided, working. Measured with pretend libraries
**Context**: Services only said what had changed, but nobody else did. Every hour, Pica put the whole list together again, held all of it in memory, compared every photo and filled every album again. Most of the time, nothing was new. More services, and larger libraries, would have made that worse.
**Decision**: A list is asked for with the mark of the one before. What comes back is what's different since then: photos that are new or not what they were, photos and albums that are gone, and albums whose photos changed. If the service doesn't know that mark, it tells everything, and whatever isn't in there is gone.
- **Nothing is missed.** The mark is saved after all the rest of a list, so what was cut off is told once more. The notes forget what was handed over only when the catalog comes back with the mark.
- **The notes are one thing now**, in `pica-cloud/src/notes.rs`: opening them, what has changed, what's in which album. Each service adds what it has to remember. iCloud is the third.
- **Notes are written to the file less often.** IDs have no order, so each page of a list changes hundreds of places in it. SQLite brought the file up to date after every 4 MB, and now after 64. That halves the time for a first list of a few hundred thousand photos.
- Photos are handed over a few thousand at a time and looked up one by one, so a library is never in memory as a whole, except for its IDs the first time.
- Google's places come from an index. Before, every place that had changed read the whole library.
- How many photos a source has is counted in memory. The catalog took 0.4 s for that with a million photos, several times for each list, while others were waiting for it.

**Measured** with a pretend library of a million photos in 2,000 albums (`library-bench cloud`), and Google's notes of a million photos:

| | Before | Now |
|---|---|---|
| Nothing is new | 4.5 s, with 5.9 s of work | 0.09 s |
| Ten photos are new | the same | 0.5 s, mostly for putting the timeline together |
| The first time | 19 s | 17 s |
| Google's notes: one photo is new | read all of them | 0.1 ms |

**Alternatives Considered**:
- Only noticing that nothing is new: one new photo a day would still cost as much as all of them
- Comparing the lists in the library instead of the notes: finds the same, but has to read everything for it
**Consequences**:
- (+) It costs as much as there is news, whatever the size of the library
- (-) When Pica learns to read something else from the notes, `READS` in `notes.rs` has to go up, or only new photos get it
- (-) If a service forgets to mention a change, the catalog doesn't notice until the list starts over

## [Technical] Google Photos, as the Android app sees it

**Date**: 2026-12-30
**Status**: Decided, working. On a real account, the sign-in, the list and its pictures work. The rest is only tested against a made-up server
**Context**: The user wants Google Photos next to Amazon's, not only a copy from a Takeout.
**Decision**: `crates/pica-cloud/src/google` is a port to Rust of what xob0t found out about the app's requests: `gotohp` for signing in, uploads and Live Photos, `google_photos_mobile_client` for the list, albums and changes. Both are under the MIT license. The app itself (8.4.0) was used to check the names of the requests, and that time zones are in milliseconds. Where a video's length, size and original are, and the clip of a Live Photo, comes from the app, too.
- **The sign-in** is that of a phone. The user signs in on Google's page and copies a cookie, which works once (since 2026-12-31, Pica takes it from the page itself, see "Google's sign-in page opens in Pica"). Pica trades it for a token that lasts, and that token can do more than photos. So it's only in the Keychain, only goes to two addresses of Google's sign-in, and is forgotten when the library is removed from Pica. Renewing it keeps the same phone.
- **The list** comes in pages, and is kept in `google.sqlite3` in our own words. After that, Google only says what's new. If it broke off, it goes on from there, and if Google has forgotten where we were, it starts over without losing anything on the way. Photos show up while it comes in, once a second. Only the whole list says what's gone.
- **Only the user's own photos** count: nothing from partners or shared albums, and nothing from the locked folder.
- Originals are checked against the SHA-1 that Google gives, unless Google made them smaller.
- **Uploads count towards the user's storage.** Both projects, and `gunshot`, can also claim to be an old Pixel, which gets unlimited storage. That takes something from Google under a false name, and could cost the user their account, so it isn't here.
- The lists of details that the app asks for are data files. The account tokens someone had left in them are gone.
**Alternatives Considered**:
- `gunshot`: under the GPL, and Pica is under the MIT license. So nothing is copied from it. What it does beyond `gotohp` and concerns Pica, Live Photos in pairs, Pica has from `gotohp`.
- Running `gotohp` as a program of its own: it only uploads
- Reading the cookie from the browser: Pica would need access to all of them
**Consequences**:
- (+) Google Photos is as good as Amazon Photos in Pica, apart from the table above
- (-) It isn't meant for others. Google can change it or refuse it at any time, and could object to the account. The Takeout stays as the safe way.
- (-) The meaning of some fields is a guess, such as those of deleted albums. A wrong one shows up as an album that stays until the next full list.

## [Fix] What Google says about a shot

**Date**: 2026-12-31
**Status**: Decided, working. Whether Google fills in the lens can only be seen on a real account
**Context**: A comparison with the Android app showed that three numbers were read from the wrong fields: the focal length was taken for the aperture, the aperture for the exposure time, and that for the focal length. What real accounts have agrees with that: "apertures" that only make sense as focal lengths, and "exposure times" that are apertures.
**Decision**: The fields are what the app takes them for, and the lens is read, too. What was stored is put right on the spot, because all three numbers are there, just in the wrong place. This happens once in the mirror and once in the catalog, for photos that are only at Google. Where another copy may have filled in some of them, they're cleared, and Google fills them in again. The list is asked for once more from the start, for the lenses.

The focal length is shown next to the aperture, and the lens in the info panel. Phones begin the name of a lens with their own, which is left out.
**Alternatives Considered**: Only asking for the list again. The catalog keeps the first value it gets for a photo, so the wrong ones would have stayed.
**Left out**, because they need tries on a real account first: taking a photo out of an album, searching at Google, and people and things it has found. Uploading a Live Photo whose still is there already doesn't tell whether the clip is, too.

## [Feature] Several accounts at Google

**Date**: 2026-12-30
**Status**: Decided, working. Tested with pretend accounts, not yet with two real ones
**Context**: One person can have several Google accounts, with other photos in each.
**Decision**: Each account is a library of its own, next to the others.
- There are eight ways into Google, called doors, and each has room for one sign-in in the Keychain. They're made when the app starts, so nothing else had to change: whatever knew one service knows a door now. The catalog notes which door opens which library.
- **Another Google Account…** is in the sidebar as soon as there's one. `⇧⌘G` does the same, or renews a sign-in that has ended.
- The same account can't be connected twice. If its first sign-in has stopped working, the new one takes over.
- With several, each library says whose it is. With one, there's nothing to tell apart.
- A photo that's in two accounts is one photo, as it is between services.
**Alternatives Considered**:
- One sign-in that switches between accounts. Only one library could be up to date.
- Several accounts at Amazon, too. Its sign-in comes from the desktop app, which has only one.
**Consequences**:
- (-) Changes from the timeline need a single connected library. With several, open the one it's about first

## [Feature] Google's sign-in page opens in Pica

**Date**: 2026-12-31
**Status**: Decided. Works with a pretend page, and Google's own page loads. Not tried with a real account yet: only that shows whether Google lets one sign in there
**Context**: Connecting Google Photos took a browser's developer tools: find a cookie, copy it, paste it. The user wants to sign in inside Pica.
**Decision**: A click on **Google Photos** opens Google's page in a sheet over the window (`crates/pica/src/webpage.rs`). It's the page from before, `accounts.google.com/EmbeddedSetup`, in macOS's own WebKit. Once the cookie is there, the sheet closes, and the code that took the pasted one goes on with it.
- **Google asks for the password, not Pica.** Nothing is put into the page, and nothing is read from it. Pica knows its address, which is always shown, and looks for that one cookie twice a second. WebKit's own notice of new cookies came for the first one only.
- **Only Google's sign-in opens there**: `accounts.google.` in any country, over HTTPS, and `accounts.youtube.com`, which it passes by. Links to help open in the browser. Accounts that sign in with their company or school can't do it there.
- **Nothing stays.** Its cookies and pages are only in memory, and each time starts from nothing. The token goes to the Keychain as before.
- **Every request says what it is, and always the same**:
  - The page: `Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)`. That's what WebKit says by itself, so it's never out of date.
  - Trading the cookie, getting access, and everything about photos: the names of one phone, as since the first sign-in. They're in `google/phone.rs` now and nowhere else, and a test checks what each address is told. The phone's number stays the same when a sign-in is renewed.
- **The browser stays as the other way.** **Use My Browser…** shows the steps from before. If Google turns the account away, or asks for a passkey or security key, a line in the sheet says so. Pica can only tell that from the address.

**What Google says about it**: It [may stop sign-ins](https://support.google.com/accounts/answer/7675428) from browsers that are "embedded in a different application", and [announced in 2020](https://developers.googleblog.com/en/guidance-to-developers-affected-by-our-effort-to-block-less-secure-browsers-and-applications/) to block all of them. There, it also asks browsers to say clearly what they are, and not to use the name of another. This page is made to be embedded, but in Android's settings. So it may refuse, and then Pica doesn't try to look like something else.
**Alternatives Considered**:
- Adding Safari's version to what the view says. It's the same engine, but then it says exactly what Safari says. If Google only lets it in like that, that's getting around its block, and up to the user.
- `ASWebAuthenticationSession`, which signs in with the user's own browser, passkeys included: an app only gets the address that the page ends at. This one doesn't end at an address for Pica, and the cookie stays in the browser.
- Google's official interface: since 31 March 2025, it only shows photos that the app itself has uploaded, or some that the user picks each time.
- [Blood Browser](https://github.com/context-dot-dev/blood-browser) (MIT, 26 MB): a browser for scraping and automation, without a window for people. It says itself that it's not audited and not for secrets, that sites that block robots will block it, and it has no real passkeys.
- Chrome with an empty profile, controlled by Pica: needs Chrome, and Google blocks browsers that are controlled by software.
**Consequences**:
- (+) One click, and the sign-in on Google's page. No developer tools
- (+) No other browser engine: WebKit is part of macOS, and the app gets 80 KB larger
- (-) Passkeys and security keys don't work in there. macOS only lets browsers that Apple has approved use them for any site
- (-) An app that shows a sign-in page could read along. Pica doesn't, but the user has to trust it, more than with their browser
- (-) Google can refuse it any day, as it can the rest

## [Feature] iCloud Photos, as icloud.com sees it

**Date**: 2027-01-01
**Status**: Decided. Tested against a server that behaves like Apple's, as far as four other projects know it, and Apple's own page loads in the sheet. Not tried with a real account yet
**Context**: iCloud was the last of the three clouds the user has photos in. Before building it, the user wanted `icloudpd`, Skykeep and rclone compared. `kei` and `pyicloud` turned out to be worth a look, too.

| | icloudpd | rclone | Skykeep | kei | pyicloud |
|---|---|---|---|---|---|
| In | Python | Go | Rust | Rust | Python |
| License | MIT | MIT | **GPL** | MIT | MIT |
| The list | All of it, each time | All of it, then what changed. Kept in a file for each album | In SQLite, then what changed. Once a week all of it | What changed, and where it was is saved with each page | All of it, each time |
| Changes | Deletes on request | None | Favorites, hide, delete, captions | None | Favorites, delete, albums |
| Uploads | No | No | No | No | Yes |
| Advanced Data Protection | Yes, if asked for | Yes | Yes | Has to be off | Yes |
| Sign-in | Each takes the Apple password itself, and then a code | | | | |

None does all that Pica does with the other clouds, and each keeps a list of its own. So Pica doesn't run one of them. It talks to iCloud itself, in `crates/pica-cloud/src/icloud`, with the best of each: `kei`'s way of never losing its place, rclone's for Advanced Data Protection, and `pyicloud`'s for albums and uploads. The list is in SQLite, as those of Amazon and Google are. Skykeep does that, too, and can do the most of the five, but it's under the GPL and Pica isn't, so nothing is copied from it.
**Decision**:
- **Apple asks for the password, not Pica.** That's where Pica does something else than all five. Apple's own page opens in the same sheet as [Google's](#feature-googles-sign-in-page-opens-in-pica), with the code and everything else that Apple may ask for. Pica takes the cookies that the page ends with. They could open all of iCloud, so they're only in the Keychain, only go to `icloud.com` and its parts, and are only used for photos. Apple renews them along the way, and Pica keeps the newest.
- **Advanced Data Protection**: another device of the user has to allow it. Pica only asks for that when somebody clicks to connect, and never in the background. What to do is on screen until it's done. Apple only allows it for a while, its documents say an hour. After that, everything that's here stays visible, and **Connect Again** next to the library asks once more.
- **The newest 2,000 photos come first.** iCloud's list of changes has no order, and a large library takes a while. After those, everything comes once, and from then on [only what's new](#performance-lists-only-tell-whats-new). Every page is saved together with where to go on. If iCloud forgets where that was, the list starts over, and nothing disappears until it's clear that it's gone.
- **Links to pictures are never written down.** They end after a while, and anyone can open them. When a photo is looked at, 80 around it get their links in the same request, which are in memory for 20 minutes.
- **Pictures are the ones that iCloud has ready.** The grid uses the smallest that's sharp there. A photo that's zoomed in is the original, or the edited one if it was edited in Photos. Downloads are always the original, without those edits.
- **Shared Library**: its photos can be looked at and downloaded. Nothing in it can be changed from here, because that would change it for others.
- Changes say which version of a record they're about. If another device was faster, Pica looks again and tries up to three times. When iCloud wants less traffic, Pica waits as long as it says.
- Copies that icloud.com leaves out are left out here: the other shots of a burst, and duplicates that were merged.

**Measured** with a million made-up photos: the first list takes 160 s of Pica's own time, or 16 ms for each page of 100, which takes iCloud far longer to send. A quarter of them takes 14 s. Nothing new: 0.1 ms. The links around a photo are found in 0.1 ms.
**Alternatives Considered**:
- PhotoKit, the plan until now. No sign-in at all, and it's official. But it only has the account of this Mac, only if the Photos app keeps a library here, and Photos then does its own downloading. Permission depends on how the app is signed, which [it isn't](#technical-one-line-installs-pica). It's the way to go if Apple closes this one.
- Signing in as the others do, with the password in Pica: it would work without WebKit, but nobody should have to trust an app with their Apple password
- Asking for the whole list each time: 10,000 requests for a million photos, to learn that there's nothing new
**Consequences**:
- (+) Amazon, Google and iCloud can do nearly the same, and the same photo in all three is one photo
- (-) It isn't meant for others. Apple can change or refuse it any day
- (-) Passkeys don't work in the sheet, as at Google. There's the browser for those
- (-) iCloud's checksums are Apple's own, and can't be compared with a file. Whether two photos are the same has to be seen from their time, name and looks, and a download is checked by its size
- (-) No search, people, or camera details before a photo is downloaded
- (-) Taking photos out of an album is in none of the other projects. It follows from how albums are put together, and has only worked with the pretend server so far
- (-) Accounts from mainland China are on `icloud.com.cn`, and can't be connected

## [Technical] One item in the Keychain for every sign-in

**Date**: 2026-12-31
**Status**: Decided, working. Tried with the real Keychain and an item that was only there for that. The user's own sign-ins move over the first time that each is needed
**Context**: The Keychain opens an item without asking only to the build that saved it. Each sign-in had an item of its own, so after every update macOS asked as often as there were accounts.
**Decision**: All of them are in one item called "Sign-ins". macOS asks once after an update, and Pica saves the item again, so it doesn't ask that build any more.

- **Moving in**: an item from before is read once more, which asks for the last time, gets into the new one, and is only then deleted
- **Which accounts there are** stands in the item's comment. macOS tells that without asking, and it says "Google Photos 2", not whose that is.
- **Nothing gets lost**: if the user says no, nothing is changed or deleted, neither the one that was needed nor the others
- Signing out takes one of them out, and the last one takes the item with it

**Alternatives Considered**:
- Signing Pica with a certificate, so that macOS knows every build: needs a paid account at Apple, or a certificate that the user has to make and trust
- Letting every program read the item: then any of them could

**Consequences**:
- (+) One question, however many accounts there are
- (-) An older Pica doesn't find the sign-ins any more and asks to connect again

## [Feature] All photos at once

**Date**: 2026-12-30
**Status**: Decided, working
**Context**: Folders and cloud libraries that are only looked at could be seen one at a time. To see them together, each had to be kept in the library first.
**Decision**: **All Photos**, above the library, has everything: the library, folders that are only looked at, and every cloud library. Each shot is there once, in its best version. What's hidden or in the trash of a service isn't. Favorites, albums, people and search work across all of it. `⌘0` goes there, `⌘1` to the library.
- The app starts with whichever of the two was used last. As long as nothing is kept, that's everything.
**Alternatives Considered**: Keeping every source as soon as it's connected. Then a drive that's only being sorted would stay in the library.
**Consequences**: (-) Photos that are only in the cloud get their preview when they're scrolled to, so the first look at each is less sharp

## [Performance] Photos in the cloud open in full

**Date**: 2026-12-30
**Status**: Decided, working. Sizes above the preview haven't been fetched from the real services yet
**Context**: An open photo was the 600 px preview of the grid, unless it had been downloaded. That's no way to look at photos.
**Decision**: Once a photo is open, Pica asks for one as large as the window, and for every pixel when it's zoomed in further. Google makes any size up to 16,383 px. Amazon has 2048 px ready, and makes larger ones from the original.
- They stay in memory, up to 256 MB, and on the disk (see below)
- Large ones load two at a time, and thumbnails don't wait for them. **Loading…** shows up if it takes longer than a moment.
- Google gives the size from before a photo was turned upright. When its picture has the other shape, Pica turns the size around. That was wrong for one in five of the photos looked at, so previews from before are fetched once more.
**Alternatives Considered**: Downloading the original whenever a photo is opened. It's several times as large, and would have to be put somewhere.
**Consequences**: (-) Without a connection, the preview is all there is of photos that nobody has opened

## [Performance] Opened photos stay on the disk

**Date**: 2026-12-31
**Status**: Decided, working
**Context**: Going back to a photo in the cloud on another day fetched it again, and without a connection there was only its preview.
**Decision**: Large pictures of photos in the cloud are kept in the folder `closeups` of the library, up to 2 GB. When that's full, those that nobody has looked at for the longest time go.

- **One file for each**, with the time it was last used as its date. There's no list to keep up to date, and any of them can be deleted at any time.
- **A larger one will do** if another size is asked for. Without a connection, a smaller one is still better than the preview.
- **It never fills the disk**: 2 GB always stay free, even if everything in the folder has to go for that. Time Machine leaves it out.
- **What's private isn't kept**: nothing that's hidden or in the trash of a service. Hiding a photo deletes what was kept of it, and closing a cloud library deletes all of its pictures.
- Anything new that a service says about a photo has it fetched again
- The statistics tell how often a photo came from the disk, and how much is there

**Alternatives Considered**:
- One large file, like the one for thumbnails: those stay for good, but here something goes all the time
- The folder for caches of macOS: it can be emptied at any moment, and a library in another place would leave part of itself behind
- A setting for its size: 2 GB are one to three thousand photos, and the disk says when it has to be less

**Consequences**:
- (+) Photos that were opened before are there without a connection
- (-) Marking a favorite counts as something new, so that photo is fetched once more

## [Fix] A folder is a drive only while it is one

**Date**: 2026-12-31
**Status**: Decided, working
**Context**: Exporting sometimes said that the original wasn't on a drive that's plugged in, although it was on the Mac's own disk. When a drive is pulled out, macOS lists its folder for a moment longer, and says it's the disk that the folder is on. Pica took that for the Mac's own disk in a new place, and found nothing there until it looked again.
**Decision**: A folder counts as a drive if it's on another device than the folder it's in, before and after asking for its ID. One without an ID is asked again before Pica goes by its name, because some only have it a moment later.
**Measured**: with a drive coming and going all the time, one of 400 lists was wrong. Now, none of 1.5 million is.

## [Performance] Import in two passes

**Date**: 2026-12-28
**Status**: Decided, working
**Context**: Full HEIC decoding tops out near 25 photos per second however many cores are used, so 100K HEICs take over an hour. Embedded previews read at about 2,900 per second.
**Decision**: Pass one reads metadata and the embedded preview and makes tiles, so the library is browsable. Pass two makes 512 px thumbnails, visible photos first. Progress is stored per photo, so pausing, quitting or pulling the drive loses nothing. RAW files use their embedded JPEG.
**Alternatives Considered**: One full pass, as in v1.
**Consequences**:
- (+) 100K photos browsable in minutes
- (-) Photos without an embedded preview go straight to the slow pass

## [Technical] What an edit is

**Date**: 2026-12-29
**Status**: Decided, working
**Context**: Filters and curves are a big part of v2. Edits must never touch a file, and have to be easy to copy to hundreds of photos and undo.
**Decision**:
- An edit is plain values: 44 sliders, four curves, a look, and a frame (turns, mirror, angle, crop). Only what differs from the default is stored, as JSON in the catalog.
- A look is a preset with a strength. It sits below your own adjustments, so changing it never overwrites them. The 24 from v1 come with Pica; you can save your own.
- Auto sets ordinary sliders, so you can see and change what it did
- One undo history for the whole app. A change to many photos is one step.
- With several photos selected, a change goes to all of them or only to the open one. Only what you touched is changed. Crops never spread by themselves.
- Edits belong to the photo, not the file. They survive moves, and wait in the catalog when a folder is closed.
**Alternatives Considered**:
- A list of steps that is replayed: the order starts to matter, and copying a part of it is hard to explain
- A file next to each original, as a backup: writes into your folders. The catalog is one file and easy to back up. MCP or an export can write them later.
**Consequences**:
- (+) Comparing, copying, storing and undoing are trivial
- (-) Local adjustments (brushes, gradients) will need a list after all

## [Feature] Auto, all at once or one by one

**Date**: 2027-01-01
**Status**: Decided, working. Judged by eye, on test photos as they are and on some that were made too dark, flat or blue
**Context**: The user wants really simple automatic adjustments, for brightness, contrast and so on. There was one button for everything in the panel, which was easy to miss, couldn't be taken back with another click and was too careful with photos that are really dark or flat.
**Decision**: Four buttons above the sliders: **Auto** (`A`), **Brightness** (`⌥B`), **Contrast** (`⌥C`) and **Color** (`⌥O`). Auto is also above every open photo, without the panel.
- **Each is a switch.** It's lit while it's done, and another click takes only that back. One that has nothing to do is dim, and says so when it's clicked.
- **They only move sliders**, so everything can be seen and changed: exposure, shadows and highlights; contrast, whites and blacks; temperature, tint and vibrance. After one of these is changed by hand, the button is no longer lit, and a click sets it again.
- **Nothing is stored about it.** What a photo needs is worked out from its small version whenever it's opened, and compared with its sliders.
- What's fine is left alone, also if the user has changed it
- Changes too small to see aren't made, so a good photo isn't marked as edited for nothing
- Contrast depends on how bright the photo gets, so it follows when brightness goes on or off
- With several selected, they go to all of them. If even one still needs something, they improve, and only then does another click take it back.
- **How far it goes**: about half of the way to an ordinary brightness, because dark and light photos may be meant that way. Further, up to twice that, if nothing in the photo is bright, because then it got too little light. Contrast first looks for black and white, and then makes the middle steeper if most of the photo is still of a similar tone, unless that's a dark or a light one: it would only get darker or lighter. Color casts are only taken away in part, and green ones even less.

**Measured**: 3 ms to find out what a photo needs, in the background
**Alternatives Considered**:
- A model that was trained on retouched photos: a download, for somebody else's taste, and it can't say what it did
- One slider for how much of it: the sliders are there already
- A button next to each section of sliders: brightness and contrast are both in Light
**Consequences**:
- (+) A hundred photos of a dull day take one key
- (-) It doesn't know what's on a photo. Snow gets a bit darker, and a sunset may lose some of its red
- (-) In a small window, the tray, collages and the side by side view leave the bar above an edited photo. Their keys still work

## [Performance] One shader for screen, thumbnails and export

**Date**: 2026-12-29
**Status**: Decided, measured
**Context**: v1 had three renderers in 8-bit sRGB, and they disagreed.
**Decision**:
- One draw call does everything: resampling with crop and angle, light, curves, color, grain and vignette. It works in linear Display P3 with floating point.
- Everything that treats channels one by one is folded into a table of 1024 entries, and the color mixer into a table by hue. Any number of curves costs the same.
- Shadows, highlights and clarity need to know the brightness around a pixel. A guided filter works that out once per photo, at 384 px, without halos at edges.
- Edited thumbnails are made from the original's thumbnail, so they take under a millisecond and don't need the drive
**Measured**: 4032x2688 photo at 3024x1964 on an M4 Pro
- Changing everything on every frame: 1.2 ms, 99th percentile 1.5 ms. At 200%: 0.9 and 1.7 ms.
- Loading a photo onto the GPU: 9 ms, off the UI thread. A thumbnail: 0.4 ms. Full size: 7.4 ms.
- Decoding, off the UI thread: 45 ms for a 12 MP HEIC, 62 ms for a 12 MP JPEG, 102-234 ms for a 48 MP JPEG
**Alternatives Considered**: A chain of passes, one per tool. Easier to extend, but each pass reads and writes the whole picture.
**Consequences**:
- (+) What you see is what you export. A test compares them.
- (-) Sharpening and noise reduction need neighbouring pixels and will be a pass of their own
- (-) Pictures are still decoded to 8 bits, and RAW is edited from its embedded JPEG. Strong changes to dark areas can show steps.
- (-) The looks were converted by calculation. They need a check by eye.

## [Technical] The grid and an open photo share one surface

**Date**: 2026-12-29
**Status**: Decided. Drawing is measured; smoothness on a real screen isn't yet
**Context**: Opening a photo should feel like moving closer to it, not like changing pages.
**Decision**: One native view fills the window and GPUI draws its panels above it. The grid, the photo and the filmstrip are areas of its surface. A photo grows out of its place in the grid, and nothing is resized when that happens.
- Photos load as thumbnail, then as large as the window, then in full once you zoom past that. Neighbours load ahead.
- The previous photo stays until the next one has something to show, so there is never an empty frame
**Measured**: the whole window at 2880x1800, including GPUI and waiting for the GPU. Median and 99th percentile in ms: scrolling 2.3 and 3.3, opening photos 2.5 and 4.4, next photo 3.8 and 4.9, dragging a slider 2.2 and 2.7, zooming a photo 3.8 and 8.2.
**Alternatives Considered**: A second native view for the photo. Two surfaces can't be animated together.
**Consequences**:
- (+) The grid's renderer also draws the filmstrip
- (-) macOS lets a window be dragged by a native view, and sends nothing while the button is down. The whole view has to be covered by an element of GPUI's that takes the mouse. Without it, the strip of years only reacted when the button was let go.
- (-) Two early runs had one slow frame while going through photos, of 46 and 67 ms. In two later ones the slowest took 13 ms. The cause isn't known.

## [Feature] Scrolling zooms an open photo

**Date**: 2026-12-30
**Status**: Decided, working
**Context**: Zooming took a pinch, or a scroll with `⌘` held. Scrolling only moved the photo.
**Decision**: Scrolling up and down zooms at the mouse, also while editing. Sideways moves the photo, or goes to the next one if all of it is in view. `⇧` with it only moves, and so does dragging. *Since 2026-12-31, only while editing, unless the user prefers it: see the next decision.*
- A gesture keeps the direction it starts with, and so does the movement after the fingers are lifted. Hands are never quite straight, and a zoom shouldn't turn the page.
- While a photo is only partly in view, an overview in the corner has all of it, with a frame around what's seen. Dragging the frame or clicking somewhere goes there.
- The overview is drawn by the same shader, with the edit on it.
**Measured**: Zooming a photo with the overview takes 0.9 ms for each frame, and never more than 1.6 ms.
**Alternatives Considered**: Zooming by scrolling only while editing. The same movement would do two things to the same photo.

## [Feature] Scrolling goes through open photos

**Date**: 2026-12-31
**Status**: Decided, working
**Context**: The user wants to scroll through photos while one is open. Up and down zoomed there, and a swipe only went to the next one.
**Decision**: While a photo is looked at, scrolling up and down goes through photos, one for each 60 points, and goes on after the fingers are lifted. While editing or comparing, it zooms.
- A strip of photos is below every open photo, not only while editing. Scrolling over it goes twice as fast. `V` hides it (`S` at first), which leaves more room for the photo.
- A photo that's zoomed in moves instead of leaving. `⌘` with scrolling zooms anywhere, and so does pinching.
- Each notch of a wheel is at least one photo, because slow ones only report a tenth of a line.
- **Beside the photo**, scrolling any way goes through photos, also while editing, since 2027-01-01. The next photo can have another shape, so what a scroll does stays the same until the mouse moves. The user asked for zooming over the photo and the gallery everywhere else.
- The strip's photos come once the open one has come to rest, because the grid draws them and is still fading before that.
- "Scroll through open photos" is a setting. Whether to zoom or go on is a matter of taste, and both were asked for.
**Measured**: With the strip, going to the next photo takes 0.8 ms for each frame without a screen, and never more than 1.5 ms.
**Alternatives Considered**:
- Only the strip, with zooming everywhere else: people scroll where they look, which is the photo
- Going on with a long swipe sideways: a flick would often go past two or three
**Consequences**:
- (-) Over the photo, the same movement does different things while editing and while looking
- (-) After closing a photo, the grid loads its thumbnails again, which takes less time than it needs to fade in

## [Feature] Videos are photos that move

**Date**: 2026-12-31
**Status**: Decided, working for files on disks and drives, and for made-up cloud libraries. Real accounts haven't been tried, and neither have speakers, because tests stay silent
**Context**: Videos were skipped without a word, so a folder showed only half of a trip. The moving half of a Live Photo was left behind when its photo went to the Trash.
**Decision**: A video is listed between the photos of its time, with its length on it. It can be marked, put in albums, searched for ("videos", or "videos 2025") and moved to the Trash like any photo. **Videos** in the sidebar has only those. Open, it shows a button that plays it, and so does `Space`.

- **One picture stands for it**, from a second after its start: many begin black or shaken. Thumbnails and collages show that one.
- **It doesn't play by itself**. Going through photos with the arrows would be a noisy affair.
- **Controls** are a pause, a slider and sound. They leave after two seconds without the mouse. `⌥←` and `⌥→` go 5 seconds back and on, `M` turns sound off for all videos until Pica quits.
- **When it was filmed** is what the clock showed there, as for photos. iPhones note that. Most others only note the world's time, so a date in the file's name wins over it, and otherwise it's this Mac's time zone.
- **Clean Up only points at extra copies of videos**, which take the most room, and stacks leave them out. One picture doesn't say whether a video is any good.
- **Live Photos are one photo**. Both halves carry the same mark, or have the same name next to each other. The moving half isn't listed, but goes to the Trash with the photo and comes back with it. It stays if another copy of the photo needs it. `L`, or a click on **Live** in the corner, has it move once. That works for what iPhones make, for photos of Pixels and Galaxies that have the movie in the same file, and in both cloud libraries. What was done to the photo is done to its moving part as well: it's the same shader, and edits that need to see all of a picture first take the photo's word for it.
- **No edits yet**. The buttons are dimmed, and a batch leaves videos out. Exporting one copies the file.
- **In Amazon Photos and Google Photos**, the service makes the picture that stands for a video, and says how long it is. Playing it gets the original first, into a folder that's emptied when Pica starts. A line shows how much is there, and going on to another photo stops it. Up to 1 GB of them stay until Pica quits, so that going back to one is quick, but nothing that's hidden.

**How it plays**: macOS decodes it, and the GPU reads the picture right where the decoder left it. It's drawn by the same shader as any photo, so zooming, the strip and everything around it stay as they are. Converting its colors takes up to 6 ms for a 4K video, so a thread of its own does that and hands the picture over. The UI thread only says for each frame that it would like one.

**Measured**: while a 4K video plays, half of all frames take 3.8 ms and 95% at most 6.5 ms. Before pictures had their own thread, 95% took up to 13 ms, and 42% were late. Removing a copy by the CPU alone didn't change that.

**Alternatives Considered**:
- A layer of Core Animation above the window, as other apps have: smooth without any work, but it can't be zoomed with the photo, covers the controls, and can't be seen by tests
- GPUI's own element for video: only takes the decoder's format, and is drawn apart from the photo it replaces
- The smaller versions of videos that the services make for their own players: they'd start sooner, but how to ask for them isn't known here
- FFmpeg: plays more kinds of files, but is large, and a lot of work to keep safe

**Consequences**:
- (+) Folders and cloud libraries are complete. After an update, videos in the library's folders appear with the next scan. Amazon's list had them all along, and Google's is asked for once more from the start
- (-) What the system can't play isn't listed, such as MKV. On Windows, that's less, see [Videos on Windows](#technical-videos-on-windows)
- (-) Pictures are at most 2560 points long, or as large as the window
- (-) A long video in the cloud takes a while to start. Playing it while it comes would need a go at how each service gives out parts of a file
- (-) Live Photos are stills in a slideshow
- (-) Whether a photo is a Live Photo is only known once it's open. Saying so in the grid would mean looking at each file, or a new column for each library

## [Feature] Culling from the keyboard

**Date**: 2026-12-29
**Status**: Decided, working
**Context**: Going through hundreds of photos has to be fast, and similar shots are the hard part.
**Decision**:
- `P` picks, `X` rejects, `U` takes that back, `1`-`5` give stars. With one photo, picking or rejecting goes on to the next, because that ends looking at it. Stars don't.
- The same keys with option show only photos like that. A photo that no longer fits leaves, and the next one takes its place. Undo brings it back and goes there. With shift as well, it's what Pica would pick or reject.
- `C` puts photos beside each other and zooms them together. With one photo selected, it finds the similar shots around it by itself. Rejecting one lets the others grow, until the best is left.
- Marks are one byte per photo in memory that can be read without a lock, and a table in the catalog
- Rejecting only marks a photo. See the next decision for what can happen to it then.
**How similar shots are found**: Each thumbnail is reduced to 32x32 pixels and compared at small offsets, going outward from the photo while shots are less than a minute apart. In 434 real photos, that connects 80% of those taken within two seconds of each other, and 0.7% of those from different days. A search takes well under 0.1 s and stores nothing.
**Alternatives Considered**:
- Perceptual hashes: smaller, but a moving camera or subject changes them too much
- Collapsing bursts into stacks in the grid: done since then, see below
**Consequences**:
- (+) Everything can be undone, in the same history as edits
- (-) Pressing `P` in the grid moves the selection, which isn't what every other app does

## [Feature] Rejected photos can go to the Trash

**Date**: 2026-12-29
**Status**: Decided, working
**Context**: Rejecting a photo should stay harmless, but there has to be a way to get rid of the rejects.
**Decision**: Nothing moves by itself. "Move Rejected to Trash" (`⌘⇧⌫`) shows what's rejected in the open source, says how many files and how much space that is, and asks. `⌘Z` puts the files back.
- Exactly the files that were asked about go. One that changed or isn't rejected any more since then stays.
- Only copies inside the open source go, or inside kept folders when the library is open. The question says when a photo has another copy, or isn't on a drive that's plugged in.
- A file that can't go to the Trash stays where it is. There is no code that deletes a photo.
- Putting a file back never replaces another one
- This never touches cloud libraries. They have a trash of their own (`⌫`)
- The photo stays in the catalog with its edits and marks, because it's marked. If the file ever comes back, so do they.
**Alternatives Considered**:
- Moving rejects right away, or when a source is closed: too easy to do without noticing
- A Trash of its own inside Pica: the Mac has one, and drives have theirs
**Consequences**:
- (+) `crates/pica-library/src/trash.rs` is the only place that moves originals, so it's the only one to check
- (-) Undo works until Pica quits. After that, files have to be taken out of the Trash in Finder.
- (-) Thumbnails of photos in the Trash are kept, about 60 KB each
- The clip that belongs to a Live Photo goes with it, since 2026-12-31

## [Feature] Settings are for taste only

**Date**: 2026-12-29
**Status**: Decided, working
**Context**: v1 had settings for thumbnail storage and worker counts. Those are the app's job. How it feels to use is the user's.
**Decision**: `⌘,` opens one small pane of switches. They apply right away, and there's nothing to confirm.
- **Open photos ready to edit**: opening a photo from the grid brings the adjustments along. Escape then goes back to the grid in one step instead of two. Comparing photos doesn't bring them, because it needs the room.
- **Show all looks together**: every kind in one list. The amount moves above them and stays there, so looks don't move under the mouse.
- **Unfold every section**: all sections of the panel are unfolded at launch. Each can still be folded.
- **Stack similar shots**: see below. The only one that's on at first. Under it is how long a stack may last.

Choices are kept by name in the catalog's `setting` table, and in memory for the UI thread.
**Alternatives Considered**: macOS preferences. A library could then behave differently on another Mac, and tests would change the user's own.
**Consequences**: (-) With all looks shown, the sliders start below the edge of a small window until the Look section is folded

## [Feature] The gallery shows whole photos

**Date**: 2026-12-29
**Status**: Decided, measured
**Context**: Squares are good for finding a photo, but cut off most of a panorama. Google Photos shows whole photos in rows that fill the width.
**Decision**: `V` goes from the grid to the gallery to the events and back. The gallery is another way for the same renderer to arrange the same list, so scrolling, zooming, selecting and marking work the same.
- Rows are about as high as the zoom says, and never less than 0.7 or more than 1.45 times that. Where they break is worked out for a whole event at once, so that no row sticks out. A panorama that's too wide for that gets a lower row of its own.
- Each event has a heading. A click selects its photos, two open it.
- When photos get smaller than 76 points, the gallery turns into squares. Below that, shapes only look untidy.
- A sharp thumbnail is cut into square pieces, which go where the squares go. Until it's loaded, the square one is shown and mirrored at its edges.
- Headings, captions and counts are drawn by the grid in the same frame as the photos. As GPUI elements above it, they could lag behind by a frame while scrolling.
**Measured**: Arranging a million photos takes 2-5 ms on the UI thread. That's once per list and zoom step.
**Alternatives Considered**:
- Masonry columns: photos of one moment end up far apart, and there's no reading order for the arrow keys and for culling
- Breaking rows one after another, as most galleries do: leaves uneven rows
- Tiles that aren't square: more on disk for every photo, and the ring of textures only works with one shape
**Consequences**:
- (+) Changing the arrangement keeps the photo in the middle where it is, with a cross-fade
- (-) The mirrored edges can be seen for a moment after a jump

## [Feature] A timeline that works like a map

**Date**: 2026-12-31
**Status**: Decided, working. How scrolling and throwing it feel under a real hand hasn't been tried, because tests stay hidden
**Context**: The grid is dense, and says little about when things happened. A quiet year and one with four trips look the same. Photos should be laid out along time, with more of them the closer one looks, and those below the mouse should come forward.
**Decision**: `V` has a fourth arrangement. Time goes from one side to the other, and the photos of a month, a week or an hour are piled up on it, so busy times stand out like towers.

- **Piles**: each is one step of the calendar, from 20 years down to a second. The step is the finest one whose piles are wide enough, so zooming splits piles instead of shrinking photos. That's 46 points when years are in view, and up to 120 when it's an hour, so photos get larger on the way. If piles have more photos than they could show then, it's only half as much.
- **Height**: grows with the square root of the number of photos. A trip with 500 then doesn't turn everything else into a single row. Piles that can't show all of their photos say how many there are.
- **The best are shown**, and the very best are on the ground: picks and stars first, then edits, event covers, looks, and how many similar shots there are. Notes and blurry ones come last. Going closer only ever adds photos, and none of them pass each other on the way.
- **Zooming holds on to a photo**: the one below the mouse, or for keys the selected one. A pile can be a year wide, so zooming at the exact spot of the mouse would lose it.
- **The lens**: once everything is at rest, the photo below the mouse grows to 190 points and its whole shape, and says when and where it was taken. The others make room, and dates bend along. It stays still while the mouse moves within that photo.
- **Names of events** are below the dates, the largest first, as long as there's room. A click on one, or on the number of a pile, goes there. The strip at the bottom shows all the time there is and can be dragged. Where there's nothing, it says what comes before and after.
- **Strays**: a few photos from long before or after all others would take most of the room. In a real library, one in two thousand is from years before the others, and those would get nearly half of it. Some cameras also have no clock. If at most one in a thousand is like that, and leaving them out saves a fifth of the time, they're a button beside the strip. Going to one of them in any way brings them back.
- **One renderer**: the same shader, tiles, sharp pictures and text as the grid. Only here can photos from anywhere in the list be next to each other, so tiles have places that are given out, instead of a photo's place in the list.

**Measured**: 1,048,576 photos at 3024x1964 on an M4 Pro. In all 14 scenarios most frames take at most 1.4 ms, the 99th percentile is at or below 3.3 ms and the worst frame took 4.6 ms. That includes zooming from years to seconds, jumping somewhere else in every frame, and an import. Everything on screen is sharp 10-41 ms after a jump.

**Alternatives Considered**:
- A single row of photos: a day with 200 photos and a year with none have the same look, or most of the screen stays empty
- Equal heights, which is the grid again, turned on its side
- A lens that follows the exact spot of the mouse, and one that fades quickly. With the first, the photo slid out from below the mouse. With the second, those that made room shrank to two thirds and left holes
- Photos in a pile by time: they'd have to change places all the time while zooming

**Consequences**:
- (+) Trips, gaps and busy years can be seen at once, and any day in ten years is three scrolls away
- (-) Within a pile, photos aren't in the order they were taken until it's close enough
- (-) A trip with an unusual number of photos isn't as high as it should be next to others, because the highest piles all end where the room does

## [Feature] A timeline without gaps

**Date**: 2026-12-31
**Status**: Decided, working
**Context**: Most of the time, nobody takes photos. A timeline that's true to time is mostly empty, and trips are small towers far from each other.
**Decision**: `Y`, or a click on "With gaps" in the toolbar, leaves out the time between photos. Only parts of time with photos have a pile, all of them are equally wide, and what's in between moves them apart a bit: a fifth of a pile each time the gap is twice as long, up to a whole one. The height still says how many photos there are. Pica remembers it.

- **Everything else stays**: steps, sizes, zooming, the lens and the dates are the same. The same photo stays in the middle, and all others move to their new places.
- **All of it in view** shows as much as there's room for: three days in six years are fifteen photos in their hours, instead of three piles.
- **The strip at the bottom stays true to time**, and so says where the gaps are. The line below the piles is broken there, too.
- **Strays** take no more room than any other photo, so they're always there.

**Measured**: 262,144 photos at 3024x1964. 1.6 ms at the 99th percentile and 3.1 ms at worst while zooming from everything to seconds and back, about the same as with gaps.
**Alternatives Considered**:
- Time that's stretched by how many photos there are: piles would then all be equally high, and a busy day looks like a quiet month
- Piles with the same number of photos: that's the grid again, and they'd begin and end at odd times
- Making it the usual way: when things happened is what a timeline is for

**Consequences**:
- (+) There's never an empty screen
- (-) When a step gives way to the next, piles from a quiet time stay one while those of a busy one become several. So the rest moves aside, which takes a fifth of a second

## [Feature] Everything goes the same way round

**Date**: 2026-12-31
**Status**: Decided, working
**Context**: The timeline had the oldest photos on the left, while every other list began with the newest. Going from the grid to the timeline turned everything around, and the newest photos were at the far end.
**Decision**: There is one order, for the grid, gallery, events, albums and timeline. The first photo of the list is at the top, or on the left of the timeline. It begins with the newest. `O`, or a click on "Newest first" in the toolbar, turns all of it around, and Pica remembers that.

- What was found, Clean Up, people and places keep their own order: the best match or the most photos first.
- Slideshows still tell each event from beginning to end. Only the order of the events changes.
- An event has the same picture and name either way.

**Alternatives Considered**:
- Turning around only the timeline: the arrow keys and the place on screen would then go against the grid
- Sorting by name, size or rating as well: nothing asked for it, and filters already show the best

**Consequences**:
- (+) Changing the arrangement keeps the direction
- (-) The other way than most drawings of time, until it's turned around

## [Fix] A photo comes back from the Trash, or nothing does

**Date**: 2026-12-31
**Status**: Decided, working
**Context**: A test failed about once in 20 runs. If two programs move files with the same name to the Trash at the same moment, macOS can say the wrong name for one of them. Putting it back then failed, or brought back the other file.
**Decision**: Pica keeps the file open while it moves, and checks that what's in the Trash is that file. If it isn't, the open file tells where it went. Before anything is put back, its size and date have to be those of the photo.
**Consequences**:
- (+) `⌘Z` can't bring back somebody else's file
- (-) If macOS refuses to move one of two such files, it stays where it is, and has to be moved again

## [Feature] A photo comes forward by itself

**Date**: 2026-12-31
**Status**: Decided, working
**Context**: With the lens, everything around the mouse moves while it goes over the timeline. That can be too much.
**Decision**: "Bend the timeline around the mouse" in the settings can be turned off. The photo below the mouse then springs out of its pile to 240 points, in its whole shape, and nothing else moves. After a third of a second, up to four photos from the same ten minutes look out from behind it: later ones on one side, earlier ones on the other, in the direction of the timeline.

- Going from one photo to the next, both are there for a moment. The new one is in front.
- Photos that come forward stay in their pile as well, so there are no holes.
- The lens stays the usual way. It hides nothing, while this covers what's next to the photo.

**Measured**: 262,144 photos. 0.4 ms per frame and 2.0 ms the worst while the mouse goes across, about the same as with the lens.
**Alternatives Considered**:
- Photos of the same stack behind it: most photos have no stack, and those that do look alike
- Turning them like cards in a hand: harder to see what's on them

## [Feature] From a photo to everywhere it is

**Date**: 2026-12-31, the choice of view on 2027-01-01
**Status**: Decided, working
**Context**: Photos turn up in a search, an album or a suggestion, or on the map. The next question is often what was around them.
**Decision**: Next to the name of a photo, there are links to the cloud library, folder and albums that it's in. A click shows it there, selected in the middle of its surroundings. `J`, "Show In…" or a click with the right button lists every place, also all photos, its event, people, places, things, and Finder, for a number, the arrow keys or a click.

- The links are below the photos, above an open one and on its card. The bars have room for three, and then the number of others, which opens the list.
- **There's a way back**: `Esc` leads from there to where the user came from, such as what a search has found, with the same photo selected. That works for one after the other, until they go somewhere else.

- **The list also has the views**: grid, gallery, events, timeline and map, as at the top of the window. `V`, `←` `→` or a click chooses one, and then a place is shown like that. Among events, it's the one with the photo that's selected.
- From the map or the timeline, it begins with the grid or the gallery, whichever was there before. Somebody who wants to see the album of a photo on the map would only get another map otherwise. That goes for the links, too. What's on the map is in the list then, as it's going to look different.
- Going back also brings back the view. The map is where it was left.
- An open event stays open when another view is chosen, as albums do. It used to be left for all photos.
- What's selected on the map is in sight in the next view. That used to be whatever was closest to the middle of the map.

- A folder shows what's right in it, as a list of its own. Opening it as a source would add one to the sidebar each time.
- Other versions of the photo count as well: if only a smaller one is in an album, that's the one shown there.
- What's hidden or in the trash of a service is found there, not among its photos.
- The place that's on screen already isn't offered, and a filter that would hide the photo is turned off.

**Alternatives Considered**:
- Links only on the card, or only the list: the card is closed most of the time, and nobody presses a key that they don't know. In use, a photo from a search had no visible way to its album
- A list of everything visited, as in a web browser, with keys for back and forward: albums and events have a way out already, and two of them would lead to different places
- Opening the photo on the website of its service: another program, where nothing of Pica works
- A place for each view in the list, such as "Album, as a gallery": five times as many, and most of them never wanted
- Keeping the view, and leaving it to `V` afterwards: that's how it was, and nobody finds it

**Consequences**:
- (+) Works the same for photos from everywhere
- (-) Google tells what's in an album only once somebody opens it, so new albums can be missing until then

## [Feature] Hidden photos stay hidden

**Date**: 2026-12-31
**Status**: Decided. What macOS and Windows ask hasn't been tried, because tests stay hidden: they use an answer of their own. On GitHub's Linux, a test types a password
**Context**: What's hidden in Amazon Photos or archived in Google Photos was one click away, with a count beside it, and showed in albums, too.
**Decision**: Nothing says that there are hidden photos until "Offer hidden photos" is turned on in the settings. Then there's a row in the sidebar that says "Locked". A click on it, or `⇧H`, has macOS ask who is there: Touch ID, a watch, or the password of the Mac. On Windows, Windows Hello asks for a face, a finger or a PIN. Where that isn't set up, Pica says where to do so, and they stay locked. On Linux, it's [polkit](#technical-hidden-photos-on-linux).

- They're locked again a minute after somebody last looked at them, after three minutes in which nobody touches the computer, when that setting is turned off, and when Pica quits. A slideshow of them isn't interrupted.
- As long as they're locked, neither the info panel nor "Show In" mentions them.
- They're not in albums, people, places and things either, whether they're locked or not. A copy on a drive that isn't hidden still is.
- Hiding photos with `H` works as before.

**Alternatives Considered**:
- A password of Pica's own: one more to remember, and to store well. macOS has all of that already
- The password of Windows where Windows Hello isn't set up: Pica would have to take it and check it itself, and it learns no passwords
- Blurring them until a click: tells everyone that they're there
- Encrypting their thumbnails: those are in the same place as all others, in a folder that only the user can read. Someone who can read that can open the cloud library as well

**Consequences**:
- (+) Nobody comes across them by accident, also with someone looking over the shoulder
- (-) The photos of an album can be fewer than the service says

## [Feature] Events are found, not made

**Date**: 2026-12-29
**Status**: Decided. Tested with made-up trips and on a library where no photo has a location
**Context**: What happened is the natural way to remember photos, but nobody wants to sort them into albums.
**Decision**: Pica splits the timeline by when and where photos were taken. The events view shows one photo of each, with its name and days.
- A pause of 5 hours starts something new, and so does one of 3 hours over night
- Home is the town with photos on the most days of a year. What was taken more than 80 km away from it becomes one trip, unless there are more than 3.5 days between photos.
- Without locations, 3 to 30 days in a row with at least 20 photos each belong together
- Fewer than 8 photos aren't an event. They are collected by month.
- A trip is named after its town, region or country. Anything else gets the name of its folder, if that holds most of it and not much else. The rest are called by their date.
- Its picture is the best photo by picks and stars, or else the largest stack, or else the one in the middle
- Nothing is stored. Events are worked out with every new list, so the rules can change at any time.
**Places** come from GeoNames: 3 MB with every town of more than 1,000 people, built into the app. Locations never leave the Mac.
**Alternatives Considered**:
- Apple's geocoder: more exact, but sends every location to Apple and takes one at a time
- Clustering with a model that's fitted to the library: a photo added today could split an event from years ago
**Consequences**:
- (+) Works right away for folders that are only looked at
- (-) They can't be named, merged or split by hand yet
- (-) Photos in the cloud only have a location if the service tells

## [Feature] A map of its own

**Date**: 2026-12-31
**Status**: Decided, working
**Context**: Most photos from phones say where they were taken. A map is the quickest way to "that place in the hills, whenever that was".
**Decision**: The map is a fifth way to look at whatever is shown: the library, an album, an event, what was found. It's drawn by Pica from data that comes with it.

- **Nobody is asked.** Maps from a service come in tiles, and asking for those tells it where the user has been. Outlines, borders, lakes, cities and main roads are from Natural Earth, which is in the public domain; towns are those that already name events. That's 2.4 MB in the app, for the whole world. There are no streets: `⇧M` opens the place of a photo in Apple's Maps for that, because the user asked.
- **One photo stands for its neighborhood.** Photos closer than a tile's width are shown as the best of them, by the same measure as on the timeline, with their number. Going closer has them fall apart, going away joins them, and what's below the mouse grows and says where that is, how many photos there are and from when.
- **All levels are made at once**, on another thread: 27 steps from close by to far away. At each, whatever gets too close to something with more photos joins it. So a frame only looks up what's in view.
- A click selects all photos of a place, for stars, albums or a slideshow. Two clicks open them as a list of their own that's called after the town, and one step back leads to the map as it was. A single photo opens at once.
- Going closer aims at the photo below the mouse, not at the point: its tile covers far more than its place.
- The world goes around. It's shown from the middle of what's there, so a trip across the Pacific stays in one piece.
- It says how many photos aren't on it, because they don't say where they were taken. If another version of a photo knows, that counts. If none does, photos from around the same time may: see "Photos from a camera are where the phone was".
- **Show In…** has the map in its list.

**Drawing it**: outlines are cut into triangles once, by another thread, in four levels of detail; each frame draws those near what's in view. Positions are too fine for the numbers GPUs use, so the middle of the view is sent in two parts. Edges of areas are covered by thin, smooth lines, which costs less than drawing everything four times.
**Measured**: 0.4 to 0.7 ms per frame with 262,144 photos at 3024 x 1964, 2.4 ms the worst, also while photos are being added. It's there 0.4 s after it's opened for the first time.

**Alternatives Considered**:
- Tiles from Apple, Google or OpenStreetMap: streets, but every look at the map tells them where the photos are from
- Apple's MapKit view inside the window: the same, and it's another renderer that doesn't mix with ours
- Clusters by squares of a grid: quick, but photos of one place are split wherever a line happens to go through

**Consequences**:
- (+) Works on a plane
- (-) Close up, there's little to see but towns and main roads
- (-) Where a photo was taken can't be changed yet. That would be an edit that has to go into exports and to the services, too

## [Feature] Similar shots become stacks

**Date**: 2026-12-29
**Status**: Decided, working
**Context**: Bursts and retries fill the grid with the same picture.
**Decision**: Shots that are alike and were taken right after each other appear as one photo with a number. That's on by default; `⇧S` turns it off.
- They are found the way `C` finds similar shots. How alike two photos are is saved, so each pair is compared once.
- The best one is on top: picks before the rest, then stars, then edited ones. Of several that are as good, it's the last.
- `S` or a click on the number unfolds a stack. `C` compares all of it.
- An open photo says so as well, since 2026-12-31: see "Stacks can be seen and unfolded while editing".
- From its first shot to its last, a stack takes no longer than the setting says: 5 seconds for bursts only, 30 seconds, 2 minutes at first, or 10 minutes. A longer row of similar shots is cut at its longest pause, over and over, until every part is short enough. Changing the setting compares nothing again.
- What's done to a folded stack is done to the photo on top. Selecting everything and rejecting it can't touch a photo that isn't shown.
- After rejecting the one on top, the next best takes its place and is selected. Only after the last does `X` go on to another photo.
**Measured**: The first time, it takes 1.2 s per 1,000 photos that have others within a minute of them, in the background. Those that are alone cost nothing.
**Alternatives Considered**: Stacks made by hand. They could come later, on top of these.
**Consequences**:
- (+) A burst can be culled without leaving the grid
- (-) The number of photos in the grid is smaller than the count in the toolbar

## [Feature] Stacks can be seen and unfolded while editing

**Date**: 2026-12-31
**Status**: Decided, working
**Context**: The user couldn't see while editing which photos are stacks. The strip had no numbers, an unfolded stack was only marked on its first photo, and `S` hid the strip instead of unfolding.
**Decision**: Stacks look and work the same wherever photos are.
- The strip has the grid's numbers, and a click on one unfolds or folds that stack. It also got the lengths of videos.
- A blue line is above all shots of an unfolded stack in the grid, so it's clear where it ends. Each of them can fold it. *In the strip, they're above each other since 2027-01-01: see the next decision.*
- An open photo that has similar shots says how many in its corner, with **Unfold** or **Fold**. That also works without the strip.
- `S` and `⇧S` do the same as in the grid. The strip is shown or hidden with `V` now, which changes the view in the grid as well.
- Folding while one of the others is open goes to the best of them, which is what stands for the stack.
**Measured**: With 262,144 photos, the grid takes as long for a frame as before: 4.0 ms at the 99th percentile while flicking through medium squares, and 6.9 ms while jumping through the whole library with every frame.
**Alternatives Considered**:
- Another key for stacks in an open photo: the same thing would have two keys, and one key two meanings.
- A button in the toolbar: it's full, and far from the photos it's about.
- A frame around all shots: too close to what says that they're selected.
**Consequences**:
- (+) No need to leave editing to get at the other shots
- (-) Who was used to `S` for the strip unfolds a stack now. Without similar shots, it says so instead

## [Feature] An unfolded stack rises from the strip

**Date**: 2027-01-01
**Status**: Decided, working
**Context**: Unfolding a stack while a photo is open pushed the others in the strip aside. A long stack filled all of it. The user asked for its shots to go up instead.
**Decision**: In the strip, a stack always takes the place of one photo. While one of its shots is open and it's unfolded, the others are above it, over the lower part of the photo.
- The first shot stays in the strip, with the blue number. The next ones go up from there, with the blue line beside them.
- Left and right go through all of them as before, and up and down only through the stack. A click opens a shot, and scrolling over them goes on like over the strip.
- They cover no more than half of the photo's height. If there are more, the open one stays in the middle of them, and a bit of the next one shows that it goes on.
- Other unfolded stacks look like folded ones until one of their shots is open. A click on their number opens them and lets them rise.
- They make way while photos are compared or cropped.
**Alternatives Considered**:
- All unfolded stacks at once: after unfolding many in the grid, they would hide most of the photo.
- Room for them below the photo: it would get smaller and larger again on the way through the library.
**Consequences**:
- (+) The strip stays the same when a stack is unfolded, and shows as many other photos as before
- (-) The shots cover a part of the photo. `S` folds them

## [Feature] Clean Up points at what could go

**Date**: 2026-12-30
**Status**: Decided, working. Checked by counts on a real library and on pictures of test photos
**Context**: A large library is full of duplicates, near misses and old screenshots, and nobody wants to look for them.
**Decision**: `⇧X` goes through what's on screen and has five lists. Pica only suggests: what could go gets an orange mark, and nothing is rejected, moved or changed until the user says so. What was kept with `K` is never suggested again.

| List | What's in it | What stays |
|---|---|---|
| Copies | The same bytes twice on one drive | The one in the better folder: not "Backup", "Copy" or "Downloads" |
| Duplicates | The same picture in another size or quality | The largest |
| Similar | Shots of a stack that show the same thing | The best, and every shot with something else on it |
| Blurry | Out of focus, shaken, black or white | - |
| Screenshots | Screens, receipts and the like, by year | - |

- **Never suggested**: photos with a pick, stars, an edit, a favorite in the cloud or a place in an album, and what the user has kept
- **A larger picture never goes for a smaller one**, whatever the user likes about the smaller one. Then both stay.
- **In another place, a duplicate is a backup.** Only what's in the same place twice counts.
- **What only looks the same isn't a duplicate**: another moment by the camera's clock (time zones aside), the next number of a series, the RAW next to its JPEG, another page of the same app. Dates in file names count too: a few seconds apart are two shots, a day apart is the same picture saved again.
- **Copies are the only files that go without being rejected**, because the photo stays. They go to the Trash after a question, and each is compared byte by byte with the one that stays right before that.
- **One group after another**: `⇧X` selects the next group, and rejects what's marked in it when pressed again. `P`, `X`, `K` and `C` work on single photos. `⌘⇧X` rejects everything in the list. Anywhere else, it shows Auto Rejects. `⌘Z` undoes each.
- The list doesn't change while something on it is selected. An answer that's older than the user's last decision is thrown away.

**How a photo is judged**: Apple's Vision says how good it looks, how people came out, whether it's a note and what's on it. Pica measures sharpness itself, as the finest detail in the sharpest part, so a blurred background does no harm. All of it comes from the preview, runs on this Mac on three threads, and is kept as about 100 bytes of numbers. Who is on a photo isn't one of them.
**How duplicates are found**: a hash of 64 bits from the brightness of the thumbnail. Two of the same picture differ in 6 at most, so one of four parts of 16 bits differs in one at most. Looking those up finds all candidates without comparing everything with everything. Then the two thumbnails are compared closely.
**Photos nobody has looked at**: those in the cloud have no preview until they've been on screen. Pica fetches up to 500 by itself. For more, it says how many are left and asks, and offers to begin with those that have a likely duplicate by date and shape.
**Measured**: a real library of more than 200,000 photos. Looking at those with a preview took 79 s, once, at about 100 a second. After that, everything is worked out again in 0.24 s.
**Alternatives Considered**:
- Rejecting by itself what's certain: a suggestion that's wrong once costs more trust than a key costs time
- One score from 0 to 100 for each photo: says nothing about why
- Vision's own number for blur: it doesn't have one, and its score for looks likes a soft photo of a nice view
- Comparing what's in different places: every photo with a backup would be a duplicate
**Consequences**:
- (+) Rejects still go to the Trash the same way as before
- (-) What Vision calls good is general taste. Of similar shots, it's right about sharp faces and light, not about which smile matters.
- (-) Closed eyes only count as part of how well a face came out

## [Feature] What could go says why

**Date**: 2026-12-31
**Status**: Decided, working. Checked on pictures of test photos
**Context**: The user couldn't tell why a photo was suggested. The list's name said it in general, and so did a grey line at the bottom, until something was selected. The photos themselves only had an orange mark, and those in Blurry and Screenshots not even that. Nothing said why one of two duplicates was the one to keep, and an open photo said nothing at all.
**Decision**: The reason is on every photo, in the grid and on an open one.
- In the grid, it's the one that counted most, in a word or two: Smaller, Less sharp, Too dark, Screenshot, Extra copy. What stays says so and why, such as "Stays · largest". Headings of duplicates begin with "Same picture twice".
- An open photo has all of them in a sentence, and the name of the one it was compared with: "Same picture as IMG_1.jpg, but smaller: 0.5 MP instead of 12.2 MP". `C`, or a click on that, shows them next to each other, each with its reason.
- **A reason is what decided, and nothing else.** The library notes it while it compares, as `Why`, so it can't say something else than what was done. Of duplicates, that's the first difference in the order of what makes one worth more. Of similar shots, it's each part of the score that is clearly lower, the largest first, or what the user thinks of the other one. If there's no difference, it says that one is enough.
- Pica can't tell shaken from out of focus, or why Vision rates a photo lower, so it doesn't pretend to.
- `C` on an open photo took similar ones from around the same time there, too. A duplicate that was saved later got compared with a photo that has nothing to do with it. Now it's always the group.

| Reason | What it's based on |
|---|---|
| Smaller, Smaller file | Pixels, or bytes if there are as many pixels |
| You like another | The other one is a pick, has stars or an edit, is a favorite in the cloud or in an album |
| One too many | Nothing that counts is different, or the other one is somewhere else, too |
| No camera data, Not HEIC | The other one has what a camera wrote into it, or is in a phone's own format |
| Looks worse, Faces worse | Vision's ratings of photos and of faces |
| Less sharp, Blurry | The finest detail in the sharpest part |
| Too dark, Empty | The brightest part is darker than 15%, or light and dark are closer than 12% |
| Screenshot, Note | Its name, or the size of a screen without a camera. Vision takes it for a page or a receipt |
| Extra copy | The same file again. It goes from a folder that's called like one for copies, or is further down |

**Measured**: With a reason on each of 262,144 photos, a frame takes as long as without: 3.3 ms at the 99th percentile while flicking through medium squares, and 3.4 ms in a gallery of small photos.
**Alternatives Considered**:
- The reason only while the mouse is on a photo: nobody would know that it's there
- A number for each photo: says nothing about why, and looks more exact than it is
- More lists, one for each reason: most photos have several
**Consequences**:
- (+) A suggestion that's wrong can be seen to be wrong
- (-) Photos narrower than 80 points have no room for words, and only the mark is left
- (-) A few more pixels are enough to stay, even if the smaller one is sharper. That was so before, but now it can be seen

## [Feature] Duplicates are looked for by their time first

**Date**: 2026-12-31
**Status**: Decided, working
**Context**: Clean Up began to look at every photo when it was opened for the first time. That keeps a Mac busy for a minute per 6,000 photos, although most duplicates give themselves away: a copy in another size or quality keeps the time that the camera wrote into it.
**Decision**: At first, only photos that a camera took in the same second, in the same shape and in the same place, are looked at and compared. The page says so, and **Look at Everything** (`L`) goes through all the others: copies that have lost their time, similar shots, blurry photos and notes.
- What has the same time is still compared picture by picture before it's called a duplicate. A clock that stands still, with more than 40 photos in a second, says nothing.
- Extra copies of the same file need no look at all, so they are there right away
- If no more than 500 photos are left, that takes seconds, and Pica goes on without a question. So this only matters the first time, or after a lot has been added.
- Everything found out is kept. After asking once, the rest of what's added is looked at in the background until Pica quits. It no longer goes on by itself the next time it's started.
- Previews from the cloud are fetched for those with the same time first, up to 500 without a question
- Suggested albums still look at everything, because they need to know which shots are good
**Alternatives Considered**: Hashes of all pictures first and Vision only for those that match. The hash alone is much faster, but still has to read every thumbnail, and finds little that the time doesn't.
**Consequences**:
- (+) Opening Clean Up costs next to nothing
- (-) Copies from chat apps, which have no time, are only found after asking

## [Feature] Albums are suggested, and Pica has its own

**Date**: 2026-12-30
**Status**: Decided, working
**Context**: Trips and special days deserve an album, but choosing 40 photos from 600 is what keeps one from making it.
**Decision**: `⇧B` shows albums there could be: trips, events with a name, busy days, and the best of each year. Each is narrowed down to its good shots already. `Tab` switches between those, one of each thing, and all of them, `B` saves it under any name, `⌫` says no for good.
- **What belongs together** comes from the events. One needs 40 photos, or 20 if it has a name or takes several days, and at least 12 good ones.
- **The best**: from the best to the worst, each keeps others of the same thing within 20 minutes out. A larger event gets more photos, about four times the square root, and never more than 80. Every day of a trip has its share, and so does every week of a year. What the user has picked or given stars always comes first. Rejected and blurry photos and notes are left out.
- **The best of a year** needs previews of most of its photos, and is left out if one trip makes up most of it. It would be the same album twice.
- It isn't suggested if half of it is in one album already
- There are 48 at most, the largest and those with a name first
- **Pica's own albums** need no cloud. They are in the catalog, can hold photos from anywhere, and stay out of every service. `B` offers them next to the albums of a cloud library.
  - An own album gets another name with `⇧N`, where it's open or selected on the page of albums. There, `⌫` removes it. Its photos stay where they are, and both can be undone.
  - A removed album only moves aside in the catalog, with its photos, until Pica starts again. So undoing brings back the same album, whatever happened to its photos meanwhile, and older steps that are about it still fit.

**Measured**: ideas from more than 200,000 photos in 0.23 s
**Alternatives Considered**:
- Making the albums right away: the sidebar would fill up with what nobody asked for
- Grouping by what's on the photos, such as all beaches: that's what [things](#feature-pica-knows-whats-in-photos) are for
**Consequences**:
- (+) A saved album plays as a slideshow, like any other
- (-) In a library that's mostly in the cloud, choices are poor until previews are there. The page says how many are missing, and gets them if asked.
- (-) Albums of a cloud library can't be renamed or removed from Pica

## [Feature] Auto Picks

**Date**: 2026-12-31, as a filter since 2027-01-01
**Status**: Decided, working
**Context**: The user wants picks without going through every photo. Suggested albums already know which photos of an event are the best, but only for events that could be an album.
**Decision**: `⌘⇧P`, or Auto Picks in the sidebar or the toolbar, shows only the best of what's on screen: an album, an event, a folder, what another filter leaves, or the selected photos. Nothing is marked until **Pick These** or the same key again, and `⌘Z` takes all of it back at once.
- **How many**: about four times the square root, as in an album, but with no limit. "One of Each" has one of every thing instead, for keeping everything that isn't the same twice. `Tab` goes from one to the other.
- What the user has picked already always stays among them, and rejects never are. Rejecting one there brings up the next best of the same thing.
- A photo that stands for a stack is chosen from all shots of that stack, also if it's selected
- Other photos aren't rejected. Not being the best is no reason to go, and Auto Rejects is there for that.
- It looks at photos nobody has looked at yet, and fetches up to 500 previews, as Clean Up does. What's shown gets better until that's done, but never while something is selected.

**Alternatives Considered**:
- Picking right away: the user would have to look for what was marked, to check it
- A slider for how many: two numbers with a reason say more than any number between
**Consequences**:
- (-) What looks good is general taste, as in suggested albums. Stars and picks of the user's own count more.

## [Feature] What Pica thinks is a filter, and on the photos

**Date**: 2027-01-01
**Status**: Decided, working
**Context**: Auto Picks was a page of its own: a gallery, whatever view the user came from, without the timeline, the map or events. What could go was only in Clean Up. The user's own picks and rejects are filters that work everywhere, so these should be, too, and it should be enough to point at a photo to hear about it.
**Decision**: **Auto Picks** and **Auto Rejects** are next to Picks and Rejects in the toolbar, `⌥⇧P` and `⌥⇧X`. They go with every view, any list and the other filters, such as those for stars.
- **They follow every decision.** Picking, rejecting or keeping a photo counts at once, and Pica thinks again about the rest 0.3 s later, in the background. Until then, the list is what it was before, without what was decided.
- **Auto Rejects has what Clean Up suggests**, each photo with its reason: duplicates, the weaker of similar shots, blurry ones and screenshots. `K` keeps one for good. Extra copies aren't there, as only a file goes then, and not the photo. Clean Up stays for comparing what goes with what stays.
- **All at once**: `⌘⇧P` and `⌘⇧X` show them, and pressed again do it to all of them. What's shown has to be there first: nobody can agree to what they haven't seen.
- **A photo says it itself** when the mouse rests on it for 0.15 s, or when it's the one that's selected: "Pick · best of 5" in green or "Reject · less sharp" in orange, at its bottom. A click agrees, and **Keep** says no. A photo that's neither says nothing, so nothing comes up on most of them.
- For that, Pica only works with the 60 photos before and the 60 after, which it has at hand, so it's as fast in a large library as in a small one. It doesn't fetch anything.
- After a click has brought another photo under the mouse, it waits for 0.45 s. Otherwise, a second click would mean a photo that nobody has looked at.
- A setting turns the words on photos off. Nothing else about this has one.

**Measured**: what to pick and reject of a real library of more than 200,000 photos takes 1.1 s, on another thread (`library-bench review`)
**Alternatives Considered**:
- A badge on every photo that could be picked or rejected: most of a grid would have one, and the user's own marks would drown in them
- Doing it with the keys alone, such as `⏎` for "agree": it opens photos. `P` and `X` already do what the words say
- Keeping the page next to the filter: two ways to the same photos, and one of them without most views
**Consequences**:
- (+) Everything that works with a list works with these: slideshows, collages, exporting, the map
- (+) There's one answer to what could go, whether it's from Clean Up, a filter or the photo itself
- (-) With another filter, it's the best of what that leaves. Auto Picks of photos with three stars isn't the same as three stars among Auto Picks
- (-) The toolbar is full. In a small window, the zoom, the count, the stars, these two and the order leave it, in this order. Their keys still work

## [Feature] On This Day

**Date**: 2027-01-01
**Status**: Decided, working
**Context**: Most of a large library is never seen again, because nobody goes looking for it. Google Photos, Apple Photos and Facebook show what was there on the same day in other years.
**Decision**: **On This Day** is a page in the sidebar, next to the number of photos it has today. `⇧T` goes there, also from an open photo. It has what was taken on today's date in the years before, newest first, with how long ago that was, the date and the town above each year. Among events, each year is a card.

- **It's a list like any other**: it can be narrowed down to picks, turned around, played as a slideshow with `⌘↩`, or put through Auto Picks for the best of it. `Esc` leads back to where the user was.
- **Other days are one step away**: `Tab` and `⇧Tab`, or the buttons at the bottom, go to the closest day after and before that has something. A day to come shows what there will be to look back at.
- **It's about all photos**: the library, folders that are only looked at, and every cloud library. What's hidden or in the trash of a service isn't there.
- Today's own photos aren't either. They're what's new.
- The 29th of February is on the 28th in years without one. Otherwise it would come back once in four years.
- A photo that only has the date of its file isn't there. That's the day of a download.
- In the grid, it has rows like the gallery, as squares have no headings.
- From the map or the timeline, it opens as a list, and `Esc` brings them back.

**Alternatives Considered**:
- A card that comes up when Pica starts, or a notification: nobody asked at that moment. The number in the sidebar says enough
- Only a few photos of each year, chosen by Pica: it has to look at them for that, which takes a while for those in the cloud. The cards of events have one for each year, and Auto Picks does the rest when asked
- The week around the day as well, as some do when there's little: with the closest days next to it, nothing has to be mixed in

**Consequences**:
- (+) It takes a few milliseconds to find out what a day has, also in a large library, and that happens in the background (`library-bench days`). The list itself is made like every other
- (-) A camera whose clock was never set has all its photos on one day of the year

## [Feature] Pica knows what's in photos

**Date**: 2026-12-31
**Status**: Decided, working. Tried with the real models on test photos. Downloading them from inside the app has only been tested with a pretend server
**Context**: Most photos have no words at all. The user wants categories to browse and captions to search, both without doing anything for it.
**Decision**: Two models, both on this Mac. Neither is there at first: the page of things and the bottom of a search offer them, with their size, where they come from and what they do.

| | What it does | Model | Download | Time per photo |
|---|---|---|---|---|
| Things | Turns each photo into 768 numbers. Finds things, photos that fit words, and similar ones | SigLIP 2 (base, 224 px) | 690 MB | 25 ms |
| Captions | One sentence and five words | LFM3-VL-2B, 4 bits | 1.5 GB | 1.4-2.0 s |

- **Things** (`G`): 47 of them, from dogs to sunsets, as albums next to those of the clouds. All photos with a thumbnail are looked at once, the newest first, in the background.
- **A thing must fit a photo well, and at least 0.8 times as well as the best one does.** Without the second part, every landscape was a mountain and a forest, too.
- **Search** ends with a part "By what's in them": any words, the best photos first. Years, months and places in the same search narrow it down.
- **More Like This** (`N`) has what looks similar, at any time and place
- **Captions** are written for the photos somebody looks at, and for those selected when `D` is pressed. Nobody waits for a whole library at 2 s each. They're in the info card and in search.
- **Kept numbers**: 776 bytes per photo in one mapped file, `sight`. Things are worked out from those, so a better list of things needs no second look at any photo.
- **Hidden photos** aren't in any of it, the same as everywhere else

**The models** run in ONNX Runtime on the plain CPU (except for the one that makes [photos larger](#feature-photos-can-be-made-larger)), on four threads with little priority, and leave the memory after 90 s without work.
- They come from Hugging Face, at a fixed version, over HTTPS. Each file has to have the size and SHA-256 that Pica knows. A download that was cut off goes on where it stopped.
- The request says nothing about the user or their photos, and no photo ever leaves the Mac
- `PICA_MODELS` names a folder with models that are there already

**Measured** on an M4 Pro
- 1,048,576 photos: any search or similar photo takes 5 ms, the first one 44 ms. Finding all things takes 4 ms, and working them out again after an update 60 ms.
- Things on 2,000 labelled photos of COCO: 87% are right, and half of what's clearly visible is found. Without the 0.8, it's 85% and 53%.
- Words: asked for one photo of 500 by a caption of it, it comes first in 75% and among the first five in 95%. Of 2,500: 58% and 81%.
- Similar photos: 61% of the first ten show the same main thing. They're compared after taking away what all photos have in common, which 512 ordinary photos say.
- Reading words takes 0.7 s for the first search and 11 ms after that

**Alternatives Considered**:
- Core ML and the Neural Engine: 20-115 s to load, more than 1 GB of cache, and wrong numbers on the Neural Engine
- SigLIP 2 with 4 or 8 bits for photos: slower on a CPU, and the smallest gave wrong numbers
- Apple's Vision for categories: already there, but its 1,300 names know nothing about words in a search
- A caption for every photo, and only searching those: a week of work for 300,000 photos, and it only finds what the sentence happens to mention
- Numbers in SQLite: every search would read a million rows, where a mapped file only has to be compared
- An index for nearest neighbours: 5 ms need none

**Consequences**:
- (+) Works on photos in the cloud, too, once they have a thumbnail
- (+) Another model needs a few lines in `files.rs`, and faces can use the same way in
- (-) Captions can be wrong. They stay in Pica's catalog: neither files nor cloud libraries get them
- (-) The list of things is Pica's. The user can't add to it, but can search for anything
- (-) LFM3-VL may only be used for free by those who earn less than $10M a year with it

## [Feature] Pica knows who's in photos

**Date**: 2026-12-31
**Status**: Decided, working. Tried with the real model on public test pictures. Downloading it from inside the app has only been tested with a pretend server
**Context**: Cloud libraries know people, but only for photos that are there, and each has its own. The user asked for InsightFace, or another good and fast model.
**Decision**: The page of people (`⇧P`) offers InsightFace's buffalo_l, 190 MB. Once it's there, Pica looks for faces in all photos that have a thumbnail, the newest first, in the background. It puts everyone's photos together, and the user says who they are.

- **Two steps**: one model finds faces, the other turns each into 512 numbers. They go into one mapped file, `faces`. Where faces are, whose they are and what people are called is in the catalog.
- **Two groups become one if their faces are alike on average**, starting with those that are most alike. If one similar pair were enough, a single face between two people would make them one.
- **Three photos make a person**, or a name does. Until then, a face is only in the info card, so strangers in the background don't fill the page.
- **Blurred or tiny faces** can join somebody who's known, but never start anyone new
- **Names** (`⇧N`): the question shows who it could be, the most alike first. The same name for two people makes them one, and does the same with somebody of that name in a cloud library. Two people with names never become one by themselves.
- **What the user says always holds**, however alike faces are: who somebody is, that a photo isn't of them, or that they shouldn't be shown. Photos taken out of somebody become somebody else if there are three of them. All of it can be undone.
- **On cards**, the part around the face is shown, and not the middle of the photo
- **Search** knows names, also together with what's in photos: "Ada on a beach"
- **Hidden photos** aren't in any of it. The original photo is looked at, not the edited one.

It runs the same way as the other models: on the plain CPU with little priority, from Hugging Face at a fixed version, checked by SHA-256, and only after a click. Neither photos nor what's known about faces leave the Mac, and cloud libraries aren't told any names.

**Measured** on an M4 Pro
- Telling whether two photos show the same person (6,000 pairs of LFW): right in 99.85%. With faces only 32 pixels wide it's the same, and at 22 pixels 99.5%, so thumbnails are enough.
- All 13,233 photos of LFW at once: 99.56% of the faces shown are with the right person. Of everyone who is there three times or more, 99.13% of the faces are in one group.
- 48 ms for an everyday photo (2,500 of COCO), and about 0.1 s to load the model
- Comparing everyone: 0.1 s for 13,000 faces, 9.6 s for 105,000, in the background. New faces are only compared with the others once.

**Alternatives Considered**:
- SFace: Apache 2.0 and small, but wrong in 21 pairs of 6,000 instead of 9
- AuraFace: may be used commercially, but wrong in 36 pairs
- Apple's Vision: finds faces, but has no way to tell whose they are
- Only using people from the clouds: photos on the Mac would have none, and somebody in two libraries stays two people
- A list of groups the user has to confirm one by one: that's work, and most groups are right anyway

**Consequences**:
- (+) Works on photos in the cloud, too, once they have a thumbnail
- (-) The model is only for research that isn't commercial. Pica says so before downloading it. It would have to be replaced if Pica ever became a product, and AuraFace would fit in its place.
- (-) The test pictures are press photos of adults. How well it does with children over the years, or with faces from the side, is still to be seen. Somebody who becomes two people is one again once both have the same name.
- (-) Faces narrower than 20 pixels on the thumbnail are left out
- (-) Files and cloud libraries don't get the names

## [Feature] Export

**Date**: 2026-12-29
**Status**: Decided, working
**Context**: Edited photos have to leave Pica somehow.
**Decision**: Export writes new files in Display P3 to a folder: JPEG, HEIC or PNG, in full size or with a limited longest side, in one of three qualities. Or the original itself, without edits. It never replaces a file; a number is added to the name. An untouched JPEG is copied as it is, unless it's to be smaller or to say less. All choices are remembered.
The new file says all that the original does, or all but the place, or nothing. "The place" is the position and also the town and country in words, which some cameras and programs add.
A photo that's only in the cloud is exported from its original, too. That's fetched into a folder that goes away afterwards, as for an upload to another cloud library, so it doesn't join the library as a download does.
**Alternatives Considered**: Saving over the original with a backup, as Picasa did. That breaks the first rule of this project. For photos in the cloud, using the picture that's on screen: it's a JPEG that the service has made, not the file that was uploaded.
**Consequences**: (-) Photos whose drive is unplugged can't be exported until it's back, unless a cloud library has them, too. Those only in the cloud need a connection.

## [Feature] Copied photos are files

**Date**: 2026-12-31
**Status**: Decided, working
**Context**: A photo should get into a chat or a document without a detour through a folder. Cmd-`C` only copied edits.
**Decision**: Cmd-`C` puts photos on the clipboard as JPEGs in full size, with their edits, and still remembers the edits for Cmd-`V` in Pica. Each is a file, as from Finder, so it can be pasted into a folder, too. For a single one, the picture itself comes along, for apps that take no files. **Copy** in the export dialog does the same in the chosen format, size and detail.
The files are made in the folder `copied` in the library, in the background, and stay until the next copy, also after quitting. If something else is copied before they're ready, that stays on the clipboard. More than 200 photos aren't copied.
**Alternatives Considered**: Handing out the original file when there are no edits. Whatever another app does to it would happen to the original. Files that are only made when they're pasted: other apps wait for that, and get nothing once Pica has quit. A key of its own: everybody knows Cmd-`C`.
**Consequences**: (-) The last copied photos take up space until others are copied. In a hidden build, they go on a clipboard of their own, never the user's.

## [Technical] Tests use the real app

**Date**: 2026-12-29
**Status**: Decided, working
**Context**: v1 had 92 stories marked as done and hardly any test that ran the code.
**Decision**: A build with `--features shot` runs the app from a script of keys, clicks and drags, without needing a screen, and saves a picture of the window. End-to-end tests use it and check pixels and what the library remembers. `--measure` uses the app by itself and times it.
**Alternatives Considered**: Recording the screen. macOS asks for permission, and nothing is drawn while the screen is off.
**Consequences**:
- (+) Also shows what the app looks like, so changes to the interface can be reviewed
- (+) Clicks and drags go to the view that AppKit finds under the mouse, so they take the same way as the user's. Before, they were handed to GPUI, and the tests didn't notice that dragging the strip of years didn't work.
- (+) All of it is hidden: no window, no icon in the Dock, and the focus stays where it is. Tests start the app about 190 times, so anything else makes the Mac unusable while they run.
- (+) No test can reach the user's accounts: `Library::open` has no services, and only the app itself calls `services()`. Before, a test that opened a library again after a pretend service had been there went on with the real one of the same name, and macOS asked for the user's sign-ins.
- (-) Frame rate and gaps between frames only mean something on a real screen

## [Technical] Builds and tests have to be quick

**Date**: 2026-12-31
**Status**: Decided, working
**Context**: Trying a change took minutes. The end-to-end tests alone ran for 202 seconds, and each small change took 10 to 23 seconds to build.
**Decision**:
- **Hidden runs go on when the app is at rest** instead of after a fixed time: nothing moves, loads or is being looked up for 0.1 seconds after a step, and for 0.3 seconds before the picture. `wait:3` is for what only happens after a while. If something doesn't come to rest within 20 seconds, the test fails.
- **Release builds are incremental.** Building again takes about 5 seconds, and the programs are as fast as before.

**Measured** on an M4 Pro, in seconds:

| | Before | Now | Forge |
|---|---|---|---|
| End-to-end tests | 202 | 41 | not tried |
| App, after a change in `pica` | 9.5 | 5.3 | 2.5 |
| App, after a change in `pica-library` | 15.5 | 4.8 | 3.7-4.9 |
| All tests, after a change in `pica-library` | 23 | 6 | 7.6-8.6 |
| Loading a JPEG, in milliseconds | 4.7 | 4.2 | 6.5 |

**Alternatives Considered**: [Forge](https://github.com/0xtlt/forge) 0.3.0, which replaces Cargo and the code generator of the compiler. It builds Pica, and all tests but the end-to-end ones, which weren't tried, pass. With its default settings it was slower than Cargo. With its best ones it saves up to 3 seconds more, but it's seven weeks old, needs a newer Rust and a second folder of several gigabytes, and loads photos more slowly. Worth another look when it's older.

**Consequences**:
- (+) A change is built and tested end to end in less than a minute
- (+) Tests are more reliable on a busy Mac, because they wait for as long as it takes
- (-) Anything new that works in the background has to be part of `Pica::is_busy`, or tests won't wait for it

## [Performance] Statistics from real use

**Date**: 2026-12-30
**Status**: Decided, working
**Context**: The benchmarks tell how fast Pica is with made-up photos. How it does with real ones, over a real connection, nobody knew.
**Decision**: Pica times what it does and shows it with `T`: since the launch, today, over 30 days, or ever.
- It covers what the user waits for, frames, everything that's loaded, what comes from each service, and the work in the background.
- What comes from the cloud is counted by size: previews of 600 px, pictures as large as the window, every pixel for zooming in, and original files. Only a download is the file that was uploaded. The others are JPEGs that the service makes.
- Times go into buckets, four for each doubling. Percentiles are off by a tenth at most, days can be added up, and a million times take as much room as ten.
- They're counted in memory. Once a minute and on quitting, what's new is added to a small table in the catalog, one row per day, service and bucket.
- All times are drawn on one scale from 0.1 ms to 100 s, so anything can be compared with anything.
- Nothing leaves the Mac.

**Alternatives Considered**:
- DuckDB: made for scanning millions of rows, and there are a few hundred a day here. It would be a second database and a large library in C++. Those who want to ask more can open `catalog.db` with it.
- A row for every event: exact, but scrolling alone makes 120 a second
- Averages: hide the slow ones, which are the ones that matter

**Consequences**:
- (+) It shows what to speed up next, and whether that worked
- (-) What took how long can't be told for one photo afterwards. That's what the console is for.

## [Feature] A small console

**Date**: 2026-12-30
**Status**: Decided, working
**Context**: The statistics say how much and how fast. What happens right now, and why something takes so long, was nowhere to be seen.
**Decision**: `` ` `` opens a console below the photos. It has a line for each picture that's fetched, with its size, bytes and time, and for downloads, uploads, lists, what's opened from the disk or from memory, slow frames and everything that goes wrong. Above them are the totals by size, how many are loading and how fast.
- It keeps the last 2,000 lines in memory and writes none of them to the disk. They can be narrowed down to the cloud or to problems, and copied.
- Lines have names of photos, albums and folders, but no links, IDs or sign-ins.
- Photos make room for it instead of being covered. It looks for new lines five times a second, and only builds the rows that can be seen.
- A frame that only shows new lines never gets a line itself, or it could go on forever.

**Alternatives Considered**: A log file. It would have to be cleaned up, and would keep names of photos that are long gone.
**Consequences**: (-) Requests are told as a whole. When a service asks to slow down and Pica tries again, that only shows as a long time.

## [Feature] Slideshows

**Date**: 2026-12-30
**Status**: Decided, working. Taking over the whole screen hasn't been tried, because tests stay hidden
**Context**: Photos should be nice to watch, too: an event, an album, the best ones or a few that were selected.
**Decision**: Cmd-`Enter` or ▶ plays what's on screen: the selected photos if there are several, or else all of the event, album or library. From the card of an event or album, it plays that one and goes back to the cards afterwards.

- **Order**: an event or album from its first photo to its last. A whole library starts with the newest event, and each event is in the order it happened. It goes on until it's stopped. Rejected photos are left out. The controls can switch to highlights, which are photos with a pick or stars, and to any order.
- **Automatic** decides for each photo. One that fits the screen well enough fills it and slowly moves in or out. A panorama goes by from one side to the other and stays longer. Anything else is shown whole. Photos of the same moment follow quickly, those of one occasion dissolve, and between occasions it gets dark. The other effects do the same to every photo: Ken Burns, fade, slide and cut.
- **Around what matters**: Apple's Vision finds faces, or else what people look at first, on the thumbnail and in about 11 ms. Zooms go towards that, panoramas end there, and a photo whose faces wouldn't fit is shown whole. It runs on this Mac, and nothing it finds is kept.
- **Movement never stops** while a photo is on screen, also not while it comes or goes. Growing by the same factor all the time looks even; growing by the same number of pixels doesn't.
- **One renderer**: slides are drawn like open photos, with their edits. The shader can now add only a part of a photo's light, so two of them dissolve without another picture in between, also where they don't cover the same part of the screen.
- **Nothing is late**: the next two photos are loaded ahead. If one isn't sharp after 10 seconds, it comes anyway. One that can't be opened is skipped.
- **Idle when still**: without movement there are no new frames until the next change.
- It covers the screen without going to another desktop, while it's dark anyway. Controls and pointer leave after 2.5 seconds, and the display stays on while it plays.

**Measured**: 0.9 ms per frame while photos move and dissolve, 4.3 ms the worst, at 2880 x 1800.
**Also found**: photos were read in two ways, depending on whether they're shown larger or smaller than they are. A slow zoom showed the switch as a jump in sharpness. Now one turns into the other bit by bit.

**Alternatives Considered**:
- A random effect for each photo: most effects suit most photos badly
- The middle of each photo: cuts off heads, and zooms in on nothing
- A full screen of its own as macOS makes it: slides over to another desktop first, which takes longer than the first photo

**Consequences**:
- (+) Pauses, edits, picks and stars work while it plays
- (-) Highlights don't count favorites in the cloud yet. Those can be played from **Favorites**.

## [Feature] Videos play in slideshows

**Date**: 2026-12-31
**Status**: Decided, working. On speakers it hasn't been tried, because tests stay silent
**Context**: Videos were stills between photos, on screen and in saved slideshows, although half of a trip may be in them.
**Decision**: A video starts when it's its turn, and plays with every effect, also on a cube or in a row.

- **It stays for as long as it is**, but at least two seconds, and at most as long as three photos. Nobody wants to sit through ten minutes of one in the middle of a slideshow. If it's shorter than that, its last picture stays.
- **It's shown whole and doesn't move itself**, whatever the effect would do with a photo. There's enough going on in it.
- **It's opened early**, like photos are loaded early: the next two are ready, or on their way from the cloud. The photo before it stays up to 10 seconds longer for that. After that, or if it can't be played, its still has to do. If somebody goes there by hand, the still comes at once, and its time begins with its first picture.
- **Either the videos are heard or the music**, and never both. Their sound comes and goes together with the picture. Turning off the sound of videos with `M` while one is open also counts here.
- **In a saved slideshow** nothing is skipped: time stands still until the video is there. Its pictures are then read one after the other, each at its time, so that takes as long as it takes and not as long as watching it.

**What to know about macOS**:
- Asking a player where it is can take 10 to 24 ms just after it started. The slideshow knows where it should be, so it doesn't ask.
- Whoever writes a video gets stuck if there isn't sound for a second more than there are pictures. What's heard with videos isn't known that early, so their sound is handed over as if it was recorded live. That has no such rule, and nothing gets lost.

**Measured**: with a 4K video in it, half of all frames take 0.9 ms and 99% at most 2.0 ms. Starting to play one takes 2 to 7 ms, once. In tests, one frame now and then came up to 20 ms late at that moment.

**Alternatives Considered**:
- All of each video: one long one would stop the show
- Music that gets quieter while somebody speaks: nice, but wind and traffic are more common than words
- Sound worked out a second ahead: would need to know what the slideshow is going to do before it does

**Consequences**:
- (-) Live Photos are still stills there
- (-) The beginning of a long video may not be its best part

## [Feature] Slideshows in space

**Date**: 2026-12-31
**Status**: Decided, working
**Context**: The user wants 3D effects as well, such as cover flow.
**Decision**: Four more effects for slideshows, next to the others and with the same keys:

- **Cover Flow**: photos stand in a row on a shiny floor, with the one that's up in front, and all of them move on together. In a show of few photos, each is there up to three times, so that the row has no end.
- **Cube**: photos are on its sides. It's as wide and deep as the two photos, so they meet at an edge, whatever their shapes.
- **Flip**: the next photo is on the back of the last
- **3D Slide**: one swings away to the side while the next one swings in
- **How far a photo is from its turn says where it is**, and nothing else does. Going on before a change is over starts from there, so nothing jumps.
- **One renderer**: the shader that draws every photo now takes how it's turned in space and how far away it is. A photo that lies flat is drawn as before, to the pixel. One that's turned is read by the GPU's own filter for that, because a pixel there covers more of the photo one way than the other. In the first moments it changes from one to the other, or it would get softer all at once.
- From a row to any other effect, it gets dark in between
- **Automatic** doesn't use them. They're for fun, and draw attention to themselves instead of to the photo.

**Measured**: 0.8 ms per frame for cover flow, with eleven photos, and 4.2 ms the worst, at 2880 x 1800
**Alternatives Considered**:
- A 3D engine, or layers of Core Animation: photos would have to be developed into pictures first, and videos of a slideshow couldn't be made the same way
- Edges smoothed by drawing everything four times: the shader knows how far each pixel is from an edge, also when it's turned
**Consequences**:
- (-) Photos on a cube or in a row don't move by themselves, as they do with Ken Burns

## [Feature] All of the screen becomes the next photo

**Date**: 2027-01-01
**Status**: Decided
**Context**: The user wants more ways from one photo to the next in a slideshow, and named some: seven of Codrops' WebGL Image Transitions, a grid whose tiles turn over, and ten of GL Transitions, such as a book, a clothesline and dominoes.
**Decision**: Eighteen more effects, and **Surprise Me**, which takes another one of them each time.
- **Both pictures are drawn first**, each on a plate as large as the screen, by what draws slideshows anyway. Edits, videos and slow movement all go on meanwhile. Then one shader makes one picture of two, in `crates/pica-edit/src/mix.wgsl`. At the beginning and at the end, that's exactly the picture that's there without it, and so nothing jumps.
- **A change can be cut short.** What's seen of it then is kept as a picture, and the next change starts from that. If that isn't one of these, it's a quick dissolve.
- **Eleven are from GL Transitions**, whose license is MIT. They were translated, go both ways, and have names that fit on a button. **Seven are our own**, after what Codrops shows. Its license doesn't let others publish its code, so none of that was used.
- **Photos keep moving slowly** as with Automatic, and one that doesn't fill the screen has itself behind it, blurred and dark. Black bars would turn over and fall with the photo, and look like a mistake.
- **Choosing one shows it right away**, with the next photo. If the slideshow is paused, the photo that's up becomes itself.
- **The controls have four groups**: Simple, In Space, Fluid and Playful, and so does the question before a video is saved. `E` still goes through all of them, and `⇧E` back.
- **No rainbow.** There was a twelfth one from there, in which colored lanes went over the photo. The user found it ugly.
- **Automatic has none of them.** It's for looking at photos, and these are for fun.
- **Shaders are made ready on another thread** when a slideshow starts, the chosen one first. Each takes about 0.1 s. One that isn't ready yet is a dissolve instead, and no frame waits. A video waits for it.
**Measured** on an M4 Pro at 3024 x 1890: 0.4 to 1.9 ms for the change itself. In the app at 2880 x 1800, a slideshow in which they come one after the other takes 0.9 ms per frame, and 99 of 100 frames less than 3 ms.
**Alternatives Considered**:
- All 501 of GL Transitions, translated while the app runs: most of them are much alike, and somebody would have to look through them
- Changes that take longer than 1.8 s, as on the websites: photos are there to be seen, and in a quick show they'd always be on their way
- A plate for each photo that's only drawn once: twice as fast, but photos would stop moving, and videos would stand still
**Consequences**:
- (+) Another one is a function in the shader, a name and a length
- (+) They're in saved videos, too, as it's the same code
- (-) Three pictures as large as the screen in the graphics card's memory while they're used, which is about 100 MB

## [Feature] Slideshows as videos

**Date**: 2026-12-31
**Status**: Decided, working. The dialog that asks for a folder hasn't been tried, because tests stay hidden
**Context**: Others should see a slideshow, too, on a phone, a TV or in a chat.
**Decision**: **Save Video…** in the controls of a slideshow, or `V`, saves what plays there: the same photos in the same order, with the same effect and time for each. `⇧⌘↩` does that without playing it first. It asks for the shape, which is wide, square or tall, for 1080p or 4K, and for a folder, and says how long the video is going to be.

- **The same slideshow**: the code that plays photos on screen also draws every picture of the video, with their edits. Only time is different: it stands still while a photo loads, so each one is there and sharp when it's due. Each comes once, from black to black.
- **60 pictures a second**, like a screen, because slow zooms stutter with fewer. While nothing moves, the last picture is used again instead of being drawn.
- **Compressed by quality**, not to a certain size. What stands still takes next to no room, and leaves show no blocks. That's done by the part of the chip that's made for it: as H.264 up to 1080p, which plays anywhere, and as HEVC above that, which H.264 has no room for. The user isn't asked about any of this.
- **Colors** are those that every screen can show, converted from Display P3 by macOS. The file says that it has the curve of sRGB, as recordings of the screen do: apps that look at that show the photos as they are, and so do those that don't.
- **In the background**: it has a connection to the graphics card of its own, and the sidebar says how far it is. Closing the slideshow or going elsewhere doesn't matter. The Mac doesn't go to sleep before it's done.
- **Nothing half done stays**: until it's complete, the file is called "(unfinished)", so that nobody wonders what it is if the Mac loses power. If it's stopped or fails, the file is removed. Quitting asks first. A video never replaces another file, and it stops before the disk is full.
- Photos that can't be opened are left out, and of some there's only a small version while their drive is away. Pica says how many.
- One at a time

**Measured** on an M4 Pro: 1080p takes about a quarter of the time that watching it would, and 4K about half. A slideshow of 62 photos, 3:10 long, has 238 MB in 1080p and 166 MB in 4K. While one is made in 4K, no frame of the app takes longer than 6.1 ms.

**Alternatives Considered**:
- Recording the screen: takes as long as watching it, has whatever else is on there, and photos that weren't ready
- ffmpeg: another program to install, for what macOS has
- Handing over pictures without copying them, from one graphics interface to the other: compressing is what takes the time, so that wouldn't make it faster
- Fewer pictures while nothing moves: some apps for cutting videos can't cope with that
- Display P3: more colors on Apple's screens, but pale ones in apps and on TVs that don't know it

**Consequences**:
- (-) No titles or dates on the photos

## [Feature] Music for slideshows

**Date**: 2026-12-31
**Status**: Decided, working. Sound in videos is tested. On speakers it hasn't been tried, because tests stay silent, and neither has the dialog that asks for songs
**Context**: A slideshow without music is only half as nice, and so is its video.
**Decision**: **Music…** in the controls of a slideshow asks for songs or folders of them. They play one after the other, and then from the first again. `M` turns music off and on, `⇧M` chooses other songs. A video has the same music as the slideshow, and can be told otherwise when it's saved.

- **Files of the user's own**: anything that macOS can play and that isn't protected from copying. Pica remembers where they are, and doesn't copy or change them. What isn't music is named, and doesn't replace what was chosen before.
- **A pause fades out**, and so does the end. Music doesn't wait for photos or the other way around: a slideshow is as long as its photos take.
- **In a video**, the last three seconds fade, so that it's silent when the last photo is gone. Less if the last photo isn't up that long. That's AAC with 192 kbit/s, which plays anywhere.
- Songs are opened before a video is started. If one is gone, that's said at once and not after ten minutes.
- On screen they're played by macOS, on a thread of their own. Nothing in the app waits for it.

**Alternatives Considered**:
- Music that comes with Pica: somebody else's, and everybody knows it after the third slideshow
- Songs from Apple Music: protected from copying, so a video couldn't have them
- Photos that change with the beat: nice for some songs, restless for most. Maybe later.

**Consequences**:
- (-) The same songs for every slideshow, until others are chosen

## [Feature] Collages

**Date**: 2026-12-31
**Status**: Decided, working. The dialog that asks for a folder hasn't been tried, because tests stay hidden
**Context**: Picasa could make one picture of several, for a print or to send around.
**Decision**: `⇧C` makes a collage of the selected photos, up to 100. The page takes the place of the grid, and its photos can be dragged. Everything can be undone.

- **It can be found**: there's **Collage…** in the sidebar, above an open photo and next to selected photos. Nobody found it when it was only the last of these.
- **Photos are chosen anywhere**: with fewer than two selected, a click adds a photo or takes it out, and that lasts while the user goes from one album, event or library to another. Other keys do nothing to photos meanwhile. The same way, a collage gets more photos later, and what was done to it stays.
- **Mosaic** comes first, because it shows whole photos. The page is cut in two, and each part again, until there's one for each photo. Cut in a given way, photos fit together without a gap at one shape of page only. So Pica tries tens of thousands of ways and keeps the one that comes closest to the page that's wanted, with photos of about the same size. The little that's left over is trimmed from all of them.
- **Feature** is the same with one large photo, wherever it fits best. **Frame** has it in the middle, like Picasa's Frame Mosaic: strips of others are cut off on all four sides, in up to three rings, and what's searched for is how many go where. With fewer than 9 photos, a strip would have photos larger than the one in the middle, so that's a Feature then.
- **Grid** has even rows, and crops photos for it. **Contact Sheet** has whole photos in as many columns as make them the largest, with their names below.
- **Pile** has them turned like prints on a table, with none of them hidden. A click on one shows its edge. Its corner turns and resizes it around its middle, and keys do that in steps. It can go above or below the others.
- **Around photos** there's nothing, a white edge, or a Polaroid's with room for words: the date, the place or the name of the file. Pica draws words, shadows and edges with the photo, so they turn with it. A layout has what suits it until the user wants something else.
- **The background** is one of a few colors, one picked from a photo, or a photo itself. That one leaves the others, and nothing can be done to it until there's a color again.
- **The page** is a print, a screen, or whatever is typed: `1920x1080` and `3000` are pixels, up to 12,000, and `8x10` is only a shape.
- **What matters stays in view**: where a photo is trimmed, faces, or else what people look at first, decide which side goes. It's the same check that slideshows use.
- **The page suits the photos** at first: two wide ones go on a tall page. After that, it's what was used last.
- **One renderer**: the same shader draws photos on screen, in a slideshow and on a collage, with their edits, and now also turned and with round corners. The file is drawn the same way, from the originals, one after another.
- **The file** is a new JPEG with a longest side of 3000 to 8192 pixels, depending on how large the photos are, unless a size was typed. `Enter` saves it in `Pictures/Pica/Collages` without asking, and Save To… anywhere else. A library that was opened with `--library` has a folder of its own for them. It never replaces another file, and only says where or when photos were taken if that stands below them.
- **It's never finished**: what was changed about a collage is kept, in a moment while it's open and when it's closed or Pica is quit, saved as a picture or not. **Collages** in the sidebar, or `⇧⌘C`, has all of them, and a click goes on with one as it was. Looking at one isn't enough to keep it, so there's no list of accidents. `⌫` takes one off that list, and Cmd-`Z` puts it back until the page is closed. Photos on a kept collage stay known when their folder isn't looked at any more, like those with edits. A collage with a hidden photo is only listed while hidden photos are unlocked.
- **How it's kept**: the catalog has everything about it in one column, which only the app can read, and which photos are on it in a table of its own. If another version of Pica can't read that, it starts again with the same photos. The small pictures on the page are files next to the catalog, made from thumbnails, and made again if they're missing.

**Measured**: finding a mosaic takes 2 ms for 6 photos and about 30 ms for 30 to 100, in the background, and a frame of 100 photos 70 ms. 100 captions take 4 ms to draw, so no frame draws more than 24. Of 36 mosaics each, half have at least 97% of every photo. With 5 photos or fewer there's sometimes less to choose from, and up to a third of one is lost. Frames with 62 photos take 4 to 5 ms, and a few up to 12.6 ms while pictures are still loading.

**Alternatives Considered**:
- Templates for each number of photos: they crop, because they don't know the photos
- Rows of equal height, as in the gallery: hardly ever end where the page does
- Four strips around the middle for any number of photos: with 7, the one in the middle was smaller than the others, and with 100 they were too thin to see anything
- Picasa's wheel in the middle of a photo, to turn and resize it: it hides what it's about
- Keeping only those that were saved as a picture: what's lost by closing one too early is exactly what nobody saved
- A file for each, next to the picture, as Picasa had them: they'd get lost or copied without their photos, and the catalog is where Pica keeps everything else
- What can be undone is kept, too: after days, nobody knows what the last step was

**Consequences**:
- (+) Photos in the cloud work, too. Their originals are downloaded when it's saved
- (-) Photos can't be moved or zoomed within their part
- (-) Only photos that know where they were taken have a place to write below them

## [Feature] A tray for photos from anywhere

**Date**: 2026-12-31
**Status**: Decided, working
**Context**: A selection ends with the page it's on. Photos for a collage or an album come from different days, folders and services, and looking for them takes a while.
**Decision**: `Q` puts the selected or open photos in the tray, and takes them out if all of them are there. So does **Tray** next to what else can be done with them. It's a row of pictures below the grid, only while there's something in it, with buttons for a slideshow, a collage, an album, files, and for emptying it.
- **It stays** until the user takes photos out, also after a restart. Using them for something leaves them there, because the same photos often become an album and a collage. `⌘Z` takes back every change.
- **`⇧Q` shows all of it** in the grid, where everything works as in an album. `⌫` there only takes photos out of the tray, also those from a cloud library, which go to its trash anywhere else.
- A click on a picture goes to that photo, and the cross takes it out. If there isn't room for all, it shows the last ones, and how many more there are.
- `⇧C` makes a collage of what's in the tray if nothing is selected
- **Hidden photos and those in a trash** aren't shown, and can't be put there. One that's hidden later is back once it isn't any more.
- Photos in the tray stay known when their folder isn't looked at any more, like those with edits
- The tray isn't an album: it's kept with the settings in the catalog, and is nowhere in a cloud library

**Alternatives Considered**:
- A selection that stays from page to page: nobody sees what's still selected, and the next key does something to it
- Emptying it once it was used: whatever comes next would start all over again
- Always showing it: most of the time, that's an empty row in the way of photos
**Consequences**:
- (-) There's only one. Those who want two make albums

## [Technical] GitHub builds the app with every push

**Date**: 2026-12-31
**Status**: Decided. Its steps work on a fresh copy of the repository here, and on GitHub they start with the first push
**Context**: The user wants a build of every branch and tag without making it themselves.
**Decision**: `.github/workflows/build.yml` builds `Pica.app` on GitHub's Macs with Apple silicon, and keeps it for 14 days, or 90 for a tag.
- Changes to documents alone don't start it, and the next push to a branch stops the build before it. Tags are always built.
- `scripts/bundle.sh` makes the app out of a build, here as well as there.
- It can only read the code, has no secrets, and uses other people's steps at fixed commits. Pull requests don't start it. That matters in a public repository.
- No tests of the Mac app run there. They need a screen's worth of graphics and take minutes on a much faster Mac, so they stay here, before a push. Those for [Linux and Windows](#technical-pica-on-linux-and-windows) do, as nobody can run them here.
**Measured**: 1.5 minutes on an M4 Pro, 10.5 minutes of work for all its cores together. The app is 73 MB, and 27 MB as a zip.
**Alternatives Considered**:
- Giving others the builds of each push: GitHub only lets those download them who are signed in, and deletes them after a while.
- A runner on the user's own Mac: costs nothing, but gets in the way of work, and isn't safe with a public repository.
**Consequences**:
- (+) Every commit that changes something can be tried without building it
- (+) It costs nothing, because the repository is public. In a private one, each minute on a Mac costs ten times as much as on Linux
- (-) Without a signature that lasts, macOS asks for the Keychain again with every build

## [Feature] Photos from a camera are where the phone was

**Date**: 2027-01-01
**Status**: Decided, working
**Context**: Most cameras don't note where they are, so the better photos of a trip were missing from the map. But there are usually photos from a phone in between.
**Decision**: A photo without a place gets one from those that were taken right before and after it, in proportion to the time. The map, search by town, events, suggested albums and Info use it.

| The photos before and after are | The place is |
|---|---|
| up to 3 hours and 50 km apart | on the way between them |
| up to 12 hours and 2 km apart, such as in the evening and the next morning | between them |
| up to 3 hours apart but further, with one of them within 30 minutes | on the way between them |
| anything else, with one of them within 30 minutes | where that one is |
| so far apart that nobody could have gone from one to the other | unknown: they're from two people |

- **It's always said that it's a guess**: "Probably near" in Info, "probably here" on the map. A collage doesn't write it below a photo, because there's no room to say so.
- **It's never kept.** It isn't in the catalog, in a file, an export or a cloud library. So it's right again as soon as there are more photos, and a place that a photo does have always wins.
- Only photos that name their camera get one. Screenshots, scans and pictures somebody sent have a time, but weren't taken by whoever had the phone. Times also have to be from the camera itself, not those of a file.
- There's no setting, because nothing is lost by it.

**Measured**: 31 to 36 ms for 1,048,576 photos of which half don't know, on another thread, once after photos have changed.
**Alternatives Considered**:
- Writing it into the catalog for good: needs undo, and somebody to confirm each. A wrong one would be found as if it were true
- Everything in an event is in the same place: an event can be a trip through a whole country
- The place of the nearest photo, always: puts an hour's walk in two heaps
**Consequences**:
- (+) Photos from a camera are found by town, and their events get a name, without doing anything
- (-) A camera whose clock is off, or still on the time at home, has its photos in the wrong place. Noticing that from the photos themselves could come later

## [Feature] Info can be above the histogram

**Date**: 2027-01-01
**Status**: Decided, working
**Context**: `I` covers a corner of the photo, which is in the way while editing it.
**Decision**: **Show Info above the histogram**, in the settings, has the same card as the first part of the panel. It's off at first.
- `I` and its cross still show and hide it. Without the panel, it's over the photo as before, so there's one key and one card, in one of two places.
- It takes up to 38% of the panel and scrolls inside. The histogram and the sliders below keep the rest.
**Alternatives Considered**:
- Always there: the panel is short on a laptop, and most of the time the sliders need it more
- A section to fold, as the others have: a second way to do what `I` does
**Consequences**: (-) The histogram moves down when Info is shown

## [Technical] One line installs Pica

**Date**: 2027-01-01
**Status**: Decided
**Context**: Others should be able to install Pica without Rust, Xcode or an account.
**Decision**: A tag with a version becomes a release on GitHub with `Pica.zip`, and `scripts/install.sh` gets the latest one. `curl … | bash` runs it.
- It goes to `/Applications`, or the one in the home folder if that can't be changed. It never asks for a password.
- The new version is complete and checked before it takes the place of the old one, and another app with the same name is left alone. Running it again brings it up to date.
- The tag has to be the version in `Cargo.toml`. Only the step that makes the release may write to the repository, and it runs no code from there or from packages.
- The app has the licenses of everything inside it, which `scripts/licenses.py` collects. Most of them ask for that as soon as others get the app.
**Alternatives Considered**:
- Homebrew: its own collection only takes apps that Apple has checked. A collection of our own could come later, and would use the same release.
- A disk image: looks familiar, but without a signature from Apple it ends in a warning that only the Terminal or the settings get past.
**Consequences**:
- (+) It opens without a warning, because macOS only checks what browsers and the like have marked as downloaded
- (-) So nobody checks it but those who run it. A signature from Apple, for $99 a year, would change that, and the questions about the Keychain after each update

## [Feature] Pica replaces itself with a newer one

**Date**: 2027-01-01
**Status**: Decided, working
**Context**: Who has installed Pica doesn't hear about newer versions, and needs the Terminal for each.
**Decision**: Pica looks at the newest release on GitHub, offers it at the bottom of the sidebar, and takes its own place with it after **Update**.
- It asks once whether it may look, and sends nothing before that. Then it's once a day, which the settings can change. **Check for Updates…** (`⇧⌘U`) looks right away. The request is the same for everybody, and says nothing about the user, their library or their version.
- GitHub says which version is the newest, how large its `Pica.zip` is and what its checksum is. Where it is, only the code says. `fetch.rs`, which gets models, gets it, too, and each download has its own list of hosts.
- The rules are those of `scripts/install.sh`. The new one is unpacked next to the old one, and has to be whole, signed, called `io.github.zz85.pica`, the version that was promised, and for this macOS. Until then, nothing changes. Nobody is asked for a password: who may not change the folder gets the page of the release instead.
- Both change places in one step (`RENAME_SWAP`), so there's never a moment without Pica. The old one goes when Pica quits, because macOS wants to see that a program that runs is still the same.
- **On Linux and Windows**, Pica is a folder of files, and `about.json` in it says what it is. Each new file takes the place of the one with its name, the program last, and if one can't, all go back. Only those files are touched, because the folder is a place where people put things. Windows lets a program that runs be moved, but not deleted or replaced, and its folder not be moved at all. So the old files wait next to it until Pica starts the next time. Both unpack with the system's own `tar`, and on Linux, `ldd` says first if the new one couldn't start.
- **Restart** opens the new one with the same library. Otherwise, it's there the next time.
- Only a release does that. One from cargo isn't in an app, and one from `scripts/bundle.sh` or `scripts/package.sh` has the build number 0.
**Measured**: 1.3 s for all of it with a real release of 27 MB.
**Alternatives Considered**:
- Sparkle, which most Mac apps use: a second way to download, a framework to bundle and sign, and a list of versions to keep somewhere
- To look without asking: it's only one request a day, but Pica says that nothing leaves the Mac unasked
- To install while quitting: nobody would see if it went wrong
- A folder for each version on Windows, and a small program that starts the newest: nothing would have to be moved, but it's one more program, and shortcuts to the old place would break
- Signatures with a key of our own, whose private half would be a secret at GitHub: who can change releases there can most likely also start a build that uses it. A key that stays on one Mac would help, but then only that Mac could make releases. Still open; from the first version on that asks for signatures, every release needs one
**Consequences**:
- (+) Newer versions reach everybody, with two clicks
- (-) Only HTTPS and GitHub vouch for what's installed, as with the script
- (-) To macOS, each version is another app, so it asks again about the Keychain and some folders. A signature from Apple would end that
- (-) Copies of 0.2.0 and before don't have it, and on Linux and Windows those of 0.5.0 and before. They need the script once more

## [Feature] Looking around in 360° photos

**Date**: 2027-01-01
**Status**: Decided, working. Photos of one kind of Insta360 and of the 360fly 4K were tried, and stitched ones of several cameras, such as the Giroptic iO
**Context**: Cameras with two lenses take everything around them. Stitched, that's a map of the world: twice as wide as high. What comes straight from an Insta360 (`.insp`) are two circles on their side, which nobody can make sense of. A 360fly has one lens that looks up, and leaves a single circle in a square. All were only shown flat.
**Decision**: **Look Around** (`O`) shows such a photo from the inside, and **Tiny Planet** (`⇧O`) from far above. Both are in the corner of every photo that can do it. Dragging looks elsewhere or turns the planet, scrolling and pinching zoom, and `Esc` goes back to the flat photo.
- **It's one projection**, and a flight from one to the other. The eye is in the middle of a globe for a close look, where straight lines stay straight. The more is in view, the further it moves back, until shapes stay true in every direction. A planet is that, looking down.
- **The same shader** draws it, so all edits are on it, and the GPU goes from the raw circles to the screen in one step. Nothing is stitched beforehand or kept on the disk.
- **Photos are recognized by what they look like**, because pictures from a cloud library say nothing about the camera. Two circles with black around them, or a left edge that goes on at the right one and isn't plain, in what's exactly twice as wide as high. In a square, one circle that's cut off by all four edges, with black corners: other round things end before the edges.
- **The lenses were measured** on photos of things far away that both of them saw: the middle of each, and how an angle becomes a distance from there. One lens gives way to the other within 3° to both sides. The single lens of a 360fly was measured on things that are straight in the real world, and on a screen and a window that have square corners. It sees 112° to all sides, and has more room for the horizon than for the sky.
- **Below a 360fly is what's around that**, more and more blurred and a bit darker towards the middle. A planet with a black hole in it isn't one. Looking ahead starts a bit higher up there, where there's only what the camera saw.
- **What's up is found in the picture**, for raw ones. Trees and houses point at the sky, the horizon lies across that, and the sky is brighter, bluer and plainer than the ground. A camera that looks up most likely stood upright, but if it didn't, every other way is as likely: people also hold it in front of them. Stitched ones are taken as they are. `⌥` with a drag turns the world by hand if that went wrong.
- Going on to the next photo stays inside if that's one, too.
**Measured**: 1.4 ms for each frame on the screen of a 14" MacBook Pro, and 2.9 ms at most with every edit at once. Looking for what's up takes 35 ms while a raw photo is loaded, and nothing for others. Of the pictures with about that shape that a real library had thumbnails of, all 360° ones were recognized, and none of the others, which were mostly screenshots. What was up was right in all raw ones from an Insta360, after one of them had led to a slight preference for cameras that aren't held sideways. Of those from a 360fly, all were recognized as well, and no other square picture. About six of seven were level, among those where a person could tell. The preference was chosen with the same photos, so others may do a bit worse.
**Alternatives Considered**:
- To stitch them once and keep that: another picture of 16 million pixels for each, resampled twice, and the same math
- The numbers that the camera leaves at the end of an `.insp` file, about its lenses and about what was down: better than measuring and guessing, but pictures from the cloud don't have them, and there was no file to try it with. The next step
- To look around at once when such a photo is opened: scrolling through photos would end there
- To find what's up in stitched ones as well: right for only about half of them, and most are level already
**Consequences**:
- (+) Photos from these cameras can be seen without the maker's app
- (-) Things within an arm's length show twice where the lenses meet
- (-) Every camera is a bit different, so the seam of another one may be off by a few pixels
- (-) What was turned by hand is forgotten when the photo is closed
- (-) Thumbnails and exported files still are the flat photo, and 360° videos are flat as well

## [Feature] Photos can be made larger

**Date**: 2027-01-01
**Status**: Decided, working on a Mac. On Windows, graphics cards do it since 2 January 2027, which nobody has tried or measured yet. On Linux, it runs on the processor
**Context**: A 360° photo of 4,000 pixels has about 750 for what's on the screen while looking around, so it looks soft. Old photos and small copies do, too. The user wants a good and fast model that runs here, and to say which one.
**Decision**: **Upscale** (`⇧E`) makes the open or selected photos larger. Pressed again, it stops, or goes back to their own pixels. Which way it's done is in the settings and in the menu **Photo ▸ Upscale**:

| Way | Model | For |
|---|---|---|
| **Restore, 2×**, unless another one is chosen | NERVE, a GAN | Most photos: takes away noise and JPEG blocks, and draws fine detail |
| **Restore, 4×** | NERVE | Tiny ones |
| **Careful, 2×** | PULSE | Sharp ones, and many at once: six times as fast, and it invents little |

- **One download of 15.7 MB** has all three, after a click and checked like the other models.
- **On the graphics card.** The other models are fine on the processor, and this one isn't: it took 3.7 s there for each million pixels, instead of 1.6 s with Core ML. Core ML only gets there if it knows all sizes beforehand, so a photo is done in tiles of 256 pixels. Each has 24 more on all sides that are thrown away, so no seams show. The Neural Engine is left out: it was slower than the processor with most of these models, and had given wrong numbers before.
- **On Windows**, that's DirectML, which comes with Windows and works with cards of all makers. Older versions of it, cards and drivers can't do everything, and that only shows once they try. So each model first gets a plain grey picture, and if that fails or has wrong numbers in it, the processor does the work.
- **In a 360° photo, the left edge goes on at the right one**, so there's no line behind the camera.
- **The larger one is a file in the library**, a JPEG in `upscaled`. Pica never touches the original. What's on the screen, exports and collages use the larger one. Exports of the original file and uploads don't. If the photo changes or goes, so does the larger one.
- **Edits stay**, and are on the larger one. While zoomed in, the same part stays in view.
- **Before and after** is the one that edits have: Original, Split and Side by Side also show what was there before, while looking around as well.
- 134 million pixels is the most, and 16,384 on a side, which is what graphics cards take. A photo that would be larger is turned down.
**Measured**: on an M4 Pro, a photo of 3,840 × 1,920 takes 11.4 s with Restore 2×, 26.4 s with 4×, and 1.9 s with Careful. Opening a model takes .1-.3 s. Meanwhile a photo was drawn 120 times a second: 3.3 ms for each frame, 1 in 20 over 5.0 ms, and 2 of 1,370 too late. Without any work beside it, that was 2 of 238. Before that, models were compared on 14 photos that had been made small, soft, noisy and compressed: NERVE came closest to the originals, with a PSNR of 29.45 and an LPIPS of .154, where plain scaling had 28.88 and .225.
**Alternatives Considered**:
- A GAN with the `compact` design: faster than NERVE, but those with a free license come without a file that ONNX Runtime reads
- Real-ESRGAN: what many apps have, but it smears fine detail
- Models that imagine detail from noise (diffusion): not tried, as they are gigabytes, far slower, and can change faces
- What macOS has for this: fast, but hardly better than plain scaling here, and only on a Mac
- A newer DirectML next to Pica on Windows: one more file to pass on. Worth it if the one in Windows turns out to be too old on many computers
- To do it by itself for every photo, or every 360° one: 12 s and some megabytes each, for photos that nobody may look at closely. Clean and sharp ones even came out worse than with plain scaling
- To keep only the tiles that were looked at: nothing could be exported, and looking around would be soft first
**Consequences**:
- (+) Looking around in 360° photos is sharp
- (-) What's drawn is likely, and not what was there. Small faces and writing show that first, which is why Original is one key away
- (-) About 1 MB for every 4 million pixels in the library's folder
- (-) Thumbnails still come from the original, as nobody would see a difference

## [Technical] Pica on Linux and Windows

**Date**: 2027-01-01
**Status**: Decided. It works there, with everything that isn't listed as left out. How fast it is on a real computer still has to be measured
**Context**: The user wants Pica on Linux and Windows as well: browsing, culling, editing, JPEG and HEIC first. The Mac app mustn't change or get slower for it. Nobody here has such a computer, so GitHub's have to say whether it works.
**Decision**: One app for all three. What a system does in its own way is behind one interface each, with a file per system: `mac.rs`, `linux.rs`, `windows.rs`, and `other.rs` for what the last two share. The grid, the editor, the catalog and the whole interface are the same code.
- **Photos below the panels.** GPUI has `NativeView` only on macOS. On Linux, its renderer uses wgpu, as Pica's does, so both share one connection to the graphics card, and GPUI shows Pica's picture behind everything else. On Windows, a window has two layers, and Pica has the lower one. Both take small changes to GPUI's renderers, which are copies in `vendor`. Its `README.md` says what was changed.
- **Colors.** Everything is in Display P3, as on a Mac. Neither system is told that, so the last step turns it into sRGB. On Windows, a screen can have a profile, and then that says what the last step is: a table of 33³ colors, with a tetrahedron between them so that grey stays grey. So a screen that shows more than sRGB does, and one that was measured is right. It's looked at again when the window goes to another screen. With HDR, or where Windows takes care of colors by itself, a window is sRGB, and nothing brighter or more colorful.
- **Reading photos.** Without ImageIO, that's zune-jpeg for JPEG, libheif for HEIC, `image` for the rest, and moxcms for color profiles. All of it is built on Macs for the tests, too, which read the same photos in both ways and compare colors, sizes, dates and places. A JPEG is opened at a half, a quarter or an eighth of its size where that's enough.
- **libheif stays a file of its own**, and so does libde265. Both are under the LGPL, which asks for that. Linux has them in its packages. On Windows, they're next to `pica.exe`, and nowhere else is looked for them.
- **Exporting HEIC** takes an encoder that libheif can use. On Windows, kvazaar comes along, which is under a BSD license. The one that most others use, x265, is under the GPL, so Pica never brings it, but uses it on Linux if somebody has installed it. Without any, HEIC isn't offered. A quality means what it does for a JPEG: libheif's own numbers would make files several times as large, for something nobody sees. A test compares the two.
- **RAW** is shown as the JPEG that the camera put into it, as on a Mac. `crates/pica-library/src/media/raw.rs` finds the largest one: most files have lists like TIFF, Canon's newer ones are boxes like a movie, and Fujifilm's say it at the start. Where nothing does, as with Olympus, it looks through the file. Usually 1 MB and the JPEG are read, not what the sensor saw. Of 35 files from 12 makers, 34 showed the same picture as on a Mac, with the same camera, date and place. One phone had put none into it. Most sizes are the same, or have the sensor's edges in them; Panasonic's sensitivity (ISO) isn't read.
- **A DNG without a JPEG**, or with only a small one for lists, is developed from what the sensor saw (`crates/pica-library/src/media/develop.rs`), as ImageIO does on a Mac. That's what phones write, and it's a small part of what other RAW files would take: the file itself says what its numbers, colors and lens need. How bright things get was measured with a scale of greys that ImageIO developed. Of 15 photos from phones, those whose lens needs no correction differ by 1 to 5 of 255 steps. ImageIO ignores that correction in the others, which are darker in their corners on a Mac. A whole photo takes 25 to 55 ms. Newer ones that are packed as JPEG XL aren't read, and say so.
- **AVIF** is read by libheif as well, with a decoder for AV1: aom, under a BSD license. It's next to the others on Windows, and a package on Linux.
- **The Trash on Linux** is the one that desktops share, with the note that lets them put things back. A drive that goes to the same place again is found by its number, as on a Mac.
- **The Recycle Bin on Windows** is filled the way File Explorer does it (`IFileOperation`), which says where a file went, so `Ctrl-Z` can bring it back. Windows deletes files for good when their drive has no Recycle Bin, or not enough room in it. Pica says no to that as soon as it's told, and doesn't rely on it: until a file is surely in there, it has a second name in its own folder (a hard link, or a copy on drives that have no such links), and gets its old one back otherwise. So on memory cards, rejects stay where they are, and Pica says why.
- **Keys** have `Ctrl` for `⌘`, and what Pica says about them does, too.
- **The menu** is behind a button in the corner, because windows there have none of their own. Some desktops, such as GNOME, draw no title either. Then Pica does, with buttons to close, shrink and grow the window.

**Left out for now**, and offered nowhere instead of failing. [PARITY.md](PARITY.md) has what each takes, and the order:
- Amazon Photos on Windows, as nobody has looked at where Amazon's app keeps its sign-in there, and on Linux, where there's no such app. Google Photos and iCloud Photos are [there](#technical-signing-in-to-cloud-libraries-on-linux)
- RAW without a JPEG in it, other than DNG

**How it's checked**: GitHub runs the same tests there as here, those with the real window too, on a screen that nobody sees. So far that's only on the branch `feat/linux-windows`: on 1 January 2027, a third of the window tests still failed on Linux, mostly because they click where a Mac has its buttons, and Windows was too slow to finish them. Without a graphics card, the processor draws. So they say that pictures are right, and nothing about speed. `pica --measure` does, on a computer with a card.

**Downloads**: every push makes all three, and starts the finished ones once. A release waits for all of them, so a version is the same everywhere. If GitHub had no Mac for one of them, "Re-run failed jobs" makes the release after all. `scripts/package.sh` puts them together: a folder in an archive, with the licenses of what's inside. Linux has to be as new as Ubuntu 24.04, because ONNX Runtime was built for that. Windows gets the files that Microsoft's compiler needs, which everybody may pass on.
**Alternatives Considered**:
- To develop all RAW: rawler can, but photos would look different from what the camera showed, and from how the Mac has them. It's under the LGPL, so it would have to be a file of its own
- Windows' own encoder for HEIC: nothing to pass on, but it takes two extensions from the store, and only works where the graphics card has one
- dav1d for AVIF: faster than aom, but vcpkg makes it a plugin in a folder of its own
- Photos in a window of their own behind GPUI's: they come apart while moving, and Wayland doesn't allow it
- Drawing photos into pictures that GPUI shows: each frame would go from the graphics card to memory and back
- To wait for `NativeView` on both: nobody has announced it
- Leaving the changes to GPUI's authors: worth offering them, but it takes as long as it takes
- `SHFileOperation` for the Recycle Bin: it doesn't say where a file went, or that it's about to be deleted
- Flatpak, Snap, MSI: nicer to install, each with rules of its own about folders and drives. They can come later, and would use the same build
**Consequences**:
- (+) A change to the grid or the editor is there on all systems
- (-) GPUI's updates need those changes again, on both
- (-) Copies of GPUI's renderers are 13,500 lines in this repository that aren't Pica's
- (-) On Windows, space from removed photos only comes back in pieces of 64 KB
- (-) The mouse stays visible in slideshows on Linux

## [Feature] Auto Picks and Clean Up without Apple's Vision

**Date**: 2027-01-01
**Status**: Decided, working. On Windows and Linux only
**Context**: On a Mac, Vision says how good a photo looks, whether it's a note, how people came out, and which photos show the same. Auto Picks, Auto Rejects, Clean Up, suggested albums and what Pica says on photos go by that, so Windows and Linux had none of them.
**Decision**: There, the model that finds photos by what's in them says all of it. It looks at every photo once anyway, and keeps 768 numbers for each.

| What Vision says | What it is there |
|---|---|
| How good it looks | How much closer those numbers are to six phrases for good photos ("high quality photo", "sharp focus, shallow depth of field") than to six for bad ones ("low quality photo", "a cluttered messy scene"). Pica's own measure of sharpness takes up to .6 off, as the model sees photos so small that it hardly notices blur |
| Whether it's a note | It has **Documents** or **Screens** in it, as on the page of things |
| What it looks like | 256 bits that say which side of 256 random directions the numbers are on, as with Vision's own |
| How people came out | How clear and how large the faces are that [Pica has found](#feature-pica-knows-whos-in-photos), if it may look for people |
| Where people are, for slideshows and collages | The same faces, turned and cropped with the photo. Without any, it's the middle |

- **The model is a download of 690 MB**, so the first click on any of these asks for it, and then goes on with what was clicked. Nothing is suggested before. With it, search by content works, too.
- **The Mac keeps Vision**: it's there already, a bit better, and nothing has to be downloaded.
- Photos that somebody waits for are looked at first.
- All limits are the same on all systems, as the numbers are on Vision's scale.

**Measured** with 5,000 public photos from COCO, next to what Vision says about them:

| | |
|---|---|
| How good photos look, in the same order (Spearman) | .65 |
| A blurred version of a photo is worse / a shaken one / a dark one | 100% / 96% / 98% of 400. Vision: 100% each |
| A tilted one is worse | 49%, so it doesn't notice. Vision: 85% |
| Bits that differ between two shots of one thing, in the middle | 18. Vision: 18 |
| The same for two photos that have nothing in common | 78. Vision: 90. The limits are 36 and 40 |
| The middle of the people, next to Vision's | 2.4% of the photo away for half of them |

And 60 photos in four versions each, two of them blurred or dark: the 60 groups were found, and all picks were among the better ones.
**Alternatives Considered**:
- To learn from Vision's answers: .77 instead of .65, but this would be a copy of Apple's work in a public repository
- A model made for judging photos: one more download, and those with a free license are for other image encoders than this one
- Clean Up without the model, for copies, duplicates and blurry photos only: two kinds of Clean Up to explain
- Simple ways to find what stands out in a photo, for slideshows: contrast and color were further from Vision's answer than the middle is
**Consequences**:
- (+) Tests of all this run on all three systems
- (-) About 25 ms for each photo on an M4 Pro, so 100,000 take 40 minutes there, and longer on most computers. Vision needs 13 ms
- (-) Closed eyes aren't noticed
- (-) The phrases know what photos usually are: a messy room looks bad to them, whoever lives there

## [Technical] Videos on Windows

**Date**: 2027-01-02
**Status**: Decided. Tests play, hear and save them on GitHub's Windows, which has no graphics card and no speakers. On a real computer, they still have to be tried, above all those of iPhones
**Context**: Videos, Live Photos, music in slideshows and slideshows as videos were only there on a Mac, because AVFoundation does all of that. Half of a trip was missing on Windows.
**Decision**: Media Foundation does it, which is a part of Windows. What's shown, when and where is the same code as on a Mac: only reading, playing and writing are each system's own.

- **It's loaded when it's needed**, and only from Windows' own folder. Windows N, which is sold in Europe, comes without it. If Pica was linked to it, it wouldn't even start there. Now it says what's missing.
- **Pica has a player of its own**, because those of Windows draw into a window or a picture of theirs, which would be above the photos and couldn't be zoomed. A thread reads pictures a little ahead, and the sound says what time it is: a picture that comes late is left out, and nobody hears a gap. Without speakers, a clock does.
- **The graphics card decodes** if it can, and the processor otherwise. Pictures go through memory from there to wgpu, as they're made by another interface. They're small for that: how bright each pixel is, and the colors at half the size.
- **Colors are those that macOS makes**, which has its own idea of how videos look. That was measured with pictures of every brightness, for usual videos and both kinds of HDR, and a shader does the same. So a video looks the same on both, and next to its photo.
- **HEVC** is what iPhones and many others film in. Windows only has it with an extension from Microsoft's store, which most new computers come with. Without it, such videos are listed as grey pictures with their length, and [open in another app](#feature-videos-open-in-another-app-where-pica-has-no-player), while Pica says what's missing. Once it's there, they get their pictures by themselves.
- **When it was filmed**, and what belongs to a Live Photo, Pica reads from the file itself, as Windows only says the world's time.
- **Saved slideshows** are H.264 up to 1080p and HEVC above, by quality, as on a Mac. Without a part of the graphics card that's made for it, the processor compresses them, and where nothing can write HEVC, it's H.264.

**Alternatives Considered**:
- FFmpeg or GStreamer: one way for Windows and Linux, and no extension for HEVC. But that's 50 MB or more to pass on and keep safe, and patents on HEVC and H.264 are paid for by Windows, not by those who bring their own decoder
- `MFPlay` or `IMFMediaEngine`: they'd keep time by themselves, but hand out finished pictures in colors of their own, and can't say when a video was filmed
- Sharing pictures between the two graphics interfaces without going through memory: possible on Windows, but it takes another way into wgpu for a few milliseconds, on a thread that nobody waits for

**Consequences**:
- (+) Nearly all of the player is tested on Macs as well, with videos that are made up
- (-) Two ways to play a video have to look the same. Tests compare their colors
- (-) AV1 and VP9 take extensions, too

## [Technical] Videos on Linux

**Date**: 2027-01-02
**Status**: Decided. Tests play, hear and save them on GitHub's Linux, with speakers that nobody hears. On a real computer, they still have to be tried
**Context**: Linux was the last without videos, Live Photos, music in slideshows and slideshows as videos. The player that [Windows got](#technical-videos-on-windows) is Pica's own, and only takes something that decodes.
**Decision**: GStreamer does that, which GNOME's own apps play videos with, so most desktops have it.

- **It's looked for when it's needed**, as libheif and WebKitGTK are. Without it, Pica starts, and videos are listed as grey pictures and [open in another app](#feature-videos-open-in-another-app-where-pica-has-no-player). Which formats it knows depends on its plugins, and Pica says which are missing.
- **What it does is a line of text**, such as `filesrc ! decodebin ! videoconvert ! appsink`. It decodes ahead on threads of its own, with the graphics card where there's a plugin for that, and otherwise without. Everything after that is shared with Windows: when a picture is due, its colors, and how sound is brought into one form.
- **Sound** goes to PulseAudio, which PipeWire also is for apps, or else to ALSA. It's told to keep less than what Pica writes ahead. Otherwise it asks for sound that isn't there yet, and there are gaps.
- **Saved slideshows** are always H.264, by quality with x264. Where that isn't there, which is so on systems that are careful about patents, it's OpenH264 or the graphics card.

**Alternatives Considered**:
- FFmpeg: its libraries have another number with every version, and what's in their structures moves, so a program that finds them at run time has to know each. GStreamer's have been the same since 2012. And it only decodes: speakers would be another library
- To bring either along: 50 MB or more, and patents, as on Windows
- GStreamer's crates for Rust: they link to it, and Pica wouldn't start without it
- GStreamer's own player (`playbin`): keeps time by itself, but then Linux would be the only one where nobody can test what happens to a late picture

**Consequences**:
- (+) One player for Windows and Linux, which is tested on Macs, too
- (-) Three ways to decode have to look the same. Tests compare their colors
- (-) What a video can be depends on what's installed, and Pica can only say so

## [Feature] Videos open in another app where Pica has no player

**Date**: 2027-01-02
**Status**: Decided. It works on a Mac that pretends to have no player. Since videos play on [Windows](#technical-videos-on-windows) and [Linux](#technical-videos-on-linux), it's for those in a format that the system doesn't know, also on disks and drives
**Context**: On Windows, cloud libraries show their videos, with a picture and how long they are. Both come from the service, so a video looks as if it could be played. Without a player, or without what it takes for that format, it can't.
**Decision**: The button over such a video, or `Space`, gets the original and opens it in the system's own player. It says so below the button, because another app comes to the front.
- **Only what's called like a video is opened.** The system looks at a file's name to find an app for it, and in the cloud that can be any name. A `film.mp4.exe` would be started.
- **It's gone when Pica quits**, like those that are watched on a Mac. Hidden ones already go when hidden photos are locked again, or when another video is opened. If the other app still has one open, Windows doesn't let go of it, and Pica deletes it the next time it starts.
- **Slideshows show its picture**, for as long as a photo. Until now, they got the whole video first, and then said that it can't be played.
- `--videos elsewhere` makes a hidden run on a Mac do all this, and say what it would open instead of doing it.
**Alternatives Considered**:
- To only say what's missing: Windows' own player offers to get it, and others, such as VLC, don't need it
- To only offer a download: it's there, but nobody looks for it after pressing play
- The smaller versions that services make for their own players: they'd start sooner and need no extension. A good next step for iCloud
**Consequences**:
- (+) Videos can be watched there
- (-) All of a video has to arrive before it starts
- (-) The other app's list of what was played last has its name, also if it's hidden in the cloud
- (-) If there's no app for a video, Pica doesn't get to know that

## [Technical] Signing in to cloud libraries on Windows

**Date**: 2027-01-01
**Status**: Decided. Tests sign in on pages of their own there, and Google's and Apple's pages open; with real accounts, it still has to be tried
**Context**: The user wants Google Photos and iCloud Photos on Windows, too. Both need a page to sign in on, and a safe place for what comes of it. Everything else about them is the same code on every system.
**Decision**:
- **The page** is in Edge's web view (WebView2), which comes with Windows, in a window over Pica's. What may open there, when it's done and what's said is the same as on a Mac, in `crates/pica/src/webpage.rs`; only the view is each system's own. It's always a private one: cookies are in memory and gone with the page. Versions that can't do that, or Windows without Edge, get the steps for the user's own browser instead. What else the view writes is in a temporary folder, which goes as soon as Edge lets go of it.
- **The sign-in** is in Windows' Credential Manager, which encrypts it for the user. An entry has room for 2560 bytes, and iCloud's cookies need more, so one sign-in is in several. A last entry says which, and changes last, so there's always a whole one.
- **Hidden photos** need somebody who asks whose they are, which is [Windows Hello](#feature-hidden-photos-stay-hidden).
- **Videos** are fetched when they're played, as on a Mac.
**Alternatives Considered**:
- A file that's encrypted with the same key (DPAPI), as browsers have: as safe, but AGENTS.md says no files, and the user can see and delete entries of the Credential Manager
- wry, which has a web view for every system: another way to do what's there on the Mac, and most of it isn't needed
- Only the user's own browser: it works, but copying a cookie is nothing for most people
**Consequences**:
- (+) The same page on both systems, with the same rules
- (-) Microsoft's loader for the view is linked in, under a BSD license
- (-) Google may turn away this view as well, and then the browser is the way

## [Technical] Signing in to cloud libraries on Linux

**Date**: 2027-01-02
**Status**: Decided. Tests sign in on pages of their own there, and keep a sign-in in a real keyring; with real accounts, it still has to be tried
**Context**: As on Windows, it takes a page to sign in on and a safe place. Linux has both on most desktops, but on none for sure.
**Decision**:
- **The page** is WebKitGTK's view, in a window of a second process, which is Pica's own program started with `--sign-in-page`. GTK and GPUI both want to run all windows of a program, and this way neither knows of the other. The process only says one line at the end: what the sign-in is, that the user has cancelled, or that they'd rather use their browser. It closes as soon as Pica doesn't want it any more or is gone. What may open there is the same as elsewhere, in `webpage.rs`.
- **Nothing new has to be installed for Pica to start**: GTK and WebKitGTK are found while the page opens, as libheif is. Without them, or with a version before 2.42, the user gets the steps for their own browser.
- **The sign-in** is in the user's keyring, through the Secret Service that GNOME Keyring, KWallet and KeePassXC have in common. GPUI uses the same crate for it, oo7. Each sign-in is one item, which a newer one replaces as a whole. If there's no keyring, connecting says so, and nothing is kept anywhere else.
**Alternatives Considered**:
- The page in a thread of Pica: GTK allows it, but WebKit's memory stays, and if it crashes, so does Pica
- Linking WebKitGTK, or its crates for Rust: Pica wouldn't start without it
- GTK 4 and WebKitGTK 6: newer, but not there on as many systems. Worth a second look once the older one goes
- A file of Pica's own that's encrypted, for those without a keyring: its key would have to be somewhere, too
**Consequences**:
- (+) The same page on all three systems, with the same rules
- (-) WebKitGTK doesn't say whether an address is for the whole page or a part of it. So a page that only may be a part is stopped a moment later, as it comes
- (-) On Wayland, the page is a window next to Pica's, and not fixed to it
- (-) The view draws without the graphics card, as some drivers leave it white

## [Technical] Hidden photos on Linux

**Date**: 2027-01-02
**Status**: Decided. A test on GitHub's Linux types the right password, and a wrong one. The window in which a desktop asks still has to be seen
**Context**: [Hidden photos](#feature-hidden-photos-stay-hidden) are shown once the system says who is there. Linux has nothing for apps like Touch ID or Windows Hello. What all desktops have is polkit, which asks for a password or a finger when something takes more rights.
**Decision**: Polkit asks for the user's own password, each time. Pica never gets to see it, and is only told yes or no.
- **It takes a file in `/usr/share/polkit-1/actions`**, which says what's asked for and in which words. Only an administrator can put it there, and Pica is installed without one. So it's next to the program, and the first time, Pica says which command to type. Until then, hidden photos stay locked. A package of a distribution would bring it along.
- **Pica doesn't put it there by itself**, although polkit could ask for that as well. Another program of the same user could change the file right before, and have more rights than anybody meant to give.
- **Anything but a clear yes is a no**, also if there's nobody on a desktop who could ask, which Pica then says.
- **Whether somebody is still there** is what's done in Pica's window, as every desktop has another way to say how long nobody has touched the computer. So hidden photos are locked three minutes after the last move there, also while somebody works elsewhere.
**Alternatives Considered**:
- PAM: knows the user's password without any file, but Pica would have to take it, and it learns none
- One of the questions that are there already, such as that for changing one's own password: it would ask for something else than what happens
- A keyring of its own that's locked each time: the desktop asks for its password, but that's one more to remember, and there's a checkbox to never ask again
- To lock the screen, and to go on once it's unlocked: works nearly everywhere without a file, and everybody would wonder what has happened
- A fingerprint reader by itself (fprintd): only on some laptops
**Consequences**:
- (+) The same question on every desktop, with a finger where that's set up
- (-) One command to type, once

## [Feature] Links to photos in cloud libraries

**Date**: 2027-01-01
**Status**: Decided. Works with pretend services; neither kind was tried with a real account yet
**Context**: The user wants to copy a link to a photo in a cloud library: one that opens it for themselves, and one to share.
**Decision**:
- **Two kinds, never mixed up.** A link for oneself is the address of the photo on the service's own site. Making one changes nothing and asks nobody. A link for anyone is a change to the cloud library, so it's asked about each time, with what others get: the photos without signing in, perhaps the originals with where they were taken, and not what was changed in Pica.
- **For oneself**: Amazon Photos, Google Photos and iCloud Photos. The addresses are those that their web apps make. Google's opens with the first account in the browser.
- **For anyone**: only Amazon Photos. The photos go into a container of Amazon's kind `SHARED_COLLECTION`, and the link is to that. A link to the photo itself can be made as well, but Amazon's page for shared things lists what's inside, and calls such a link invalid.
- **Stop Sharing** takes the photos out of the container, looks whether it's empty, and moves it to Amazon's trash. The photos stay where they are. It's checked that it is such a container before, so that no photo or album goes. Undoing that puts the same photos back under the same link.
- **What's shared is remembered here**, in the tables `link` and `link_file`. The same photos give the same link again, unless it was stopped. What's shared is listed under Shared, and said in the toolbar and the info of each photo. Hidden photos aren't in that list.
- **If stopping fails, it says "Still shared"**, and the link stays in the list.
- **Up to 500 photos**, as sharing everything would only be two keys away.
- **The address counts as a secret**: it's in no log line, and only on the clipboard and in the catalog. If something else was copied while a link was made, that stays on the clipboard.
**Alternatives Considered**:
- Google: links for others need an album that's shared, and making one needs a proof from Android (DroidGuard) that Pica doesn't fake
- iCloud: its web app can make links that work for 30 days. Possible later
- Deleting the container for good, which also ends a link: needs a request that `pica-cloud` doesn't have on purpose, and can't be undone
- Amazon's newer links, which are to a group: that has members and invitations, which is more than a link
- Uploading a smaller copy with the changes and sharing that: others would never get the original, but the cloud library would fill up with copies
**Consequences**:
- (+) Nothing is shared by a slip of the hand, and nothing stays shared unnoticed
- (-) Amazon's own site calls this kind of link an earlier one. It may stop making them
- (-) Links that were made elsewhere aren't listed, and can't be stopped here
- (-) Closing Amazon Photos in Pica doesn't stop its links. They're known again once it's connected
- (-) Who has downloaded a photo keeps it

## [Feature] Photos in slideshows have depth

**Date**: 2027-01-02
**Status**: Decided
**Context**: The user wants to try models such as Depth Anything in slideshows: photos that become surfaces in space, and a camera that moves past them a little.
**Decision**:
- **A switch for all effects.** "3D" (`D`) goes with every effect but those in which photos turn in space, as those are cards. What's near then moves further than what's far away, by up to 3.2% of the width while a photo is up, and the camera comes or goes a bit. What the photo is of stays in its place. Another way each time: to the right or the left, up or down, closer or away.
- **And an effect of its own**, "3D Perspective", because the switch is so quiet that the user asked where the 3D was. There, a photo is a window into what was in front of the camera, and all of it is on the screen with its own blurred colors behind it. The camera goes around what the photo is of, by 15° to each side, so that what's in front of it and what's behind it move in opposite directions, and walls and the ground turn. It always goes the same way around, and swings on 17° further while one photo fades into the next, so both changes are one movement.
- **How deep it is depends on what the photo is of.** The farthest is always as far behind that, if there's room. Otherwise, a loudspeaker at the front of a stage makes the singer and the wall one thing.
- **The mouse looks around.** The view follows it, also while it's paused. From one side to the other, what's near moves by up to 14% of the width against what's far away, and by more on tall photos. That's four times as far as what the camera does by itself: who moves the mouse wants to see it.
- **The window turns with what's in it.** Its edges are as near as the left and right edge of the photo are, so those hardly move against it. The camera is always a little above the middle, as from below one could see that there's nothing under the ground. However far somebody goes, a photo is as large as it can be so that its corners stay on the screen, which is mostly some 80% of it.
- **Depth Anything V2, small**, with 8 bits for each number: 27 MB, downloaded after a question, as all models are. It looks at the thumbnail, so edits are in it, for 0.1 s on four threads of the CPU, and ahead of time for the next photos. Nothing of that is kept, unless it's for [a blur](#feature-blur-for-what-isnt-in-focus).
- **The photo isn't a mesh.** A shader follows each line of sight into the photo until something is in the way (24 steps, then 6 halves of one). Before that, once for each photo, depths get the edges of the photo, as the model only sees 500 pixels, and what's near gets 4 of 1536 pixels wider, so that no seam of it stays behind.
- **What was hidden** goes on like what can be seen next to it, with less detail the further it is.
- **If depths are late**, a photo is flat and gets them over 1.2 s. Nothing waits for them, and nothing jumps.
- **With the switch, the photo is a little larger** than it would be, so that its edges aren't seen: by up to 17%, and mostly by less than a tenth. For half of what the mouse does, it isn't, and beyond its edges it's there once more the other way around, with less detail.
**Alternatives Considered**:
- Depth Anything V3, small: newer, but 105 MB, half a second to open, and in the form there is for ONNX its edges were soft and skies were near
- The full numbers of V2: 99 MB for the same pictures in the same time
- Its larger versions: may not be used for anything commercial
- A grid of triangles, as with three.js: edges get teeth, and things that are apart are connected by stretched skin
- Going around a photo that fills the screen: that was the first version. It cut off heads, and nobody could tell that it was the photo that turned
- What's near coming out of the window: its edges became ragged wherever the model wasn't sure
- Filling what was hidden with a model that paints: seconds for each photo, for strips of 40 pixels
- Filling it with an average of what's around: that had another color than what's right next to it, which looked like a halo
**Consequences**:
- (+) A frame takes 1.0 ms instead of 0.9 (99th: 2.1 ms, worst: 4 ms), at 2880 × 1800 on an M4 Pro
- (+) Videos that are saved have it, too
- (-) Hair, fences and glass aren't cut out well. They move with what's behind them, or the other way round
- (-) Each photo needs 40 MB more on the graphics card while it's up

## [Feature] All photos of a slideshow on a wall

**Date**: 2027-01-02
**Status**: Decided
**Context**: The user wants to see photos in a grid that opens them, and walls that lean with the mouse, as in Airtight's TiltViewer.
**Decision**:
- **Photo Wall** is an effect like others. All photos hang on one wall, in rows that are as wide as each other, from the same layout as the gallery. A camera goes from one to the next: it steps back until both are seen, leans to where it goes, and comes in again. The others get little light while one is up.
- **Every other row goes to the left**, so that the next photo is always beside the last. Otherwise, the camera would have to go back along the whole row each time.
- **From afar** (`W`, or a click on the photo), some 30 of them are seen. The wall leans with the mouse, the photo below it stands out, and a click goes there. Arrows and `Enter` do the same, scrolling goes up and down, and `Esc` goes back. The show pauses for it. The controls only come if the mouse is at the bottom, or they'd hide photos.
- **The wall is as wide as what's seen of it from afar**, and gets higher with more photos. So there's only one way to scroll.
- **A new way begins before the last one ends**, without a jerk: each is a mix of where the camera would be otherwise, and where it goes.
- **A show begins with all of it**, also in saved videos.
**Alternatives Considered**:
- Squares, as in TiltViewer: crops most photos, and then shows something else when they open
- Going all the way from the last photo back to the first: with hundreds of photos, nobody can follow that. What's further than two and a half screens comes out of the dark
- A page of photos at a time: the camera couldn't go to the next page
**Consequences**:
- (+) 1.0 ms for a frame, 2.1 ms the 99th percentile and 3.3 ms the worst, at 2880 × 1800 on an M4 Pro. From afar: 0.7, 2.4 and 4.7 ms
- (-) From afar, photos are thumbnails of 512 pixels, which a large screen could show a little sharper
- (-) Photos on a wall have no depth, as it turns
- (-) A wall has 10,000 photos at most. After that comes another one

## [Feature] A long wall to fly along, also from the grid

**Date**: 2027-01-02
**Status**: Decided
**Context**: The user asked for what PicLens did, later called Cooliris: three rows of photos without an end, which swing into perspective while one flies along them. First in slideshows, and then whatever of that is good for the gallery.
**Decision**:
- **"3D Wall" is the second kind of wall**, next to the one of [Photo Wall](#feature-all-photos-of-a-slideshow-on-a-wall), and everything but where photos hang is the same: the camera, a click that opens a photo, and how the next one comes.
- **Three rows, each as full as the others.** A photo goes where the wall is shortest. So photos keep their shape, and the next one is always near. Fewer than six are in one or two rows, as they'd be a column otherwise.
- **It swings around as fast as somebody flies**, by up to 38°, and what they fly to is further away, so more of that is seen. When they stop, it faces them again. The mouse only turns it a little, as it's for pointing here.
- **Two fingers, a wheel, a hand or a handle.** The hand takes the wall along, and it rolls on once it's let go of. The handle below it gets anywhere. Arrows, `Home`, `End` and the pages do, too. Flights of more than six screens begin nearer, as all of that is only a blur.
- **A shiny floor** shows the lowest row, as Cover Flow has it.
- **In the grid, it's one button away** (`⇧W`), with the same photos in the same order. It isn't an arrangement such as the gallery: it covers everything, and Pica doesn't start with it. A click opens a photo, `Esc` goes back to the wall and then to the grid, where the photo is chosen that was meant last. Picks and stars go to the one that the mouse is on. What slideshows look like isn't changed by that.
- **Who chooses it in a slideshow sees the wall at once**, and the show waits. That's what it's for. With `Space` it plays.
**Alternatives Considered**:
- Tilting the grid itself while it scrolls: it's for finding photos, and squares that lean are harder to look at. It would also take the flat path away that makes a million photos fast
- Cells of the same size, as PicLens had: bars next to most photos, or parts cut off
- Columns from top to bottom, one after the other: wide photos would leave holes
- The other effects as arrangements: they show one photo at a time, and for that there's the viewer
**Consequences**:
- (+) Flying as fast as possible takes 0.9 ms for a frame, 2.2 ms the 99th percentile and 4.0 ms the worst, at 2880 × 1800 on an M4 Pro
- (+) 100,000 photos hang on one wall, which takes 3 ms. After that comes another one
- (-) Nobody sees on the wall which photos have a star
- (-) Photos are thumbnails of 512 pixels there, as on the other wall

## [Feature] Blur for what isn't in focus

**Date**: 2027-01-02
**Status**: Decided
**Context**: Knowing how near things in photos are is good for three things: what's near moves further, a camera goes around it, and what isn't in focus gets blurred, as with a large lens. The user asked for the first two and named the third.
**Decision**:
- **"Lens Blur" is a part of every edit**, with two sliders: how much blur there is, and what's in focus. So it can be undone, copied to hundreds of photos, saved in a look, compared with the original, and is in thumbnails, slideshows and exported files.
- **A click on the photo chooses the focus** (`⇧F`). Dragging over the photo moves it, until `Esc`.
- **Zero is what the photo is of**, not a distance. -100 is the farthest and 100 the nearest. That way, the same edit is right for another photo, too. What a photo is of comes from the same place as for slideshows; without that, it's whatever is in the middle.
- **Blurred before anything else is done to the photo**, in linear light, as a lens would. Each pixel looks at 112 places around it, and only takes light from those that are blurred that far. What's in focus never bleeds into what's behind it, but something near that's blurred does go over its own edge. Places that are almost white count up to seven times, which makes discs of lamps.
- **Once for each change, at 1152 pixels**, and mixed with the photo's own pixels. Where the blur is smaller than one of those pixels, a smaller version of the photo takes its place. Zooming and all other sliders don't need it again.
- **Depth is found before any edit, and kept in the catalog**: a photo has to look the same tomorrow, without the model, or with another one. With a byte for each place, it's some 50 KB for each photo that has a blur. In slideshows, nothing is kept, as nobody would notice another depth there.
- **The same model**, so it's 27 MB once, after a question. The one click that was made before it's there counts when it is.
**Alternatives Considered**:
- A distance for the focus: wrong for every other photo it's copied to
- Blurring at the photo's own size: 16 times the pixels for something that has no detail
- Separate blurs across and down: fast, but dots become squares or stars
- Cutting out people with Vision: only people, only on a Mac, and everything else is blurred the same, near or far
- Blurring the background in 3D Perspective by itself: it would change photos without being asked. Those with a blur have it there, too
**Consequences**:
- (+) 4.6 ms for a frame in which the focus changes, 5.5 ms the 99th percentile and 6.2 ms the worst, at 2880 × 1800 on an M4 Pro
- (-) Hair, fences and twigs can be sharp where they shouldn't be, or the other way round
- (-) The histogram is that of the photo without a blur
- (-) None in 360° photos while looking around
- (-) The catalog has version 16, which older versions of Pica don't open

## [Performance] A pipeline for what each photo needs

**Date**: 2027-01-02
**Status**: Decided
**Context**: On Windows without a graphics card, as on GitHub, drawing an open photo took 400 to 550 ms, and getting its shader ready 1.3 s at every start. Everything a photo could need is in one shader, which asks for each pixel what's wanted. Microsoft's compiler, and what stands in for a graphics card, do most of the rest anyway: a photo that fills the window was also read as if it were tilted, and as if it were a 360° photo.
**Decision**:
- **Still one shader, with four pipelines**: for a photo as it is, one with edits, one that's turned in space, and one to look around in. Each can do all that those before it can, and they only differ in three constants.
- **Only the first is made at the start**, the others right after that on another thread. Whoever needs one earlier makes it, or waits for it.
- **Sixteen pixels are read one by one** when a photo is shown larger than it is, instead of nine reads between pixels. The result is the same.
**Alternatives Considered**:
- Microsoft's newer compiler: 170 ms instead of 410 ms for the old shader, but a file of its own to ship, and no better than the old one for the new shader
- Fewer reads for photos that are shown larger: faster, but not as crisp
**Consequences**:
- (+) 90 ms instead of 520 ms without a graphics card for a photo that's shown larger, and 95 ms instead of 380 ms for one that's smaller. The shader for the first photo is ready in 60 ms instead of 1.3 s
- (+) Also faster on a Mac: 0.9 ms instead of 1.6 ms for a photo that's shown larger on a 5K screen, with an M4 Pro
- (-) A test has to make sure that all four draw the same

## [Technical] Everything is a command

**Date**: 2026-12-28
**Status**: Proposed
**Context**: MCP and AI-assisted culling are on the roadmap.
**Decision**: Search, rate, tag, stack, edit and export are typed commands on a core library with no UI. Buttons, shortcuts, tests, undo and a later MCP server all call the same ones. The MCP server will be local only, and can't delete originals.
**Alternatives Considered**: Adding an API afterwards, which is how v1 ended up with 110 commands and 102 mirrored routes.
**Consequences**:
- (+) MCP is a thin layer when we get to it
- (-) UI code can't take shortcuts into the database

## Build order

1. **Grid**: done, apart from the gaps above
2. **Real library**: done. Catalog, drives, two-pass import, timeline with dates, Amazon Photos, Google Photos, several accounts, Google Takeout, versions across services, changes in the cloud, all photos at once, iCloud Photos. Still to do: a try of iCloud and of the changes on real accounts
3. **Editor**: done. Sliders, curves, mixer, looks, crop, batches, export. Moved ahead of culling, because it uses the viewer too
4. **Culling**: mostly done. Stars, pick and reject, filters, comparing similar shots, stacks, rejects to the Trash, duplicates and other photos that could go
5. **Ways to look**: gallery, events, the timeline, the map and suggested albums are done. Still to do: naming events, noting by hand where photos were taken
6. **AI and MCP**: suggestions by sharpness, looks and faces are done. Search by content, things, captions and people are done, too. Still to do: closed eyes; text in photos; MCP server
