# Measurements

Taken on 2026-12-24 with `python tools/measure.py target/release/inlet.exe`, 1920x1080 at 200 Hz, 100% scaling.

| | Goal | Without graphics card (used) | With graphics card |
|---|---|---|---|
| Memory collapsed | 20 MB | 5.6 to 8.9 MB | 24.4 to 25.4 MB |
| Memory expanded | 40 MB | 7.0 to 7.5 MB | 25.4 MB |
| Delay, median | less than 100 ms | 68 to 73 ms | 68 ms |
| Delay, worst | less than 100 ms | 80 ms | 70 ms |
| CPU while music plays | | up to 0.2% | up to 0.16% |
| CPU with music paused | about 0% | 0.00 to 0.02% | not measured |
| Focus kept | yes | yes | yes |

The delay includes the 60 ms settle time. Opening redraws every 5 ms, which matches 200 Hz.

## Toolchain

The GNU linker that ships with Rust produced programs that crashed at start. `.cargo/config.toml` uses the LLVM linker from the same toolchain. It also needs `llvm-dlltool.exe`, which is a copy of `llvm-ar.exe` from the `llvm-tools` component, placed in `.cargo/bin` of the user folder.

## After phase 2

Same method, with the floating shape and the Ask and Translate pages.

| | Result |
|---|---|
| Memory collapsed | 5.8 to 8.7 MB |
| Memory expanded | 7.1 to 7.3 MB |
| Delay, median and worst | 71 to 77 ms, 84 ms |
| Closing | starts after about 65 ms, done after about 190 ms |
| Focus | kept on hover and clicks, returned after `Esc` |

Ask and Translate were tested against a local stand-in server, and the real service was only asked to refuse an invalid key. Memory during a real request is not measured.

## After phase 3

Same method, with the lyrics and focus pages.

| | Result |
|---|---|
| Memory collapsed | 5.9 to 9.1 MB |
| Memory expanded | 7.3 MB |
| Memory after a real lyrics request | 8.4 MB |
| Delay, median and worst | 65 ms, 84 ms |
| Focus | kept on hover and clicks |

The timer was watched to its end on the real window with shortened minutes. `cargo test -- --ignored` also asks the real lyrics service.

## After phase 4

Same method, with the shelf, clipboard and quick launch pages.

| | Result |
|---|---|
| Memory collapsed | 5.9 to 8.7 MB |
| Memory expanded | 8.1 MB |
| Memory with twelve files on the shelf | 9.3 MB |
| Memory after visiting every new page, collapsed again | 9.3 MB |
| Delay, median and worst | 70 ms, 84 ms |
| Closing | done after 183 to 203 ms |
| Focus | kept on hover and clicks |

Dragging was tested on the real window with File Explorer in both directions. The originals stayed in place. Memory with many copied images is not measured, their limit is 32 MB.

The clipboard test moves its process to a separate window station, so it never touches the real clipboard. Run it alone with `cargo test -- --ignored private_clipboard`.

## All pages

Same method, with the widgets, calendar, system and settings pages, weather and text recognition.

| | Result |
|---|---|
| Memory collapsed | 6.1 to 8.9 MB |
| Memory expanded | 8.2 MB |
| Memory after visiting every new page | 10.9 MB open, 10.5 MB collapsed |
| Delay, median and worst | 72 to 74 ms, 95 ms |
| Closing | done after 195 to 206 ms |
| CPU on the System page and collapsed | 0.00% |
| Text recognition of two lines | 0.1 s |

Weather and the city search were tested with the real services and with London. "My location" is not tested. The battery views were drawn with made-up values, because the target PC has no battery.

## Version 0.1.3

Taken on 2026-12-25 with the same method, then a pass over the shown pages with the real mouse, Deezer, weather and one real translation.

| | Result |
|---|---|
| Memory collapsed | 6.8 to 9.8 MB |
| Memory expanded | 8.8 MB |
| Memory after visiting every shown page | 13.3 MB |
| Delay, median and worst | 72 ms, 84 ms |
| Translation after the last key | 1.3 s, of which 0.6 s is the wait for a pause |
| Exit from the tray | notch gone after 3 ms, program ended after 18 ms |

Files were dragged in and out with File Explorer while the notch was away from its usual place. A 15 minute timer ran to its end and its sound was measured at the sound device. YouTube in Brave and Edge reports no previous or next to Windows. "My location", Ask with a real key and the start after a restart of Windows are not tested.

## Version 0.2.0

Taken on 2026-12-25 with a release build that draws outside the screen and gets a made-up pointer and song.

| | Result |
|---|---|
| Memory, private | 10.7 to 14.6 MB |
| CPU collapsed, nothing playing | 0.00% |
| CPU collapsed with music | 1.4 to 2.5% of one core |
| CPU with the lyrics strip | 2 to 12% of one core, most while a line moves |
| One report from an agent program | 11 to 24 ms |

Claude Code 2.1.355 and Codex 0.162.1 ran with the hooks Inlet wrote, against a made-up model on the same computer. Start, tool and end of a task arrived from both. A permission question was only tried with a made-up report, and approving the hooks in Codex with `/hooks` was skipped with its command line switch.

## Version 1.0.0

Taken on 2026-12-25 in the same way, side by side with version 0.2.0. Both turned through 12 pages six times, one page every 0.4 seconds.

| | 1.0.0 with moving pages | 0.2.0 |
|---|---|---|
| Memory open, before turning | 12.9 to 13.4 MB | 12.6 to 13.6 MB |
| Memory while turning | 15.3 to 17.3 MB | 14.5 to 17.3 MB |
| Memory collapsed again | 16.6 to 17.4 MB | 15.7 to 15.8 MB |
| CPU while turning without a pause | 23 to 42% of one core | 24 to 25% of one core |

One turn draws about 40 frames.
