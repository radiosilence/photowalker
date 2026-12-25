# photowalker

Geotags photos from a recorded walk, by matching when each was taken to where you were. It is an app for macOS and Linux, a Lightroom Classic plug-in and a command, and takes walks from Strava or from GPX, TCX and FIT files.

With Strava there is no cable: the watch syncs as it always does; you open the photos, check what it found and tag them.

## The app

| | Download from [the latest release](https://github.com/radiosilence/photowalker/releases/latest) |
|---|---|
| macOS 26 or later, Apple silicon | `Photowalker.dmg` |
| Linux, any distribution with glibc 2.35 | `photowalker-gui-x86_64.AppImage` or `photowalker-gui-aarch64.AppImage` |
| Ubuntu 22.04, Debian 12 and later | `photowalker-gui_*_amd64.deb` or `photowalker-gui_*_arm64.deb` |

On a Mac, Homebrew installs it too:

```sh
brew install --cask radiosilence/tap/photowalker
```

The first time, it asks you to connect Strava, whether to show maps, and which time zone home is in. Each can be skipped, and changed later in Settings.

Then choose a folder or photos, drop them on the window, or pick a card or disk from the list. It shows every photo it can work with, under the walk it was taken on, all of them ticked; those with a place show it on a small map, which opens the place in OpenStreetMap, Google Maps or Apple Maps. **Tag** writes the places of the photos that are ticked, into the files as [the command does](#at-a-terminal). Photos that already have a location are left alone unless you say to replace it.

The options beside the photos, or behind the button at the top of a narrow window, have the rest: track files instead of Strava, how far from a recorded point a photo may be, and [each camera's clock](#the-cameras-clock), with what it showed beside the time it was on the walk. A camera whose clock could be read two ways is not tagged until you choose.

It updates itself from the releases, which Settings can turn off; the `.deb` only says that there is a new version. Settings can also have it follow each change to `main`.

## The plug-in

It needs **Lightroom Classic** on macOS. The cloud Lightroom (once called Lightroom CC) has no plug-ins; use the app, or [the command](#at-a-terminal), on the files before importing them.

### Setting up

1. **Install the plug-in.** `mise run plugin:install` builds it and puts it where Lightroom Classic finds it. Or download `photowalker.lrplugin.zip` from a release, unzip it somewhere it can stay, and add it in **File > Plug-in Manager**. Take the release marked **Latest**: a newer one gets the plug-in and the Mac app, and the mark, once a Mac has built them.
2. **Connect Strava**, unless you will only use track files. In **File > Plug-in Manager > Photowalker**, press **Connect** and sign in, or run `photowalker connect` at a terminal. Leave the box for private activities ticked: it also lets the plug-in see the parts of a walk that a privacy zone hides.

Until Strava has reviewed photowalker's app, it lets ten people sign in. If Strava turns you away, or you would rather not go through [the service](https://github.com/radiosilence/photowalker/blob/main/crates/photowalker-auth/README.md) that holds the app's secret, use an app of your own: create one at [strava.com/settings/api](https://www.strava.com/settings/api), which needs a Strava subscription, with `127.0.0.1` as its **Authorization Callback Domain**. Then give its ID and secret to the app, under **Use a Strava app of your own**, or to `photowalker connect --own-app` [at a terminal](#at-a-terminal). The app, the plug-in and the command share one sign-in, and the plug-in has the command inside it: `photowalker.lrplugin/photowalker`.

If your Garmin does not reach Strava yet, link the two in Garmin Connect's settings, under connected apps.

### Using it

Select the photos, then **Library > Plug-in Extras > Geotag from Strava**, or **File > Plug-in Extras** in any module. **Geotag from Track Files** beside it asks for the files instead. macOS can give either a keyboard shortcut in System Settings > Keyboard.

- **Rides, runs and hikes count too**, and one selection can span several walks.
- **Photos that already have a location are left alone** unless you tick the box under **Adjust**.
- **Undo** takes the whole lot back.
- Locations go into Lightroom's catalogue, as an edit does. To put them in the files as well, use **Metadata > Save Metadata to File**.

## The camera's clock

Newer cameras record a time zone with each photo; older ones only what their clock showed, and abroad that may be local time or still home's. photowalker tries all three, uses the one that puts most photos on a walk, and says which it chose. Each camera's clock is read from its own photos, those that already have a location included. Home is the computer's time zone when you first connected Strava, since a laptop abroad moves to local time by itself; the app's settings, or `--home` at a terminal, say otherwise. If none fits, it tries a clock that missed the change to or from summer time. A track file's local time comes from where it was recorded. A file that holds several days counts as several walks.

When another reading would put photos somewhere else it says so; check a photo whose place you remember. If the other fits as many photos as the one it chose, or more, if the choice goes against a time zone the camera recorded, or if the clock would have to be an hour out for any to fit, the app and `photowalker tag` leave that camera's photos alone until you choose. `--camera X-T4` keeps an option to one camera's photos. A clock that was wrong some other way has to be put right by hand, in the app's options, under the plug-in's **Adjust** or at a terminal:

| The camera | At a terminal |
|---|---|
| Was left on the time of somewhere else | `--clock Europe/London` |
| Missed the change to or from summer time | `--clock +01:00`, what it was set to all along |
| Ran fast, or slow | `--fast 1h7m`, `--fast -90` (seconds) |
| Lost its date | `--fast -3650d` |

Photograph the watch's face at the start of a walk and you have the difference to the second. Only the location is put right: the photo keeps the time the camera gave it, which Lightroom can change with **Edit Capture Time**.

### Where a photo is put

Between two recorded points, on the line between them. Up to five minutes before a walk starts or after it ends, at that end. In a gap of more than two minutes, at the nearer end if that is within five minutes, unless the gap is an hour or less and starts and ends in the same place. Anywhere else, it gets no location.

## At a terminal

`cargo install photowalker` installs the command, on macOS and Linux, or `mise use -g cargo:photowalker` with mise. Each release also has it built: `photowalker-linux-x86_64.tar.gz` and `photowalker-linux-arm64.tar.gz`, which run on any Linux, and `photowalker-macos.tar.gz`. `mise run cli:install` builds it from a checkout.

```sh
photowalker tag ~/Pictures/cairo                      # walks from Strava
photowalker tag ~/Pictures/cairo --track walk.gpx     # or from files; --track repeats
photowalker tag *.JPG --track walk.fit --dry-run      # say where each would go, write nothing
photowalker tag . --clock Europe/London --fast 2m30s  # the camera's clock was wrong
photowalker connect                                   # sign in to Strava
photowalker completions zsh                           # or bash, fish, elvish, powershell
```

It lists each photo under the walk it was taken on, and accounts for the rest:

```
Morning Walk, 15 Dec 2026 09:42 to 10:56
View on Strava: https://www.strava.com/activities/7
  DSCF0001.RAF  09:52:00  30.01000, 31.00000
  DSCF0002.RAF  09:53:30  30.01150, 31.00000
  and 13 that already had a location

15 photos
    2  placed, in an .xmp file beside the raw
   13  already had a location and left alone; --replace changes that
```

A camera paired with a phone may already have put the phone's location in some of them, which can be a minute or more old. In a terminal that supports links, a photo's name opens the photo and its place opens a map.

Point it at everything if that is easier: photos taken away from any walk are left as they are. Strava is asked once for the list of walks between the first photo and the last, 200 to a request, and then once for each walk that has photos on it. It allows a hundred requests a quarter of an hour; past that, run the same command again later and it carries on from where it stopped.

Folders are searched all the way down, except for those that belong to an app, such as a Photos library or Lightroom's previews. `--clock`, `--fast` and `--slack` do what **Adjust** does, and `--replace` changes locations photos already have.

| Kind | Where the location goes |
|---|---|
| JPEG, DNG, TIFF | Into the file's own metadata; the picture and the rest of the metadata are untouched |
| RAF, CR2, CR3, NEF, NRW, ARW, SR2, SRF, ORF, ORI, RW2, RWL, PEF, SRW, IIQ, 3FR, ERF, GPR | Into the `.xmp` sidecar beside it, keeping any edits there. The raw file is never written |
| HEIC and the rest | Nowhere: it says so. The plug-in can place these, since Lightroom holds the location |

### From the camera to Lightroom

Put the card in the computer, or plug the camera in, and tag the photos where they are, in the app or at a terminal:

```sh
photowalker tag /Volumes/CARD/DCIM
```

Then import them. Only a few kilobytes of each photo are read, and only the location is written, so a slow card does not matter much; the exception is a JPEG with no room in its metadata, which is written out again whole. Many cameras do not appear as a disk over USB: copy the photos to a folder with Image Capture, which comes with macOS, and tag that.

Lightroom reads locations when it imports. For photos already in its catalogue use the plug-in, or **Metadata > Read Metadata from File**, which also replaces edits not yet saved to the file.

## How it is put together

| Path | What |
|---|---|
| `crates/photowalker-core` | Everything that decides, with no I/O: `track.rs` and `trackfile.rs` (where someone was), `clock.rs` and `matching.rs` (which walk a photo is on), `photo/` (reading and writing a photo's metadata) |
| `crates/photowalker` | The command, and what it shares with the app as a library: `walks.rs` gets walks from Strava (`strava.rs`, `cache.rs`, `connect.rs`, `credentials.rs`) or files, `files.rs` finds, reads and writes photos. `tag.rs` and `report.rs` are the terminal's side, `lightroom.rs` the plug-in's |
| `crates/photowalker-gui` | The app, in GPUI with [koan-kit](https://github.com/radiosilence/koan/tree/main/crates/koan-kit). `roll.rs` is the photos that are open and what is known of them, `photos.rs` and `options.rs` show it, and `packaging/` is what the bundles are made of |
| `crates/photowalker-auth` | The service that signs users in to Strava, holding the shared app's secret, and the Pulumi package that deploys it. Its [README](https://github.com/radiosilence/photowalker/blob/main/crates/photowalker-auth/README.md) has the rest |
| `lightroom/photowalker.lrplugin` | The plug-in: menus, dialogs and writing to the catalogue |
| `crates/photowalker/tests` | The command and the plug-in's Lua against a stand-in for Strava |

## Privacy

It talks to Strava and to photowalker's sign-in service, only when asked, and to neither when given track files. The service adds the Strava app's secret when you connect, when the sign-in is renewed and when you disconnect: it sees the sign-in as it passes and stores nothing, and never sees your walks. With `--own-app` it is not used. Walks read from Strava are kept in `~/.cache/photowalker` for a week, the longest Strava allows, so that a dry run and the real one read each once; the next run after that deletes them. Capture times and photos never leave the computer: Strava is asked for the activities between two dates. Map links go to OpenStreetMap, Google or Apple, which learn of a place only if you follow one. The app's small maps are drawn by OpenStreetMap, which can tell from the pieces asked for roughly where the photos were taken: they are off until you turn them on, and the pieces are kept in `~/.cache/photowalker-app` for a week. The app asks GitHub for new versions of itself unless you turn that off. The sign-in, and your own app's secret if you use one, are in `~/.config/photowalker/credentials.json`, readable by you alone, as the walks are; **Disconnect** revokes the sign-in and deletes it all.

MIT, but for the app, `crates/photowalker-gui`, which is AGPL-3.0-or-later, as koan-kit is. Not affiliated with Strava, Garmin or Adobe.
