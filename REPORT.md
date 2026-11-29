# W0 REPORT — Windows build + baseline

Worker: W0 (swe-2.1-max subagent). Worktree `wt-build` @ branch `ws/build`, base commit `5328bc4`
(upstream trycua/cua v0.68.0). Machine: Windows 11 x64, 32 threads, VS 2022 BuildTools MSVC
14.44.35207 with Spectre libs, rustup 1.97.1. All times UTC 2026-11-29.

## 1. Build — PASS

```
cd libs/cua-driver/rust
cargo build --release -p cua-driver --locked
   Finished `release` profile [optimized] target(s) in 5m 39s
```

(exact line from `logs/W0-build.log`; the second, freshness-check run inside build-windows.ps1
took 1.50s). Output: `target/release/cua-driver.exe` — 33,371,648 bytes, `cua-driver 0.68.0`.

**No source change was needed.** The historical blocker (`msvc_spectre_libs` v0.1.3 build script
panicking on missing Spectre libs) does not occur: the libs are installed and the probe passes
(`msvc_spectre_libs` compiled cleanly in the log). MSVC linker auto-detection works from a plain
shell — no vcvars needed; only `%USERPROFILE%\.cargo\bin` must be on PATH for the rustup shims.

## 2. Smoke tests — ALL PASS

| test | result |
|---|---|
| `cua-driver.exe --version` | `cua-driver 0.68.0` |
| `cua-driver.exe doctor` | all `[ok]`: binary, install dir, home dir, telemetry default, interactive session (session 2, input desktop Default), UIA CoCreateInstance, EnumWindows 11 visible |
| MCP initialize over stdio | one `initialize` JSON-RPC line piped into `cua-driver.exe mcp` (stdin closed) → valid `result` with `serverInfo {name: cua-driver, version: 0.68.0}`, `protocolVersion 2025-06-18`, tools+resources+skills capabilities |

The installed official binary at `%LOCALAPPDATA%\Programs\Cua` was not touched (never invoked,
never overwritten).

## 3. Tests — exact counts

Command (run in `libs/cua-driver/rust`, logs in `../cua-work/logs/`):

```
cargo test --locked --no-fail-fast -p cua-driver-core -p cua-driver-contract -p cua-driver-uia
```

Per-target results copied from `logs/W0-test3.log` (run finished 11:21:21, exit 101 because of the
two documented upstream failures below):

| target | result |
|---|---|
| cua-driver-contract lib | **80 passed, 0 failed** |
| cua-contract-gen bin | 0 tests |
| contract visual_contract | **4 passed, 0 failed** |
| cua-driver-core lib | **1426 passed, 0 failed, 3 ignored** |
| core integration (18 binaries: batch_nudge_dispatch, contract_parity, cursor_hook_×3, get_guide_tool, recording_×6, recovery_hints_dispatch, session_lifecycle, snapshot_×2, tool_arguments_boundary) | **all pass** (2+1+2+1+1+5+1+3+1+4+2+1+9+3+4+7+3 = 50 passed total) |
| core docs_capability_manifests | 1 passed, **1 failed — upstream Windows-specific, see below** |
| cua-driver-uia lib | **2 passed, 0 failed** (authorization policy tests) |
| cua-driver-uia bin | **cannot execute: os error 740 elevation — upstream-known, see below** |
| doc-tests | 0 run (1 ignored) |

**Totals for the mandated three packages: 1563 passed, 1 failed (docs manifest, Windows-inherent),
plus 1 test binary that cannot execute unelevated (uia bin).** Extended platform-windows suite
below adds **349 passed, 0 failed** → combined 1912 passed / 1 upstream-platform failure.

### Documented upstream failure 1 — `docs_capability_manifests` (Windows-inherent)

`documented_capability_manifests_load_in_bounded_mode` fails:
`docs/content/docs/cua-driver/guides/permissions.mdx:89: application executable identities must be
canonical absolute paths`. Mechanism: the docs example uses `executable: /usr/bin/example-editor`;
the validator (`crates/cua-driver-core/src/session_manifest.rs` line ~1132) requires
`Path::is_absolute()`, which on Windows is **false** for root-relative Unix paths without a drive
prefix. This test reads only docs+code I did not touch, so it fails identically at base commit
`5328bc4` on any Windows host — it is inherent to the platform, not to this work. Per spec it is
documented, not "fixed". (Upstream CI runs Windows core tests as `--lib --test
recording_shutdown_errors` only, so it never executes this docs test on Windows.)

### Documented upstream failure 2 — `cua-driver-uia` bin test target cannot execute

`could not execute process …cua_driver_uia-….exe (never executed) — The requested operation
requires elevation (os error 740)`. The binary carries a `uiAccess=true` manifest; the crate's own
lib.rs documents that it "cannot be launched by an unelevated test runner" — which is why the
policy logic lives in the lib (whose 2 tests pass). Upstream Windows CI compiles it with
`--all-targets --no-run` and never executes it. Same at base commit; unfixable without elevation,
by design.

### Load-sensitive test note

`batch_tools::tests::pauses_between_steps_but_not_after_the_last` **fails only under heavy parallel
compile load** (observed in the first run: elapsed 1.32s vs the 240ms bound while 285 crates were
compiling; passes in 0.02s when run alone, and passed in the full quiet re-run — it is inside the
1426). Do not weaken it; run tests after compilation is cached. This matches the test's own comment
about the paused clock.

## 4. Extended Windows suite — `platform-windows` lib

Upstream Windows CI (`ci-rust-windows.yml`) runs `cargo test --locked -p platform-windows --lib` on
hosted runners (the inline unit suite is hermetic by design; the clipboard round-trip test skips
unless `CUA_TEST_ALLOW_CLIPBOARD=1`, which I deliberately did NOT set — it would clobber the user's
clipboard; interactive desktop tests stay `--ignored`).

```
cargo test --locked -p platform-windows --lib
```

Result copied from `logs/W0-test-platform-windows.log` (finished 11:22:59, exit 0):

```
test result: ok. 349 passed; 0 failed; 9 ignored; 0 measured; 0 filtered out; finished in 10.36s
```

**349 passed, 0 failed, 9 ignored** (the 9 ignored are the desktop-interactive tests upstream runs
only on hosted runners with `--ignored`; the clipboard round-trip skipped itself because
`CUA_TEST_ALLOW_CLIPBOARD` was not set — exactly the repo's hermetic-test design).

## 5. Deliverables

| file | status |
|---|---|
| `libs/cua-driver/rust/scripts/build-windows.ps1` | committed `513f1dd`; tested end-to-end: detects toolchain 1.97.1, MSVC 14.44.35207, Spectre libs; builds; prints exe + `cua-driver 0.68.0`; exit 0 |
| `CUA_PLUS_MAP.md` | committed `513f1dd`; sections (a)–(e) with file/line citations verified by opening every file at 5328bc4 |
| `REPORT.md` | this file |

Build script gotcha worth keeping: the first version of the script failed to parse because it
contained UTF-8 em-dashes/box chars written without BOM — Windows PowerShell 5.1 reads BOM-less
.ps1 as ANSI, and the mis-decoded bytes land on characters its tokenizer treats as smart quotes.
The script is pure ASCII now (comment in the header says why).

## 6. CUA_PLUS_MAP.md — one-paragraph summary

(a) `element_token` = `"s<8hex snapshot>:<row>"`, minted in `element_token.rs`, resolved by
`SnapshotStore::resolve` (snapshot_store.rs:967) which every Windows action tool calls;
schemas are per-tool inline `json!` composed from shared fragments in `tool_schema.rs` with a
structural consistency gate — and **bare row numbers already resolve** through the same function
(rows 1006–1013), which is the hook for an `element_index` alias (plus schema + gate additions).
(b) `verify_state` polls `ToolObservationProvider` → real `get_window_state` with
`_observation_only`; a `{role:"Document"}` predicate on Win11 Notepad returns `unknown` primarily
because `target_is_in_web_area` (expectation.rs:739) treats ANY role containing "document" as
untrusted web content, filtering the match out of `trusted_matches` — compounded by
`elements_complete` being force-false for observation reads on Windows (get_window_state.rs:648),
the `value` key existing only when ValuePattern exposes non-empty text, and multi-match rules.
(c) hotkey routes XAML hosts to a UIA `AcceleratorKey`/name-hint subtree scan (error at
hotkey.rs:291–302 when the scan misses — usually because the item hides behind a closed menu) and
everything else to PostMessage (background) or `SendInput` inside `with_confirmed_foreground`
(foreground), gated by the `would_be_silently_dropped` class matrix in input/delivery.rs.
(d) "Sent, effect not verified:" is written by `lead_text_with_effect` (tool.rs:3876) when the
action's `ActionExecutionRecord` effect is `Unverifiable` — most PostMessage/UIA actions, since they
have no independent readback; `run_steps`' `observe` is one trailing get_window_state with
`since:"latest"`, diffed as markdown rows (indent|role|label identity pairing) in
window_state_view.rs. (e) `clipboard_read` omits text unless `include_text:true` because
`ClipboardReadInput.include_text` is `#[serde(default)]` false — deliberate privacy design, not a
bug.

## 7. Problems / cannot confirm

- Two upstream test failures documented above (both reproduce at base commit on Windows by
  construction; neither is caused by this work — no upstream code or doc was modified).
- Did not verify against live applications (rule: never drive the user's windows) — the Notepad
  Document analysis in the map is from code reading; W3 should confirm against a real Win11 Notepad
  whether its Document control exposes ValuePattern text or only TextPattern.
- Timings: release build 5m39s (clean, 32 threads); test3 (three mandated packages incl. compile)
  ~7 min wall; doctor/MCP smoke < 30s each.
- Disk: target dir is 13 GB after release+test builds; C: went 66→53 GB free. Per instructions no
  `cargo clean` was run — orchestrator deletes the target dir after merge.
