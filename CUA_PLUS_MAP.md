# CUA+ code map — for workers W2–W5

Written by W0 against worktree `wt-build` @ commit `5328bc4` (branch `ws/build`), upstream
trycua/cua v0.68.0. Every path below is relative to `libs/cua-driver/rust/` unless absolute.
**Line numbers were verified by opening each file at this commit**; they will drift if you edit
above them — re-locate by function name when in doubt.

Crate layout (Cargo workspace at `libs/cua-driver/rust/Cargo.toml`):

| crate | role |
|---|---|
| `crates/cua-driver-core` | cross-platform engine: tool registry/dispatch seam, snapshot store, batch tools (`run_steps`), `verify_state`, delivery-mode contract, clipboard tools |
| `crates/cua-driver-contract` | wire types (`VerifyStateInput`, `ClipboardReadInput`, …), JSON schemas generated with schemars, tool contracts |
| `crates/platform-windows` | every Windows tool (`tools/`), UIA walker (`uia/`), input injection (`input/`) |
| `crates/cua-driver` | the binary: CLI, MCP server, `doctor` |
| `crates/cua-driver-uia` | the UIAccess worker binary + authorization policy lib (not the UIA client code — that lives in platform-windows) |

---

## (a) `element_token` resolution in `click` / `type_text` / `set_value` / `scroll`, and where tool arg schemas are defined

### The token itself

`crates/cua-driver-core/src/element_token.rs`:

- `token_for(snapshot_id, element_index)` (line 21) mints the wire form `"s0000002a:11"` —
  `format_snapshot_id` (line 17) is `s` + 8 lowercase hex digits, then `:` + decimal row.
- `parse_token` (line 25) splits it back; `parse_snapshot_handle` (line 30) enforces the 8-hex shape.
- `fill_pid_from_token(args, owner_for_token)` (line 178) — dispatch-time helper: if the call has no
  `pid` but has `element_token`, insert the pid the token's snapshot was minted for. A stale/unknown
  token is **refused** (`stale_element_token`) rather than treated as a missing pid
  (`stale_token_without_pid`, line 138).

### Where schemas are defined (this is where an `element_index` alias would go)

Two layers:

1. **Shared fragments** — `crates/cua-driver-core/src/tool_schema.rs`. `element_token_schema()`
   (line 96) is the canonical fragment: `{"type":"string","pattern":"^s[0-9a-f]{8}:[0-9]+$", …}`.
   `shared_schema_violations(tool_name, input_schema)` (line 260) is the consistency **gate** — every
   platform runs it in a test over its registry, and it fails CI when a shared param drifts
   structurally (type/enum/pattern; prose is ignored except `session` guidance). `required_canonical`
   (line 196) pins required-sets per tool (`click` → `[]`, `set_value` → `["value"]`, `scroll` →
   `["direction"]`); note element-addressed tools must **not** require `pid` (test at line 424).
   **Any new shared alias param (e.g. `element_index`) must be added to `shared_param_canonical`
   (line 176) or the gate will not police it — and if you add it to tools' `properties` without
   touching the gate it is simply ignored (line 186: unknown names return `None`).**
2. **Per-tool inline `json!` blocks** in each Windows tool's `def()`:
   - `crates/platform-windows/src/tools/click.rs` line 210 (`ClickTool::def`; `element_token` uses the
     shared fragment at line 215)
   - `crates/platform-windows/src/tools/type_text.rs` line ~70–86 — **warning**: type_text overrides
     the fragment inline (line 76) with a hand-written pattern+longer description, it does NOT call
     `element_token_schema()`
   - `crates/platform-windows/src/tools/set_value.rs` line 52, `scroll.rs` line 51,
     `hotkey.rs` line 75, `press_key.rs` line 56 — all use the shared fragment.
   All schemas use `"additionalProperties": false`, so an unknown arg like `element_index` is
   **rejected today at schema validation** — the alias must be added to each tool's schema (or
   stripped at dispatch) before it can reach any tool logic.

### The snapshot store and resolution

`crates/cua-driver-core/src/snapshot_store.rs` — `SnapshotStore<S: SnapshotPayload>` (line 507),
one per platform runtime, keyed by pid, per-session lanes (`Snapshot.session`, line 36):

- **publish**: Windows `get_window_state` publishes at
  `crates/platform-windows/src/tools/get_window_state.rs` line 652–663 —
  `state.snapshots.publish_for_session(pid, hwnd, payload, session, screenshot_scale)`
  (`publish_for_session` at snapshot_store.rs line 533). `_observation_only` reads skip publishing
  (line 652 `(!observation_only).then(...)`), so `verify_state` never retires the caller's tokens.
- **resolve**: `SnapshotStore::resolve(pid, args)` (line 967) is what every action tool calls.
  Windows call sites: click.rs line 368, type_text.rs line 149, set_value.rs line 73,
  scroll.rs line 130, hotkey.rs line 181, press_key.rs line 113, all shaped
  `self.state.snapshots.resolve(pid as i32, &args)` then `.into_parts(args.opt_u64("window_id"))`.
  Resolution logic:
  - full token → parse id, look up the snapshot in the pid's lane; missing → `stale_token_refusal`
    (line 182) which lists the **current** snapshots so the caller can recover;
  - **bare row number** (`element_token: "11"`, no `s…:` prefix) — ALREADY SUPPORTED at line
    1006–1013: `row_snapshot` (line 262) resolves it against the `reads` table, honestly only while
    the caller's single read is still current; `RowMiss` cases (Reread/Replaced/NotRead/Ambiguous,
    line 216–230) produce the `invalid_element_token` refusal in `row_refusal` (line 307);
  - window consistency check at line 1016 (`conflicting_element_target`);
  - `snapshot.payload.retain(element_index)` (line 1024) clones the element out;
    `out_of_range_refusal` at line 382.
- **pid fill at dispatch**: `PidOnlyWindowTargetGuard::invoke` in
  `crates/cua-driver-core/src/window_target.rs` line 196–203 calls `fill_pid_from_token` with the
  `TokenPidResolver` (line 79/132), so a token-only call reaches the tool with `pid` inserted.
  The guard then passes token/window-id calls straight through (line 207–215) and otherwise resolves
  pid-only calls to a window (`resolve_pid_window_target`, line 42; ambiguous → `ambiguous_window_target`).

### What a retained element IS on Windows

`crates/platform-windows/src/uia/snapshot.rs`:

- `UiaSnapshot { elements: Vec<RetainedElement> }` (line 135) implements `SnapshotPayload` (line 172);
  `retain(index)` (line 179) clones the entry (COM AddRef) or returns None for out-of-range/detached.
- `RetainedElement` (line 12) = raw COM pointer (`ptr: usize`) of either `IUIAutomationElement` or
  MSAA `IAccessible` (discriminated by `kind: SnapshotKind`, line 129), plus cached `center`, `rect`,
  `msaa_role`, `read_while_minimized`. `Clone` AddRefs, `Drop` Releases (lines 85–127) —
  `snapshot_uaf_repro.rs` (line 188) is the use-after-free regression test.
  `focus_element` (line 48) and `element_is_enabled`/`element_has_keyboard_focus` (lines 60/72)
  rehydrate the COM interface from the raw pointer with `mem::forget` games.
- The walker (`uia/mod.rs` `emit_cached_node`, line 843) indexes a node (assigns `element_index`)
  only when `detect_cached_actions` (line 1064) finds a pattern — Invoke/Toggle/SelectionItem/
  ExpandCollapse/Value/RangeValue/Text/Scroll — or it has content (then it's display-only, index
  `None`, goes to `observations`). Element rows are serialized by `build_element_entry`
  (get_window_state.rs line 145): `role` is the **raw UIA control-type name** (`control_type_name`),
  `label` collapses name→value→automationId→helpText, `value` only when non-empty (line 176).

**Bottom line for W2 (ergonomics / `element_index` alias):** the resolution machinery for bare row
numbers already exists inside `element_token` parsing (`SnapshotStore::resolve` line 1006–1013);
an `element_index` alias means (1) adding the param to each tool schema (or stripping/rewriting it
at the dispatch seam in `crates/cua-driver-core/src/tool.rs` before schema validation — find where
`additionalProperties` rejection happens), (2) teaching `shared_param_canonical` (tool_schema.rs
line 176) its shape, and (3) mapping it onto the same `row_snapshot` path — whose conservative
refusals (Reread/Replaced/NotRead) are the designed behavior you'd inherit. Note the reads table is
keyed `(session, pid, window_id)` and populated on publish — check `ReadRecord` at snapshot_store.rs
line 406–435 for exactly what counts as a "read".

---

## (b) `verify_state` evaluation path — and why `{selector:{role:"Document"}, value_equals:"<exact Notepad text>"}` can return `unknown` on Win11 Notepad

### The path

`crates/cua-driver-core/src/expectation.rs`:

- `VerifyStateTool::invoke` (line 267) parses `VerifyStateInput` (contract-generated schema),
  validates 1–8 predicates, `timeout_ms` ≤ 10000, then polls: `provider.observe(...)` every
  `STATE_POLL_INTERVAL` = 100 ms (line 31) until all predicates are `Satisfied` for
  `stable_samples` (default 2) **consecutive** samples, or the deadline hits.
  A satisfied-but-not-stable verdict is **demoted to `unknown`/`StabilityUnproven`** (line 339–346).
- `ToolObservationProvider::observe` (line 80) is the Windows-relevant provider: it invokes the
  platform's real `list_windows` then `get_window_state` tools directly (never re-entering the
  registry — one auth admission for the whole polling window, module doc line 4–8). Critically it
  passes `"_observation_only": true` (line 218) and merges `elements` + `observations` into the
  search domain (`observed_elements`, line 178; display-only rows get `display_only: true`).
  `element_source_trusted` is false when the read says `degraded: true` (line 152–155);
  `elements_complete` requires the walk complete AND observations present and untruncated
  (`observed_complete`, line 193).
- `evaluate_predicates` (line 421) → `evaluate_element` (line 532) is the core:
  1. invalid predicate → `unknown/InvalidPredicate` (line 536–559);
  2. window missing → `unknown/TargetMissing` (line 561);
  3. `!snapshot.element_source_trusted` → `unknown/UntrustedSource` (line 568–573);
  4. selector match: role normalized (`normalized_role` line 722 — strips non-alphanumerics,
     lowercases, drops `ax` prefix, aliases pushbutton→button), `label_contains` lowercase substring
     (`selector_matches` line 699);
  5. addressable rows win over display-only rows (partition at line 591–598);
  6. **zero matches**: if `!elements_complete` OR `contains_untrusted_region` → `unknown`
     (`ObservationUnavailable`/`UntrustedSource`, line 604–617), never `unsatisfied`;
  7. **web-area filter**: `trusted_matches` drops any match where `target_is_in_web_area`
     (line 632–643); empty after filtering → `unknown/UntrustedSource`;
  8. multi-match + a value/enabled/selected expectation → `unknown/MultiMatch` (line 644–654);
  9. the field comparison itself (line 663–691): `element.get("value")` — **if the row has no
     `value` key at all** → `unknown/UnsupportedPredicate` (line 677–683); mismatch → `unsatisfied`.

`target_is_in_web_area` (line 739) walks up to 32 ancestors via `parent_index` and returns true when
the element itself has `in_web_content` OR **any** element in the chain has a role whose lowercase
squashed form `contains("webarea")` **or `contains("document")`** or == "embedded" (line 757–767).

### The Windows publication side

`crates/platform-windows/src/tools/get_window_state.rs`:

- **`elements_complete` is force-false for observation reads**: line 647–648
  `structured["elements_complete"] = json!(tr.elements_complete && !observation_only)`.
  Since `verify_state` always passes `_observation_only`, on Windows **every** verify read reports
  `elements_complete: false`. The comment (line 644–646) says why: the structured rows omit
  non-actionable UIA nodes, so the projection can never honestly prove absence.
  → consequence: rule 6 above fires for ANY zero-match element predicate on Windows; you can never
  get `unsatisfied` from a missing element, only `unknown`.
- `degraded` is set for MSAA-fallback reads or empty trees (line 725–744) → rule 3 fires.
- `in_web_content` propagation in the walker: `uia/mod.rs` `walk_cached_bounded` line 681 —
  children of a `Document` control are walked with `in_web_content = true` (the Document node itself
  keeps whatever its own parent chain had, so usually false).
- The `value` published in a row comes **only** from `UIA_ValueValuePropertyId` (the ValuePattern
  `Value` property, cached): `read_cached_bstr_value` in `uia/mod.rs` line 990, cached in the
  `CacheRequest` at line 716. TextPattern content is NOT published as `value`. Empty/whitespace
  values are dropped (line 1002). Values of password fields are redacted (`redact_password_value`
  line 957).
- A Document control practically always exposes TextPattern → action `"text"` (`detect_cached_actions`
  line 1092) → `is_actionable` → the row lands in `elements` with an `element_index`, role `"Document"`.

### Why the Notepad Document predicate returns `unknown` — the mechanisms, in firing order

Win11 Notepad's editor is a UIA `Document` control, so `{role:"Document"}` matches it (role
normalization keeps "document"). Then, independent reasons, any one sufficient:

1. **`unknown/UntrustedSource` — the primary killer.** `target_is_in_web_area` (expectation.rs line
   757–767) treats *any* element whose role contains "document" as a web area — the heuristic exists
   to distrust browser DOM content, but it makes no browser/Notepad distinction. The matched Document
   row is filtered out of `trusted_matches` (line 632–636); with nothing left, line 637–643 returns
   `unknown` + `UntrustedSource`. Even before that, for the zero-match shape, `contains_untrusted_region`
   (line 600) is true on almost any Notepad snapshot because the Document's *children* carry
   `in_web_content: true` from the walker.
2. **`unknown/UnsupportedPredicate` — if the row has no `value` key.** `value` exists only when the
   control's ValuePattern reports a non-empty string. A Document holding a large text may expose its
   content only through TextPattern (which this driver never publishes as `value`) or an empty Value;
   the row then lacks `value` entirely and line 677–683 returns `unknown`. (When Value IS exposed but
   differs — e.g. trailing newline, or the provider truncates — you get `unsatisfied` instead, which
   is at least a usable signal.)
3. **`unknown/MultiMatch`** — more than one Document row in the window (multiple editors/panes) with
   a `value_equals` present (line 644).
4. **`unknown/ObservationUnavailable` on the zero-match path** — because `elements_complete` is
   force-false for `_observation_only` reads (get_window_state.rs line 648), a Notepad where the
   selector matches nothing can never prove absence.
5. **`unknown/UntrustedSource` up front** — if the read was MSAA-fallback or otherwise `degraded`
   (line 568), or the window itself wasn't listed (`TargetMissing`, line 561).

**Bottom line for W3 (verify_state):** the fix isn't in the Windows walker alone — the evaluator's
`target_is_in_web_area` role heuristic (expectation.rs line 739) conflates "browser web document"
with "any Document control". Realistic directions: only treat as web area when the root process is a
browser/the node is genuinely renderer-owned (`in_web_content` flag, which the Windows walker already
computes per-node), and/or special-case a Document whose ancestors contain no web content. Separately,
consider surfacing TextPattern text as `value` (or a `text` field) for Document controls so
`value_equals` has something to compare — and decide what an equality on a multi-KB value should mean.

---

## (c) Windows `hotkey` / `press_key` delivery — the AcceleratorKey error, and `delivery_mode:"foreground"`

### hotkey routing (`crates/platform-windows/src/tools/hotkey.rs`, `HotkeyTool::invoke` line 86)

1. `scope:"desktop"` + no pid → `send_key_synthesized` on the foreground window (line 123–138).
2. Parse `keys` (array, modifiers first + one non-modifier, line 142–175); legacy `key`+`modifiers`
   shape still accepted.
3. `snapshots.resolve` (line 181) → `(elem_idx, hwnd_opt, admitted)`; HWND from `window_id`/token or
   first window of pid (line 189–211).
4. px form (`x,y` without token): `focus_by_pixel` first (line 235).
5. **XAML branch** (line 266): `crate::input::is_xaml_host_hwnd(hwnd)` — true when the window class is
   one of `XAML_HOST_CLASSES` (`keyboard.rs` line 55: `ApplicationFrameWindow`,
   `WinUIDesktopWin32WindowClass`, `Windows.UI.Core.CoreWindow`,
   `Microsoft.UI.Content.DesktopChildSiteBridge`) or the exe is in `XAML_HOST_EXES` (line 62) —
   routes to `try_invoke_accelerator_in_window(hwnd, "ctrl+s")` in
   `crates/platform-windows/src/uia/windows_enum.rs` line 542. That helper does a **full
   `FindAll(TreeScope_Subtree)`** (line 580) with a deadline (`run_uia_with_deadline_cancelable`,
   line 544), matching first the UIA `AcceleratorKey` property (line 598) and falling back to a
   `(Ctrl+X)`-style hint inside the element's **Name** (`extract_shortcut_from_name`, defined line
   795, called at line 609),
   canonicalized by `canonical_accelerator` (line 683), then fires Invoke→Toggle pattern fallback
   (`try_invoke_via_patterns`, line 640).
   **The error "could not find a UIA AcceleratorKey or `(Ctrl+X)`-style name hint … PostMessage
   WM_KEYDOWN/UP is ignored" is produced at hotkey.rs line 291–302** when the scan returns
   `(false, scanned)`. Its own text names the common cause: the action hides behind a closed menu —
   the element is not in the visible subtree, so the scan cannot see it. Note this branch returns
   early — a XAML host never falls through to PostMessage/SendInput, and `delivery_mode` does not
   change the XAML routing at all (only the px-focus inside it).
6. **Non-XAML routing** (line 308–392): compute `EventKind::KeyCombo` (has modifiers) or `Keystroke`;
   if `delivery.is_background()` and `would_be_silently_dropped(hwnd, kind)` → return
   `background_unavailable_error` (line 346–355). `use_send_input = delivery == Foreground`
   (line 365): foreground → `send_key_synthesized_after_focus` (focus callback runs UIA SetFocus on
   the cached element only AFTER the exact foreground is confirmed), background → `post_key`.

### The drop matrix

`crates/platform-windows/src/input/delivery.rs` — `would_be_silently_dropped(hwnd, kind)` line 104:
Chromium (all event kinds, line 106–115), embedded-WebView2 hosts (move/scroll/combos, 116–121),
WPF (`HwndWrapper` class; clicks/moves always, keys when not foreground, line 122–133/175–178),
Tk (`TkTopLevel`; clicks+keys+text, 134–140/180–185), GTK (`gdkWindow`/`gdkSurface`; clicks, 150–158),
VCL/LibreOffice (`SAL*` classes; keystrokes+combos, 159–171). WinUI3 deliberately NOT flagged
(line 141–149 comment). `background_unavailable_error` (line 299) builds the structured refusal via
`cua_driver_core::delivery::background_unavailable_result` with `target_class` + `event_kind` and the
foreground-retry suggestion; `background_injection_error` (line 341) variants carry
`background_occluded`/`background_uipi_blocked` codes.

### The delivery machinery

`crates/platform-windows/src/input/keyboard.rs`:

- `post_key(hwnd, key, modifiers)` (line 449): pure `PostMessageW` — modifiers down, key down/up,
  modifiers up (reverse), using `WM_SYSKEYDOWN/UP` when Alt is involved; retargets to the focused
  child HWND (`focused_descendant`, defined line 172, used at line 458) so editor controls in child
  windows actually receive it.
  Modifier state is encoded in the messages, NOT in system `GetKeyState` — that's the root cause of
  the TranslateAccelerator miss the hotkey description warns about.
- `send_key_synthesized` (line 545) / `send_key_synthesized_after_focus` (line 556): builds the
  `INPUT` array (scancode + EXTENDEDKEY flags) and runs it inside `with_confirmed_foreground`
  (line 842): force-foreground the target (`force_foreground_assisted`), **verify** the exact HWND
  really became foreground within 500 ms (else `foreground_unavailable` and NOTHING is sent),
  run the caller's focus callback, attach input queues (`InputQueueAttachment::attach` —
  `AttachThreadInput`), `SendInput`, then wait for the target thread to drain the input (up to 2 s;
  failure → `input_delivery_stalled`), restore the previous foreground. This is the machinery
  `delivery_mode:"foreground"` buys.
- `DeliveryMode` itself is cross-platform: `crates/cua-driver-core/src/delivery.rs` line 31 —
  three-way enum: `BackgroundPreferred` (default/omitted/garbage/`"auto"`), `BackgroundStrict`
  (explicit `"background"` — never escalates, `allows_escalation` line 67), `Foreground`
  (only exact case-insensitive `"foreground"`). `parse`/`from_args` lines 43/52. Windows tools read
  it with `DeliveryMode::from_args(&args)` and branch on `delivery == DeliveryMode::Foreground`.
  The operator env-var escape hatch `CUA_DRIVER_ALLOW_BRIEF_FOREGROUND` is defined in the same file
  (`BRIEF_FOREGROUND_ENV`, line 74) but today only macOS drag uses it.
- `press_key` (`tools/press_key.rs`, invoke line 67) has the same skeleton minus the XAML
  accelerator branch: scope:desktop → `send_key_synthesized` on the foreground window (line 88);
  `would_be_silently_dropped` guard at line 193; element_token path focuses the cached element in
  background (line 262); foreground → `send_key_synthesized_after_focus` (line 293–303), else
  `post_key` (line 325).

**Bottom line for W4 (keyboard):** the "AcceleratorKey not found" failure is a *scan-visibility*
problem, not a matching problem: the subtree scan (windows_enum.rs line 580) only sees what UIA
currently exposes; closed-menu items (Notepad Save etc.) aren't instantiated. Options: open the menu
first (menu walking exists — `uia/windows_enum.rs` and `tools/invoke_menu.rs`), add a foreground
fallback for XAML (currently the XAML branch ignores delivery_mode entirely — note press_key doesn't
even have the branch), or do a targeted menu-item invoke. The `SendInput` confirmation machinery is
solid and shared; reuse `with_confirmed_foreground` rather than reinventing it.

---

## (d) "Sent, effect not verified" — where action results get their effect, and how `run_steps` `observe` computes changes

### Effect reporting

`crates/cua-driver-core/src/action_record.rs`:

- `ActionEffect` enum (line 12): Confirmed/Partial/Unverifiable/SuspectedNoop/Refused.
- `effect_from_value_readback(confirmed, changed, readback_available)` (line 23): the canonical
  classifier — confirmed+readable → Confirmed; changed or unreadable → Unverifiable; readable but
  unchanged → SuspectedNoop.
- `ActionExecutionRecord` (line 263): the internal truth. Windows tools either build one explicitly
  (click.rs line 128 `.with_action_record(record)`) or — most legacy paths — let the dispatch seam
  derive one with `ActionExecutionRecord::from_legacy(tool_name, args, structured)` (line 490),
  which reads the legacy structured fields: `effect`, `path`/`route` → transport, `delivered_chars`,
  `verify` → evidence, `escalation.recommended` → escalation kind (`foreground`/`px`/`page`/`session`).
  Look at how the Windows tools emit `"verified": false, "effect": "unverifiable"` inline in their
  json! structured payloads (e.g. click.rs lines 147/357/609/770) — those become the effect.
- `public_result()` (line 359) projects the internal record onto the closed wire contract
  `cua_driver_contract::ActionResult` (effect, route, delivery.mode+delivered_count, evidence,
  escalation target+reason).

The dispatch seam — `crates/cua-driver-core/src/tool.rs`:

- After the tool runs, `invoke_with_context` backfills `result.action_record` from legacy when the
  tool didn't attach one (line 2762–2777) and calls `publish_action_result` for action tools
  (line 2816). `is_action_tool` gates which tools this applies to.
- `publish_action_result` (line 3838) validates and serializes the public projection into
  `structured_content`, copies the producer text into `summary` (line 3852–3858), and calls
  **`lead_text_with_effect` (line 3876)**: when the effect is not Confirmed it rewrites the producer's
  leading `✅` glyph into words — `Unverifiable` → **"Sent, effect not verified:"** (line 3879),
  `SuspectedNoop` → "Sent, but probably had no effect:", `Partial` → "Partly done:", `Refused` →
  "Refused:". So the string appears exactly when a tool's record says Unverifiable — i.e. almost
  every PostMessage/UIA-invoke action that has no independent readback.
  (Why: #4723 — a text-only client reads ✅ as confirmed.)
- type_text's element path is the exception that CAN reach Confirmed: it writes via UIA ValuePattern
  and reads the element back (type_text.rs schema line 76 describes the contract; degraded readback
  → Unverifiable with no escalation).

### `run_steps` observe

`crates/cua-driver-core/src/batch_tools.rs` (the `run_steps` implementation; tool def with schema
around line 160–280; `observe` arg documented at line 276):

- The batch executor (`execute`, loop around line 660–730) runs steps in order with `delay_ms`
  between them, stopping at first failure; each step goes through `run_step` with the shared
  `Locator` (line 622). `MAX_BATCH_MS` is the batch time budget. `StepPacing::Batched` skips the
  cursor glide / full report for non-final steps (line 687–692).
- **observe is just one `get_window_state` call at the end** (line 734–801), also after a failure.
  Defaults filled at line 752–758: `max_elements` = `DEFAULT_OBSERVE_MAX_ELEMENTS` (batch_tools.rs
  line 55, aliasing `window_state_view::DEFAULT_MAX_ELEMENTS` = 250 at line 35 there)
  and `since` = `window_state_view::SINCE_LATEST` ("latest"). `fill_observed_window` (line 1218)
  defaults pid/window_id from the last window the batch acted on. A failure that names a recovery
  window redirects the observation there (`Recovery::after`, line 736–750). The response summary
  line comes from `observation_summary` (line 1234): `since_status` "diff" → "N added, N changed, N
  removed"; "no_change"; otherwise "full read…".
- The diff itself is **not** in batch_tools — it's the generic `since` machinery in
  `crates/cua-driver-core/src/window_state_view.rs`, applied inside every get_window_state backend
  (`apply`, line 303):
  - every read's markdown is remembered per (pid, window_id, view-key) in a global TTL store
    (`remember` line 739, `StoredSnapshot` line 725, `STORE_TTL` 15 min at line 42);
    `since:"latest"` resolves to the most recent *other* read of the same view
    (`latest_snapshot` line 586);
  - `resolve_since` (line 908) falls back to a full read with `since_status` ∈
    unknown_snapshot/other_window/view_changed/no_baseline/diff_too_large/too_much_changed when the
    baseline is unusable (fallback texts line 601);
  - `diff_markdown` (line 1027) parses `- [N] Role "label" …` rows (`parse_rows` line 972) and runs
    a line diff (`diff_ops` line 1100); insert/delete hunks are re-paired by `identity_of` (line 998 —
    indent|role|id-or-label) so a delete+insert of the same identity becomes a `~` changed row;
    index moves of unchanged rows become the `reindexed:` line. `DiffReport` at line 960;
    rendered by `render` (line 1180) with `+`/`~`/`-` rows. When the diff would be bigger than
    `DIFF_MAX_PERCENT_OF_FULL` (60%, line 47) of the full tree, it's abandoned as "too_much_changed"
    (line 934); oversized trees give up as "diff_too_large" (`DIFF_CELL_LIMIT` = 6M row-pairs,
    line 44);
  - a diff read keeps only added/changed rows in structured `elements` (`retain_elements` line 671)
    and sets `diff_counts` (line 415).
  - `ui_tree_revision` is recorded per read (`record` call at line 316) and can be passed back to
    actions as a stale check.

**Bottom line for W5 (observe):** `observe` = one trailing get_window_state + the generic since-diff.
Changes are *markdown row* diffs, identity-paired by indent|role|label/id — NOT element-identity
diffs: an element whose label text changes is "changed" only because its identity string survived,
and rows whose identity changes look like remove+add. `elements` in the diff response is filtered to
added+changed rows only (retain_elements), `observations` are dropped on diff reads. Known sharp
edges: `too_much_changed` silently degrades to a full read; the baseline is keyed on the exact
query/max_elements/max_depth triple (the "view"), so a batch that read the window with different
params never diffs against it; screenshot-only reads don't erase baselines (`remember` line 741–745).

---

## (e) `clipboard_read` text omission

- The wire input: `crates/cua-driver-contract/src/inputs.rs` line 1014 — `ClipboardReadInput` has
  `include_text: bool` with `#[serde(default)]` (line 1018–1019), so **omitted = false**. The schema
  is contract-generated (`SchemaMode::CanonicalRuntime`, desktop.rs line 109–113); description says
  clipboard content is privacy-sensitive and never retained in telemetry.
- The tool: `crates/cua-driver-core/src/clipboard.rs` `ClipboardReadTool::invoke` (line 73): reads
  `available_formats` always, but the text only when asked —
  `let text = if input.include_text { backend.read_text()? } else { None };` (line 81–85). Output
  `ClipboardReadOutput { types, text, privacy_sensitive: true, content_redacted_from_telemetry: true }`
  (line 95–101); the human text literally says "text omitted" when not requested (line 102–110).
  So an agent calling `clipboard_read({})` gets only the type list; it must pass
  `include_text: true` to receive the text. There is no redaction/preview mode — it's all or nothing.
- Windows backend: `crates/platform-windows/src/clipboard.rs` — thin `clipboard-rs` wrapper;
  `read_text` (line 51) checks `ContentFormat::Text` then `get_text()` (returns None when the
  clipboard has no text format); `WindowsClipboard::new` builds one `ClipboardContext` behind a
  Mutex. Note `available_formats` returns Windows format names, not MIME types.
- Both clipboard tools are registered cross-platform from `register_clipboard_tools`
  (clipboard.rs line 28) — the same binary shape on all platforms.

**Bottom line:** omission is deliberate privacy design (never in telemetry either), not a bug. If an
eval expects text from a bare `clipboard_read`, the fix belongs in the caller/eval (pass
`include_text: true`), or — if the product wants it — a deliberately-designed preview field
(length/first line), which is a privacy decision, not a drive-by.

---

## Build & test facts (W0 baseline, this machine)

- `cargo build --release -p cua-driver --locked` from `libs/cua-driver/rust`: **green, 5m39s** on
  this 32-thread machine (fat LTO + codegen-units=1 per workspace Cargo.toml profile). Output:
  `target/release/cua-driver.exe` (~33 MB). Spectre libs were the historical blocker
  (`msvc_spectre_libs` v0.1.3 build-script panic); now installed and probe-passing.
- `scripts/build-windows.ps1` (added by W0) checks toolchain/MSVC/Spectre and builds; keep it ASCII —
  PowerShell 5.1 mis-decodes UTF-8-no-BOM and its tokenizer treats the mis-decoded bytes as smart
  quotes.
- `cargo test --locked -p cua-driver-core -p cua-driver-contract -p cua-driver-uia`: contract 80+4
  pass; core 1426/1426 pass when not under load — `batch_tools::tests::pauses_between_steps_but_not_
  after_the_last` is a paused-clock timing test that **fails under heavy parallel compile load**
  (observed 1.32s vs 240ms bound while 285 crates were compiling; passes in 0.02s alone). Do not
  "fix" it; run tests after compilation is cached.
