![Watch videos or make slideshows from your favorite booru/imageboard. Intiface Central connects compatible devices. Spotify Soloist plays background music.](packaging/banner.png)

# BooruController for macOS

BooruController is a Mac app for timed Edge and Endurance sessions and for slideshows. It plays pictures and videos from your Mac, Gelbooru, e621, Rule34.xxx, or Yande.re. Connect compatible toys over Bluetooth or through Intiface Central and set their intensity limits in the app. Spotify Soloist plays background music and adds playback controls to the Player tab. (iOS Version coming soon!)

- [Screenshots](#screenshots)
- [Set up the app](#set-up-the-app)
- [Connect your toys](#connect-your-toys)
- [Get a Gelbooru API key](#get-a-gelbooru-api-key)
- [Get a Rule34.xxx API key](#get-a-rule34xxx-api-key)
- [Features](#features)
- [Build it yourself](#build-it-yourself)

## Screenshots

Results from Gelbooru in the Booru tab, searched with `no_humans scenery flower rating:general -animated`:

![Booru tab showing a blue sky over a flower meadow from Gelbooru](screenshots/booru-1.png)

![Booru tab showing a cartoon otter floating in a lily pond from Gelbooru](screenshots/booru-2.png)

The search form:

![Booru search form with tags, page and result limit](screenshots/booru-search.png)

A slideshow session with random motion:

![Slideshow session with its countdown, motion level and picture](screenshots/slideshow.png)

Session setup:

![Session page with Edge mode, pacing options and media source](screenshots/session.png)

Toy limits on the Intiface page, shown with a simulated toy:

![Intiface page with minimum and maximum intensity and motor limits](screenshots/intiface.png)

The artwork belongs to its artists. Sources: Gelbooru posts [15488860](https://gelbooru.com/index.php?page=post&s=view&id=15488860) and [15486316](https://gelbooru.com/index.php?page=post&s=view&id=15486316).

## Set up the app

You need a Mac with Apple Silicon (M1 or later). You don't have to install a video player, because FFmpeg is included.

1. Download the zip from the [latest release](../../releases/latest) and open it to unpack the app.
2. Drag BooruController.app into Applications.
3. Open it. The app is ad hoc signed and not notarized by Apple, so macOS blocks the first launch. Go to **System Settings → Privacy & Security**, scroll down and click **Open Anyway**. On older macOS versions you can right-click the app and choose **Open** instead.
4. Add something to watch. Use **Pictures** for files on your Mac or **Booru** to search online.
5. Open **Session**, pick a mode, set **Media source** to Local, Booru or Both, and click **Start session**.

Toys are optional. Sessions work without one.

Settings and picture paths are saved on your Mac when you quit, in `~/Library/Application Support/BooruController/settings.json`.

## Connect your toys

BooruController offers two connection methods in **Devices**. Both use the same limits and test controls.

- **Direct Bluetooth** uses the Rust Buttplug library to connect to supported Bluetooth Low Energy devices. Turn on Bluetooth, click **Connect**, and allow Bluetooth access if macOS asks.
- **Intiface Central** is the default. Start the [Intiface Central](https://intiface.com/) server and click **Connect**. Use `ws://127.0.0.1:12345` if Intiface runs on the same Mac. BooruController accepts localhost and private network addresses.

1. Turn on your toy and put it in pairing mode if it has one. Release it from any other app that is connected to it.
2. Click **Scan for devices**. Each detected toy gets a card. **Refresh** reads the current device list.
3. Check that the card says **Enabled**, then use **Test** at a low setting. Set **Min intensity** and **Max intensity** to the range you want sessions to use.

### Toy types

Each card shows what kind of toy it is: stroker, auto stroker, sex machine, thrusting dildo, butt plug, prostate massager, G-spot vibrator, wand, cock ring, egg or bullet, pump, rotating toy, vibrator or e-stim. BooruController checks the reported name against known product lines and uses the motors as a fallback. A rebranded toy appears under the name Buttplug reports. An Einso 7-mode stroker, for example, shows up as JoyHub Mowgli II.

New toys are enabled automatically, except e-stim. E-stim starts disabled with limits of 10% or less. Enable it only once the electrodes are placed.

### Limits

You only see controls for outputs the toy reports and the app supports, such as Vibrate, Oscillate, Rotate, Constrict, Inflate, Position and linear movement. Motors of the same type share a limit, and the linear speed sliders only appear for toys with linear motion.

Starting limits come from your previous settings and are adjusted for the kind of toy:

| Output | Starting limit |
| --- | --- |
| Auto strokers, sex machines and thrusting toys | 60% speed, 15% minimum so the motor doesn't stall at a crawl |
| Linear travel | 60% |
| Other vibration, rotation and oscillation, with fresh settings | 30% |
| Constriction and inflation, with fresh settings | 0 |

Saved profiles keep your values. While a session drives a toy, its motors never drop below the minimum you set, unless the motor's own limit or your maximum is lower. On toys with linear motion, a lower maximum slows the strokes.

**Preview changes** runs a short test of the function you just adjusted. Turn it off if you only want manual tests. **Test** repeats the current value. Vibration and rotation tests last 0.6 seconds, and linear tests run one cycle of up to two seconds. A zero limit or a disabled toy sends no test. **Stop test**, leaving the tab or disconnecting cancels it. How quickly a toy responds depends on its hardware.

### Staying connected and stopping

The toy holds its last level through rest intervals, slide changes and loading, so it doesn't stop and restart during a session. **Pause**, **Pause clip**, **Stop devices** and ending the session stop it. **Stop devices** keeps toys still for the rest of that session.

The connection stays open after a session. If Intiface Central disconnects, the app tries again every 3 seconds so a running session can pick the toys back up. **Stop reconnecting** or **Disconnect** ends that. If Direct Bluetooth disconnects, connect and scan again. Turning a toy off removes it from the list.

If the app stops responding for 30 seconds, output pauses until it responds again.

All enabled toys take part when you start a session. One that disconnects and pairs again mid-session can rejoin if its saved profile was included at the start. A new toy joins at the next session.

Profiles are matched by the reported name and supported controls, using the [Buttplug v3 device list](https://buttplug.io/docs/spec-v3/spec/enumeration/). Toys with matching profiles share settings. Intiface Central supports setting distinct display names to keep separate profiles.

## Get a Gelbooru API key

Choose a site from the **Source** dropdown in **Booru**. e621 and Yande.re searches require no account. You can search Gelbooru without an account through **Search page**. A Gelbooru key enables API search with up to 100 results at a time, compared with 42 for a public page.

1. Create a [Gelbooru](https://gelbooru.com/) account if you don't have one.
2. In the app, open **Booru**, choose **Gelbooru** and click **Sign in to Gelbooru API (optional)**.
3. Click **Open Gelbooru Account Options**. This opens a private Chrome or Chromium window, so you'll need to sign in to Gelbooru there. You can also open the [options page](https://gelbooru.com/index.php?page=account&s=options) in your own browser.
4. Find **API Access Credentials** on that page. The line looks like `&api_key=...&user_id=...`. Copy all of it.
5. Paste it into the **API key** field. The app splits out the user ID. You can also enter the two values separately.
6. Click **Sign in**, then use **Search**.

Treat the key like a password. The app sends it only to Gelbooru, keeps it in memory and leaves it out of the settings file, so you'll paste it again after you quit or sign out. The options page also opens for guests, but the empty key shown there won't work.

## Get a Rule34.xxx API key

Select **Rule34.xxx** in **Booru**, then open **Rule34.xxx Account Options**. Generate an API key in your account settings. Paste the full credentials line into **API key**, or enter the key and numeric user ID separately. Click **Sign in**, then search by tag. BooruController keeps the key in memory for the current run.

## Features

### Session modes

- **Edge** runs timed intervals toward a target duration of 5 to 240 minutes, with an adjustable chance of a final interval.
- **Endurance** adds a random number of rounds based on the mood you pick: Gentle, Average or Hard.
- **Slideshow** changes media at a random interval within the range you set, and can move your toy with it.

In Edge and Endurance you can switch off **Rest intervals**, the elapsed timer and the tick sound, and change the pace indicator. **Advanced pacing and pictures** has the active and rest pace, picture timing and colors.

### Pictures and videos on your Mac

**Pictures** takes images, animated GIFs, and MP4, M4V, MOV and WebM videos. You can include subfolders, shuffle, bookmark or hide items, and choose a final-interval image.

### Booru search

Open **Booru**, choose a source and enter tags separated by spaces. Scroll through the thumbnails and use **Load page** at the bottom to add the next page. Results can stack across sources, up to 1,000 items. **Edit search** reopens the form.

Select the items you want, then click **Save for session**. You can keep browsing and update your selection from the Booru tab. **Preview** opens one item full screen. **Clear results** clears the gallery and its checkboxes while keeping the saved set available until you quit. The **Both** media source mixes the saved set with your local library.

**Animated only** adds an animated tag and keeps supported videos and GIFs. The app applies no rating filter of its own and leaves any rating tags you type alone. Content a site hides from guests stays hidden.

**Search page** searches Gelbooru without an account. It lists up to 42 results from the public page and loads each original file when you reach it. Change **Page** and search again for more. It doesn't use your browser profile, and it stops if the site returns an access error. Gelbooru can change its pages or availability at any time, and it restricts automated retrieval in its [site terms](https://gelbooru.com/tos.php). Use this only where permitted.

**Display all site content** sends Gelbooru's guest preference with your next search and the public posts it opens. It works separately from your tags and **Animated only**. Filters reset when you quit and don't change your Chrome settings.

### Other ways to add online media

**Add direct links** takes image and video addresses copied from posts, separated by spaces. They must be HTTPS file addresses from the selected site with no query string. Post pages don't work. Direct links skip search filters and carry no rating information.

**Private browser and folder import** has three options:

- **Open private browser** opens the selected site in Chrome or Chromium with a fresh profile that is deleted on close. Extensions, sync, Safe Browsing and cross-site cookies are off, and Chrome's sandbox stays on. A local proxy allows HTTPS to supported Booru sites and media hosts. Files you download there go to the Booru list until you quit.
- **Watch Downloads** imports new files with names like `gelbooru_1234.webm` from your Downloads folder.
- **Watch dedicated folder…** imports all new supported media from a folder you choose.

Watching skips files that were already there. Imported files have no rating check, and files in your own folders stay on disk. Watching ends when you click **Stop importing**, go over 1,000 items, or quit.

### Playback

Video sound is always on, and clips with sound show a **Volume** slider that is saved between launches. Drag or click the bar under a clip to scrub. **Pause clip** pauses the video and any motion synced to it.

Videos play in full during sessions. The timer can't end a slide while its clip is on its first play, and a slideshow moves on when the clip finishes. Clips under 4 seconds, like most short Booru GIFs, repeat at least 3 times and for at least 10 seconds. The countdown shows the clip's remaining time, and the picture and sound fade out over the last second. **Next** skips at any time, and scrubbing near the end counts as watching.

**Background music** uses [Spotify Soloist](https://developer.spotify.com/personal/documentation/soloist). Open **Player** and choose **Install Spotify Soloist** to download the signed Apple Silicon build directly from Spotify. Use **Get a Spotify Soloist API key** to create a key with your Spotify Premium account. Paste it into the masked field and choose **Start Spotify Soloist**. In Spotify on the same network, select **Controller** in the device picker and play a track. Soloist keeps the key and pairing in its private local data directory for later starts. Use **Update Spotify Soloist** when Spotify releases a newer build. The Player page shows the current track, artist, elapsed time, and playback controls. BooruController can still pause and resume Spotify during sessions. The pacing tick and video volume have separate controls.

Before a session begins, BooruController downloads every online file and checks that each video and downloaded picture can be decoded. Pictures from your Mac only get a quick check of their type and size, so a damaged one can end the session when it comes up. If any check fails, the session stays in setup and names the file. During playback, adjacent items are prepared in advance, and the current frame stays visible until the next image or video is ready. Video data is streamed from local storage during playback. Each GIF or video can be up to 8 GiB, and cached downloads use temporary disk space until the app quits.

Videos and GIFs display at 30 fps within 1280 by 800 pixels. e621 videos use a smaller version when the site has one.

### Slideshow motion

Choose **Session → Slideshow** and a motion mode. Motion starts **Off** each time you open the app, and your mode and scripts are kept only until you quit. To preview without moving a toy, disable it on the **Devices** page. The meter shows the requested level before your limits are applied.

- **Random** makes a new pattern for each slide. Pause and click **Save pattern…** to save it as a .funscript you can edit in Pawscript.
- **Media sync** estimates activity in videos and GIFs from changes in the picture. The busier the scene, the faster the motors run. Cuts and flashes can affect it. Still images get a random pattern.
- **Pawscript** plays the stroke track of a local [.funscript file](https://github.com/openvalence/Pawscript/blob/main/src/lib/io/funscript.js). Choose one for every slide, or several for a random pick each time. Scripts work with local and online media.

To pair scripts with local files, turn on **Prefer a matching .funscript** and put clip.funscript next to clip.mp4, or photo.funscript next to photo.jpg. If there's no match, your selected scripts are used. If there's nothing to fall back on, the match is invalid, or the script has run out, the toy holds its last level. **Repeat short scripts** starts a script over after its last timestamp.

Scripts can be up to 8 MiB and need at least two different timestamps. The app reads `actions` or `channels.stroke.actions`, fills in the positions between points and honors inversion. It doesn't open .pawproj projects, run the Pawscript editor or do AI tracking. Scripts follow the video's own timing and restart when it loops. On a still image they start when it appears. New slides pick new patterns, and a clip that continues in a one-item list keeps its place.

Linear and Position motors follow the scripted position. Every other motor follows how fast the script strokes, smoothed over about half a second, so an auto stroker runs steadily instead of stalling on each stroke. Two full strokes a second counts as full speed. Linear toys use centered travel up to your maximum speed. The app sends motion up to 10 times a second and skips levels that haven't changed. Bluetooth and the toy itself can add delay.

### Full screen and keyboard shortcuts

Click **Full screen**, double-click the media or press F. Media is fitted to the screen with the controls on top, and in Edge mode the cues, timing, progress and pace indicator stay visible. The app follows the macOS Reduce Motion setting it finds at launch.

| Key | Action |
| --- | --- |
| Space or P | Pause or resume |
| A and D, or the left and right arrows | Previous and next |
| M | Tick sound on or off |
| B | Bookmark a local picture |
| X | Hide the picture. An online one is removed from the current session |
| F | Enter or leave full screen while playback continues |
| Esc | Leave full screen and pause a running session. In the window, end the session |

### Quitting and cleanup

Closing the window asks **Quit BooruController?** Temporary Booru media is always deleted when you quit. Check **Move downloaded Booru photos to Trash** to clean up photos you saved as well.

The app looks in Downloads, the watched folder and folders with files you imported. It selects images with numbered Gelbooru or e621 filenames, or with download information from those sites. Other imported photos start unchecked. **Check a different folder…** replaces the list with that folder. Subfolders, symlinks and saved videos are left out. Review the list before you confirm. Files that changed or went missing are skipped, and you can restore moved files from the Trash.

Quitting with ⌘Q skips this window but still deletes temporary media.

Only one copy of the app runs at a time. Opening a second one shows a message and closes it, though macOS usually just brings the open window forward.

### Privacy

Search results stay in memory, and your picture library only holds local files. Booru requests made by the app use HTTPS, send Global Privacy Control and can only load media from the allowed Booru hosts. The private browser and its proxy use your Mac's normal DNS. These protections cover BooruController's own traffic and its private window. Your regular Chrome windows keep their own profile and settings.

## Build it yourself

Run `cargo test --locked`, then `./package.sh`. The script builds a release and ad hoc signs the app. Cargo may download public Rust dependencies the first time. The tests use a mock Intiface server and a simulated device in the embedded Buttplug server.

The icons are already built. To change them, replace `packaging/app-icon.png` (Finder, Dock and window icon) or `packaging/mascot.png` (in-app header) with a square PNG and run `swift packaging/icon.swift` on macOS before rebuilding. The header's blink and teary cels are separate files, `packaging/brand-blink.png` and `packaging/brand-sad.png`.

## License

MIT License. Copyright (c) 2026 rasuto404. See [LICENSE.md](LICENSE.md). The bundled FFmpeg executable is licensed separately under the LGPL. The [FFmpeg notices and build recipe](packaging/vendor/NOTICE.txt) accompany the executable, and the exact source archive is available on the [release page](../../releases/latest).
