// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cua AI, Inc.

//! Optional before/after window observation for Windows input actions.
//!
//! The reads deliberately go through the same `get_window_state` implementation,
//! but in its internal observation-only form: tree-only, bounded, unpublished,
//! and without a capture id. They therefore never retire the element token the
//! action is about to use. Authorization is not bypassed: dispatch composes the
//! private-observation adapter into any action call carrying `observe:true`.

use async_trait::async_trait;
use cua_driver_core::{
    protocol::{Content, ToolResult},
    tool::{ProtectedResourceOwnership, Tool, ToolDef},
};
use serde_json::{json, Value};
use std::sync::Arc;

use super::{get_window_state::GetWindowStateTool, impl_::ToolState};

/// Node budget for each side of the comparison. This matches the compact
/// model-facing default of `get_window_state` and avoids the screenshot cost.
pub(crate) const OBSERVE_MAX_ELEMENTS: usize = 250;
/// Let synchronous UIA effects publish before the post-action read.
const POST_ACTION_SETTLE: std::time::Duration = std::time::Duration::from_millis(120);
/// Each side uses the normal walk timeout default explicitly, so a provider
/// cannot inherit a larger first-snapshot grace from a platform heuristic.
const OBSERVE_TIMEOUT_MS: u64 = cua_driver_core::tool_schema::TIMEOUT_MS_DEFAULT;

/// Input schema fragment for the opt-in flag.
pub(crate) fn schema() -> Value {
    json!({
        "type": "boolean",
        "default": false,
        "description": format!(
            "Default false. Set true to compare a bounded tree-only read of the target window before and after the action (max {OBSERVE_MAX_ELEMENTS} elements per read, no screenshot, no published snapshot, about 120 ms settle time). The result gains `observe`: `effect` changed/unchanged/unknown, counts, and a structural diff capped at {} bytes. `unknown` means the comparison could not establish the tree state; it is never success.",
            cua_driver_core::window_state_view::ACTION_DIFF_MAX_BYTES
        )
    })
}

pub(crate) fn requested(args: &Value) -> bool {
    args.get("observe").and_then(Value::as_bool) == Some(true)
}

/// Decorator for an input action. It is registered inside the window-target
/// guards, so pid-only calls have already been resolved to their concrete
/// `window_id`; token-only calls are resolved through the snapshot store.
pub(crate) struct ObservedActionTool<T> {
    inner: T,
    state: Arc<ToolState>,
    observed_def: std::sync::OnceLock<ToolDef>,
}

impl<T> ObservedActionTool<T> {
    pub(crate) fn new(inner: T, state: Arc<ToolState>) -> Self {
        Self {
            inner,
            state,
            observed_def: std::sync::OnceLock::new(),
        }
    }
}

#[async_trait]
impl<T: Tool> Tool for ObservedActionTool<T> {
    fn def(&self) -> &ToolDef {
        self.observed_def.get_or_init(|| {
            let mut def = self.inner.def().clone();
            def.description.push_str(
                "\n\nPass `observe:true` to compare bounded tree-only reads before and after this action; the result carries a compact structural diff in `observe`.",
            );
            def
        })
    }

    fn has_independent_input_lane(&self, args: &Value) -> bool {
        self.inner.has_independent_input_lane(args)
    }

    async fn protected_resource_ownership(
        &self,
        adapter_id: &str,
        args: &Value,
    ) -> ProtectedResourceOwnership {
        self.inner
            .protected_resource_ownership(adapter_id, args)
            .await
    }

    async fn protected_resource_scope(
        &self,
        adapter_id: &str,
        args: &Value,
    ) -> Result<Option<Value>, cua_driver_core::tool::ProtectedResourceScopeError> {
        self.inner.protected_resource_scope(adapter_id, args).await
    }

    async fn validate_protected_resource_scope(
        &self,
        adapter_id: &str,
        args: &Value,
        approved_scope: &Value,
    ) -> Result<(), cua_driver_core::tool::ProtectedResourceScopeError> {
        self.inner
            .validate_protected_resource_scope(adapter_id, args, approved_scope)
            .await
    }

    async fn invoke(&self, args: Value) -> ToolResult {
        if !requested(&args) {
            return self.inner.invoke(args).await;
        }

        let target = self.observation_target(&args);
        let before = match target {
            Some((pid, window_id)) => capture_tree(&self.state, pid, window_id).await,
            None => Err("target_unresolved".to_owned()),
        };
        let mut result = self.inner.invoke(args).await;
        // A refusal or transport error is not an action to observe. Leave its
        // output untouched; the pre-read was only a cost of opting in.
        if result.is_error == Some(true) {
            return result;
        }

        tokio::time::sleep(POST_ACTION_SETTLE).await;
        let after = match target {
            Some((pid, window_id)) => capture_tree(&self.state, pid, window_id).await,
            None => Err("target_unresolved".to_owned()),
        };
        let observation = classify(before, after);
        attach(&mut result, &observation);
        result
    }
}

impl<T> ObservedActionTool<T> {
    fn observation_target(&self, args: &Value) -> Option<(u32, u64)> {
        if let Some((pid, window_id)) = self.state.snapshots.window_for_token(args) {
            return u32::try_from(pid).ok().map(|pid| (pid, window_id));
        }
        let pid = args.get("pid").and_then(Value::as_u64)?;
        let window_id = args.get("window_id").and_then(Value::as_u64)?;
        Some((u32::try_from(pid).ok()?, window_id))
    }
}

#[derive(Clone, Debug)]
struct TreeRead {
    markdown: String,
    partial: bool,
}

async fn capture_tree(
    state: &Arc<ToolState>,
    pid: u32,
    window_id: u64,
) -> Result<TreeRead, String> {
    let reader = GetWindowStateTool {
        state: state.clone(),
    };
    let result = reader
        .invoke(json!({
            "pid": pid,
            "window_id": window_id,
            "include_screenshot": false,
            "max_elements": OBSERVE_MAX_ELEMENTS,
            "timeout_ms": OBSERVE_TIMEOUT_MS,
            "_observation_only": true,
        }))
        .await;
    if result.is_error == Some(true) {
        return Err(first_text(&result)
            .unwrap_or("observation_failed")
            .to_owned());
    }
    let Some(structured) = result.structured_content.as_ref() else {
        return Err("observation_missing".to_owned());
    };
    let markdown = structured
        .get("tree_markdown")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if markdown.trim().is_empty() {
        return Err("empty_observation".to_owned());
    }
    let partial = structured.get("truncated").and_then(Value::as_bool) == Some(true)
        || structured.get("degraded").and_then(Value::as_bool) == Some(true);
    Ok(TreeRead { markdown, partial })
}

fn first_text(result: &ToolResult) -> Option<&str> {
    result.content.iter().find_map(|content| match content {
        Content::Text { text, .. } if !text.trim().is_empty() => Some(text.as_str()),
        _ => None,
    })
}

fn unknown(reason: &str, partial: bool) -> cua_driver_contract::ActionObservation {
    observation(
        cua_driver_contract::ActionObservationEffect::Unknown,
        cua_driver_core::window_state_view::CompactActionDiff {
            added: 0,
            changed: 0,
            removed: 0,
            text: String::new(),
            truncated: false,
        },
        partial,
        Some(reason.to_owned()),
    )
}

fn observation(
    effect: cua_driver_contract::ActionObservationEffect,
    diff: cua_driver_core::window_state_view::CompactActionDiff,
    partial: bool,
    reason: Option<String>,
) -> cua_driver_contract::ActionObservation {
    cua_driver_contract::ActionObservation {
        effect,
        diff: diff.text,
        added: diff.added as u32,
        changed: diff.changed as u32,
        removed: diff.removed as u32,
        diff_truncated: diff.truncated,
        partial,
        reason,
    }
}

fn classify(
    before: Result<TreeRead, String>,
    after: Result<TreeRead, String>,
) -> cua_driver_contract::ActionObservation {
    let partial = before.as_ref().map(|read| read.partial).unwrap_or(false)
        || after.as_ref().map(|read| read.partial).unwrap_or(false);
    let (before, after) = match (before, after) {
        (Ok(before), Ok(after)) => (before, after),
        (Err(reason), _) | (_, Err(reason)) => {
            let reason = if reason == "target_unresolved" {
                reason
            } else {
                "observation_failed".to_owned()
            };
            return unknown(&reason, partial);
        }
    };
    let diff = match cua_driver_core::window_state_view::compact_action_diff(
        &before.markdown,
        &after.markdown,
    ) {
        Ok(diff) => diff,
        Err(cua_driver_core::window_state_view::ActionDiffError::TooLarge) => {
            return unknown("diff_too_large", partial);
        }
    };
    if diff.added + diff.changed + diff.removed == 0 {
        if partial {
            // A bounded read cannot prove that nothing outside the walked
            // prefix changed. Never upgrade that ignorance to a no-op claim.
            unknown("partial_observation", true)
        } else {
            observation(
                cua_driver_contract::ActionObservationEffect::Unchanged,
                diff,
                false,
                None,
            )
        }
    } else {
        // A difference visible in the bounded prefix is real evidence of a
        // structural change, but `partial` stays visible so callers know the
        // comparison did not cover the whole window.
        observation(
            cua_driver_contract::ActionObservationEffect::Changed,
            diff,
            partial,
            None,
        )
    }
}

fn attach(result: &mut ToolResult, observation: &cua_driver_contract::ActionObservation) {
    let value = serde_json::to_value(observation).unwrap_or_else(|_| {
        json!({"effect":"unknown","diff":"","added":0,"changed":0,"removed":0,"diff_truncated":false,"partial":false,"reason":"observation_serialization_failed"})
    });
    match result.structured_content.as_mut() {
        Some(Value::Object(map)) => {
            map.insert("observe".into(), value);
        }
        _ => result.structured_content = Some(json!({ "observe": value })),
    }

    let effect = match observation.effect {
        cua_driver_contract::ActionObservationEffect::Changed => "changed",
        cua_driver_contract::ActionObservationEffect::Unchanged => "unchanged",
        cua_driver_contract::ActionObservationEffect::Unknown => "unknown",
    };
    let line = format!(
        "observe: {effect} ({} added, {} changed, {} removed{})",
        observation.added,
        observation.changed,
        observation.removed,
        observation
            .reason
            .as_ref()
            .map(|reason| format!(", {reason}"))
            .unwrap_or_default()
    );
    if let Some(text) = result.content.iter_mut().find_map(|content| match content {
        Content::Text { text, .. } => Some(text),
        _ => None,
    }) {
        text.push('\n');
        text.push_str(&line);
    } else {
        result.content.push(Content::text(line));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(markdown: &str, partial: bool) -> Result<TreeRead, String> {
        Ok(TreeRead {
            markdown: markdown.to_owned(),
            partial,
        })
    }

    const BEFORE: &str = "- [0] Window \"Doc\"\n  - [1] Button \"Save\"";
    const AFTER: &str = "- [0] Window \"Doc\"\n  - [1] Button \"Save\"\n  - [2] Tab \"Document 2\"";

    #[test]
    fn classification_distinguishes_changed_unchanged_and_unknown() {
        let changed = classify(read(BEFORE, false), read(AFTER, false));
        assert_eq!(
            changed.effect,
            cua_driver_contract::ActionObservationEffect::Changed
        );
        assert_eq!(changed.added, 1);
        assert!(changed.diff.contains("+ [2] Tab \"Document 2\""));

        let unchanged = classify(read(BEFORE, false), read(BEFORE, false));
        assert_eq!(
            unchanged.effect,
            cua_driver_contract::ActionObservationEffect::Unchanged
        );
        assert_eq!(unchanged.diff, "no structural change");

        let partial = classify(read(BEFORE, true), read(BEFORE, false));
        assert_eq!(
            partial.effect,
            cua_driver_contract::ActionObservationEffect::Unknown
        );
        assert_eq!(partial.reason.as_deref(), Some("partial_observation"));

        let failed = classify(Err("empty_observation".into()), read(AFTER, false));
        assert_eq!(
            failed.effect,
            cua_driver_contract::ActionObservationEffect::Unknown
        );
        assert_eq!(failed.reason.as_deref(), Some("observation_failed"));
    }

    #[test]
    fn a_partial_read_still_reports_a_visible_change_as_partial() {
        let observed = classify(read(BEFORE, true), read(AFTER, false));
        assert_eq!(
            observed.effect,
            cua_driver_contract::ActionObservationEffect::Changed
        );
        assert!(observed.partial);
        assert_eq!(observed.reason, None);
    }

    struct EchoTool;
    static ECHO_DEF: std::sync::OnceLock<ToolDef> = std::sync::OnceLock::new();

    #[async_trait]
    impl Tool for EchoTool {
        fn def(&self) -> &ToolDef {
            ECHO_DEF.get_or_init(|| ToolDef {
                name: "echo".into(),
                description: "test".into(),
                input_schema: json!({"type":"object"}),
                read_only: false,
                destructive: true,
                idempotent: false,
                open_world: true,
            })
        }

        async fn invoke(&self, _args: Value) -> ToolResult {
            ToolResult::text("sent").with_structured(json!({"path":"test","effect":"unverifiable"}))
        }
    }

    #[test]
    fn every_wrapped_action_advertises_and_describes_observe() {
        let state = ToolState::new(None);
        let tools: Vec<Box<dyn Tool>> = vec![
            Box::new(ObservedActionTool::new(
                crate::tools::click::ClickTool {
                    state: state.clone(),
                },
                state.clone(),
            )),
            Box::new(ObservedActionTool::new(
                crate::tools::double_click::DoubleClickTool {
                    state: state.clone(),
                },
                state.clone(),
            )),
            Box::new(ObservedActionTool::new(
                crate::tools::right_click::RightClickTool {
                    state: state.clone(),
                },
                state.clone(),
            )),
            Box::new(ObservedActionTool::new(
                crate::tools::type_text::TypeTextTool {
                    state: state.clone(),
                },
                state.clone(),
            )),
            Box::new(ObservedActionTool::new(
                crate::tools::set_value::SetValueTool {
                    state: state.clone(),
                },
                state.clone(),
            )),
            Box::new(ObservedActionTool::new(
                crate::tools::scroll::ScrollTool {
                    state: state.clone(),
                },
                state.clone(),
            )),
            Box::new(ObservedActionTool::new(
                crate::tools::press_key::PressKeyTool {
                    state: state.clone(),
                },
                state.clone(),
            )),
            Box::new(ObservedActionTool::new(
                crate::tools::hotkey::HotkeyTool {
                    state: state.clone(),
                },
                state.clone(),
            )),
        ];
        assert_eq!(tools.len(), 8);
        for tool in tools {
            let def = tool.def();
            assert_eq!(
                def.input_schema["properties"]["observe"]["type"], "boolean",
                "{}",
                def.name
            );
            assert!(
                def.description.contains("`observe:true`"),
                "{} description",
                def.name
            );
        }
    }

    #[tokio::test]
    async fn observe_false_and_absent_are_byte_identical_to_the_inner_result() {
        let state = ToolState::new(None);
        let tool = ObservedActionTool::new(EchoTool, state);
        let plain = tool.inner.invoke(json!({})).await;
        for args in [json!({}), json!({"observe": false})] {
            let wrapped = tool.invoke(args).await;
            assert_eq!(
                serde_json::to_vec(&wrapped).unwrap(),
                serde_json::to_vec(&plain).unwrap()
            );
        }
    }
}
