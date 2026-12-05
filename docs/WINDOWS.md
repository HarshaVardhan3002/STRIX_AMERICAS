# Native Windows

[Back to README](../README.md)

`project.exe` is a Windows program on every host: on Linux it runs under Wine
with vkd3d-proton and a patched RADV. This page is about running it on Windows
itself, with AMD's own driver, and first of all on Strix Halo (Ryzen AI Max,
Radeon 8060S), whose processor and graphics share one memory as the
console's do.

## Three ways to hold title memory

The runtime picks one at start (`PROJECT_MEMORY`) and says which in its log.

| | Unified (Linux) | Sections (native Windows, the default) | In place (`PROJECT_MEMORY=inplace`) |
|---|---|---|---|
| Needs | Wine, the RADV that `setup.sh` builds | Windows 10 1803 or later | as sections, and graphics that share the PC's memory (Strix Halo) |
| Physical pages (`XMemAllocatePhysicalPages`) | the card driver's memory, shown at the title's addresses | a pagefile-backed section; each mapped 64 KiB page is a view of it in place of the title's placeholder | as sections |
| Committed graphics memory | the card driver's memory | plain committed memory, write-watched | as sections |
| The GPU reads title memory | where it is (mirrors of the title's address space) | through host copies brought up to date from the pages the title wrote (`crate::watch`, `crate::shadow`) | physical pages where they are, each section opened as the card's memory; committed memory through copies |

`PROJECT_MEMORY=sections` chooses sections under Wine too, to try the Windows
path on Linux. Under Wine the default stays `unified`, and a missing patched
RADV still stops the run, as before. `inplace` on a card with memory of its
own (not shared) runs as `sections`, with a warning.

Why not the unified model on Windows: it needs the driver to put its memory
at addresses the title chose and to keep the title's whole address space open
to the card. Windows offers neither. `OpenExistingHeapFromAddress1` opens
only committed memory with one protection, and locks it (the title can then
neither decommit nor protect it); the title's address space is mostly
reservations and placeholders.

## Sections, in detail

- **Allocation.** `XMemAllocatePhysicalPages` makes one section
  (`CreateFileMappingW`, `SEC_COMMIT`) for the request and a view of the
  whole of it for the runtime's own use (DirectStorage writes into it).
- **Mapping.** Each 64 KiB page the title maps is its own view
  (`MapViewOfFile3`, `MEM_REPLACE_PLACEHOLDER`). A page that showed another
  page first is unmapped back to a placeholder (`UnmapViewOfFile2`,
  `MEM_PRESERVE_PLACEHOLDER`); a page inside a larger placeholder is split
  off it first. One view per page means unmapping or replacing a page never
  touches its neighbours: no other page of the title is ever briefly
  missing while another thread may read it.
- **Releasing.** When the title releases a reservation of physical pages,
  its views go, its placeholders are joined again
  (`MEM_COALESCE_PLACEHOLDERS`) and the reservation is released. The title's
  own requests to split or join placeholders change nothing it can see and
  are answered as done.
- **The GPU side** is told of every view (`title_memory_view`) as before; the
  guards and copies of `crate::watch` were built for these views.

## In place, in detail (phase 2)

`crates/project-gpu/src/inplace/sections.rs`.

- **Opening.** Each section is opened as a heap of the card's
  (`OpenExistingHeapFromFileMapping`; the heap is the section itself and
  locks nothing) with one buffer over all of it. The driver takes about
  0.1 ms per MiB for that (45 to 66 ms for 512 MiB), so a thread of the
  runtime's opens each section when the title allocates it, through a
  handle of its own, and keeps it only if the section is still the same
  one. A section the card refuses is copied as before.
- **Placing.** Where the GPU side would copy a title buffer or a window of
  title memory, it asks for it in place first (`um::place_for`). Title
  memory is in place when one run of views shows all of it: views that
  continue each other in one section, which the runtime's one view per page
  forms whenever the title maps pages in order. Card addresses are not
  title addresses, so the answer is per section: the section's buffer and
  the offset of the title address in it. A range over two runs, or over
  memory that is not physical pages, is copied.
- **Changes.** Unmapping or mapping over a range lets go of what is in place
  there, as in the unified model (`title_memory_freeing`); a page shown at
  two addresses is one page of the section, so the GPU's writes are at
  both. What the GPU writes in place is reported to the texture tracking as
  in the unified model (`inplace::WrittenSections`).
- **Coherence.** A section's heap is write-back memory of the PC's, as a
  readback heap is: Direct3D keeps such memory coherent between the
  processor and the card at the bounds of submitted work on every card. The
  8060S reports `UMA` but not `CacheCoherentUMA` (which only says
  write-back is the fast kind for uploads); the test
  `inplace::sections::tests::the_cards_writes_and_the_titles_meet_in_the_section`
  checks both ways on the card, through two views of one page.
- **Not yet.** Committed graphics memory (`XMemAlloc`, `VirtualAlloc` with
  graphics attributes) is still copied. Making it sections changes what the
  title can do with it: a view cannot be decommitted or protected in parts
  as committed memory can, so that waits for a run with the game that shows
  what the title does with its graphics memory. Tiled textures are
  converted as before (a heap opened on a section takes only row-major
  textures).

Measured on the Ryzen AI Max+ 395 (Radeon 8060S, 64 GB for Windows and 64 GB
for the graphics), 512 MiB buffers, compute shaders reading and writing
16 bytes a thread (`cargo test --release -p project-gpu --lib -- --ignored
--exact inplace::sections::tests::bandwidth --nocapture`):

| | GPU reads | GPU writes |
|---|---|---|
| the card's own memory (the firmware's share) | 244 GB/s | 223 GB/s |
| PC memory from the driver | 246 GB/s | 220 GB/s |
| a title section, in place | 236 GB/s | 186 GB/s |
| copying a section to the card's memory (the sections model's way) | 99 GB/s | |

In place, the GPU reads title memory at 97% of the speed of its own memory,
and the copies (each a whole pass at 99 GB/s, as well as the processor time
to find what changed) are gone. One thread of the processor writes a
section at 35 GB/s and reads it at 37 GB/s.

## As on the console

What the title sees on Windows itself, beside the memory models above.

**2 MiB physical pages.** A reservation made with `MEM_2MB_PAGES` maps
physical pages by the first page of each 2 MiB cluster, as the console's
documentation has it: the runtime maps the 32 pages of each cluster, and
refuses a mapping that does not start on a 2 MiB boundary. Freeing
physical pages answers TRUE only if every page was freed
(`xmem::tests::physical_pages_in_2mb_reservations`).

**The title's own memory.** `XMemGetWorkingSetStatistics` tells the title
what it holds itself: its physical pages, its committed memory and its
heap blocks, not the whole process (the runtime's own memory, shader
caches and pipeline library came to 27 GB in the process against a title
limit of 13.5 GB). `PROJECT_TITLE_USED=process` gives the old figure. The
log's working-set line names both.

**Cores.** The title asks for its threads by core number, as the console
has seven cores and one thread per core. `PROJECT_TITLE_CORES=spread`
gives bit `i` of an asked mask the first thread of core `i`, so no two of
the title's threads share a core; `free` lets Windows place every thread;
unset passes the masks as asked. The log names the masks the title asked
for and what it was given.

**Frames on the display's refreshes.** The title waits for each frame to
begin. Its frames now begin on the display's vertical blanks: every `n`th
blank, where the title's interval is `n` refreshes (33.333 ms: every second
blank at 60 Hz, every fourth at 120 Hz). A clock of its own drifted against
the display and showed one frame twice every few seconds. Where the
interval is no whole number of refreshes (30 a second at 144 Hz), or the
display stops blanking, the clock runs on its own as before.
`PROJECT_FRAME_CLOCK=own` keeps the clock of its own. Measured here: the
display refreshes every 16.708 ms (59.85 Hz).

**Upscaling.** The title's FidelityFX calls go to AMD's own PC upscaler,
`amd_fidelityfx_upscaler_dx12.dll` in `deps\fsr4` (`.\setup.ps1 fsr4`).
With the AMD driver on the 8060S the upscaler is FSR 4.1.2
(`fidelityfx::the_titles_upscaler_runs_on_the_host`).

**Ray tracing.** On Windows the rays traverse the console's own BVH in the
translated shaders, as on any host without the unified model: the card's
own node test needs the patched Linux driver, and Direct3D 12 offers no way
to run the node instruction on a BVH of the console's layout.
`PROJECT_BVH_HARDWARE` has no effect here.

**Shaders and pipelines.** Translated shaders and the host pipeline library
are kept on disk as under Wine (`run.ps1 shaders`, `run.ps1 warm`); the
library is keyed to this adapter and driver, so a driver update makes it
again once. AMD's driver keeps its own cache of the compiled pipelines.

**Physics.** The title's physics is its own code, run as it is. What the
runtime gives it is time (the frame clock above, timers), threads (cores
above) and memory, the same as on the console.

## Launcher

PowerShell scripts take the place of the shell scripts. `run.conf`, the
presets and the in-game menu are the same files with the same format, so one
checkout works with both. They run in Windows PowerShell 5.1 and in
PowerShell 7.

```powershell
.\setup.ps1          # checks Rust and the build tools, fetches DXC, builds
.\run.ps1 shaders
.\run.ps1 play       # or double-click play.cmd
```

| Linux | Windows |
|---|---|
| `./setup.sh` | `.\setup.ps1 [tools\|dlls\|project\|fsr4]`: no Mesa, vkd3d-proton, Wine or SDK download; Rust and the Visual Studio build tools ("Desktop development with C++") are installed by hand |
| `./build.sh` | `.\build.ps1 [diag]`: `target\release` or `target\diag`, below normal priority, one job per 2 GB of free RAM unless `JOBS` is set |
| `./run.sh shaders\|warm\|play` | `.\run.ps1 shaders\|warm\|play`, or `play.cmd` |
| `./update.sh` | `.\update.ps1` |
| `tools/backup-saves.sh`, `tools/bench-results.sh` | `tools\backup-saves.ps1`, `tools\bench-results.ps1` |

`run.ps1` does what `run.sh` does, in the same order: the first-run question
for the game folder, one run at a time, preset then `run.conf` then
`NAME=value` arguments (the window's own `PROJECT_*` variables are dropped),
benchmark runs and their report, and the restart the in-game menu asks for.
The log goes to `local\run\<mode>-<time>.log`, with `local\run\last.log`
the same file; the PC does not sleep or turn its screen off while the game
runs. A setting left empty in `run.conf` stays set and empty, as `export`
has it on Linux.

Memory: there is no cap like the systemd one. Before `play`, `run.ps1` warns
when RAM is short (`KEEP_FREE`, `WANT_RAM`, as on Linux) and when the commit
limit (RAM plus page file) has less than `WANT_COMMIT` MiB left (default
20480): physical pages are sections, and Windows refuses a section past the
limit. On Strix Halo the RAM Windows sees is what the firmware setup leaves
after the graphics' share.

### Live monitor

`monitor.cmd` (or `.\tools\monitor.ps1`) opens a window that follows the
runtime's log while the game runs: fps and frame time, frames over 50 ms
with where their time went, project.exe's processor, memory and GPU (from
Windows' own counters), warnings and errors grouped by message, stalls (no
frame for 10 s), panics, a removed GPU, the crash log and how project.exe
ended. "Mark this moment" (F8), with an optional note, puts the time and the
log lines before it into the report. The report, `local\monitor\<time>.md`
(and `last.md`, with a table of every frame line as CSV), is written every
5 s and when the window closes.

It follows the newest log in `local\run` and moves to a new run's log on its
own. A game started without `run.ps1` writes its log where
`PROJECT_LOG_FILE` says (set it for project.exe, and in the monitor's window
or pass `-Log <file>`). The monitor only reads: it never starts, stops or
changes the game. `-Once -Log <file>` writes the report of a finished log
without a window.

Another launcher starts the game as `project.exe run <game folder> --execute`:
the folder's `MicrosoftGame.config` names the executable (or, without one,
the folder's only `.exe` is taken). With no script around it, `project.exe`
runs the game as a child and starts it again when asked, so the first start
learns and prepares the pipelines as `play` does.

If Windows refuses to run scripts, use `play.cmd`, or
`powershell -ExecutionPolicy Bypass -File .\run.ps1 play`, or allow your own
scripts once with `Set-ExecutionPolicy -Scope CurrentUser RemoteSigned`.

What stays Linux-only: the GTT and TTM limits and the GPU memory guard
(kernel settings), the systemd memory cap, the network namespace the run
is started in, Proton and Wine selection, the lsfg-vk layer, muting through
PulseAudio (`MUTE=1` is ignored with a warning), and the patched dependencies
(`patches/`, `tools/patch.sh`).

## Plan

1. **Native run (done, not yet tried with the game).** Choose the memory
   model at start; sections for physical pages; PowerShell launcher; tests
   of the section model on Windows itself
   (`xmem::tests::physical_pages_in_sections`). Performance is that of
   copies, not yet of shared memory. What only the game can show: whether
   the copy path keeps up, how many views the title's mappings come to, and
   the commit charge of a run in the world. The log says all three: the
   frame line every 5 s (`copy_ms`, `copy_mb` per frame) and the title
   memory line (sections, views, runs, commit), beside the host
   capabilities line at the start.
2. **One memory, in place (physical pages done behind
   `PROJECT_MEMORY=inplace`, not yet tried with the game).** See
   [In place, in detail](#in-place-in-detail-phase-2). Physical pages are
   read and written in place through `um::place_for`, answered per section;
   the other questions of the unified model (`um::gpu_at`, `um::mirror_at`)
   still answer no, and their callers find the placed buffers through the
   copies' table. Left: committed graphics memory as sections, once a run
   shows what the title does with it; then in place the default on shared
   memory.
3. **Strix Halo (done, not yet tried with the game).** Measured: the
   card's bandwidth to section memory against its own (above). Wave size
   per program as the console's; the title's threads on cores as it asks
   (`PROJECT_TITLE_CORES`); the title told its own memory; 2 MiB physical
   pages; frames on the display's refreshes; FSR 4.1.2. See
   [As on the console](#as-on-the-console).
