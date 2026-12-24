# Changelog

## 0.0.1

### Added

- **`photowalker tag` geotags photo files without Lightroom.** Give it photos or folders: a JPEG, DNG or TIFF has its location written into it, and any other raw file gets it in the XMP sidecar, beside any edits already there.
- **Photos in Lightroom Classic are geotagged from walks on Strava.** Select them and choose Geotag from Strava: the plug-in finds the walks they were taken on, works out whether the camera's clock was on local time or home's, shows what it found and writes the locations in one step that Undo takes back.
- **Walks come from GPX, TCX and FIT files too.** `--track` at a terminal, or Geotag from Track Files in Lightroom, uses files instead of Strava, with no sign-in.
- **More raw files can be tagged.** Olympus, Panasonic, Leica, Hasselblad and others join Fujifilm, Canon, Nikon and Sony, and a camera's card can be tagged before importing from it.
- **A service that signs people in to Strava.** It holds the secret of a shared Strava app, which Strava wants for every sign-in and a downloaded program cannot keep.
- **Connecting Strava takes one click.** **Connect**, or `photowalker connect`, signs you in without a Strava app of your own; `photowalker connect --own-app` still uses one.
- **photowalker is on crates.io.** `cargo install photowalker` installs the command, and `photowalker-core` is the library that places the photos.
