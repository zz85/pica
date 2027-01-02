# Working on Pica

Pica is a personal photo browser and editor for macOS, and also for Linux and Windows, in Rust with wgpu and GPUI. Read `docs/REQUIREMENTS.md` for what it should do, `docs/DECISIONS.md` for how and why, and `docs/LESSONS.md` for what went wrong in v1.

## Rules

- **Never modify, move or delete an original photo** unless the user asks for exactly that. Only `crates/pica-library/src/trash.rs` moves them, and nothing deletes them.
- **Done means exercised.** Tests run the code and check its results. Rendering tests read pixels back. Never test by searching source files.
- **Keep every frame under 8.3 ms.** After touching the grid, run `grid-bench run` and compare it with `docs/DECISIONS.md`. The UI thread never waits for a disk, a decode or a lock held during either.
- **A cloud library only changes when the user does something to it**, and nothing there is ever deleted for good: photos go to the service's own trash. `crates/pica-cloud` has no request that could do more. Tests use pretend services, never the user's account. Only the app itself calls `pica_library::services()`, which has the real ones.
- **This repository is public.** Nothing from the user's own library goes in: no pictures, names, places, paths or exact numbers, also not in tests, documents or commit messages. Commits only have the address that's set for this repository.
- **Sign-ins stay in the Keychain**, Windows' Credential Manager or a Linux desktop's keyring. They're never logged or written to a file, and only go to the service's own addresses.
- **One of each thing.** Extend the existing renderer, pipeline or store instead of adding a second. No settings for things the app can work out; what's left is in `crates/pica/src/settings.rs`.
- **Photos never leave the Mac to be understood.** Models run here, and are only downloaded after the user says so, by `crates/pica-cloud/src/fetch.rs`. Tests use pretend models, which only know colors.
- **Pica only looks for a newer version of itself if the user wants that**, and only replaces itself when they say so. Tests get it from a folder (`--updates`), never from GitHub. `target/release/pica` never replaces itself.
- **The Mac comes first, and the others keep working.** What a system does in its own way is behind one interface, in `mac.rs`, `linux.rs`, `windows.rs`, and `other.rs` for both of the last. What a system can't do isn't offered there, see `HAS_VISION` and the like in `crates/pica-library/src/system.rs`. Shared code says `system::FILES` or `system::COMPUTER`, not Finder or Mac. GitHub builds and starts both with every push. Their tests run on the branch `feat/linux-windows` (`.github/workflows/tests.yml`), until all of them pass there.
- **Core code knows nothing about the UI.** Only `crates/pica` depends on GPUI.
- **Record decisions** in `docs/DECISIONS.md`: date, status, context, decision, alternatives, consequences.

## Commands

```bash
cargo test --release --workspace --features pica/shot   # with end-to-end tests
cargo clippy --release --workspace --all-targets --features pica/shot
cargo fmt --all

# The app, with a library of its own so yours stays out of it. test-photos isn't in
# the repository: any folder with a few dozen photos does
cargo run --release --bin pica -- test-photos --library /tmp/pica-try

# Builds with the feature "shot" would replace the app that the user runs, which is
# target/release/pica. Before those, put them somewhere else, without building
# everything twice, and run them from there
export CARGO_TARGET_DIR=/tmp/pica-hidden CARGO_BUILD_BUILD_DIR=$PWD/target

# See the interface without a screen: does something, then saves a picture.
# Each step waits until the app is at rest; "wait:3" waits for 3 seconds.
# "click:Show_In…" clicks on the button that says that, as it's elsewhere on other systems.
# Others are in crates/pica/src/shot.rs, such as drags, and what to answer
# when the app asks for a folder.
# Builds with this feature stay hidden and never take the focus. The user is
# working on this Mac, so don't open windows to check something
cargo run --release --features shot --bin pica -- test-photos --library /tmp/pica-try --shot /tmp/pica.png --press "right enter e"

# With pretend cloud libraries, which are folders (see crates/pica-cloud/src/pretend.rs).
# Runs with --shot never connect to real ones. With --today 2026-03-04, it's that day,
# and --window 1000x560 makes it the smallest window there can be. --videos elsewhere has
# videos open in another app, as those in an unknown format do, and only says which
cargo run --release --features shot --bin pica -- --library /tmp/pica-try --cloud amazon=/tmp/some-folder --shot /tmp/pica.png

# Speed. The first makes a library of 1,048,576 photos (5.4 GB); add a number for fewer.
# With "timeline" or "map" at the end, the second only measures that
cargo run --release --bin grid-bench -- build test-photos /tmp/pica-grid
cargo run --release --bin grid-bench -- run /tmp/pica-grid
cargo run --release --bin pica -- test-photos --library /tmp/pica-try --measure
cargo run --release --bin library-bench -- import /tmp/pica-new test-photos
cargo run --release --bin library-bench -- search /tmp/pica-try beach 2026
cargo run --release --bin library-bench -- days /tmp/pica-try

# Real models: how fast and how good they are, and what the things in things.rs mean.
# After changing their phrases, run "things". PICA_MODELS=/tmp/models has any run of
# Pica use those, unless it pretends: a hidden one does if the folder has a file "pretend"
cargo run --release -p pica-models --example models-bench -- speed /tmp/models test-photos
cargo run --release -p pica-models --example models-bench -- things /tmp/models
# Each way of making a photo larger: how long it takes, if it holds up drawing, and a
# picture of each in the folder
cargo run --release -p pica-models --example models-bench -- upscale /tmp/models test-photos/landscapes/landscape_01.jpg /tmp/upscaled
# How near things are in photos, and each photo from the left, the right and closer
cargo run --release -p pica-models --example models-bench -- depth /tmp/models test-photos/mixed /tmp/depth
# The same photos with what isn't in focus blurred
cargo run --release -p pica-models --example models-bench -- blur /tmp/models test-photos/mixed /tmp/blur
# How well people are told apart, with a folder of photos for each person, such as LFW
cargo run --release --bin library-bench -- people /tmp/models /tmp/lfw

cargo run --release -p pica-edit --example edit-bench -- speed test-photos/landscapes/landscape_01.jpg
# What Auto makes of photos: each of its parts, and all of them, next to each other
cargo run --release -p pica-edit --example edit-bench -- auto /tmp/auto.png test-photos/landscapes/*.jpg
# Each way from one photo to the next in a slideshow: how long it takes to draw, and six
# moments of it
cargo run --release -p pica-edit --example edit-bench -- mix test-photos/landscapes/landscape_0[12].jpg /tmp/mix.png

# A release, which is what scripts/install.sh gives to everybody: change the version in
# Cargo.toml, run any cargo command, commit, push, and push a tag with that version.
# Only when the user asks for one
git tag v0.2.0 && git push origin v0.2.0
# Its files are also what installed copies replace themselves with, so their names, the
# tag's form (v0.2.0), the bundle ID and what about.json says have to stay
# What GitHub builds with every push
scripts/bundle.sh target/release/pica dist
```

Commits follow conventional commits (`feat:`, `fix:`, `perf:`, `docs:`).

## Design

Dark and quiet: background `#1a1a1a`, panels `#242424`, borders `#333333`, accent `#0084ff`, secondary text `#888888`. Transitions take 150-300 ms; sliders respond instantly. Every action has a shortcut. The full design notes aren't in this repository.
