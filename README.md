![Watch videos or make slideshows from your favorite booru/imageboard. Intiface Central connects compatible devices. Spotify Soloist plays background music.](packaging/banner.png)

# BooruController for macOS

BooruController is a Mac app for timed Edge and Endurance sessions and for slideshows. It plays pictures and videos from your Mac, Gelbooru, e621, Rule34.xxx or Yande.re, and can move compatible toys along with them. (iOS Version coming soon!)

- [Install](#install)
- [Connect a toy](#connect-a-toy)
- [Search online](#search-online)
- [Sessions and slideshows](#sessions-and-slideshows)
- [Keyboard shortcuts](#keyboard-shortcuts)
- [Quitting and privacy](#quitting-and-privacy)
- [Build it yourself](#build-it-yourself)

| | |
| --- | --- |
| ![Booru tab with landscape thumbnails from Gelbooru, three of them selected](screenshots/booru.png) | ![Session page with Edge mode, pacing options and media source](screenshots/session.png) |
| ![Slideshow session with its countdown, motion level and picture](screenshots/slideshow.png) | ![Devices page with intensity and motor limits for a simulated toy](screenshots/devices.png) |

The artwork belongs to its artists. Gelbooru posts: [1](https://gelbooru.com/index.php?page=post&s=view&id=15488860), [2](https://gelbooru.com/index.php?page=post&s=view&id=15486316), [3](https://gelbooru.com/index.php?page=post&s=view&id=15468921), [4](https://gelbooru.com/index.php?page=post&s=view&id=15429392), [5](https://gelbooru.com/index.php?page=post&s=view&id=15418226), [6](https://gelbooru.com/index.php?page=post&s=view&id=15412274), [7](https://gelbooru.com/index.php?page=post&s=view&id=15397048), [8](https://gelbooru.com/index.php?page=post&s=view&id=15393784), [9](https://gelbooru.com/index.php?page=post&s=view&id=15385871), [10](https://gelbooru.com/index.php?page=post&s=view&id=15376333).

## Install

You need a Mac with Apple Silicon (M1 or later).

1. Download the app zip from the [latest release](../../releases/latest) and open it.
2. Drag BooruController.app into Applications and open it.
3. macOS blocks the first launch because Apple hasn't notarized the app. Go to **System Settings → Privacy & Security**, scroll down and click **Open Anyway**. On older macOS versions, right-click the app and choose **Open**.
4. Add files from your Mac in **Pictures**, or search in **Booru**.
5. Open **Session**, pick a mode, set **Media source** to Local, Booru or Both, and click **Start session**.

You don't need a toy to use the app.

## Connect a toy

1. Turn on your toy, put it in pairing mode if it has one, and disconnect it from other apps.
2. Open **Devices** and choose how to connect:
   - **Intiface Central** (the default): start the server in [Intiface Central](https://intiface.com/), then click **Connect**. Keep the address `ws://127.0.0.1:12345` if it runs on the same Mac.
   - **Direct Bluetooth**: click **Connect** and allow Bluetooth if macOS asks. This works with supported Bluetooth Low Energy toys.
3. Click **Scan for devices**.
4. Check that your toy says **Enabled** and use **Test** at a low setting.
5. Set **Min intensity** and **Max intensity** to the range you want.

With **Preview changes** on, the toy runs a short test whenever you adjust a limit.

### Before you start a session

- Toys keep running through rest intervals and slide changes. **Pause**, **Pause clip**, **Stop devices** or ending the session stops them. After **Stop devices**, they stay still for the rest of that session.
- E-stim starts disabled, with limits of 10% or less. Enable it only once the electrodes are placed.
- Toys never go below your minimum while a session is moving them, unless the motor's own limit or your maximum is lower.
- If the app freezes, output stops after 30 seconds and can start again when the app recovers.
- If Intiface Central drops out, the app reconnects and the toy can start moving again. **Stop reconnecting** or **Disconnect** prevents that. With Direct Bluetooth, you connect and scan again yourself.

## Search online

1. Open **Booru**, pick a **Source** and enter tags separated by spaces.
2. Search, then select the thumbnails you want. **Load page** at the bottom adds more, up to 1,000 items.
3. Click **Save for session**.

e621 and Yande.re need no account. For Gelbooru without an account, use **Search page**, which loads up to 42 results at a time. Gelbooru restricts automated retrieval in its [site terms](https://gelbooru.com/tos.php), so use it only where permitted.

**Animated only** finds videos and GIFs. **Display all site content** asks Gelbooru for posts it hides from guests by default. The app has no rating filter of its own, so add rating tags if you want them.

### Use an API key

Rule34.xxx needs a key. On Gelbooru it's optional and loads up to 100 results at a time.

1. Create an account on the site.
2. In **Booru**, pick the site and open its **Account Options**. For Gelbooru, click **Sign in to Gelbooru API (optional)** first.
3. Sign in on the page that opens in Chrome or Chromium, or open it yourself: [Gelbooru](https://gelbooru.com/index.php?page=account&s=options) or [Rule34.xxx](https://rule34.xxx/index.php?page=account&s=options). On Rule34.xxx, generate a key.
4. Copy the whole line that looks like `&api_key=...&user_id=...` and paste it into **API key**.
5. Click **Sign in**.

Treat the key like a password. The app sends it only to that site and forgets it when you quit.

### Add files another way

- **Add direct links** takes image and video file addresses from the selected site. Links to post pages don't work.
- **Open private browser** opens the site in a temporary Chrome or Chromium window and adds what you download there. Safe Browsing is off in this window.
- **Watch Downloads** and **Watch dedicated folder…** add new files as they arrive. Click **Stop importing** to end this.

## Sessions and slideshows

- **Edge** runs timed intervals for 5 to 240 minutes, with an adjustable chance of a final interval.
- **Endurance** adds a random number of rounds based on the mood you pick: Gentle, Average or Hard.
- **Slideshow** changes media at random times within your range.

The app downloads and checks online files before a session starts. Pictures from your Mac get a quicker check, so a damaged one can end the session when it comes up.

Videos play in full, and clips under 4 seconds repeat for at least 10 seconds. **Next** skips at any time.

### Slideshow motion

Motion is **Off** each time you open the app. Choose a mode in **Session → Slideshow**:

- **Random** makes a new pattern for each slide. Pause and click **Save pattern…** to keep one as a .funscript.
- **Media sync** follows how busy the video is. Still pictures get a random pattern.
- **Pawscript** plays your own [.funscript files](https://github.com/openvalence/Pawscript/blob/main/src/lib/io/funscript.js).

To pair a script with a local file, give both the same name, such as clip.mp4 and clip.funscript, and turn on **Prefer a matching .funscript**. When a script runs out, the toy holds its last level unless **Repeat short scripts** is on.

### Background music

You need Spotify Premium.

1. In **Player**, click **Install Spotify Soloist**. It downloads directly from Spotify.
2. Click **Get a Spotify Soloist API key**, paste the key and click **Start Spotify Soloist**.
3. In Spotify on the same network, pick **Controller** as the device and play a track.

## Keyboard shortcuts

| Key | Action |
| --- | --- |
| Space or P | Pause or resume |
| A and D, or the left and right arrows | Previous and next |
| M | Tick sound on or off |
| B | Bookmark a local picture |
| X | Hide a local picture, or remove an online one from the session |
| F | Enter or leave full screen |
| Esc | Leave full screen and pause. In the window, end the session |

## Quitting and privacy

Temporary online media is deleted when you quit. To clean up Booru photos you saved as well, close the window, check **Move downloaded Booru photos to Trash** and review the list. ⌘Q skips this step.

Settings and file paths stay on your Mac in `~/Library/Application Support/BooruController/settings.json`. Search results and Booru API keys aren't saved. Spotify Soloist keeps its own key on your Mac.

## Build it yourself

Run `cargo test --locked`, then `./package.sh`. You don't need a toy for the tests.

To change the icons, replace `packaging/app-icon.png` or `packaging/mascot.png` with a square PNG and run `swift packaging/icon.swift` before building.

## License

MIT License. Copyright (c) 2026 rasuto404. See [LICENSE.md](LICENSE.md). The bundled FFmpeg executable is licensed separately under the LGPL. See the [FFmpeg notices and build recipe](packaging/vendor/NOTICE.txt). Its source archive is on the [release page](../../releases/latest).
