//! Versioned request/response protocol of the ReachAgent service.
//!
//! Platform independent: it only parses and builds JSON lines. The service itself
//! (`ReachAgent.swift`) speaks the same protocol over a Unix domain socket.
//! Nothing here asks for a permission or posts an input event.
use serde_json::{json, Value};

pub const PROTOCOL_VERSION: u32 = 1;
/// Longest accepted request line, in bytes, without the trailing newline.
pub const MAX_LINE_BYTES: usize = 65536;
pub const METHODS: [&str; 5] = [
    "describe",
    "permissions",
    "request_permissions",
    "capture",
    "capture_all_windows",
];
/// Longest accepted `image` path of a capture request, in bytes.
pub const MAX_IMAGE_PATH_BYTES: usize = 1024;
/// Largest image side, in pixels, that a capture may report.
const MAX_IMAGE_SIDE: u64 = 8192;
pub const PERMISSIONS: [&str; 3] = ["accessibility", "screen_recording", "post_event"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionState {
    Granted,
    Denied,
    Unknown,
}

impl PermissionState {
    pub fn as_str(self) -> &'static str {
        match self {
            PermissionState::Granted => "granted",
            PermissionState::Denied => "denied",
            PermissionState::Unknown => "unknown",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    Accessibility,
    ScreenRecording,
    PostEvent,
}

impl Permission {
    pub fn as_str(self) -> &'static str {
        match self {
            Permission::Accessibility => "accessibility",
            Permission::ScreenRecording => "screen_recording",
            Permission::PostEvent => "post_event",
        }
    }

    pub fn parse(name: &str) -> Option<Permission> {
        match name {
            "accessibility" => Some(Permission::Accessibility),
            "screen_recording" => Some(Permission::ScreenRecording),
            "post_event" => Some(Permission::PostEvent),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Method {
    Describe,
    Permissions,
    RequestPermissions,
    Capture,
    CaptureAllWindows,
}

impl Method {
    pub fn parse(name: &str) -> Option<Method> {
        match name {
            "describe" => Some(Method::Describe),
            "permissions" => Some(Method::Permissions),
            "request_permissions" => Some(Method::RequestPermissions),
            "capture" => Some(Method::Capture),
            "capture_all_windows" => Some(Method::CaptureAllWindows),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PermissionSet {
    pub accessibility: PermissionState,
    pub screen_recording: PermissionState,
    pub post_event: PermissionState,
}

impl PermissionSet {
    pub fn get(&self, p: Permission) -> PermissionState {
        match p {
            Permission::Accessibility => self.accessibility,
            Permission::ScreenRecording => self.screen_recording,
            Permission::PostEvent => self.post_event,
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "accessibility": self.accessibility.as_str(),
            "screen_recording": self.screen_recording.as_str(),
            "post_event": self.post_event.as_str(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentError {
    pub code: &'static str,
    pub message: String,
    pub permission: Option<(Permission, PermissionState)>,
}

impl AgentError {
    fn new(code: &'static str, message: impl Into<String>) -> AgentError {
        AgentError {
            code,
            message: message.into(),
            permission: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub id: String,
    pub method: Method,
    pub params: Value,
}

type ParseFailure = (Option<String>, AgentError);

/// Parse one request line (without its trailing newline).
/// On failure the first tuple item is the `id` when it could be read.
pub fn parse_request(line: &str) -> Result<Request, ParseFailure> {
    let fail = |id: Option<String>, code: &'static str, message: &str| -> ParseFailure {
        (id, AgentError::new(code, message))
    };
    if line.len() > MAX_LINE_BYTES {
        return Err(fail(None, "invalid_json", "request line is too long"));
    }
    if line.contains('\n') || line.contains('\r') {
        return Err(fail(
            None,
            "invalid_json",
            "a request must be exactly one line",
        ));
    }
    let value = crate::strict_json::from_slice(line.as_bytes())
        .map_err(|e| fail(None, "invalid_json", &format!("not valid JSON: {e}")))?;
    let Some(object) = value.as_object() else {
        return Err(fail(
            None,
            "invalid_json",
            "the request must be a JSON object",
        ));
    };
    let id = object.get("id").and_then(Value::as_str).map(str::to_string);
    let Some(request_id) = id.clone() else {
        return Err(fail(None, "missing_field", "`id` must be a string"));
    };
    let Some(version) = object.get("version").and_then(Value::as_u64) else {
        return Err(fail(
            id,
            "missing_field",
            "`version` must be a non-negative integer",
        ));
    };
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        return Err(fail(id, "missing_field", "`method` must be a string"));
    };
    if version != u64::from(PROTOCOL_VERSION) {
        return Err(fail(
            id,
            "version_mismatch",
            &format!("this service speaks protocol version {PROTOCOL_VERSION}"),
        ));
    }
    let Some(method) = Method::parse(method) else {
        return Err(fail(
            id,
            "unknown_method",
            &format!("unknown method `{method}`"),
        ));
    };
    let params = object.get("params").cloned().unwrap_or_else(|| json!({}));
    Ok(Request {
        id: request_id,
        method,
        params,
    })
}

/// Only the same user may talk to the service.
pub fn check_peer(peer_uid: u32, own_uid: u32) -> Result<(), AgentError> {
    if peer_uid == own_uid {
        Ok(())
    } else {
        Err(AgentError::new(
            "peer_uid_mismatch",
            "the peer is not the user that runs the service",
        ))
    }
}

/// A method that needs a permission may run only when it is `granted`.
pub fn require_permission(set: &PermissionSet, needed: Permission) -> Result<(), AgentError> {
    let state = set.get(needed);
    if state == PermissionState::Granted {
        return Ok(());
    }
    Err(AgentError {
        code: "permission_denied",
        message: format!("{} is {}", needed.as_str(), state.as_str()),
        permission: Some((needed, state)),
    })
}

/// The permissions named in the params of `request_permissions`.
pub fn parse_requested(params: &Value) -> Result<Vec<Permission>, AgentError> {
    let invalid = |message: &str| AgentError::new("invalid_params", message);
    let list = params
        .get("permissions")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("`permissions` must be an array"))?;
    if list.is_empty() {
        return Err(invalid("`permissions` must not be empty"));
    }
    let mut requested = Vec::new();
    for item in list {
        let name = item
            .as_str()
            .ok_or_else(|| invalid("every permission name must be a string"))?;
        let permission =
            Permission::parse(name).ok_or_else(|| invalid("unknown permission name"))?;
        if requested.contains(&permission) {
            return Err(invalid("a permission name appears twice"));
        }
        requested.push(permission);
    }
    if requested.contains(&Permission::PostEvent) {
        return Err(AgentError::new(
            "not_requestable",
            "post_event cannot be requested: input stays disabled",
        ));
    }
    Ok(requested)
}

/// The validated params of `capture` and `capture_all_windows`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureParams {
    pub pid: i32,
    pub window_id: u32,
    pub image: String,
}

/// Exactly `pid`, `window_id` and `image`; the integers must be JSON integers in range and
/// `image` an absolute `.png` path. The Swift `parseCaptureParams` follows the same rules.
pub fn parse_capture_params(params: &Value) -> Result<CaptureParams, AgentError> {
    let invalid = |message: &str| AgentError::new("invalid_params", message);
    let object = params
        .as_object()
        .ok_or_else(|| invalid("params must be an object"))?;
    if let Some(extra) = object
        .keys()
        .find(|k| !["pid", "window_id", "image"].contains(&k.as_str()))
    {
        return Err(invalid(&format!("unknown parameter `{extra}`")));
    }
    let pid = object
        .get("pid")
        .and_then(Value::as_i64)
        .and_then(|n| i32::try_from(n).ok())
        .filter(|n| *n > 0)
        .ok_or_else(|| invalid("`pid` must be a positive 32-bit integer"))?;
    let window_id = object
        .get("window_id")
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .filter(|n| *n > 0)
        .ok_or_else(|| invalid("`window_id` must be a positive 32-bit integer"))?;
    let image = object
        .get("image")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid("`image` must be a string"))?;
    if !image.starts_with('/')
        || !image.ends_with(".png")
        || image.len() > MAX_IMAGE_PATH_BYTES
        || image.contains('\0')
    {
        return Err(invalid(
            "`image` must be an absolute .png path of at most 1024 bytes",
        ));
    }
    Ok(CaptureParams {
        pid,
        window_id,
        image: image.to_string(),
    })
}

/// Check a capture result against the request that produced it. The first mismatch is
/// reported as `<field>: <reason>`. `image_sha256` is not part of the result; the caller
/// computes it from the file.
pub fn check_capture_result(
    method: Method,
    params: &CaptureParams,
    result: &Value,
) -> Result<(), String> {
    let expected_scope = match method {
        Method::Capture => "onscreen_candidates",
        Method::CaptureAllWindows => "all_window_candidates",
        _ => return Err("method: not a capture method".to_string()),
    };
    let object = result
        .as_object()
        .ok_or_else(|| "result: not an object".to_string())?;
    if object.get("window_id").and_then(Value::as_u64) != Some(u64::from(params.window_id)) {
        return Err("window_id: differs from the request".to_string());
    }
    if object.get("owner_pid").and_then(Value::as_i64) != Some(i64::from(params.pid)) {
        return Err("owner_pid: differs from the request".to_string());
    }
    if object.get("image_path").and_then(Value::as_str) != Some(params.image.as_str()) {
        return Err("image_path: differs from the request".to_string());
    }
    for side in ["image_width", "image_height"] {
        match object.get(side).and_then(Value::as_u64) {
            Some(n) if (1..=MAX_IMAGE_SIDE).contains(&n) => {}
            _ => {
                return Err(format!(
                    "{side}: must be an integer from 1 to {MAX_IMAGE_SIDE}"
                ))
            }
        }
    }
    if object.get("capture_type").and_then(Value::as_str) != Some("desktop_independent_window") {
        return Err("capture_type: must be desktop_independent_window".to_string());
    }
    if object.get("window_scope").and_then(Value::as_str) != Some(expected_scope) {
        return Err(format!("window_scope: must be {expected_scope}"));
    }
    for flag in ["onscreen_before", "onscreen_after"] {
        if !object.get(flag).is_some_and(Value::is_boolean) {
            return Err(format!("{flag}: must be a boolean"));
        }
    }
    if object.get("occlusion_checked") != Some(&Value::Bool(false)) {
        return Err("occlusion_checked: must be false".to_string());
    }
    let frame = object
        .get("window_frame_points")
        .and_then(Value::as_object)
        .ok_or_else(|| "window_frame_points: must be an object".to_string())?;
    for key in ["x", "y", "width", "height"] {
        match frame.get(key).and_then(Value::as_f64) {
            Some(n) if n.is_finite() && (!matches!(key, "width" | "height") || n > 0.0) => {}
            _ => {
                return Err(format!(
                    "window_frame_points.{key}: must be a finite number"
                ))
            }
        }
    }
    Ok(())
}

pub fn describe_result(app_version: &str, test_mode: bool) -> Value {
    json!({
        "app": "ReachAgent",
        "app_version": app_version,
        "protocol_version": PROTOCOL_VERSION,
        "methods": METHODS,
        "test_mode": test_mode,
    })
}

pub fn ok_response(id: &str, result: Value) -> Value {
    json!({"version": PROTOCOL_VERSION, "id": id, "ok": true, "result": result})
}

pub fn error_response(id: Option<&str>, err: &AgentError) -> Value {
    let mut error = json!({"code": err.code, "message": err.message});
    if let Some((permission, state)) = err.permission {
        error["permission"] = json!(permission.as_str());
        error["state"] = json!(state.as_str());
    }
    json!({"version": PROTOCOL_VERSION, "id": id, "ok": false, "error": error})
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(a: PermissionState, s: PermissionState, p: PermissionState) -> PermissionSet {
        PermissionSet {
            accessibility: a,
            screen_recording: s,
            post_event: p,
        }
    }

    #[test]
    fn parse_request_accepts_describe() {
        let r = parse_request(r#"{"version":1,"id":"a","method":"describe"}"#).expect("valid");
        assert_eq!(r.id, "a");
        assert_eq!(r.method, Method::Describe);
        assert_eq!(r.params, json!({}));
    }

    #[test]
    fn parse_request_rejects_each_invalid_shape() {
        let cases: [(&str, &str, Option<&str>); 11] = [
            ("not json", "invalid_json", None),
            ("[]", "invalid_json", None),
            (
                r#"{"version":1,"version":1,"id":"a","method":"describe"}"#,
                "invalid_json",
                None,
            ),
            (
                "{\"version\":1,\"id\":\"a\",\n\"method\":\"describe\"}",
                "invalid_json",
                None,
            ),
            (
                r#"{"id":"a","method":"describe"}"#,
                "missing_field",
                Some("a"),
            ),
            (
                r#"{"version":1,"method":"describe"}"#,
                "missing_field",
                None,
            ),
            (r#"{"version":1,"id":"a"}"#, "missing_field", Some("a")),
            (
                r#"{"version":"1","id":"a","method":"describe"}"#,
                "missing_field",
                Some("a"),
            ),
            (
                r#"{"version":1,"id":1,"method":"describe"}"#,
                "missing_field",
                None,
            ),
            (
                r#"{"version":2,"id":"a","method":"describe"}"#,
                "version_mismatch",
                Some("a"),
            ),
            (
                r#"{"version":1,"id":"a","method":"nope"}"#,
                "unknown_method",
                Some("a"),
            ),
        ];
        for (line, code, id) in cases {
            let (got_id, err) = parse_request(line).expect_err(line);
            assert_eq!(err.code, code, "{line}");
            assert_eq!(got_id.as_deref(), id, "{line}");
        }
    }

    #[test]
    fn line_over_the_limit_is_invalid_json() {
        let line = "x".repeat(MAX_LINE_BYTES + 1);
        let (_, err) = parse_request(&line).expect_err("too long");
        assert_eq!(err.code, "invalid_json");
    }

    #[test]
    fn check_peer_rejects_other_uid() {
        assert!(check_peer(501, 501).is_ok());
        assert_eq!(
            check_peer(0, 501).expect_err("other uid").code,
            "peer_uid_mismatch"
        );
    }

    #[test]
    fn require_permission_only_accepts_granted() {
        use PermissionState::*;
        let granted = set(Granted, Granted, Granted);
        assert!(require_permission(&granted, Permission::ScreenRecording).is_ok());
        for state in [Denied, Unknown] {
            let s = set(Granted, state, Granted);
            let err = require_permission(&s, Permission::ScreenRecording).expect_err("not granted");
            assert_eq!(err.code, "permission_denied");
            assert_eq!(err.permission, Some((Permission::ScreenRecording, state)));
        }
    }

    #[test]
    fn parse_requested_rules() {
        assert_eq!(
            parse_requested(&json!({"permissions": ["accessibility", "screen_recording"]}))
                .expect("valid"),
            vec![Permission::Accessibility, Permission::ScreenRecording]
        );
        let invalid = [
            json!({"permissions": []}),
            json!({}),
            json!({"permissions": "accessibility"}),
            json!({"permissions": [1]}),
            json!({"permissions": ["nope"]}),
            json!({"permissions": ["accessibility", "accessibility"]}),
        ];
        for params in invalid {
            assert_eq!(
                parse_requested(&params).expect_err("invalid").code,
                "invalid_params",
                "{params}"
            );
        }
        for params in [
            json!({"permissions": ["post_event"]}),
            json!({"permissions": ["accessibility", "post_event"]}),
        ] {
            assert_eq!(
                parse_requested(&params).expect_err("not requestable").code,
                "not_requestable",
                "{params}"
            );
        }
    }

    #[test]
    fn describe_and_responses_have_the_wire_shape() {
        let d = describe_result("0.1.0", true);
        assert_eq!(d["app"], "ReachAgent");
        assert_eq!(d["app_version"], "0.1.0");
        assert_eq!(d["protocol_version"], 1);
        assert_eq!(d["methods"], json!(METHODS));
        assert_eq!(d["test_mode"], true);

        let ok = ok_response("a", json!({"x": 1}));
        assert_eq!(ok["version"], 1);
        assert_eq!(ok["id"], "a");
        assert_eq!(ok["ok"], true);
        assert_eq!(ok["result"], json!({"x": 1}));

        let err = AgentError::new("unknown_method", "no");
        let e = error_response(None, &err);
        assert_eq!(e["id"], Value::Null);
        assert_eq!(e["ok"], false);
        assert_eq!(e["error"]["code"], "unknown_method");
        assert!(e["error"].get("permission").is_none());

        let denied = require_permission(
            &set(
                PermissionState::Denied,
                PermissionState::Denied,
                PermissionState::Denied,
            ),
            Permission::Accessibility,
        )
        .expect_err("denied");
        let e = error_response(Some("b"), &denied);
        assert_eq!(e["id"], "b");
        assert_eq!(e["error"]["permission"], "accessibility");
        assert_eq!(e["error"]["state"], "denied");

        let all = set(
            PermissionState::Granted,
            PermissionState::Denied,
            PermissionState::Unknown,
        );
        assert_eq!(
            all.to_json(),
            json!({"accessibility": "granted", "screen_recording": "denied", "post_event": "unknown"})
        );
    }

    #[test]
    fn names_and_constants_agree() {
        for name in PERMISSIONS {
            assert_eq!(Permission::parse(name).expect(name).as_str(), name);
        }
        for name in METHODS {
            assert!(Method::parse(name).is_some(), "{name}");
        }
    }

    #[test]
    fn capture_methods_are_registered() {
        assert_eq!(Method::parse("capture"), Some(Method::Capture));
        assert_eq!(
            Method::parse("capture_all_windows"),
            Some(Method::CaptureAllWindows)
        );
        assert_eq!(METHODS.len(), 5);
        let d = describe_result("0.1.0", false);
        assert_eq!(d["methods"], json!(METHODS));
        let listed = d["methods"].as_array().expect("array");
        assert!(listed.contains(&json!("capture")));
        assert!(listed.contains(&json!("capture_all_windows")));
    }

    #[test]
    fn parse_capture_params_accepts_a_valid_request() {
        let got = parse_capture_params(&json!({"pid": 42, "window_id": 7, "image": "/tmp/a.png"}))
            .expect("valid");
        assert_eq!(
            got,
            CaptureParams {
                pid: 42,
                window_id: 7,
                image: "/tmp/a.png".to_string()
            }
        );
    }

    #[test]
    fn parse_capture_params_rejects_each_invalid_shape() {
        let long = format!("/{}.png", "a".repeat(MAX_IMAGE_PATH_BYTES));
        let ok = |pid: Value, window_id: Value, image: Value| json!({"pid": pid, "window_id": window_id, "image": image});
        let invalid = [
            json!([]),
            json!(null),
            json!({"window_id": 7, "image": "/a.png"}),
            json!({"pid": 1, "image": "/a.png"}),
            json!({"pid": 1, "window_id": 7}),
            ok(json!(0), json!(7), json!("/a.png")),
            ok(json!(-1), json!(7), json!("/a.png")),
            ok(json!(1.5), json!(7), json!("/a.png")),
            ok(json!("42"), json!(7), json!("/a.png")),
            ok(json!(true), json!(7), json!("/a.png")),
            ok(json!(2147483648_u64), json!(7), json!("/a.png")),
            ok(json!(1), json!(0), json!("/a.png")),
            ok(json!(1), json!(4294967296_u64), json!("/a.png")),
            ok(json!(1), json!(7), json!("a.png")),
            ok(json!(1), json!(7), json!("/tmp/a.jpg")),
            ok(json!(1), json!(7), json!("/tmp/a\u{0}.png")),
            ok(json!(1), json!(7), json!(long)),
            ok(json!(1), json!(7), json!(5)),
            json!({"pid": 1, "window_id": 7, "image": "/a.png", "ax_helper": "/x"}),
        ];
        for params in invalid {
            let err = parse_capture_params(&params).expect_err(&params.to_string());
            assert_eq!(err.code, "invalid_params", "{params}");
        }
        // The longest allowed path is still accepted.
        let longest = format!("/{}.png", "a".repeat(MAX_IMAGE_PATH_BYTES - 5));
        assert_eq!(longest.len(), MAX_IMAGE_PATH_BYTES);
        assert!(parse_capture_params(&ok(json!(1), json!(7), json!(longest))).is_ok());
    }

    fn capture_report() -> Value {
        json!({
            "window_id": 7,
            "owner_pid": 42,
            "window_frame_points": {"x": 0.0, "y": 0.0, "width": 2.0, "height": 2.0},
            "filter_content_rect_points": {"x": 0.0, "y": 0.0, "width": 2.0, "height": 2.0},
            "point_pixel_scale": 1.0,
            "image_width": 2,
            "image_height": 2,
            "capture_start_uptime_ns": 1,
            "capture_end_uptime_ns": 2,
            "capture_end_unix_seconds": 0.0,
            "image_path": "/tmp/a.png",
            "capture_type": "desktop_independent_window",
            "window_scope": "onscreen_candidates",
            "onscreen_before": true,
            "onscreen_after": true,
            "occlusion_checked": false
        })
    }

    #[test]
    fn check_capture_result_accepts_the_helper_report_and_rejects_mismatches() {
        let params = CaptureParams {
            pid: 42,
            window_id: 7,
            image: "/tmp/a.png".to_string(),
        };
        let report = capture_report();
        assert_eq!(
            check_capture_result(Method::Capture, &params, &report),
            Ok(())
        );
        let mut all = report.clone();
        all["window_scope"] = json!("all_window_candidates");
        assert_eq!(
            check_capture_result(Method::CaptureAllWindows, &params, &all),
            Ok(())
        );
        assert!(check_capture_result(Method::Capture, &params, &all).is_err());
        assert!(check_capture_result(Method::CaptureAllWindows, &params, &report).is_err());
        assert!(check_capture_result(Method::Describe, &params, &report).is_err());

        let broken: [(&str, Value); 14] = [
            ("window_id", json!(8)),
            ("owner_pid", json!(43)),
            ("image_path", json!("/tmp/b.png")),
            ("image_width", json!(0)),
            ("image_width", json!(8193)),
            ("image_width", json!("2")),
            ("image_height", json!(0)),
            ("capture_type", json!("full_screen")),
            ("occlusion_checked", json!(true)),
            ("occlusion_checked", Value::Null),
            ("onscreen_after", json!("yes")),
            (
                "window_frame_points",
                json!({"x": 0.0, "y": 0.0, "width": 0.0, "height": 2.0}),
            ),
            (
                "window_frame_points",
                json!({"y": 0.0, "width": 2.0, "height": 2.0}),
            ),
            ("window_scope", json!("onscreen")),
        ];
        for (field, value) in broken {
            let mut bad = report.clone();
            bad[field] = value.clone();
            let err = check_capture_result(Method::Capture, &params, &bad)
                .expect_err(&format!("{field} = {value}"));
            assert!(err.contains(field), "{err} must name {field}");
        }
        let mut missing = report.clone();
        missing
            .as_object_mut()
            .expect("object")
            .remove("occlusion_checked");
        assert!(check_capture_result(Method::Capture, &params, &missing).is_err());
        assert!(check_capture_result(Method::Capture, &params, &json!([])).is_err());
    }

    #[test]
    fn capture_sources_never_post_input_or_prompt_for_permissions() {
        let capture = include_str!("../ReachAgentCapture.swift");
        for needed in [
            "SCScreenshotManager",
            "desktopIndependentWindow",
            "O_EXCL",
            "O_NOFOLLOW",
        ] {
            assert!(
                capture.contains(needed),
                "ReachAgentCapture.swift must contain {needed}"
            );
        }
        for forbidden in [
            "CGEvent",
            "postToPid",
            "CGEventPost",
            "AXUIElement",
            "CGRequestScreenCaptureAccess",
            "AXIsProcessTrustedWithOptions",
            "CGPreflightScreenCaptureAccess",
            "CGWindowListCreateImage",
            "@main",
        ] {
            assert!(
                !capture.contains(forbidden),
                "ReachAgentCapture.swift must not contain {forbidden}"
            );
        }
        let service = include_str!("../ReachAgent.swift");
        for forbidden in ["ScreenCaptureKit", "SCScreenshotManager"] {
            assert!(
                !service.contains(forbidden),
                "ReachAgent.swift must not contain {forbidden}"
            );
        }
        assert_eq!(
            service.matches("SystemCaptureBackend()").count(),
            1,
            "the real capture backend is created only in main"
        );
    }

    #[test]
    fn build_scripts_compile_the_capture_file() {
        for script in [
            include_str!("../build-agent.sh"),
            include_str!("../build-agent-app.sh"),
        ] {
            assert!(script.contains("ReachAgent.swift ReachAgentCapture.swift"));
        }
    }

    #[test]
    fn service_doc_lists_the_capture_methods() {
        let doc = include_str!("../docs/AGENT-SERVICE.md");
        for needle in [
            "capture_all_windows",
            "capture_failed",
            "screen_recording",
            "image_sha256",
        ] {
            assert!(
                doc.contains(needle),
                "docs/AGENT-SERVICE.md must mention {needle}"
            );
        }
    }

    #[test]
    fn swift_source_declares_the_same_protocol() {
        let swift = include_str!("../ReachAgent.swift");
        assert!(swift.contains("let protocolVersion = 1"));
        let quoted = |names: &[&str]| {
            names
                .iter()
                .map(|n| format!("\"{n}\""))
                .collect::<Vec<_>>()
                .join(", ")
        };
        for declaration in [
            format!("let methods = [{}]", quoted(&METHODS)),
            format!("let permissionNames = [{}]", quoted(&PERMISSIONS)),
            format!("let maxLineBytes = {MAX_LINE_BYTES}"),
        ] {
            assert!(
                swift.lines().any(|l| l == declaration),
                "ReachAgent.swift must declare `{declaration}`"
            );
        }
        for name in METHODS.into_iter().chain(PERMISSIONS) {
            assert!(
                swift.contains(&format!("\"{name}\"")),
                "ReachAgent.swift must name {name}"
            );
        }
        for code in [
            "invalid_json",
            "version_mismatch",
            "missing_field",
            "unknown_method",
            "invalid_params",
            "peer_uid_mismatch",
            "permission_denied",
            "not_requestable",
            "capture_failed",
        ] {
            assert!(
                swift.contains(&format!("\"{code}\"")),
                "ReachAgent.swift must use the error code {code}"
            );
        }
        for needle in ["getpeereid", "--self-test", "--test-mode", "--serve"] {
            assert!(
                swift.contains(needle),
                "ReachAgent.swift must contain {needle}"
            );
        }
        for forbidden in [
            "CGEvent",
            "postToPid",
            "CGEventPost",
            "AXUIElementPerformAction",
            "AXUIElementCopyAttributeValue",
            "CGWindowListCreateImage",
            "SCScreenshotManager",
            "security import",
            "add-trusted-cert",
        ] {
            assert!(
                !swift.contains(forbidden),
                "ReachAgent.swift must not contain {forbidden}"
            );
        }
    }

    #[test]
    fn build_agent_script_has_no_signing_or_keychain_commands() {
        let script = include_str!("../build-agent.sh");
        assert!(script.contains("--self-test"));
        for forbidden in ["codesign", "security ", "open "] {
            assert!(
                !script.contains(forbidden),
                "build-agent.sh must not contain {forbidden}"
            );
        }
    }

    /// What `build-agent-app.sh` must never do: certificate, keychain or TCC handling,
    /// privileged or destructive commands. Substrings first, then whole words.
    fn forbidden_in_app_script(script: &str) -> Vec<String> {
        let mut found = Vec::new();
        for needle in ["import", "add-trusted-cert", "create-keychain", "keychain"] {
            if script.contains(needle) {
                found.push(needle.to_string());
            }
        }
        for word in script.split_whitespace() {
            let word = word.trim_matches(|c: char| !(c.is_alphanumeric() || c == '-'));
            if ["security", "tccutil", "sudo", "open", "defaults", "rm"].contains(&word) {
                found.push(word.to_string());
            }
        }
        found
    }

    #[test]
    fn agent_app_plist_declares_identity_and_permissions() {
        let plist = include_str!("../ReachAgent-Info.plist");
        assert!(plist.contains("<string>dev.faberline.reach.agent</string>"));
        let flat = plist.split_whitespace().collect::<Vec<_>>().join("");
        assert!(
            flat.contains("<key>LSUIElement</key><true/>"),
            "LSUIElement must be true"
        );
        assert!(
            flat.contains("<key>CFBundleExecutable</key><string>ReachAgent</string>"),
            "CFBundleExecutable must be ReachAgent"
        );
        for key in [
            "NSAccessibilityUsageDescription",
            "NSScreenCaptureUsageDescription",
            "ReachPostEventUsageDescription",
        ] {
            assert!(
                plist.contains(&format!("<key>{key}</key>")),
                "Info.plist must have {key}"
            );
        }
    }

    #[test]
    fn agent_app_script_never_touches_certificates_keychain_or_tcc() {
        let script = include_str!("../build-agent-app.sh");
        for needed in [
            "codesign",
            "REACH_SIGN_IDENTITY",
            "--adhoc",
            "dev.faberline.reach.agent",
        ] {
            assert!(
                script.contains(needed),
                "build-agent-app.sh must contain {needed}"
            );
        }
        assert_eq!(
            forbidden_in_app_script(script),
            Vec::<String>::new(),
            "build-agent-app.sh must not handle certificates, the keychain or TCC"
        );
        // The check itself fails for the commands it is meant to catch, and not for plain words.
        assert_eq!(
            forbidden_in_app_script("security import cert.p12"),
            ["import", "security"]
        );
        assert_eq!(
            forbidden_in_app_script("sudo tccutil reset All; rm -rf x"),
            ["sudo", "tccutil", "rm"]
        );
        assert!(forbidden_in_app_script("perform the form step").is_empty());
    }

    #[cfg(unix)]
    fn run_app_script(args: &[&str], identity: Option<&str>) -> std::process::Output {
        let mut command = std::process::Command::new("sh");
        command
            .arg("build-agent-app.sh")
            .args(args)
            .current_dir(env!("CARGO_MANIFEST_DIR"))
            .env_remove("REACH_SIGN_IDENTITY");
        if let Some(identity) = identity {
            command.env("REACH_SIGN_IDENTITY", identity);
        }
        command.output().expect("sh must run")
    }

    #[cfg(unix)]
    #[test]
    fn agent_app_script_stops_without_an_identity() {
        for identity in [None, Some("")] {
            let output = run_app_script(&[], identity);
            assert_eq!(output.status.code(), Some(2), "identity {identity:?}");
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                stderr.contains("REACH_SIGN_IDENTITY"),
                "stderr must explain the missing identity: {stderr}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn agent_app_script_rejects_unknown_arguments() {
        assert_eq!(run_app_script(&["--bogus"], None).status.code(), Some(2));
        assert_eq!(
            run_app_script(&["--adhoc", "--adhoc"], None).status.code(),
            Some(2)
        );
    }

    #[test]
    fn build_doc_describes_the_signing_flow() {
        let doc = include_str!("../docs/BUILD.md");
        for needle in [
            "build-agent-app.sh",
            "REACH_SIGN_IDENTITY",
            "--adhoc",
            "程式碼簽署",
            "designated requirement",
            "## 權限與簽章\n",
        ] {
            assert!(doc.contains(needle), "docs/BUILD.md must mention {needle}");
        }
    }
}
