# Inlet

A small notch for the top of the Windows 11 screen, in the spirit of the Dynamic Island. Move the pointer over it and it opens. It never takes the focus from the window you are working in, except while you type in it.

Written in Rust with Direct2D. No browser engine, no installer, no account. It uses about 6 to 11 MB of memory and opens in about 75 ms on the PC it was measured on, see [docs/measurements.md](docs/measurements.md).

## Pages

- **Music:** cover, title, position and controls for the player Windows reports, and the volume of that program only
- **Lyrics:** synced lyrics
- **Ask** and **Translate:** Google Gemini with your own key
- **Focus:** a timer that stays visible in the closed notch
- **Shelf:** drop files, drag them out again later
- **Clipboard:** recent texts and images, and "Scan text", which reads text from a part of the screen
- **Quick launch:** apps and files one click away
- **Widgets:** weather, world clock and battery
- **Calendar**, **System** and **Settings**

Grab the open notch by its top part to move it. It is back at the top center after a restart. The tray icon hides it, starts it with Windows or closes it.

## Build

Needs Windows and Rust 1.101 or newer:

```
cargo build --release
```

The program is `target\release\inlet.exe`.

The `x86_64-pc-windows-gnu` toolchain also needs `llvm-dlltool.exe` on the path. Run `rustup component add llvm-tools` and copy `llvm-ar.exe` from that component to `%USERPROFILE%\.cargo\bin\llvm-dlltool.exe`.

## What leaves the computer

- Ask sends the question you submit to Google Gemini. Translate sends the text while you type, after each pause of 0.6 seconds. The key is stored encrypted for your Windows account.
- Lyrics sends the title, artist and length of the song to LRCLIB, only while the Lyrics page is open.
- Weather sends the city coordinates, or your rounded location if you choose "My location", to MET Norway. The city search goes to Open-Meteo.

Everything else stays on the computer. The clipboard history is kept only in memory.

## Known limits

- Lyrics come from LRCLIB, a free public collection. A song can have lyrics in its player and still be missing there.
- Runs on the main monitor only.
- Previous and next for videos in a browser tab depend on what the browser reports to Windows.
- Text recognition reads the languages installed in Windows.
