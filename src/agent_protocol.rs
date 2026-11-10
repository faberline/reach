//! Versioned request/response protocol of the ReachAgent service.
//!
//! Platform independent: it only parses and builds JSON lines. The service itself
//! (`ReachAgent.swift`) speaks the same protocol over a Unix domain socket.
//! Nothing here asks for a permission or posts an input event.
use serde_json::{json, Value};

pub const PROTOCOL_VERSION: u32 = 1;
/// Longest accepted request line, in bytes, without the trailing newline.
pub const MAX_LINE_BYTES: usize = 65536;
pub const METHODS: [&str; 3] = ["describe", "permissions", "request_permissions"];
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
}

impl Method {
    pub fn parse(name: &str) -> Option<Method> {
        match name {
            "describe" => Some(Method::Describe),
            "permissions" => Some(Method::Permissions),
            "request_permissions" => Some(Method::RequestPermissions),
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
}
