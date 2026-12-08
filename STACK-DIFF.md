# Base → stack diff

- **Base:** `6b5c936a56d376f6b3d24225be9cd855eae73b5a` (larp-amd 4.6.1 merge)
- **Stack:** `b75fdf3cc706d05ed44a447b1065ec9581126030` (Nevrche/larp-RX main)
- **Diff:** 199 files changed, **+41,666 / −2,957**, across **171 commits**.

v1.2 adds iceboerg00/larp-amd **PR #768** (LarpCity DualSense and F10 menu) on top of this stack; that merge changes the input/menu/overlay layer only, and the shader set is unchanged.

This is the fork’s `main`, not a clean merge of only #832—#835. It contains the four split areas (queues/fed heap, shader translator, card memory, host backports) plus later main-branch integration and upstream work. The four-PR-specific fixes are the newest commits at the bottom of this file.

## Changed areas (share of changed files)

| Area | Files |
|---|---:|
| `shaders/replace/` | 25.6% |
| `crates/larp-gpu/src/` | 22.6% |
| `crates/larp-shader/src/emit/` | 7.5% |
| `crates/larp-hle/src/modules/` | 5.5% |
| `locales/` | 3.5% |
| `crates/larp-formats/src/` | 3.0% |
| `crates/larp-gpu/src/rv/` | 3.0% |
| `crates/larp-hle/src/` | 3.0% |
| `apps/larp/src/` | 2.5% |
| `crates/larp-hle/src/modules/gameinput/` | 2.5% |
| everything else | 19.3% |

## Latest 30 non-merge commits in base → stack

```text
0d90745 Cover unsigned extremes in the fog lane guard
a80a952 Check the maximum fog grid and both list offsets
a430c67 fix(gpu): order sparse unmaps after copy queue writes (#2378)
11f20b0 fix(gpu): normalize invalid enhanced barrier scopes (#2389)
7703c4e fix(larp-gpu): fix ResourceDesc1 64-byte ABI and allocation_info2 stride (#1825)
9a6d888 fix(gpu/fence): block on ID3D12Fence::SetEventOnCompletion(NULL) (#2201) (#2215)
6309e33 Preserve placed texture bytes for CPU row reads
381fcdf perf(shader): vectorize s_buffer_load_dwordx2/x4/x8/x16 raw buffer loads
60bfdfe perf(shader,gpu): pack raw-view alignment shift into SLOT_TABLES to eliminate t253 loads
c188007 tests: adapt PR 2692 GPU test to amd-4.6 helpers
06826b2 fix(merge): adapt lower_with HRTB closures and dstorage ZLIB staging tests
68b126d perf(shader): native half conversions, division-free normalized loads and AMD fast legacy multiply
834e73f shaders: the replacements re-translated for the shader changes
4a4daf9 perf(gpu): the fed heap in card memory, whole geometry buffers, and fewer queue stalls
d9c9e97 fix(gpu): coalesce barriers before sanitizing their access masks
c8c8529 fix(gpu): make title root views volatile
5d1ed26 hook: LARP_EXTRA_HOOKS to leave title-code hooks out, and say when the first-person hooks install
ea15e2c fix(hook): IsHoodCam answers as the title does, and only the first-person view overrides it
9d3991e fix(hook): with first person off, leave the title’s view mode alone
e3bd1bd docs: LARP_EXTRA_HOOKS, the switch that found the phone bug
690989b perf(gpu,formats): Track A CPU recording, submission, present, RT, heap, and AVX2 BCPack wins
957b085 perf(shader): port #3510 bitcode optimizer passes, post-lowering raw-load vectorization, and v_mac/v_mad FMad fusion
b1cd93c perf(gpu): direct GPU_UPLOAD writes for buffer objects and taken buffers (LARP_OPT_DIRECT_UPLOAD)
f68f9d1 fix(gpu,shader): address PR #787 review findings (mip ceiling, f16 fallback, cache key, HLSL guards, fast_legacy_mul opt-in)
f90af4b fix(gpu/heapfeed): update diagnostics model and follow.stated on write_mapped path
0e99a04 perf(shader): remove unused hoisted_set allocation in hoist_loops
4a4743e fix(gpu): address PR #834 review findings (heap drop order, zeroed residency priority, keep_compute guard, query spare cap, texheap trace lock)
58f7fe5 fix(gpu,hle): address PR #835 review findings (heapfeed send_big cards_own/last_sent races, dstorage test ZLIB staging)
86f1086 perf(shader): single-compare exact legacy_mul and startup GPU probe for signed-zero FMin/FMax
b75fdf3 fix(shader/opt): do not speculatively hoist descriptor handles, cbuffer loads, or reads out of conditional loop blocks
```

## Benchmark on RX 9070 XT

Ryzen 7 7800X3D, 32 GB, Adrenalin 32.0.32029.2010, Windows 11. Same 2560x1440 block loop, FSR 4 native, XeSS FG 2x, 60 fps cap, `game_taa = keep`, `fg_proxy = off`, `xess_fg = 2`. Warm cache.

| | base `6b5c936` | #787 `27281da` | stack `b75fdf3` |
|---|---:|---:|---:|
| mean fps | 26.11 | 31.51 | **32.15** |
| median frame | 37.84 ms | 31.13 ms | **30.82 ms** |
| 95th percentile | 42.85 ms | 36.43 ms | **34.89 ms** |
| 99th percentile | 51.40 ms | 40.62 ms | **39.24 ms** |
| longest frame | 77.2 ms | 58.8 ms | 86.5 ms |
| 5 s windows >60 ms | 12 | 0 | 1 |
| XeSS pictures/s | 52.4 | 63.6 | **64.2** |

Vs base: +23.1% mean fps, −18.6% median frame time. Vs #787: about +2% fps / −1% frame time. The stack includes the descriptor-hoist fix and did not device-remove during the run.

## Reproduce

```text
git diff 6b5c936..b75fdf3
```

GitHub compare: https://github.com/Nevrche/larp-RX/compare/6b5c936...b75fdf3

The full 199-file patch is the command above; this file is the summary, not the patch itself.
