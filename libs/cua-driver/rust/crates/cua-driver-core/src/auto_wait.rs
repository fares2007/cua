// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cua AI, Inc.

//! Bounded pre-action readiness waiting.
//!
//! `auto_wait_ms` is deliberately opt-in. When an action fails before input
//! delivery for a transient readiness reason (disabled, hidden, occluded,
//! moving, or temporarily busy), dispatch may repeat the same pre-input attempt
//! for up to five seconds. Delivery-uncertain and delivered failures are never
//! retried here: repeating them could duplicate the user's effect.

use serde_json::{json, Map, Value};
use std::time::Duration;

pub const AUTO_WAIT_MS_ARG: &str = "auto_wait_ms";
pub const MAX_AUTO_WAIT_MS: u64 = 5_000;
pub const RETRY_INTERVAL: Duration = Duration::from_millis(120);

const TRANSIENT_PRE_INPUT_CODES: &[&str] = &[
    "element_not_visible",
    "element_bounds_unavailable",
    "element_disabled",
    "target_occluded",
    "background_occluded",
    "window_minimized",
    "lane_busy",
    "primary_target_busy",
    "input_busy",
    "target_focus_unconfirmed",
    "popup_keyboard_grab",
    "uia_activation_failed",
    "uia_scan_incomplete",
    "window_target_not_found",
];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AutoWait {
    pub budget_ms: u64,
}

pub fn accepts(tool: &str) -> bool {
    cua_driver_contract::is_desktop_action_result_tool(tool)
}

pub fn schema() -> Value {
    json!({
        "type": "integer",
        "minimum": 0,
        "maximum": MAX_AUTO_WAIT_MS,
        "description": "Opt-in bounded pre-action readiness wait in milliseconds. 0 or omitted keeps single-shot behavior. Positive values retry only failures proven to occur before input delivery while the target is hidden, disabled, occluded, or temporarily busy; delivery-uncertain or delivered failures are never replayed."
    })
}

pub fn from_args(tool: &str, args: &Value) -> Result<AutoWait, (String, Value)> {
    match args.get(AUTO_WAIT_MS_ARG) {
        None => Ok(AutoWait::default()),
        Some(Value::Number(number)) => {
            let Some(ms) = number.as_u64() else {
                let detail = format!("auto_wait_ms must be an integer from 0 through {MAX_AUTO_WAIT_MS}, got {number}");
                return Err((
                    format!("{tool}: {detail}"),
                    json!({"code":"invalid_arguments","tool":tool,"detail":detail}),
                ));
            };
            if ms > MAX_AUTO_WAIT_MS {
                let detail = format!("auto_wait_ms must be at most {MAX_AUTO_WAIT_MS}, got {ms}");
                return Err((
                    format!("{tool}: {detail}"),
                    json!({"code":"invalid_arguments","tool":tool,"detail":detail}),
                ));
            }
            Ok(AutoWait { budget_ms: ms })
        }
        Some(other) => {
            let detail = format!(
                "auto_wait_ms must be an integer from 0 through {MAX_AUTO_WAIT_MS}, got {other}"
            );
            Err((
                format!("{tool}: {detail}"),
                json!({"code":"invalid_arguments","tool":tool,"detail":detail}),
            ))
        }
    }
}

fn result_text(result: &crate::protocol::ToolResult) -> String {
    result
        .content
        .iter()
        .find_map(|part| match part {
            crate::protocol::Content::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .unwrap_or("")
        .to_owned()
}

/// Whether repeating this error cannot duplicate an effect and the same call
/// can plausibly succeed once the target settles. Stale tokens are excluded:
/// retrying the same snapshot-bound token cannot repair it.
pub fn should_retry(tool: &str, result: &crate::protocol::ToolResult) -> bool {
    if result.is_error != Some(true) {
        return false;
    }
    let Some(Value::Object(structured)) = result.structured_content.as_ref() else {
        return false;
    };
    let Some(code) = crate::error_disposition::error_code(structured) else {
        return false;
    };
    TRANSIENT_PRE_INPUT_CODES.contains(&code)
        && crate::error_disposition::infer_error_delivery(tool, structured, &result_text(result))
            == crate::error_disposition::DELIVERY_NOT_DELIVERED
}

/// Attach machine-readable wait accounting to an error result. Success uses
/// the closed ActionResult contract, so this diagnostic is error-only.
pub fn annotate_error(
    result: &mut crate::protocol::ToolResult,
    budget_ms: u64,
    attempts: u32,
    elapsed_ms: u64,
    outcome: &str,
) {
    if result.is_error != Some(true) {
        return;
    }
    let mut object = match result.structured_content.take() {
        Some(Value::Object(object)) => object,
        Some(other) => Map::from_iter([("detail".to_owned(), other)]),
        None => Map::new(),
    };
    object.insert(
        "auto_wait".to_owned(),
        json!({
            "enabled": true,
            "budget_ms": budget_ms,
            "attempts": attempts,
            "elapsed_ms": elapsed_ms,
            "outcome": outcome,
        }),
    );
    result.structured_content = Some(Value::Object(object));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::ToolResult;

    #[test]
    fn omitted_and_zero_keep_single_shot() {
        assert_eq!(from_args("click", &json!({})).unwrap().budget_ms, 0);
        assert_eq!(
            from_args("click", &json!({"auto_wait_ms": 0}))
                .unwrap()
                .budget_ms,
            0
        );
    }

    #[test]
    fn positive_budget_is_capped_by_schema_validation() {
        assert_eq!(
            from_args("click", &json!({"auto_wait_ms": 5000}))
                .unwrap()
                .budget_ms,
            5000
        );
        for value in [json!(-1), json!(5001), json!("5000"), json!(true)] {
            let (_, structured) = from_args("click", &json!({"auto_wait_ms": value})).unwrap_err();
            assert_eq!(structured["code"], "invalid_arguments");
        }
    }

    #[test]
    fn browser_actions_do_not_advertise_native_desktop_readiness_wait() {
        assert!(accepts("click"));
        assert!(!accepts("browser_click"));
    }

    #[test]
    fn transient_pre_input_refusal_is_retryable_but_uncertain_is_not() {
        let retryable = ToolResult::error("disabled")
            .with_structured(json!({"code":"element_disabled","effect":"refused"}));
        assert!(should_retry("click", &retryable));
        let uncertain = ToolResult::error("ambiguous")
            .with_structured(json!({"code":"element_disabled","effect":"unverifiable"}));
        assert!(!should_retry("click", &uncertain));
        let delivered = ToolResult::error("mismatch")
            .with_structured(json!({"code":"typed_output_mismatch","effect":"unverifiable"}));
        assert!(!should_retry("type_text", &delivered));
    }
}
