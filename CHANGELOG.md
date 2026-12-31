# Changelog

## 0.2.2

### Added

- **Homebrew installs the Mac app.** `brew install --cask radiosilence/tap/photowalker` takes the latest release, and the app then updates itself.

### Security

- **zbus 6.9.0 on Linux.** Another program of the same user could cut the app off from the desktop's D-Bus with one malformed message (RUSTSEC-2026-0724). The accessibility layer uses zbus 5, where 5.19.2 has the fix.
- **zbus 6.10.0.** Fixes RUSTSEC-2026-0740 where the Linux app uses zbus 6, as 5.19.2 does where it uses zbus 5.
- **zvariant 5.15.2.** Fixes RUSTSEC-2026-0741.
- **zbus 5.19.2.** Fixes RUSTSEC-2026-0740.

### Internal

- **The latest release is the newest one that has everything.** A release whose Mac app waited long enough for a Mac could finish after the next one and take its place.
- **Renovate alone updates dependencies.** Dependabot opened the same updates beside it.
- **Only `main` can publish to crates.io.** The publish job runs in a GitHub environment that no other branch may use.
- **Cargo dependencies updated.** `base64`, `notify`.

## 0.2.1

### Changed

- **`photowalker tag` uses colour to tell things apart.** Walks, photos and places each have one, and in the count of photos green was placed, blue already had a location, yellow is in doubt and red failed. They come from the terminal's theme, apart from the orange of a link to Strava.

## 0.2.0

### Added

- **An app for macOS and Linux.** It opens a folder, photos or a camera's card, shows every photo under the walk it was taken on with a small map of where, and writes the places of those that are ticked. It has a setup that can be skipped, each camera's clock beside the time it was on the walk, and what else the command's options do. It updates itself, and comes as a notarised DMG, an AppImage and a `.deb`.

### Internal

- **The app's test of the list of disks compiles on Linux.** Clippy refused it there, and no other system compiles it.

## 0.1.1

### Changed

- **`photowalker tag` says what it did.** It lists each photo it placed under its walk, with the time, a link to the place on a map and a link to the walk on Strava, then accounts for every other photo. It used to give only a count of those that "can be placed", even after writing them, and left photos that already had a location out of the walk they were taken on. A terminal also shows what is being read or written.

### Fixed

- **`photowalker match` no longer waits in silence at a terminal.** It is how the Lightroom plug-in asks for places, so it is out of `--help` and shell completions, and run by hand it names `photowalker tag`.

## 0.1.0

### Added

- **Releases have the command built for Linux.** Static binaries for x86-64 and arm64 are attached to each, which run on any distribution and bring their own time zones. A release no longer waits for a Mac: the plug-in and the macOS command are added when they are built, and the release is then marked as the latest.
- **Shells can complete the command.** `photowalker completions zsh` prints the completions, for bash, fish, elvish and PowerShell too.
- **A wrong camera clock is easier to put right.** `--clock` takes a time zone, such as `Europe/London`, and `--fast` takes `1h7m` or `-2d` as well as seconds.

### Changed

- **A walk is read from Strava once.** It is kept for a week, so a dry run and the real one use one request between them, and a run stopped by Strava's limit carries on where it left off. Disconnecting deletes the walks kept.
- **Tagging on a camera's card is much quicker.** A DNG, a TIFF, or a JPEG from a camera that leaves room in its metadata has only the location written to it, a few hundred bytes, where the whole photo was read twice and written twice. Other JPEGs are read and written once.
- **`photowalker tag` leaves a camera's photos alone when its clock is in doubt.** It does so if another reading of the clock fits as many of them as the one chosen, or more, if the choice goes against a time zone the camera recorded, or if only a clock an hour out fits any, and it gives the options to choose from. It used to say so and write the locations anyway.
- **Each camera's clock is read from its own photos.** Those from a phone and from a camera left on another time can be tagged together. `photowalker tag --camera X-T4` keeps to one camera's.

### Fixed

- **A tagged JPEG keeps its creation date.** It became the time of tagging, which changed the order of photos sorted by it.
- **Metadata with a damaged entry stays readable.** The entry could be moved to the front, where some programs then ignored all of the photo's metadata.
- **JPEGs from recent Nikon and Fujifilm cameras can be tagged.** These cameras fill their metadata up to the longest a JPEG allows, and were refused with "it has no room for a location". The location now goes in the filler.
- **`--fast` allows for summer time on the right date.** It was worked out from the date the camera showed, so an error that crossed a clock change put photos an hour out.
- **A second run no longer reads the clock from the leftovers of the first.** With only the photos away from the walk to go by, it could find a clock that put them on it.
- **A camera that missed the end of summer time is noticed in photos from both sides of it.** Those from after the change were left out without a word.

## 0.0.1

### Added

- **`photowalker tag` geotags photo files without Lightroom.** Give it photos or folders: a JPEG, DNG or TIFF has its location written into it, and any other raw file gets it in the XMP sidecar, beside any edits already there.
- **Photos in Lightroom Classic are geotagged from walks on Strava.** Select them and choose Geotag from Strava: the plug-in finds the walks they were taken on, works out whether the camera's clock was on local time or home's, shows what it found and writes the locations in one step that Undo takes back.
- **Walks come from GPX, TCX and FIT files too.** `--track` at a terminal, or Geotag from Track Files in Lightroom, uses files instead of Strava, with no sign-in.
- **More raw files can be tagged.** Olympus, Panasonic, Leica, Hasselblad and others join Fujifilm, Canon, Nikon and Sony, and a camera's card can be tagged before importing from it.
- **A service that signs people in to Strava.** It holds the secret of a shared Strava app, which Strava wants for every sign-in and a downloaded program cannot keep.
- **Connecting Strava takes one click.** **Connect**, or `photowalker connect`, signs you in without a Strava app of your own; `photowalker connect --own-app` still uses one.
- **photowalker is on crates.io.** `cargo install photowalker` installs the command, and `photowalker-core` is the library that places the photos.
