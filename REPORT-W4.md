# W4 — Windows keyboard fallback chain

## Design
Implemented the documented Windows keyboard chain in `hotkey` for XAML/UWP targets:
1. scan the exposed UIA subtree for an exact `AcceleratorKey` or a `(Ctrl+X)`-style name hint and invoke/toggle the match;
2. when the target owns keyboard focus, expand a bounded number of collapsed menu-like UIA nodes, rescan, and collapse nodes opened during an unsuccessful scan;
3. only with explicit foreground opt-in (`delivery_mode:"foreground"` or per-call `allow_foreground_fallback:true`), borrow foreground, send the chord with SendInput, and restore/verify the prior foreground window.

A UIA activation failure stops the chain because the command may already have fired. An incomplete/timed-out scan also stops before foreground input because an activation may still be in flight. Without opt-in, a completed scan miss returns the same class of refusal plus a structured `next_call` containing the exact retry with `allow_foreground_fallback:true`.

`press_key` and `type_text` now accept the same per-call `allow_foreground_fallback`. They use foreground delivery only when the target is already known to drop background keyboard delivery; strict `delivery_mode:"background"` never escalates. UIA `SetValue` remains the preferred `type_text` path. Foreground keyboard execution now reports a structured focus-borrow record: whether focus was borrowed, duration in ms, whether the target was already foreground, and whether restoration was verified.

The core action-record legacy projection now recognizes the new `uia_accelerator` and `uia_menu_expansion` paths, preventing successful UIA keyboard actions from being misreported as `action_outcome_mismatch`.

## Files changed
- `libs/cua-driver/rust/crates/platform-windows/src/uia/windows_enum.rs` — bounded accelerator scan and menu expansion/rescan machinery.
- `libs/cua-driver/rust/crates/platform-windows/src/input/{delivery.rs,keyboard.rs,mod.rs}` — delivery-mode parsing, fallback predicate, verified foreground focus-borrow reporting.
- `libs/cua-driver/rust/crates/platform-windows/src/tools/{hotkey.rs,press_key.rs,type_text.rs}` — chain selection, opt-in schema/behavior, foreground fallback reporting.
- `libs/cua-driver/rust/crates/platform-windows/src/browser_setup_ui.rs` — adaptation to the report-returning foreground keyboard primitive.
- `libs/cua-driver/rust/crates/cua-driver-core/src/{tool_schema.rs,action_record.rs}` — canonical `allow_foreground_fallback` schema and action-record transport recognition.
- `libs/cua-driver/rust/Skills/cua-driver/{WINDOWS.md,SKILL.md,RUNTIME.md}` and `libs/cua-driver/rust/CHANGELOG.md` — contract, operator guidance, and changelog.

## Tests and build
Commands run from `libs/cua-driver/rust` with rustup on PATH:

- `cargo fmt -p platform-windows -p cua-driver-core -- --check` — exit 0.
- `cargo test -p platform-windows --locked` — **354 passed, 0 failed, 9 ignored** (10.39s).
- `cargo test -p cua-driver-core --locked` — **1422 passed, 1 failed, 2 ignored**; the single failure was the timing-sensitive `batch_tools::tests::pauses_between_steps_but_not_after_the_last` under the full-suite load. Rerun alone:
  `cargo test -p cua-driver-core batch_tools::tests::pauses_between_steps_but_not_after_the_last --locked -- --exact` — **1 passed, 0 failed**.
- `cargo test -p cua-driver-core action_record --locked` — **32 passed, 0 failed** in the lib test binary.
- `cargo test -p platform-windows hotkey::tests --locked` — **2 passed, 0 failed**.
- `cargo build --release -p cua-driver --locked` — exit 0, final build after the action-record fix (`Finished release profile ... in 4m 31s`).
- `cargo clippy -p platform-windows -p cua-driver-core --locked --all-targets -- -D warnings` — not run: `cargo-clippy.exe` is not installed for toolchain `1.97.1-x86_64-pc-windows-msvc`.

Logs are under `libs/cua-driver/rust/target/w4-logs/`.

## Live evidence
Used the just-built `target/release/cua-driver.exe` against a self-launched Win11 Notepad window only. The machine already had unrelated Notepad windows, so launch arguments were chosen to force a separate Notepad process/window; pre-existing windows were not targeted. Evidence: `libs/cua-driver/rust/target/w4-logs/final-live-evidence.json` and `final-*.log`.

Final live burst:
- target: newly created Notepad pid `31632`, window `1117656`;
- `get_window_state` tab count before `ctrl+n`: **1**;
- `hotkey` with `allow_foreground_fallback:true` completed through the UIA menu-expansion rung (`route:"accessibility"`, summary says UIA Invoke/Toggle after expanding a collapsed menu);
- `get_window_state` tab count after: **2** (`tab_count_increased:true`);
- the created tabs were empty and cleanup `ctrl+w` calls were issued only to that owned window; the owned process was then terminated.

Important limitation of the live evidence: the successful final call did not need rung 3 because the new UIA menu-expansion rung succeeded first. Therefore it did not externally prove SendInput focus restoration on that final call. A separate cleanup `ctrl+w` foreground fallback did report `Focus was borrowed for 27 ms; the previous foreground window was restored`, and the primitive verifies restoration internally. In the final burst the target was already foreground after dismissing Notepad's initial dialog, so exact external before/after foreground comparison was not meaningful (`target_was_foreground_before:true`).

## Limitations / notes
- Foreground SendInput remains deliberately opt-in only. Strict background mode never escalates.
- Scan errors/timeouts are conservative: they do not fall through to SendInput because an in-flight UIA activation cannot be ruled out.
- `effect` remains `unverifiable` for keyboard delivery unless a trusted readback exists; no `unknown` result is reported as success.
- Clippy could not be run because the toolchain lacks the clippy component.
