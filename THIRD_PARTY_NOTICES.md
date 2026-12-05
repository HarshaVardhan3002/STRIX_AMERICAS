# Third-party notices

ReVIctory is GPL-3.0-or-later ([LICENSE](LICENSE)). This file lists what in the repository
is not the project's own work, or was ported from other projects, and the terms it is under.
The repository holds **no files from the game** and none from Microsoft's console SDKs; what
it may hold is set out in [docs/asset-policy.md](docs/asset-policy.md).

Rights holders with a concern: see *Legal, asset policy and takedown requests* in the
[README](README.md#legal-asset-policy-and-takedown-requests).

## Files carried in the repository (not covered by the GPL)

| Path | What | Owner and licence |
|---|---|---|
| `bin/fidelityfx-2.4.0/amd_fidelityfx_loader_dx12.dll`, `amd_fidelityfx_upscaler_dx12.dll`, `amd_fidelityfx_framegeneration_dx12.dll` | AMD FidelityFX SDK 2.4.0 signed redistributables (FSR 3.1 / FSR 4, FSR frame generation) | Advanced Micro Devices, Inc., MIT licence: [bin/fidelityfx-2.4.0/LICENSE.txt](bin/fidelityfx-2.4.0/LICENSE.txt) |
| `bin/streamline/sl.*.dll` | NVIDIA Streamline SDK 2.14.1 runtime (interposer, common, DLSS, DLSS-RR, DLSS-G, NIS, PCL, Reflex plugins) | NVIDIA Corporation, MIT-style licence: <https://github.com/NVIDIA-RTX/Streamline/blob/main/license.txt> |
| `bin/streamline/nvngx_dlss.dll`, `nvngx_dlssd.dll`, `nvngx_dlssg.dll` | NVIDIA NGX DLSS runtimes (Super Resolution, Ray Reconstruction, Frame Generation), used only on NVIDIA RTX GPUs | NVIDIA Corporation, NVIDIA RTX SDKs licence: <https://github.com/NVIDIA/DLSS/blob/main/LICENSE.txt>. Distributed in object code only, inside this application, not as a stand-alone product; NVIDIA's terms, not the GPL, apply to them |
| `crates/victory-formats/src/bcpack-tables.bin` | Constant tables of the BCPack texture-compression format (entropy models, rank tables, dictionaries) | Not the project's work; part of the format. Kept by the upstream owner's decision (2026-11-23, [docs/asset-policy.md](docs/asset-policy.md)). The GPL does not cover it |
| `apps/victory/assets/background.jpg`, `logo.png` | Launcher artwork | From upstream [ReVIctory](https://github.com/ReTerryDavis/ReVIctory), recorded there as not from the game |

`victory.exe` embeds the `bin/` DLLs (compressed) and writes them to
`%LOCALAPPDATA%\revictory\` on first use; anyone redistributing a build redistributes them
too and must keep these notices with it.

## Code ported or adapted from other projects

Notices are also kept in the files named.

| Source | Licence | Where |
|---|---|---|
| [VIctory](https://github.com/Marvisak/VIctory) (Marvisak and contributors), and the forks credited in [docs/README-upstream.md](docs/README-upstream.md#credits): ReVIctory, fxceless/victory-fork, Belobug/VIctory-Belobug-AMD, DexNom/VIctory, myokex/victory-amd, FQY55kai/ZJOU-VICTORY, monte-alt/vesper, trustno1-coder/VIctory-NVIDIA (Darner), lobomfz/VIctory-xmem, MTrv0/VIctory-AMD-UM, Zelbrad/VIda | GPL-3.0-or-later | throughout; e.g. `crates/victory-gpu/src/cores.rs`, `crates/victory-gpu/src/host.rs`, `crates/victory-gpu/src/list.rs`, `crates/victory-gpu/src/shadow.rs`, `crates/victory-dxil/src/bitcode/opt.rs`, `crates/victory-shader/src/emit/lower/settings.rs` |
| a GPL-3.0 community loader | GPL-3.0 | `crates/victory-loader/src/title_watchdog.rs` |
| [XCL](https://github.com/ivall/xcl) (`insn.rs`, `eh.rs`) | GPL-2.0-only, as stated in the file | `crates/victory-loader/src/console_insn.rs`, `console_insn_decode.rs`; **see the note below** |
| FFmpeg `libavcodec/wmaprodec.c`, `wmaprodata.h` | LGPL-2.1-or-later, used under GPL-3.0-or-later | `crates/victory-formats/src/xma.rs`, `crates/victory-formats/src/xma/tables.rs` |
| AMD addrlib (Mesa `src/amd/addrlib`) | MIT, © Advanced Micro Devices, Inc. (notice in the file) | `crates/victory-formats/src/texture.rs` |
| Mesa `src/amd/compiler/aco_opcodes.py` (opcode names) | MIT, © 2018 Valve Corporation (notice in the file) | `crates/victory-shader/src/gfx10/opcodes.rs` |
| AMD FidelityFX SDK v2.4.0 API headers (type ids and layouts only) | MIT, © Advanced Micro Devices, Inc. | `crates/victory-gpu/src/framegen.rs` |

### Open licence questions

- **XCL is GPL-2.0-only**, which cannot be combined with GPL-3.0-or-later code. The file
  says its decoder was copied unchanged. Until this is settled (XCL's author relicensing it
  as GPL-2.0-or-later, or the two files rewritten without XCL's code), this is a licence
  conflict.
- **NVIDIA's RTX SDKs licence** forbids using the SDK in a way that would subject it to an
  open-source licence. The NGX DLLs are separate, dynamically loaded files under NVIDIA's own
  terms, but a GPL program shipping them has not been confirmed with NVIDIA.
