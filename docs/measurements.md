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
