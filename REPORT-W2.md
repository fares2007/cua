# W2 report — cua-driver agent ergonomics

## Summary

Implemented integer row targeting for element-addressed cua-driver tools, conservative stale-index refusals, actionable invalid-argument hints, and a copyable `get_window_state` follow-up call. The wire schema now advertises `element_index` beside `element_token` for click, double-click, right-click, scroll, type-text, press-key, hotkey, and set-value on Windows, Linux, and macOS. Documentation and the changelog were updated.

The implementation is committed in this worktree only; it has not been pushed.

## Implementation notes

### `element_index` targeting

- Added the shared integer schema fragment in `crates/cua-driver-core/src/tool_schema.rs` and wired it into the live schemas of all element-targeting action tools on Windows, Linux, and macOS. Windows/Linux stub schemas were kept in parity; macOS `type_text_chars` was covered as the deprecated type-text alias.
- Resolution is native in `crates/cua-driver-core/src/snapshot_store.rs`; the integer is not rewritten into a string token. This preserves the deliberately different semantics:
  - an integer row is valid only for the caller/session that read the window;
  - the printing read must be current and semantically unique;
  - a later semantic read retires prior integer rows rather than re-pointing them at whatever element now occupies the row;
  - screenshot-only captures do not count as row-printing reads.
- The integer does not carry pid/window identity the way a token does. Existing pid/window resolution rules remain; the documented and tested form passes `pid` and `window_id` with `element_index`.
- `element_index` conflicts with `element_token` as `invalid_arguments`. Null or absence preserves the existing untargeted/x-y behavior. Non-integer and negative values are invalid argument errors with a minimal valid example.
- Row-resolution failures use `invalid_element_index` with granular reasons (`stale_element_index`, `snapshot_missing`, `no_current_snapshot`, `ambiguous_window`) and include a structured `next_call` for `get_window_state`, copying the public `session` argument when present.
- `capture_scope.rs` treats `element_index` as window-targeted, and the contract cursor classifier treats it as element/AX targeting. `hotkey` now claims the existing `accessibility.element_tokens` capability because it already accepted element targets.
- `run_steps` validation accepts the new field through the same tool schemas; a focused batch test proves the value reaches the underlying action. No batch re-resolution was added.

### Invalid-argument hints

- `tool_args.rs` now computes a closest valid field for unknown arguments and appends a minimal valid example.
- The hint covers both dispatch-time closed-schema errors and serde `unknown field` errors in typed input/predicate parsing, including nested verify-state predicates.
- Existing run_steps role/name guidance remains intact.

### `get_window_state` output

- Compact tree output now appends the exact token rule and one copyable click using the real pid, window id, and a real row number, for example:
  `element_token for row [N] = s00000004:N; example: click({"pid":23716,"window_id":197208,"element_index":13})`
- The line is emitted for markdown and diff-rendered tree output when rows exist. `full_output:true` still bypasses this compact-output shaping.

### Docs

Updated `Skills/cua-driver/SKILL.md`, `WORKFLOW.md`, `WINDOWS.md`, `MACOS.md`, `LINUX.md`, and `libs/cua-driver/rust/CHANGELOG.md`. Windows docs explain integer targeting, the re-read retirement invariant, and stale-element troubleshooting.

## Verification

Exact commands run from `libs/cua-driver/rust` unless noted:

- `cargo fmt -p cua-driver-core -p platform-windows -p platform-linux -p cua-driver-contract -p cua-driver` — exit 0. Earlier in the same final formatting pass `platform-macos` was also formatted successfully.
- `cargo test -p cua-driver-core --locked --lib -- --test-threads=1` — **1430 passed, 0 failed, 2 ignored** in 71.95s.
- `cargo test -p cua-driver-contract --locked --lib` — **80 passed, 0 failed, 0 ignored**.
- `cargo test -p cua-driver --locked --test protocol_element_token_test` — **2 passed, 0 failed**. The test did not silently skip: it used the built driver binary.
- `cargo check -p platform-linux --locked` — exit 0.
- `cargo check -p platform-macos --locked` — exit 0.
- `cargo build --release -p cua-driver --locked` — exit 0, final release rebuild completed in 4m36s after the final source edit.
- `git diff --check` — exit 0 (only line-ending warnings).

- `cargo test -p platform-windows --locked --lib` — **349 passed, 0 failed, 9 ignored** in 10.32s.

### Focused tests

Focused coverage included:

- `snapshot_store` element-index resolution, missing/out-of-range refusal, stale refusal with `next_call`, and conflict/type validation;
- `tool` unknown-argument closest-form/example test;
- `tool_args` nested unknown-predicate hint test;
- `window_state_view` output/diff tests;
- `batch_tools::tests::element_index_steps_pass_validation_and_reach_the_action` — 1 passed.

### Full-core parallel-test caveat

A normal parallel run of `cargo test -p cua-driver-core --locked --lib` reported **1428 passed, 1 failed, 2 ignored**; the only failure was the pre-existing timing-sensitive `batch_tools::tests::pauses_between_steps_but_not_after_the_last`. The same test passed alone (**1 passed**) and the final serial full-core run passed all tests (**1430 passed, 0 failed, 2 ignored**). No batch production code was changed.

## Live Windows evidence

Script: `C:/Users/Work/Documents/antigravity/cua-work/w2-scratch/live_notepad_test.py`  
Evidence JSON: `C:/Users/Work/Documents/antigravity/cua-work/w2-scratch/live-notepad.log`

The test used the freshly built `target/release/cua-driver.exe`, a private daemon pipe `\\.\pipe\cua-driver-w2-0eaa1568`, and a self-launched Notepad file. Windows 11 Notepad attached the file to owning pid 23716; the test identified the unique self-launched window by title and used only window id 197208.

Observed sequence:

1. Initial read found `Add New Tab` as row `[9]`, role `Button`, token `s00000001:9`; tab count was 3.
2. `click` with `{"pid":23716,"window_id":197208,"element_index":9,"session":"w2-live-notepad"}` succeeded; the next read showed tab count 4. The add button had moved to row `[11]` in snapshot `s00000002`.
3. `click` with the corresponding exact `element_token` `s00000002:11` succeeded; the next read showed tab count 5. This establishes that the integer row and exact token invoked the same control in equivalent fresh reads.
4. After the newer read, reuse of `element_index:11` refused before action with:
   - `code: invalid_element_index`
   - `reason: stale_element_index`
   - `current_snapshot: s00000003`
   - `next_call: {"tool":"get_window_state","arguments":{"pid":23716,"session":"w2-live-notepad","window_id":197208}}`
5. A typo probe using `element_inde` refused with `invalid_arguments`, `did you mean element_index?`, and `minimal valid example: {"element_index":11,"pid":1,"window_id":2}`.
6. Text output of `get_window_state` contained the copyable line:
   `element_token for row [N] = s00000004:N; example: click({"pid":23716,"window_id":197208,"element_index":13})`
7. The test sent Ctrl+W three times to the self-launched Notepad window to close the original tab and the two tabs added by the test, then stopped its private daemon.

Live script result: **PASS**, tab counts `[3, 4, 5]`.

## Limitations and deliberate exclusions

- Typed portable SDK input structs in `cua-driver-contract/src/inputs.rs` were not expanded. This work changes the live tool wire schemas and shared runtime resolution; the portable typed contract remains a narrower stable subset. Only shared cursor/capability semantics were updated.
- `element_index` intentionally does not acquire the token's pid/window-carrying property. In practice callers should pass `pid` and `window_id`; resolution without `window_id` can only use the existing unambiguous single-read/single-window path.
- Re-reading a window retires earlier row numbers even if the tree appears unchanged. This is conservative by design because a bare integer cannot identify its snapshot.
- The copyable example line is compact-read output, not `full_output:true` output. It does not include a session field because `ViewContext` does not currently carry the public session label. In a persistent MCP session the example is directly valid; one-shot CLI users should use an explicit shared session across read and action.
- Linux and macOS crates compile-check on this Windows host, but their native behavior was not exercised here. No cross-platform desktop E2E matrix was run.
- No docker, VM, sandbox, push, pull request, or hosted CI operation was performed.
