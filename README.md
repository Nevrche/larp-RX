# larp-RX

A fork of [oopsmishap/larp-amd](https://github.com/oopsmishap/larp-amd), which is itself a fork of [iceboerg00/larp-amd](https://github.com/iceboerg00/larp-amd). It packages the author's combined `main` branch as a ready-to-play build for Radeon RX 9070 XT.

## What this fork did

- Built from `oopsmishap/larp-amd` main at `b75fdf3` (2026-12-08).
- Contains the four split areas:
  - **#832** — fed graphics heap in `GPU_UPLOAD`, whole geometry buffers, fewer queue stalls
  - **#833** — AMD shader translator: branch tables, vectorized loads, native half ops
  - **#834** — card-memory residency, zeroed upload heaps, brief RT heaps, mip ceiling
  - **#835** — upstream CPU/GPU/audio/format backports
- Includes the `hoist_loops` fix for the descriptor/view-heap page fault (`0x887A0006`) found while testing #833 on the RX 9070 XT.
- Includes the Lucia makeup fix from larpcity/larp **#3260 + #3261** (compact MRT export routing and bounded scalar table reads); Strawberry Latte and Blackberry Crimson now render naturally on RX 9070 XT.
- **v1.2 release:** [larp-rx v1.2](https://github.com/Nevrche/larp-RX/releases/tag/v1.2) — v1.1 plus iceboerg00/larp-amd **PR #768**: the new LarpCity F10 menu and DualSense input layer. Verified in game on the RX 9070 XT (F10 menu, PS5 controller triggers, keyboard, first person, FSR frame generation at 2x, no crashes).
- **v1.1 release:** [larp-rx v1.1](https://github.com/Nevrche/larp-RX/releases/tag/v1.1) — full 4.6.1-based package with the v1 stack and the Lucia makeup fix.
- **v1 release:** [larp-rx v1](https://github.com/Nevrche/larp-RX/releases/tag/v1) — original stack release.
- Base-to-stack diff summary: [STACK-DIFF.md](https://github.com/Nevrche/larp-RX/blob/main/STACK-DIFF.md).

The fork's `main` also carries later main-branch work beyond the four split PRs. It is **not** an official larp-amd release. Back up your save.

## Benchmark — RX 9070 XT

Tested on RX 9070 XT 16 GB, Ryzen 7 7800X3D, 32 GB, Adrenalin 32.0.32029.2010, Windows 11. Same city block loop, 2560x1440 output, FSR 4 native, XeSS frame generation 2x, 60 fps cap, `game_taa = keep`, `fg_proxy = off`, `xess_fg = 2`; warm shader cache.

| | base `6b5c936` | #787 `27281da` | larp-RX stack `b75fdf3` |
|---|---:|---:|---:|
| mean fps | 26.11 | 31.51 | **32.15** |
| median frame | 37.84 ms | 31.13 ms | **30.82 ms** |
| 95th percentile | 42.85 ms | 36.43 ms | **34.89 ms** |
| 99th percentile | 51.40 ms | 40.62 ms | **39.24 ms** |
| longest frame | 77.2 ms | 58.8 ms | 86.5 ms |
| 5 s windows >60 ms | 12 | 0 | 1 |
| XeSS pictures/s | 52.4 | 63.6 | **64.2** |

Vs base: **+23.1% mean fps, -18.6% median frame time**. Vs #787: about +2% fps / -1% frame time. No device removal in the tested runs.

The benchmark table is from the pre-fix 75fdf3 stack; the makeup fix changes shader translation only. v1.2 adds PR #768's input/menu layer; its shader set is unchanged from v1.1.

---

The rest of this file is the upstream larp-amd README.

# larp-amd

larp is a compatibility layer that runs Xbox Series titles natively on Windows, from files you supply. **larp-amd** is a fork of it that runs well on **AMD Radeon** cards (RX 6000, RX 7000, RX 9000), and it works on NVIDIA and Intel too.

**This repository contains no game files, code or assets.** You supply your own. larp-amd is not affiliated with or endorsed by any game developer or publisher.

**[⬇ Download the latest release](https://github.com/iceboerg00/larp-amd/releases/latest)** — one zip, ready to run.

---

## Quick start

1. **Unpack** the zip into a new, empty folder. Updating? Use a new folder too and copy your old `data\` folder into it (your saves and settings).
2. **Open `launcher.cmd`.**
3. On the **Start** tab: **Browse...** to the folder with your files, then press **"Use the recommended settings for this PC"**.
4. Press **Start game**.

The first start builds the shaders for your card once. That takes 10–30 minutes, and the panel at the top counts it; nothing is frozen. Later starts take seconds.

While running: **F10** opens the graphics settings (the same as the launcher's Graphics tab), **F9** shows the frame rate and memory use.

| Your card | Console the launcher picks |
|---|---|
| 12 GB or more | Xbox Series X: the full picture |
| 8–10 GB | Xbox Series S: lower detail, textures one level down |

Laptops and PCs with a CPU's built-in graphics: in **Windows Settings → System → Display → Graphics**, set `bin\larp.exe` to **High performance**.

---

## The launcher

| Tab | What is there |
|---|---|
| **Start** | Folder with your files, recommended settings for your PC, console, language |
| **Graphics** | Resolution (ultrawide included), display, frame-rate cap, upscaler, frame generation, low latency, detail |
| **Controls** | Mouse and keyboard, button prompts (key caps, PlayStation, Xbox), your keys |
| **Problems** | One fix per symptom, expert settings apart, one button back to the defaults |

Every setting says what it does under it. Options that do nothing on your card are hidden.

**Frame generation:** Intel XeSS 2x by default, on every card. FSR 2x is one pick away and is then paced by AMD's own swap chain.

---

## Something goes wrong?

| Symptom | What to do |
|---|---|
| Crash while the shaders are built (RX 9000, `amdxc64.dll`) | Fixed in 4.6. Using an older build? Set **Problems → Shader wave width → 32**. |
| Crash right after the shaders, or later: `exit -2005270523` (the graphics card lost) | Keep **Problems → GPU crash data** on: larp learns from the crash and the next start avoids it. Still happening? Send the logs. |
| Short stutters while driving | **Problems → Pipeline wait → 8 ms** |
| Map or pause menu stays blue (8 GB cards) | Fixed in 4.6; else set `stream_budget = default` in `options.ini` |
| FSR frame generation stutters, flickers or shows black frames | **Problems → Frame generation pacing → larp**, and turn off AMD Adrenalin's global Anti-Lag for larp |
| "memory allocation of ... bytes failed" | Set Windows' page file to "System managed" (larp needs about 11 GB) |
| RX 5000, Vega or GTX 10 cards | Not supported: mesh shaders are needed (RX 6000 / RTX 2000 or newer) |

**Reporting a bug:** in the launcher press **"Zip logs for a report"** (your Windows user name is taken out) and attach the zip to an [issue](https://github.com/iceboerg00/larp-amd/issues), with your card, driver version, CPU, RAM and the console you play as.

> ⚠️ **Never run commands or scripts posted in issue comments**, especially lines with `iex`, `irm` or `powershell`. Bot accounts post malware here disguised as fixes. Real fixes come in a release.

---

## Building from source

Windows 10/11 x64, Rust (`rust-toolchain.toml` picks the version), Visual Studio 2022 C++ build tools and the Windows SDK (`dxc.exe`).

```powershell
cargo build --release -p larp
```

Copy `target\release\larp.exe` into the `bin\` folder of a release package. Every `LARP_*` switch is listed in [docs/environment-variables.md](docs/environment-variables.md).

---

## Credits and license

- **[larp](https://github.com/larpcity/larp)** and the **[gamingwithhomie/larp](https://github.com/gamingwithhomie/larp)** fork this one builds on, with their contributors.
- **[VIctory](https://github.com/Marvisak/VIctory)** by Marvisak and contributors, the base of larp.
- **[Darner](https://github.com/tyr0nsur/Darner)** (DualSense, button prompts, mouse camera) and **MrEikka/jaxe** (RX 6000 fixes).
- Everyone whose pull requests are in larp-amd: see the [contributors](https://github.com/iceboerg00/larp-amd/graphs/contributors) and each release's notes.

Licensed under **GPL-3.0-or-later**. See [LICENSE](LICENSE).
