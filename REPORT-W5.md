# W5 — optional action auto-observation

## Result

Implemented opt-in `observe:true` for the Windows actions `click`, `double_click`, `right_click`, `type_text`, `set_value`, `scroll`, `press_key`, and `hotkey` on branch `ws/observe`.

When the action succeeds, the driver now performs a bounded tree-only read immediately before and after the action (250 elements per read, no screenshot, 120 ms post-action settle), compares those reads with the existing markdown-row diff machinery, and returns a compact typed `observe` object:

```json
{
  "effect": "changed",
  "diff": "3 added, 3 changed, 1 removed\n+ [19] TabItem \"Untitled. Unmodified.\"",
  "added": 3,
  "changed": 3,
  "removed": 1,
  "diff_truncated": false,
  "partial": false
}
```

The diff is capped at 1600 UTF-8 bytes and individual rows at 160 bytes. It is never the full tree. `observe.effect` is deliberately nested and separate from the existing top-level action `effect`: the top-level field still means delivery/readback confirmation (`confirmed`, `unverifiable`, `partial`, ...), while the nested field means only the visible before/after tree comparison (`changed`, `unchanged`, `unknown`). `unknown` is never presented as success or confirmation.

## Implementation notes

- Added a Windows `ObservedActionTool` decorator inside the existing pid/window guards, so pid-only calls are observed against the guard-resolved `window_id` and token-only calls resolve through the snapshot store.
- The internal reads call the existing `GetWindowStateTool` with `_observation_only:true`, `include_screenshot:false`, and `max_elements:250`. They publish no snapshot or capture id and therefore do not retire `element_token` or `element_index` targets.
- Added `compact_action_diff` in `cua-driver-core`; it reuses the same row parser, pairing, and LCS implementation as `since` diffs, with only a smaller renderer.
- Added typed additive contract fields `ActionResult.observe`, `ActionObservation`, and `ActionObservationEffect`, and carried the typed object through the public action projection. The closed output schema now includes `observe` as an optional field. The generated client contract advanced from `0.10.0` to `0.11.0`, and the Python and TypeScript UniFFI bindings were regenerated so SDK callers see the typed observation object.
- Authorization composition: any of the eight desktop input actions with `observe:true` now also requires the existing `private_observation` adapter. Argument scalar coercion happens before adapter selection, so a schema-coerced true boolean is covered.
- A missing exact target window, failed/empty/degraded observation, or oversize diff maps to `unknown`. An unchanged partial tree also maps to `unknown`; a visible difference in a partial tree maps to `changed` with `partial:true`.
- `observe:false` and omitted `observe` return through the decorator before any observation work; a unit test compares the serialized result byte-for-byte with the inner action result.
- No behavior was added on macOS or Linux. Their schemas and outputs are unchanged.

## Documentation

Updated:

- `libs/cua-driver/rust/Skills/cua-driver/WINDOWS.md` — detailed `observe:true` contract, output example, partial/unknown semantics, invalidation behavior, and when to use `verify_state` or a full read instead.
- `libs/cua-driver/rust/Skills/cua-driver/WORKFLOW.md` — action-facts table row for `observe`.
- `libs/cua-driver/rust/Skills/cua-driver/SKILL.md` — efficient-loop action row.
- `libs/cua-driver/rust/CHANGELOG.md` — Unreleased feature entry.

## Focused tests

The focused tests cover classification, capped rendering, public contract projection, authorization composition, and byte-identical opt-out behavior:

- `window_state_view::tests::compact_action_diff_reports_counts_and_rows_without_the_tree`
- `window_state_view::tests::compact_action_diff_stays_under_the_byte_cap_on_large_trees`
- `tool::runtime_isolation_tests::typed_action_observation_survives_the_public_projection`
- `authorization::tests::observe_true_composes_private_observation_with_desktop_input`
- `tools::observe::tests::classification_distinguishes_changed_unchanged_and_unknown`
- `tools::observe::tests::a_partial_read_still_reports_a_visible_change_as_partial`
- `tools::observe::tests::observe_false_and_absent_are_byte_identical_to_the_inner_result`
- `tools::observe::tests::every_wrapped_action_advertises_and_describes_observe`

## Generated-contract evidence

The generated client contract and both generated UniFFI binding sets were refreshed and checked:

```sh
export PATH="$USERPROFILE/.cargo/bin:$PATH"
cd "C:/Users/Work/Documents/antigravity/cua-work/wt-observe/libs/cua-driver/rust"
cargo run --locked -p cua-driver-contract --bin cua-contract-gen -- all
cargo run --locked -p cua-driver-contract --bin cua-contract-gen -- all --check
cd "C:/Users/Work/Documents/antigravity/cua-work/wt-observe/libs/cua-driver/typescript"
node ../scripts/generate-uniffi-bindings.mjs
node ../scripts/generate-uniffi-bindings.mjs --check
```

Final outputs: `generated .../contract/manifest.json`, `checked .../contract/manifest.json`, `Generated UniFFI bindings.`, and `UniFFI bindings are up to date.`

## Full test and build evidence

Final counts on the candidate tree:

- `cargo test --locked -p cua-driver-contract`: **80 passed, 0 failed** in the library suite and **4 passed, 0 failed** in the integration suite.
- `cargo test --locked -p cua-driver-core --lib -- --test-threads=1`: **1438 passed, 0 failed, 2 ignored**.
- `cargo test --locked -p platform-windows`: **355 passed, 0 failed, 9 ignored**.
- `cargo test --locked -p cua-driver-core --test contract_parity`: **1 passed, 0 failed**.
- `cargo test --locked -p cua-driver --test schema_consistency_test`: **4 passed, 0 failed**.
- `npm run typecheck` in `libs/cua-driver/typescript`: exit 0.
- `python -m py_compile python/src/cua_driver/_native_contract.py`: exit 0.

Exact commands:

```sh
export PATH="$USERPROFILE/.cargo/bin:$PATH"
cd "C:/Users/Work/Documents/antigravity/cua-work/wt-observe/libs/cua-driver/rust"
cargo test --locked -p cua-driver-contract
cargo test --locked -p cua-driver-core --lib -- --test-threads=1
cargo test --locked -p platform-windows
cargo test --locked -p cua-driver-core --test contract_parity
cargo test --locked -p cua-driver --test schema_consistency_test
cd "C:/Users/Work/Documents/antigravity/cua-work/wt-observe/libs/cua-driver/typescript"
npm run typecheck
"C:/Program Files/Python313/python.exe" -m py_compile "C:/Users/Work/Documents/antigravity/cua-work/wt-observe/libs/cua-driver/python/src/cua_driver/_native_contract.py"
```

Logs: `/d/tmp/cua-w5-final-tests.log`, `/d/tmp/cua-w5-core-final-serial.log`, `/d/tmp/cua-w5-contract-gates.log`, `/d/tmp/cua-w5-ts-typecheck.log`, and `/d/tmp/cua-w5-pycompile.log`.

One first parallel full-core run reported the unrelated timing-sensitive `batch_tools::tests::pauses_between_steps_but_not_after_the_last` as failed after measuring 2.688 s under test load. The exact isolated test passed (`1 passed; 0 failed`; `/d/tmp/cua-w5-flaky-single.log`), and the complete serial core suite then passed with the count above. The test is in batch-step pacing code untouched by this change.

Release build:

`cargo build --release -p cua-driver --locked` passed: `Finished release profile [optimized] target(s) in 4m 48s` (`/d/tmp/cua-w5-release-build-final.log`).

Exact command:

```sh
export PATH="$USERPROFILE/.cargo/bin:$PATH"
cd "C:/Users/Work/Documents/antigravity/cua-work/wt-observe/libs/cua-driver/rust"
cargo build --release -p cua-driver --locked
```

Formatting used the pinned rustfmt directly because the repository guidance warns that workspace `cargo fmt` can hit Windows command-line length limits:

```sh
"$USERPROFILE/.cargo/bin/rustfmt.exe" --edition 2021 <changed Rust files>
```

## Live Windows evidence

Script: `C:/Users/Work/Documents/antigravity/cua-work/w5-scratch/live_observe_notepad.py`
Evidence log: `C:/Users/Work/Documents/antigravity/cua-work/w5-scratch/live-notepad-observe.log`
Run log: `/d/tmp/cua-w5-live-run5.log`

The test used only a self-launched Win11 Notepad document (`w5-notepad-365e2ff1.txt`) and a private daemon pipe. It did not act on pre-existing windows. It closed only the two self-owned tabs it created/used.

Evidence from the passing run:

- Clicking the “Add New Tab” element with `observe:true` returned `observe.effect:"changed"` with this diff:

```text
3 added, 3 changed, 1 removed
+ Window "Untitled - Notepad"
+ [19] TabItem "Untitled. Unmodified." [actions=[select]]
+ [20] Text "Untitled" [actions=[text]]
~ [0] Document "Text editor" [value="" actions=[set_value,text,scroll]]
~ [39] Text "0 characters" [id=ContentTextBlock actions=[text]]
~ [44] TitleBar [value="Untitled - Notepad" actions=[set_value]]
- Window "w5-notepad-365e2ff1.txt - Notepad"
```

- Clicking the editor element with `observe:true` returned:

```json
{"effect":"unchanged","diff":"no structural change","added":0,"changed":0,"removed":0,"diff_truncated":false,"partial":false}
```

The first live run also demonstrated that the internal observation reads do not retire the `element_index` used by the first click: the click was accepted and executed after its pre-action observation. A later integer-row refusal in the test script was the documented W2 behavior after the script itself had read the same window twice, not invalidation by observation; the final script used the exact `element_token` for the second click and passed.

## Limits and notes

- Observation is best-effort visible evidence, not proof of intent. Concurrent user/application changes between the pre-read, input, and post-read are part of the diff.
- Desktop-coordinate actions with no unique target window produce `unknown` (`target_unresolved`).
- Early live harness attempts failed before any product GUI action because the hand-written pipe string had one leading backslash rather than the required two, and because an inherited `--multiInst` launch argument made Notepad open a file-not-found dialog; no product code was changed for either harness issue.
- Clippy was not run because clippy is not installed for the pinned toolchain.
