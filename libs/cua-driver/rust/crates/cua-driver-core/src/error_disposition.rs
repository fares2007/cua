// SPDX-License-Identifier: MIT
// Copyright (c) 2026 Cua AI, Inc.

//! Machine-readable delivery/retry dispositions for tool errors.
//!
//! The important distinction is not success versus failure but whether input
//! reached the application. A pre-input refusal can be repeated without
//! duplicating an effect; once delivery is uncertain or completed, repeating
//! the original action can duplicate it. This module keeps that inference in
//! one place so direct MCP, daemon proxy, batch, and script error paths agree.

use serde_json::{json, Map, Value};

pub const DELIVERY_UNKNOWN: &str = "unknown";
pub const DELIVERY_NOT_DELIVERED: &str = "not_delivered";
pub const DELIVERY_UNCERTAIN: &str = "delivery_uncertain";
pub const DELIVERY_UNVERIFIED: &str = "delivered_unverified";
pub const DELIVERY_VERIFIED: &str = "delivered_verified";

pub const RETRY_UNKNOWN: &str = "unknown";
pub const RETRY_SAFE: &str = "safe";
pub const RETRY_UNSAFE: &str = "unsafe";

/// Codes whose producers prove refusal before input delivery.
const PRE_INPUT_CODES: &[&str] = &[
    "background_unavailable",
    "background_occluded",
    "foreground_unavailable",
    "target_occluded",
    "stale_element_token",
    "element_not_visible",
    "element_bounds_unavailable",
    "target_changed",
    "stale_target",
    "stale_observation",
    "desktop_changed",
    "point_outside_window",
    "px_frame_mismatch",
    "px_capture_unavailable",
    "window_target_not_found",
    "window_id_not_found",
    "px_window_not_found",
    "window_id_required",
    "ambiguous_window_target",
    "window_minimized",
    "permission_denied",
    "permission_required",
    "authorization_required",
    "authorization_declined",
    "authorization_canceled",
    "authorization_expired",
    "authorization_scope_mismatch",
    "authorization_host_failed",
    "authorization_suspended",
    "authorization_revoked",
    "bounded_resource_outside_manifest",
    "foreign_process_termination_denied",
    "unbounded_operation_requires_unrestricted",
    "pending_operator_approval",
    "os_permission_prompt_requires_trusted_host",
    "session_ended",
    "session_owned_by_other_transport",
    "session_not_started",
    "session_required",
    "menu_path_unavailable",
    "option_not_found",
    "select_menu_would_raise_window",
    "paste_target_is_browser_chrome",
    "popup_keyboard_grab",
    "target_focus_unconfirmed",
    "lane_busy",
    "primary_target_busy",
    "desktop_coordinate_scope_required",
    "invalid_arguments",
    "element_disabled",
    "invalid_element_token",
    "invalid_element_index",
    "window_target_mismatch",
    "window_owner_pid_mismatch",
    "window_scope_unproven",
    "surface_identity_unproven",
    "bring_to_front_window_not_found",
    "bring_to_front_window_pid_mismatch",
    "bring_to_front_window_id_out_of_range",
    "bring_to_front_pid_out_of_range",
    "input_delivery_unavailable",
    "modified_pointer_unavailable",
    "browser_consent_required",
    "browser_requires_setup",
    "browser_ref_stale",
    "browser_binding_stale",
    "browser_binding_ambiguous",
    "browser_tab_required",
    "browser_tab_not_found",
    "browser_wrong_target_refused",
    "browser_route_unavailable",
    "browser_input_trust_unavailable",
    "browser_action_unavailable",
    "browser_endpoint_owner_mismatch",
    "browser_consent_revoked",
    "browser_origin_outside_scope",
    "invalid_drill_ref",
    "stale_drill_ref",
    "screenshot_context_missing",
    "zoom_context_missing",
    "unknown_tool",
    "window_not_found",
    "window_target_resolution_failed",
    "invalid_action_target",
    "stale_geometry",
    "stale_revision",
    "uia_activation_failed",
    "uia_scan_incomplete",
    "wm_chord_unavailable",
    "set_value_unavailable",
    "input_busy",
    "session_unavailable",
    "transport_lease_required",
    "client_not_bound",
    "unsupported",
    "unsupported_operation",
    "facility_unavailable",
    "invalid_batch",
    "invalid_script",
    "invalid_cursor",
    "invalid_cursor_motion",
];

/// Codes whose own diagnostics say the input may or may not have landed.
const UNCERTAIN_CODES: &[&str] = &[
    "delivery_failed",
    "foreground_partial_unknown",
    "typed_output_mismatch",
    "action_outcome_mismatch",
    "tool_output_invalid",
    "ax_timeout",
    "effect_unverifiable",
    "type_text_incomplete",
    "write_not_applied",
    "browser_input_incomplete",
    "browser_reconnect_exhausted",
];

/// Codes where input was dispatched but the postcondition was not proven.
const DELIVERED_UNVERIFIED_CODES: &[&str] = &["foreground_restore_unconfirmed"];

/// Codes for which a fresh read is the declared recovery before retrying.
const REFRESH_SNAPSHOT_CODES: &[&str] = &[
    "stale_element_token",
    "invalid_element_token",
    "invalid_element_index",
    "screenshot_context_missing",
    "zoom_context_missing",
    "stale_drill_ref",
    "browser_ref_stale",
];

const INSPECT_STATE_CODES: &[&str] = &[
    "target_changed",
    "stale_target",
    "stale_observation",
    "desktop_changed",
    "browser_binding_stale",
];

const POLICY_CODES: &[&str] = &[
    "permission_denied",
    "permission_required",
    "authorization_required",
    "authorization_declined",
    "authorization_canceled",
    "authorization_expired",
    "authorization_scope_mismatch",
    "os_permission_prompt_requires_trusted_host",
];

fn retry_for_delivery(delivery: &str) -> &'static str {
    match delivery {
        DELIVERY_NOT_DELIVERED => RETRY_SAFE,
        DELIVERY_UNCERTAIN | DELIVERY_UNVERIFIED | DELIVERY_VERIFIED => RETRY_UNSAFE,
        _ => RETRY_UNKNOWN,
    }
}

pub fn error_code(structured: &Map<String, Value>) -> Option<&str> {
    structured
        .get("code")
        .and_then(Value::as_str)
        .or_else(|| {
            structured
                .get("refusal")
                .and_then(|refusal| refusal.get("code"))
                .and_then(Value::as_str)
        })
        .or_else(|| {
            structured
                .get("error")
                .and_then(|error| error.get("code"))
                .and_then(Value::as_str)
        })
}

fn message_is_pre_input_validation(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.starts_with("missing required")
        || lower.contains(": missing required")
        || lower.contains("missing required integer field")
        || lower.contains("missing required parameter")
        || lower.contains("unknown tool:")
        || lower.contains("belongs to pid")
        || lower.contains("no window with window_id")
}

fn infer_delivery(tool: &str, structured: &Map<String, Value>, message: &str) -> &'static str {
    let code = error_code(structured);
    if structured.get("execution_state").and_then(Value::as_str) == Some("unknown")
        || code.is_some_and(|code| UNCERTAIN_CODES.contains(&code))
    {
        return DELIVERY_UNCERTAIN;
    }
    if code.is_some_and(|code| DELIVERED_UNVERIFIED_CODES.contains(&code)) {
        return DELIVERY_UNVERIFIED;
    }
    match structured.get("effect").and_then(Value::as_str) {
        Some("refused") => return DELIVERY_NOT_DELIVERED,
        Some("unverifiable" | "suspected_noop" | "partial") => return DELIVERY_UNVERIFIED,
        Some("confirmed") => return DELIVERY_VERIFIED,
        _ => {}
    }
    if code.is_some_and(|code| PRE_INPUT_CODES.contains(&code))
        || message_is_pre_input_validation(message)
    {
        return DELIVERY_NOT_DELIVERED;
    }

    if structured.get("status").and_then(Value::as_str) == Some("refused") {
        return DELIVERY_NOT_DELIVERED;
    }
    if cua_driver_contract::is_action_result_tool(tool) {
        return DELIVERY_UNCERTAIN;
    }
    if cua_driver_contract::tool_contract(tool)
        .is_some_and(|contract| contract.annotations.read_only)
    {
        return DELIVERY_NOT_DELIVERED;
    }
    DELIVERY_UNKNOWN
}

/// Infer the delivery disposition for one structured error without mutating it.
pub fn infer_error_delivery(
    tool: &str,
    structured: &Map<String, Value>,
    message: &str,
) -> &'static str {
    infer_delivery(tool, structured, message)
}

fn recovery_for(tool: &str, code: Option<&str>, delivery: &str) -> Option<Value> {
    if delivery != DELIVERY_NOT_DELIVERED || cua_driver_contract::tool_contract(tool).is_none() {
        return None;
    }
    let (strategy, requires_fresh_snapshot) = match code {
        Some(code) if REFRESH_SNAPSHOT_CODES.contains(&code) => {
            ("refresh_snapshot_then_retry_original", true)
        }
        Some(code) if INSPECT_STATE_CODES.contains(&code) => {
            ("inspect_state_then_retry_original", false)
        }
        Some("lane_busy" | "primary_target_busy" | "input_busy") => ("retry_original", false),
        Some(code) if POLICY_CODES.contains(&code) => {
            ("request_explicit_policy_then_retry_original", false)
        }
        _ => return None,
    };
    Some(json!({
        "strategy": strategy,
        "retryable": true,
        "requires_fresh_snapshot": requires_fresh_snapshot,
    }))
}

/// Ensure one structured error object carries `disposition` and, when a safe
/// declared plan exists, `recovery`. Producer-supplied dispositions win; a
/// missing retry is derived from a recognized producer-supplied delivery.
pub fn ensure_error_disposition(tool: &str, structured: &mut Map<String, Value>, message: &str) {
    if let Some(existing) = structured.get("disposition").and_then(Value::as_object) {
        let delivery = existing.get("delivery").and_then(Value::as_str);
        let retry = existing.get("retry").and_then(Value::as_str);
        if delivery.is_some() && retry.is_some() {
            return;
        }
        if let Some(delivery) = delivery {
            structured["disposition"]["retry"] = json!(retry_for_delivery(delivery));
        }
        return;
    }

    let delivery = infer_delivery(tool, structured, message);
    let retry = retry_for_delivery(delivery);
    structured.insert(
        "disposition".to_owned(),
        json!({ "delivery": delivery, "retry": retry }),
    );
    if !structured.contains_key("recovery") {
        if let Some(recovery) = recovery_for(tool, error_code(structured), delivery) {
            structured.insert("recovery".to_owned(), recovery);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn infer_with(tool: &str, structured: Value, message: &str) -> Value {
        let Value::Object(mut object) = structured else {
            panic!("object")
        };
        ensure_error_disposition(tool, &mut object, message);
        object["disposition"].clone()
    }

    #[test]
    fn stale_token_is_not_delivered_and_refreshes_before_retry() {
        let mut object = Map::new();
        object.insert("code".into(), json!("stale_element_token"));
        ensure_error_disposition("click", &mut object, "stale");
        assert_eq!(
            object["disposition"],
            json!({"delivery": "not_delivered", "retry": "safe"})
        );
        assert_eq!(
            object["recovery"],
            json!({
                "strategy": "refresh_snapshot_then_retry_original",
                "retryable": true,
                "requires_fresh_snapshot": true,
            })
        );
    }

    #[test]
    fn internal_action_mismatch_is_uncertain_and_unsafe() {
        let disposition = infer_with(
            "type_text",
            json!({"code": "action_outcome_mismatch", "execution_state": "unknown"}),
            "mismatch",
        );
        assert_eq!(
            disposition,
            json!({"delivery": "delivery_uncertain", "retry": "unsafe"})
        );
    }

    #[test]
    fn plain_missing_action_argument_is_pre_input_validation() {
        let disposition = infer_with(
            "click",
            json!({"code": "tool_invocation_failed"}),
            "Missing required integer field pid.",
        );
        assert_eq!(
            disposition,
            json!({"delivery": "not_delivered", "retry": "safe"})
        );
    }

    #[test]
    fn unverifiable_action_error_does_not_claim_safe_retry() {
        let disposition = infer_with(
            "press_key",
            json!({"code": "effect_unverifiable", "effect": "unverifiable"}),
            "write ambiguous",
        );
        assert_eq!(
            disposition,
            json!({"delivery": "delivery_uncertain", "retry": "unsafe"})
        );
    }

    #[test]
    fn generic_read_error_is_safe_but_generic_action_error_is_not() {
        assert_eq!(
            infer_with(
                "list_windows",
                json!({"code": "tool_invocation_failed"}),
                "transport"
            ),
            json!({"delivery": "not_delivered", "retry": "safe"})
        );
        assert_eq!(
            infer_with(
                "click",
                json!({"code": "tool_invocation_failed"}),
                "transport"
            ),
            json!({"delivery": "delivery_uncertain", "retry": "unsafe"})
        );
    }

    #[test]
    fn lane_busy_can_retry_original_without_a_fresh_snapshot() {
        let mut object = Map::new();
        object.insert("code".into(), json!("lane_busy"));
        ensure_error_disposition("click", &mut object, "busy");
        assert_eq!(
            object["recovery"],
            json!({
                "strategy": "retry_original",
                "retryable": true,
                "requires_fresh_snapshot": false,
            })
        );
    }

    #[test]
    fn producer_supplied_complete_disposition_wins() {
        let mut object = Map::new();
        object.insert(
            "disposition".into(),
            json!({"delivery": "delivered_unverified", "retry": "unsafe"}),
        );
        ensure_error_disposition("click", &mut object, "anything");
        assert_eq!(
            object["disposition"],
            json!({"delivery": "delivered_unverified", "retry": "unsafe"})
        );
    }
}
