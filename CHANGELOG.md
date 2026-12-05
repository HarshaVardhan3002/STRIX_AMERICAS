# Changelog

## Unreleased (branch `remove-zluda`, 2026-12-05)

### Removed
- **ZLUDA features**: DLSS 5 Neural Rendering, DLSS 5 Super Resolution and the DLSS
  frame-generation bridge (`dlss5_runtime.rs`, `dlss_sr.rs`, `dlssg.rs`, `neural.rs`), with
  their launcher tab, F1 overlay section, settings and environment switches. They ran
  NVIDIA's libraries through ZLUDA and were deleted because of bad performance (far too much frame time, worse frame pacing). AMD FSR stays the
  upscaler and frame generator.
- The old `.github/workflows/ci.yml` (clippy + tests).

### Added
- **CI lint** (`.github/workflows/lint.yml`): black for Python files and clippy for Rust,
  normal and diagnostics builds, warnings as errors.
- **`victory zip-logs`**: bundles the newest play logs, recent crash records and
  `victory.toml` into a zip for bug reports, with the Windows user and PC names taken out.
  Its `summary.txt` names known crashes and their fixes (exit codes and title crash
  offsets; offsets from larp's notes, GPL-3.0-or-later).
- **Phone-call voice audio**: the audio decoder's rate-conversion connections
  (`DECODE_CONVERT_OPUS`, `CONVERT_PCM`) are served by a converter ported from larp
  (`crates/victory-hle/src/modules/apu_convert.rs`); they were refused before.
- **Replacement shaders** (`VICTORY_SHADER_REPLACE=<folder>`, off by default): compiled
  `<hash>.<stage>.dxil` files used in place of a program's translation, checked against
  the translation's bindings (`PSV0`). Replacement files stay outside the repository.
- **AMD RX 9000 crash workaround**: the glass prepass program `cad3ecfdcdcf2a7d`, which
  crashes AMD's shader compiler (`amdxc64`) on RX 9060/9070, is left out on those cards
  only (`VICTORY_AMD_GLASS_PREPASS=1` keeps it).
- **Legacy multiply `clamp` form** (`VICTORY_LEGACY_MUL=clamp`): clamps the factor that
  can be infinite instead of testing both; the optimizer drops it when the value is
  known finite.
- **Cheats**: relationship level and Jason's and Lucia's criminal profiles set
  separately, with an "Apply all changes" button; benchmark tools (teleport, speed, fly,
  damage immunity, cash, reset) in the F1 overlay.
- **`scripts/pr-check.ps1`**: checks open pull requests (safety scan, merge, build,
  clippy, tests, asset policy, optional in-game benchmark) or sorts open issues by
  problem, and writes a Markdown report.
- **README**: English / 简体中文 switch, Discord and QQ group links, star history;
  `README.zh-CN.md` from `main`.

### Fixed
- **Commit valve** (`crates/victory-gpu/src/commit.rs`): the headroom now counts how far
  the page files can still grow (system-managed or up to their maximum, within free disk
  space). It used to let go of caches while Windows could still grow the page file, a
  likely cause of a repeating stall on PCs near their memory limit.
  `VICTORY_COMMIT_GROWTH=0` restores the old reading.
- Two clippy errors (`opt.rs` match range, `title_cheats.rs` range check).
