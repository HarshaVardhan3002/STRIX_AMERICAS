# Settings reference

[Back to README](../README.md)

"Unset" means no value is defined by default. The "Values" column lists menu
choices or the accepted range.

### Display and performance

| Setting | Default | Values | Effect |
|---|---|---|---|
| `PROJECT_PANEL` | `full` | full, compact, fps, off | Performance panel: everything, graph and summary line, frame rate only, or off. `F3` hides it; `Shift+F3` steps through modes |
| `PROJECT_LOG` | `info` | info, warn, error, off | Log level (stderr and run log). Also accepts a filter such as `project_gpu=warn,info` |
| `PROJECT_PRESET` | unset | potato, low, medium, high, ultra | Preset base (see [Presets](../README.md#presets)) |
| `CONSOLE` | `series-x` | series-x, series-s | Console profile |
| `PROJECT_OUTPUT` | `2560x1440` | 1280x720, 1664x936, 1920x1080, 2560x1440, 3840x2160 | Output size. With FSR 4, 3840x2160 unless set. Series S: 1920x1080 unless set; larger sizes stop the title while it starts |
| `PROJECT_FULLSCREEN` | unset | 0, 1 | `1`: borderless fullscreen |
| `PROJECT_FULLSCREEN_RES` | unset | Same sizes as `PROJECT_OUTPUT` | Fullscreen size, if not the screen's |
| `PROJECT_PILLARBOX` | unset | 0, 1 | With `PROJECT_FULLSCREEN=1`, black bars on non-16:9 screens. Uses a little more VRAM |
| `PROJECT_FRAME_INTERVAL_MS` | unset | 0, 16.667, 20, 33.333, 50, 100 | Frame interval in ms: 16.667 is 60 fps, 33.333 is 30 fps, 0 is no wait. Unset follows the title |

### Upscaling and frame generation

| Setting | Default | Values | Effect |
|---|---|---|---|
| `PROJECT_FSR_4K` | unset | quality, balanced, performance | FSR 4 (or FSR 3.1 fallback on RDNA 2/3) to the output size. **Requires `CONSOLE=series-x` and `./setup.sh fsr4`** |
| `PROJECT_FSR_HOST` | unset | 0, 1 | FSR 4 for the title's own upscaling at its own sizes, any profile (`CONSOLE=series-s`: 720p to 1080p). **Requires `./setup.sh fsr4`** |
| `PROJECT_FIDELITYFX_FRAMEGEN` | unset | 0, 1 | AMD frame generation (FSR 3.1) over FSR 4. An interface presented on its own plane stays sharp; otherwise it is interpolated with the scene |
| `PROJECT_FIDELITYFX_FRAMEGEN_DIRECT` | unset | 0, 1 | With `PROJECT_FIDELITYFX_FRAMEGEN=1`: no AMD proxy swap chain; frames are generated and presented on Project's own queue. The real frame is shown about half a frame after the generated one |
| `PROJECT_UI_PLANE` | unset | 3840x2160 | Separate 4K HUD plane, including with host FSR |
| `PROJECT_PRESENT_TIMING` | unset | 0, 1 | Logs Present time, successful render presents, generated frames and display timestamps where available |
| `PROJECT_LATE_FENCE` | unset | 0, 1 | Submits behind in-flight cross-queue fences instead of draining on the CPU. Helps some 1% lows (empirical) |
| `PROJECT_BAKE_SOURCES_ONLY` | unset | 0, 1 | Prepare a decoration bake's named textures and skip the broad pre-bake queue pass only for a complete recognized binding layout with successful preparation. Experimental. Missing inputs or failed preparation retain the broad pass |

### Input and audio

| Setting | Default | Values | Effect |
|---|---|---|---|
| `PROJECT_KBM_PC` | unset | 0, 1 | PC-style keyboard and mouse (see [Controls](CONTROLS.md)) |
| `PROJECT_DUALSENSE` | unset | 0, 1 | DualSense on USB: light bar, adaptive triggers and haptics |
| `PROJECT_DUALSHOCK` | unset | 0, 1 | DualShock 4 on USB or Bluetooth: light bar colours only |
| `PROJECT_RUMBLE_GAIN` | `2` | 0.5 to 8 | Controller motor strength |
| `PROJECT_DUALSENSE_RUMBLE` | unset | 0, 1 | `0`: leaves the motors of either Sony controller alone. The name is historical; it applies to both |
| `PROJECT_HAPTICS_GAIN_DB` | `8` | 0, 4, 8, 12, 14 | DualSense haptics gain in dB |
| `MUTE` | unset | 0, 1 | `1`: no sound |

### Ray tracing, memory and paging

| Setting | Default | Values | Effect |
|---|---|---|---|
| `PROJECT_BVH_BUILDER` | `1` | 0, 1 | Ray tracing; `0` turns it off |
| `PROJECT_BVH_HARDWARE` | unset | 0, 1 | Ray tracing with the card's own node test; `0` runs without it |
| `PROJECT_BVH_LOOKAHEAD` | `0` | 0, 1 | After serving shader faults, try to show up to four adjacent 4 MiB cells in existing in-place mirrors. Compare page faults, frame times and rendering against `0` |
| `PROJECT_UNIFORM_GUEST_LOADS` | `0` | 0, 1 | Opt in to uniform descriptor selection for scalar guest loads with a proven dispatch-uniform address |
| `PROJECT_AMBIENT_ALPHA` | `1` | 0, 0.5, 1, 2, 4 | Holds the light volume of indoor dust and particles to this multiple of the surrounding light. `0`: the title's own |
| `PROJECT_PAGES` | unset | 0, 1 | `0`: no title-memory paging; memory stays where it starts (RAM or card) |
| `PROJECT_PAGE_PASS_MS` | `400` | 200, 400, 800 | Paging interval in ms |
| `PROJECT_PAGE_MOVE_MB` | `32` | 16, 32, 64, 128 | Paging pass budget in MiB |
| `PROJECT_PAGE_ADAPTIVE` | unset | 0, 1 | Adjusts the paging budget using migration time and present intervals |
| `PROJECT_CLUSTER_GUEST_LOADS` | `0` | 0, 1 | Opt in to grouping up to eight consecutive global loads with a shared, available guard and a proven common directory page |
| `PROJECT_POOL_MOVE` | unset | 0, 1 | Drains occupied texture blocks under VRAM pressure |
| `PROJECT_HEAP_SPAN_INDEX` | `0` | 0, 1 | Maintain buffer-copy bounds as descriptor slots change. Compare against the default full fold on the same streaming route |
| `PROJECT_CARD_PULL` | unset | 0, 1 | How title memory on the card is read (details below) |
| `PROJECT_CARD_PULL_BATCH` | `1` | 0, 1 | Groups GPU readback of title memory up to 16 MiB when one mirror covers the whole group. `0` uses the original 4 MiB copy size |
| `PROJECT_PAGES_SEEN` | unset | 0, 1 | Also moves pages that were shown but never read hot to the GPU. Off by default because they filled VRAM at 8 MB/s (empirical) |
| `PROJECT_GPU_GUARD` | unset | 0, 1 | Stop a play run before the card driver's GTT limit on 16 GB APUs, instead of letting the kernel freeze the desktop when it is reached. Off by default; `PROJECT_STEAMDECK=1` is its Steam Deck name |
| `PROJECT_GPU_GUARD_PERCENT` | `85` | 80, 85, 90 | GTT percentage at which `PROJECT_GPU_GUARD` stops the run |
| `PROJECT_RAM_GUARD_STALL` | `40` | 0, 20, 30, 40, 50 | With the guard on: RAM-pressure `full` percentage over 10 s that stops the run; 0 turns this off |
| `KEEP_FREE` | `8192` | 2048, 4096, 8192, 12288 | MiB of RAM left to the system. 2048 by default on hosts with 18 GiB or less |
| `PROJECT_TILE_HEAP_MB` | unset | 3977, 4500, 5000, 5500 | Series X streaming heap in MiB (the title's own is 6236). 3977 is Series S's size: much less pinned RAM, for PCs with 16 GB. Series X may stream more and count on the larger heap, so it can show late or blurry textures or other issues. See [16 GB of RAM](../README.md#16-gb-of-ram) |

`PROJECT_CARD_PULL`:

- `0`: the CPU reads GPU memory.
- `1`: the GPU copies it.
- Unset: copies are used only where the CPU reads under 1000 MB/s. The runtime
  also disables copies after 64 MiB if they run below 1.25x CPU speed.
- The log line `unified memory: the CPU reads` reports the CPU speed.

### Detail and scene

These are all optional. Where the default is unset, the title's own setting is
kept.

| Setting | Default | Values | Effect |
|---|---|---|---|
| `PROJECT_LOD_SCALE` | `1.0` | 0.05 to 1.0 | Model detail distance. Lower: fewer draws, more pop-in. Empirical examples: 1.0 is 1,000 m, 0.1 is 145 m |
| `PROJECT_SMALL_CULL` | `1.0` | 0.25 to 128 (menu: 1.0 to 16.0) | Small-object cull threshold. Higher removes small objects sooner |
| `PROJECT_VEHICLE_LOD_BIAS` | `0.0` | -2 to 4 (menu: -1.0 to 4.0) | Higher simplifies distant vehicles sooner |
| `PROJECT_LOW_SHADOWS` | unset | 512, 768, 1024, 1280, 1536, 2048 | Shadow map resolution |
| `PROJECT_SHADOW_CASCADES` | unset | 1, 2, 3 | Active shadow cascades |
| `PROJECT_SHADOW_DIST` | unset | low | Shorter extended and four-cascade shadow distances |
| `PROJECT_GRASS_SHADOWS` | unset | 0 | Grass shadows off |
| `PROJECT_SHADOW_EXTRAS` | unset | 0 | Alpha-tinted and particle shadows off |
| `PROJECT_LOW_VOLUMETRIC` | unset | 1 | Forces the 128px, 7-mip volumetric/reflection map |
| `PROJECT_VOLUMETRIC_QUALITY` | unset | 0 to 3 | Volumetric raymarch and lighting quality |
| `PROJECT_TREE_QUALITY` | unset | 0 to 3 | Tree LOD quality |
| `PROJECT_TREE_TESS` | unset | 0 | Tree tessellation off |
| `PROJECT_FOLIAGE_TIER` | unset | 0 | Low foliage distance tier |
| `PROJECT_TESS_LOW` | unset | 1 | Low tessellation and deep-surface quality |
| `PROJECT_ITER_TIER` | unset | 0 | Low subsystem iteration count tier |
| `PROJECT_WORLD_DIST_SCALE` | unset | 0.05 to 1.0 | Scales the squared world LOD0/LOD1/LOD2 distances |

### Startup and cache

| Setting | Default | Values | Effect |
|---|---|---|---|
| `PROJECT_SKIP_BINK` | unset | 1, all | `1`: skips one-time movies. `all`: also skips looping menu backgrounds, which stay dark |
| `PROJECT_SKIP_INTRO` | unset | 0, 1 | Skips only the intro movie |
| `PROJECT_WARM` | unset | 0, 1 | `0`: no pipeline preparation before start |
| `PROJECT_WARM_JOBS` | unset | 1 to 64 | Pipeline preparation processes. Unset: half the logical processors, at least 1 and at most 16 (8 on Windows itself), limited by memory |
| `PROJECT_WARM_SYNC` | unset | 0, 1 | `1`: syncs each prepared pipeline file to disk (slower) |

A preparation worker can use two CPU threads. Too many processes can stall
preparation on some systems; if workers stop making progress, lower
`PROJECT_WARM_JOBS` (for example, to 10). An explicit value overrides the CPU
and memory limits of the default. For standalone `project warm`, `--jobs`
takes precedence over `PROJECT_WARM_JOBS`.

### Textures and glass

| Setting | Default | Values | Effect |
|---|---|---|---|
| `PROJECT_PLACED_COPIED` | unset | 0, 1 | Shares GPU-written mips with compatible placed views, including views made after a copy |
| `PROJECT_KEEP_GPU_WRITTEN` | unset | 0, 1 | Keeps GPU-written mips through deferred uploads. `PROJECT_PLACED_COPIED=1` enables it unless this is set to `0` |
| `PROJECT_GLASS_DITHER_OFF` | unset | 0, 1 | Stops blinking stripes on house window glass |
| `PROJECT_GLASS_DIRT_OPACITY` | unset | 0.2 to 0.6 | Removes grey vertical drips on house window glass; 0.4 keeps average brightness |
| `PROJECT_QUAD_GUARD` | unset | 1, 2 | Gives 0 for a pixel quad read from a neighbour that did not run the block, against noise; 2 also covers pixel swizzle quad reads |
| `PROJECT_KILL_CONTINUE` | unset | 0, 1 | Keeps killed pixels in their quad, for blinking frosted-glass lines |

### Experimental speed switches

Listed in the menu under Performance.

| Setting | Effect |
|---|---|
| `PROJECT_RECORD_PLACES=1` | Shaders find a texture's view at the places its record in the title's heap carries instead of hashing its key every wave (`2`: typed buffers too). Off by default; changes the translations, so shaders are prepared again once (`./run.sh shaders` and a warm) |
| `PROJECT_RECORD_RANGES=1` | Shaders read a buffer they read as raw bytes (constant buffers among them) by its record in the title's heap alone: a constant buffer by the address and size its record names, any other buffer by the range the host writes into its record, instead of looking it up in the host's table (one load less in the chain before the data, some 15 scalar instructions less per buffer). Typed buffers then hash their places at any `PROJECT_RECORD_PLACES` level. Off by default; changes the translations, so shaders are prepared again once |
| `PROJECT_PARTS_ONE_CALL=1` | A submission's joined parts go to the queue in one `ExecuteCommandLists` call, with a global barrier between each two parts, instead of one call each (fewer kernel submissions a frame). Needs enhanced barriers. Off by default; the per-second "calls to the queue per frame by submissions sent ahead" line counts them |
| `PROJECT_KEEP_HOST_BUFFERS=1` | Host lists' and preludes' command allocators are kept instead of made anew every 60 s, and idle host lists are not let go for age, while the card's memory is within its budget: the driver's command memory (command and upload blocks, in the card's memory) stays at the largest a list recorded instead of being freed and grown back block by block, each free an unmap whose page-table update waits for all queued work. Off by default; the per-second "host command allocators a second" line counts what is made and let go |

### Runtime-only settings

These are not in `run.conf.default`, apart from `PROJECT_MENU=0`, which is
mentioned in its header. Diagnostics settings are listed under
[Diagnostics](DIAGNOSTICS.md).

| Setting | Effect |
|---|---|
| `PROJECT_MENU=0` | Disables the settings menu |
| `PROJECT_MOUSE_SENS` | Scales mouse look |
| `PROJECT_MOUSE_INVERT_Y=1` | Inverts mouse Y |
| `PROJECT_HAPTICS_LOG=1` | Logs haptic levels |
| `PROJECT_BENCH_MINUTES` | Benchmark length: 1 to 240, default 5 |
| `LSFGVK_PROFILE=<profile>` | [lsfg-vk](https://lsfg-vk.dev) 2.x frame generation with that profile from its `conf.toml`. Off by default |
| `LSFG_PROCESS=<entry>` | The equivalent for lsfg-vk 1.0 |
| `VERBOSE=1` | Turns Wine, vkd3d-proton and DXVK log lines back on |
| `PROJECT_MEMORY` | How title memory is held: `unified` (the default under Wine), `sections` (the default on Windows itself) or `inplace` (sections, and graphics that share the PC's memory read and write the title's physical pages where they are, with no copy; being tried). See [Native Windows](WINDOWS.md) |
| `PROJECT_LOG_FILE=<file>` | Also writes the log to that file (appended, no colour codes), however project.exe was started; the live monitor follows it. See [Native Windows](WINDOWS.md#live-monitor) |
| `PROJECT_TITLE_CORES` | Windows itself: `spread` gives each core the title asks for a core of its own (no two of its threads on one core), `free` lets Windows place its threads, unset passes its masks as asked. See [Native Windows](WINDOWS.md#as-on-the-console) |
| `PROJECT_TITLE_USED=process` | Windows itself: the title's working-set figure is the whole process's, as before, not the title's own memory |
| `PROJECT_FRAME_CLOCK=own` | Windows itself: the title's frames begin on a clock of their own, not on the display's refreshes |
| `WANT_COMMIT` | `run.ps1` on Windows: warn before `play` when less than this many MiB of commit charge is left. Default 20480 |
