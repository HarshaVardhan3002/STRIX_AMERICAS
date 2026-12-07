# STRIX_AMERICAS

A runtime that runs the Xbox Series version of the title on a Windows PC from **your own
copy** of the game, set up for **AMD Strix Halo** (Ryzen AI Max+ 395, Radeon 8060S, unified
memory) and other Radeon cards.

> **No game files are in this repository.** You need your own copy of the Xbox Series game,
> version 1.0.2.1, with its files readable on disk. This project is not affiliated with or
> endorsed by the game's developer or publisher.

## Where it comes from

This is [ReVictory-RDNA3](https://github.com/VGLALALA/ReVictory-RDNA3) v0.5.0 by VGLALALA,
itself built on [ReVIctory](https://github.com/ReTerryDavis/ReVIctory). Both are GPL-3.0, and
so is this repository ([LICENSE](LICENSE)). Their own notes are in
[docs/README-RDNA3.md](docs/README-RDNA3.md) and [docs/README-upstream.md](docs/README-upstream.md).

The earlier runtime of this repository is kept at the tag `strix-runtime-1`.

What this repository changes:

- **Started from another launcher, it prepares everything first.** `victory run --execute
  <game exe>` (what a launcher calls) now uses the same settings as ReVictory's own
  launcher, translates the shaders, and makes **every pipeline recorded so far** on all
  CPU cores before the game opens, with a small "Preparing the game" window that shows how
  far it is. Close that window to skip it: the game starts at once and the preparing goes
  on next time. `VICTORY_DIRECT=0` turns this off.
- The repository never names the title, its publisher, its engine or its files. The
  launcher finds the game's executable from the game's own `MicrosoftGame.config`. The
  commit hook refuses those names (`cargo xtask policy`).
- NVIDIA's Streamline / DLSS DLLs are not in the repository. On an NVIDIA card, put them in
  `bin/streamline` before building, or beside `victory.exe` in a `streamline` folder.
- The launcher's logo and background are plain ones drawn for this repository.

## Build

You need [Rust](https://rustup.rs) (the version in `rust-toolchain.toml` installs itself) and
Visual Studio 2022 Build Tools with the C++ workload.

```powershell
git clone https://github.com/HarshaVardhan3002/STRIX_AMERICAS
cd STRIX_AMERICAS
cargo build --release -p victory
```

The program is `target\release\victory.exe`. To update later: `git pull`, then build again.

To check a change before you commit it: `cargo xtask install-hooks` once, then every commit
runs the policy check.

## Play

- **From another launcher:** point it at `target\release\victory.exe` (it runs
  `victory run --execute <game exe>`). The first start after recording new pipelines
  prepares them first; that can take a while once, and is quick after.
- **With ReVictory's own launcher:** run `victory.exe` with no arguments.

### Settings

Settings are kept in `%LOCALAPPDATA%\revictory`:

- `launcher.txt`: one `name=value` per line. For example `output=native` (draw at your main
  monitor's own size), `series_s=1` (the Xbox Series S target: 1080p and its lighter
  settings), `threads=auto|low|medium|high|max`.
- `overlay.txt`: what the in-game menu keeps. `fsr_profile=quality|balanced|performance|ultra-performance|native|off`,
  `fsr_version=3|4`, `fsr_framegen=1`, `frame_interval_ms=33.333` (a 30 fps cap; `16.667`
  for 60).

In the game, **F1** opens the menu (FSR, frame generation, frame limit, lighting) and **F3**
shows the numbers. FSR profile and version chosen in F1 apply from the next start.

On RDNA 3 and RDNA 3.5 (RX 7000, Radeon 8060S), **FSR 3** is the better choice: FSR 4 is
built for RX 9000 cards and costs about 11% of the frames on an RX 7900 XTX.

### Mouse and keyboard

With no controller in use, the mouse and keyboard drive the game (`VICTORY_CONTROLS=auto`;
`mnk` always, `pad` never). Click in the window to capture the mouse; Alt+Tab, F1 or F6 let it go.
The keys follow the classic open-world PC layout.

- The mouse turns the camera 1:1 (raw input, no Windows pointer speed): `[` and `]` change the
  sensitivity while playing, or set `cm_per_360` and `mouse_dpi` in `controls.ini` to match
  another game exactly.
- On foot: WASD move, Shift sprint, Space jump, Ctrl duck, R reload, Q cover, F enter a vehicle,
  E context action, Tab (or mouse button 4) the weapon wheel, C look behind, V camera, Caps Lock
  special, Alt (held) the character wheel, Up or the middle button the phone, Esc / P pause,
  M map. Left / right mouse fire / aim; the wheel changes weapon. Hold mouse button 5 to steer
  the right stick with the mouse (lockpicking, fishing).
- In the driver's seat: W / S gas and brake, A / D steer, Space handbrake, Shift / Ctrl lean,
  E horn, H headlights, Q radio wheel, `.` next station, F leave; the left
  mouse button fires. F8 cycles the vehicle camera's re-centering (auto: 1.5 s after the
  mouse moves it; off; the game's own).
- On the world map the cursor is free: click sets a waypoint, drag pans, the wheel zooms.

To change keys or the sensitivity, copy `docs/controls.example.ini.txt` to
`%LOCALAPPDATA%\revictory\controls.ini` and edit it. The mouse and keyboard code comes from
upstream's newer engine and, before it, Darner (GPL-3.0, TrustNo1).
