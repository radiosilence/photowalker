# photowalker

A Lightroom Classic plug-in that geotags photos from a walk on Strava. The watch syncs to Strava as it always does; you select the photos, choose **Geotag from Strava**, check what it found and press **Geotag**. No cable and no GPX file.

It needs **Lightroom Classic** on macOS. The cloud Lightroom (once called Lightroom CC) has no plug-ins, so nothing can be added to it.

## Setting up

1. **Install the plug-in.** `mise run plugin:install` builds it and puts it where Lightroom Classic finds it. Or download `photowalker.lrplugin.zip` from a release, unzip it somewhere it can stay, and add it in **File > Plug-in Manager**.
2. **Create a Strava app** at [strava.com/settings/api](https://www.strava.com/settings/api), which needs a Strava subscription. Set its **Authorization Callback Domain** to `127.0.0.1`. The name and website can be anything. A new app works for one athlete, its owner, which is all this needs.
3. **Connect.** In **File > Plug-in Manager > Photowalker**, paste the app's client ID and secret, press **Connect** and sign in. Leave the box for private activities ticked: it also lets the plug-in see the parts of a walk that a privacy zone hides.

If your Garmin does not reach Strava yet, link the two in Garmin Connect's settings, under connected apps.

## Using it

Select the photos, then **Library > Plug-in Extras > Geotag from Strava**, or **File > Plug-in Extras** in any module. macOS can give the menu item a keyboard shortcut in System Settings > Keyboard.

- **Rides, runs and hikes count too**, and one selection can span several walks.
- **Photos that already have a location are left alone** unless you tick the box under **Adjust**.
- **Undo** takes the whole lot back.
- Locations go into Lightroom's catalogue, as an edit does. To put them in the files as well, use **Metadata > Save Metadata to File**.

### The camera's clock

Lightroom does not tell a plug-in what time zone a photo was taken in, and abroad a camera may be on local time or still on home's. photowalker tries both, uses the one that puts most photos on a walk, and says which it chose. If neither fits, it tries a clock that missed the change to or from summer time.

When the choice was close it says so; check a photo whose place you remember. **Adjust** sets the clock by hand, and corrects one that runs fast or slow: photograph the watch's face at the start of a walk and you have the difference to the second.

### Where a photo is put

Between two recorded points, on the line between them. Up to five minutes before a walk starts or after it ends, at that end. In a gap of more than two minutes, at the nearer end if that is within five minutes, unless the gap starts and ends in the same place. Anywhere else, it gets no location.

## At a terminal

The plug-in holds a program that does the work, and it runs by itself:

```sh
photowalker connect      # asks for the client ID and secret
printf 'a\t2026-05-04T10:15:00\n' | photowalker match --clock +01:00
```

## How it is put together

| Path | What |
|---|---|
| `src/strava.rs` | Strava's API: signing in, activities, routes |
| `src/connect.rs` | The sign-in's round trip through the browser |
| `src/credentials.rs` | The saved sign-in |
| `src/clock.rs`, `src/matching.rs`, `src/track.rs` | The camera's clock, which walk a photo is on, and where on it |
| `plugin/photowalker.lrplugin` | The plug-in: menus, dialogs and writing to the catalogue |
| `tests/` | The program and the plug-in's Lua against a stand-in for Strava |

## Privacy

It talks to Strava and nothing else, only when asked. Capture times and photos never leave the computer: Strava is asked for the activities between two dates. The app's secret and the sign-in are in `~/.config/photowalker/credentials.json`, readable by you alone; **Disconnect** revokes and deletes them.

MIT. Not affiliated with Strava, Garmin or Adobe.
