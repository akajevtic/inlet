# Inlet

A small notch for the top of the Windows 11 screen, in the spirit of the Dynamic Island. Closed, it shows the time and the cover of the song that plays. Move the pointer over it and it opens. It never takes the focus from the window you are working in, except while you type in it.

Written in Rust with Direct2D. No browser engine, no account. It uses about 6 to 11 MB of memory and opens in about 75 ms on the PC it was measured on, see [docs/measurements.md](docs/measurements.md).

## Install

Download `Inlet-Setup.exe` from the [latest release](https://github.com/akajevtic/inlet/releases/latest), run it and move the pointer to the top center of the screen. It installs for your Windows account only and needs no administrator.

The setup is not signed, so Windows may show "Windows protected your PC". Choose "More info" and then "Run anyway".

Made for Windows 11, 64-bit. Remove it in Windows Settings, under Apps. Your settings, the shelf and the encrypted Gemini key stay in `%LOCALAPPDATA%\Inlet`; delete that folder to remove them too.

## Pages

- **Music:** cover, title, position and controls for the player Windows reports, and the volume of that program only
- **Lyrics:** synced lyrics. While this page is chosen, the closed notch keeps the current and the next line on the screen. Without lyrics, or 10 seconds after a pause, it is the usual closed notch
- **Ask** and **Translate:** Google Gemini with your own key
- **Agents:** what Claude Code and Codex are doing, one row for each session, named after its project or, without one, its title. A small note next to the notch says when one is done or needs you. Click it to open the page
- **Focus:** a timer that stays visible in the closed notch
- **Shelf:** drop files, drag them out again later
- **Clipboard:** recent texts and images, and "Scan text", which reads text from a part of the screen
- **Quick launch:** apps and files one click away
- **Widgets:** weather, world clock and battery
- **Calendar**, **System** and **Settings**

Grab the open notch by its top part to move it. It is back at the top center after a restart. The tray icon hides it, starts it with Windows or closes it.

## Agents

Press "Connect" on the Agents page. Inlet then adds hooks to `~/.claude/settings.json` or `~/.codex/hooks.json`, which start `inlet.exe --report` at every step and tell the running Inlet about it. Everything else in the file stays as it is. "Disconnect" and the uninstaller take the hooks out again.

Codex runs new hooks only after you approve them. Type `/hooks` in it once.

Inlet only shows. Permissions are still given in the program that asks. If you move `inlet.exe`, press "Connect" again.

## Build

Needs Windows and Rust 1.101 or newer:

```
cargo build --release
```

The program is `target\release\inlet.exe`.

The `x86_64-pc-windows-gnu` toolchain also needs `llvm-dlltool.exe` on the path. Run `rustup component add llvm-tools` and copy `llvm-ar.exe` from that component to `%USERPROFILE%\.cargo\bin\llvm-dlltool.exe`.

The setup is made by `installer\inlet.iss` with Inno Setup 6. Every push builds, installs, runs and removes it on GitHub, and a tag such as `v0.1.0` publishes it as a release.

## What leaves the computer

- Ask sends the question you submit to Google Gemini. Translate sends the text while you type, after each pause of 0.6 seconds. The key is stored encrypted for your Windows account.
- Lyrics sends the title, artist and length of the song to LRCLIB, only while the Lyrics page is the chosen one.
- Weather sends the city coordinates, or your rounded location if you choose "My location", to MET Norway. The city search goes to Open-Meteo.

Everything else stays on the computer, also what the agents do. The clipboard history is kept only in memory.

## Known limits

- Lyrics come from LRCLIB, a free public collection. A song can have lyrics in its player and still be missing there.
- Runs on the main monitor only.
- Previous and next work in a browser tab only when the page offers them. YouTube does not, so there the two buttons stay dim. Play, pause and seeking work.
- Deezer comes first when several programs play. While it is paused, the notch shows what plays now.
- Agents are followed only in Claude Code and Codex on this computer, not in a browser or in the cloud. After you allow something, the row says so when that step is finished.
- Text recognition reads the languages installed in Windows.
