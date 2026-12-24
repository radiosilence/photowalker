# photowalker

Geotags photos from a recorded walk, by matching when each was taken to where you were. It is a Lightroom Classic plug-in and a command, and takes walks from Strava or from GPX, TCX and FIT files.

With Strava there is no cable: the watch syncs as it always does; you select the photos, choose **Geotag from Strava**, check what it found and press **Geotag**.

The plug-in needs **Lightroom Classic** on macOS. The cloud Lightroom (once called Lightroom CC) has no plug-ins; use the command on the files before importing them.

## Setting up

1. **Install the plug-in.** `mise run plugin:install` builds it and puts it where Lightroom Classic finds it. Or download `photowalker.lrplugin.zip` from a release, unzip it somewhere it can stay, and add it in **File > Plug-in Manager**. The newest release can be without it for some hours, since it and the macOS command are added once a Mac has built them.
2. **Connect Strava**, unless you will only use track files. In **File > Plug-in Manager > Photowalker**, press **Connect** and sign in, or run `photowalker connect` at a terminal. Leave the box for private activities ticked: it also lets the plug-in see the parts of a walk that a privacy zone hides.

Until Strava has reviewed photowalker's app, it lets ten people sign in. If Strava turns you away, or you would rather not go through [the service](https://github.com/radiosilence/photowalker/blob/main/crates/photowalker-auth/README.md) that holds the app's secret, use an app of your own: create one at [strava.com/settings/api](https://www.strava.com/settings/api), which needs a Strava subscription, with `127.0.0.1` as its **Authorization Callback Domain**, and run `photowalker connect --own-app` [at a terminal](#at-a-terminal), which asks for its ID and secret. The plug-in then uses that sign-in too, and has the same program inside it: `photowalker.lrplugin/photowalker`.

If your Garmin does not reach Strava yet, link the two in Garmin Connect's settings, under connected apps.

## Using it

Select the photos, then **Library > Plug-in Extras > Geotag from Strava**, or **File > Plug-in Extras** in any module. **Geotag from Track Files** beside it asks for the files instead. macOS can give either a keyboard shortcut in System Settings > Keyboard.

- **Rides, runs and hikes count too**, and one selection can span several walks.
- **Photos that already have a location are left alone** unless you tick the box under **Adjust**.
- **Undo** takes the whole lot back.
- Locations go into Lightroom's catalogue, as an edit does. To put them in the files as well, use **Metadata > Save Metadata to File**.

### The camera's clock

Newer cameras record a time zone with each photo; older ones only what their clock showed, and abroad that may be local time or still home's. photowalker tries all three, uses the one that puts most photos on a walk, and says which it chose. Home is the computer's time zone when you first connected Strava, since a laptop abroad moves to local time by itself; `--home` sets it at a terminal. If none fits, it tries a clock that missed the change to or from summer time. A track file's local time comes from where it was recorded. A file that holds several days counts as several walks.

When another reading would put photos somewhere else it says so; check a photo whose place you remember. **Adjust** sets the clock by hand, and corrects one that runs fast or slow: photograph the watch's face at the start of a walk and you have the difference to the second.

### Where a photo is put

Between two recorded points, on the line between them. Up to five minutes before a walk starts or after it ends, at that end. In a gap of more than two minutes, at the nearer end if that is within five minutes, unless the gap is an hour or less and starts and ends in the same place. Anywhere else, it gets no location.

## At a terminal

`cargo install photowalker` installs the command, on macOS and Linux, or `mise use -g cargo:photowalker` with mise. Each release also has it built: `photowalker-linux-x86_64.tar.gz` and `photowalker-linux-arm64.tar.gz`, which run on any Linux, and `photowalker-macos.tar.gz`. `mise run cli:install` builds it from a checkout.

```sh
photowalker tag ~/Pictures/cairo                      # walks from Strava
photowalker tag ~/Pictures/cairo --track walk.gpx     # or from files; --track repeats
photowalker tag *.JPG --track walk.fit --dry-run      # say where each would go, write nothing
photowalker connect                                   # sign in to Strava
```

Folders are searched all the way down, except for those that belong to an app, such as a Photos library or Lightroom's previews. `--clock`, `--fast` and `--slack` do what **Adjust** does, and `--replace` changes locations photos already have.

| Kind | Where the location goes |
|---|---|
| JPEG, DNG, TIFF | Into the file's own metadata; the picture is untouched |
| RAF, CR2, CR3, NEF, NRW, ARW, SR2, SRF, ORF, ORI, RW2, RWL, PEF, SRW, IIQ, 3FR, ERF, GPR | Into the `.xmp` sidecar beside it, keeping any edits there. The raw file is never written |
| HEIC and the rest | Nowhere: it says so. The plug-in can place these, since Lightroom holds the location |

A camera's card can be tagged before importing from it. Lightroom reads locations when it imports. For photos already in its catalogue use the plug-in, or **Metadata > Read Metadata from File**, which also replaces edits not yet saved to the file.

## How it is put together

| Path | What |
|---|---|
| `crates/photowalker-core` | Everything that decides, with no I/O: `track.rs` and `trackfile.rs` (where someone was), `clock.rs` and `matching.rs` (which walk a photo is on), `photo/` (reading and writing a photo's metadata) |
| `crates/photowalker` | The command. `walks.rs` gets walks from Strava (`strava.rs`, `connect.rs`, `credentials.rs`) or files; `tag.rs` and `files.rs` are the terminal's side, `lightroom.rs` the plug-in's |
| `crates/photowalker-auth` | The service that signs users in to Strava, holding the shared app's secret, and the Pulumi package that deploys it. Its [README](https://github.com/radiosilence/photowalker/blob/main/crates/photowalker-auth/README.md) has the rest |
| `lightroom/photowalker.lrplugin` | The plug-in: menus, dialogs and writing to the catalogue |
| `crates/photowalker/tests` | The command and the plug-in's Lua against a stand-in for Strava |

## Privacy

It talks to Strava and to photowalker's sign-in service, only when asked, and to neither when given track files. The service adds the Strava app's secret when you connect, when the sign-in is renewed and when you disconnect: it sees the sign-in as it passes and stores nothing, and never sees your walks. With `--own-app` it is not used. Capture times and photos never leave the computer: Strava is asked for the activities between two dates. The sign-in, and your own app's secret if you use one, are in `~/.config/photowalker/credentials.json`, readable by you alone; **Disconnect** revokes and deletes them.

MIT. Not affiliated with Strava, Garmin or Adobe.
