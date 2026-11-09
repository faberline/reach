use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::PathBuf,
    process::{Command, Stdio},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};
fn invoke(bytes: &[u8]) -> (i32, Value) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_cu-agent"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(bytes).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.stderr.is_empty());
    (
        out.status.code().unwrap(),
        serde_json::from_slice(&out.stdout).unwrap(),
    )
}
fn tmpdir() -> PathBuf {
    static N: AtomicU64 = AtomicU64::new(0);
    let n = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let p = std::env::temp_dir().join(format!(
        "cu-agent-{}-{n}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    fs::create_dir(&p).unwrap();
    p
}
#[test]
fn describe_and_invalid_requests_return_json() {
    let (code, v) = invoke(br#"{"id":"a","method":"describe"}"#);
    assert_eq!(code, 0);
    assert_eq!(v["id"], "a");
    assert_eq!(v["action_allowed"], false);
    assert_eq!(
        v["result"]["methods"]["action"]["availability"],
        "unsupported"
    );
    let (code, v) = invoke(br#"{"id":"a","method":"describe","bad":true}"#);
    assert_eq!(code, 1);
    assert_eq!(v["status"], "error");
    let (code, v) = invoke(&vec![b' '; 65_537]);
    assert_eq!(code, 1);
    assert_eq!(v["status"], "error");
}
#[test]
fn multiple_event_kinds_are_unvalidated_and_unsupported() {
    for kind in ["pointer_click", "pointer_move", "key_press"] {
        let r = json!({"id":"a","method":"action","event":{"kind":kind}});
        let (code, v) = invoke(r.to_string().as_bytes());
        assert_eq!(code, 3);
        assert_eq!(v["status"], "unsupported");
        assert_eq!(v["action_allowed"], false);
    }
}
#[test]
fn capture_failure_preserves_sidecar_and_is_not_success() {
    let d = tmpdir();
    let image = d.join("frame.png");
    let r = json!({"id":"a","method":"capture","pid":1,"window_id":1,"image":image,
 "capture_helper":"/no-such-capture","ax_helper":"/no-such-ax"});
    let (code, v) = invoke(r.to_string().as_bytes());
    assert_eq!(code, 1);
    assert_eq!(v["status"], "observation_incomplete");
    assert_eq!(v["action_allowed"], false);
    assert!(PathBuf::from(v["result"]["evidence_file"].as_str().unwrap()).is_file());
    assert!(!image.exists());
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn duplicate_keys_are_rejected_at_any_depth() {
    let requests: &[&[u8]] = &[
        br#"{"id":"first","id":"second","method":"describe"}"#,
        br#"{"id":"a","method":"describe","meth\u006fd":"action"}"#,
        br#"{"id":"a","method":"action","event":{"kind":"pointer_move","kind":"pointer_click"}}"#,
        br#"{"id":"a","method":"action","event":{"kind":"x","nested":[{"x":1,"x":2}]}}"#,
    ];
    for request in requests {
        let (code, report) = invoke(request);
        assert_eq!(code, 1);
        assert_eq!(report["status"], "error");
        assert_eq!(report["action_allowed"], false);
        assert!(report["id"].is_null());
    }
    // The same key in different objects is not a duplicate.
    let (code, report) =
        invoke(br#"{"id":"a","method":"action","event":{"kind":"x","nested":{"kind":"y"}}}"#);
    assert_eq!(code, 3);
    assert_eq!(report["status"], "unsupported");
}

#[test]
fn ocr_refuses_invalid_paths_and_never_authorizes_input() {
    for request in [
        json!({"id":"ocr", "method":"recognize_text", "image":"relative.png", "ocr_helper":"/tmp/helper"}),
        json!({"id":"ocr", "method":"recognize_text", "image":"/tmp/missing-ocr-image.png", "ocr_helper":"/tmp/helper"}),
        json!({"id":"ocr", "method":"recognize_text", "image":"/tmp/missing-ocr-image.png", "ocr_helper":"/tmp/helper", "extra":1}),
    ] {
        let (code, response) = invoke(request.to_string().as_bytes());
        assert_eq!(code, 1);
        assert_eq!(response["action_allowed"], false);
    }
}

#[test]
fn simulated_input_is_offline_and_requires_balanced_sequence() {
    let req = json!({"id":"simulation", "method":"simulate_input", "width":100, "height":80,
        "events":[{"kind":"button_down","button":"left","x":10,"y":10},{"kind":"button_up","button":"left","x":10,"y":10}]});
    let (code, result) = invoke(req.to_string().as_bytes());
    assert_eq!(code, 3);
    assert_eq!(result["action_allowed"], false);
    assert_eq!(result["result"]["status"], "synthetic_only");
    let bad = json!({"id":"simulation", "method":"simulate_input", "width":100, "height":80,
        "events":[{"kind":"button_up","button":"left","x":10,"y":10}]});
    let (code, result) = invoke(bad.to_string().as_bytes());
    assert_eq!(code, 1);
    assert_eq!(result["action_allowed"], false);
}

#[test]
fn native_preview_rejects_unbalanced_before_allocating() {
    let request = json!({"id":"native", "method":"preview_native_input", "width":100,"height":80,
        "events":[{"kind":"button_up","button":"left","x":10,"y":10}]});
    let (code, v) = invoke(request.to_string().as_bytes());
    assert_eq!(code, 1);
    assert_eq!(v["action_allowed"], false);
}

#[test]
#[ignore = "requires window server; constructs only, never posts"]
fn native_preview_through_cli_never_posts() {
    let request = json!({"id":"native", "method":"preview_native_input", "width":100,"height":80,
        "events":[{"kind":"move","x":10,"y":10},{"kind":"button_down","button":"left","x":10,"y":10},{"kind":"move","x":20,"y":20},{"kind":"button_up","button":"left","x":20,"y":20}]});
    let (code, v) = invoke(request.to_string().as_bytes());
    assert_eq!(code, 3);
    assert_eq!(v["action_allowed"], false);
    assert_eq!(v["result"]["status"], "native_memory_only");
    assert_eq!(
        v["result"]["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["native_type"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        vec![5, 1, 6, 2]
    );
    let direct = json!({"id":"direct-click","method":"preview_native_input","width":100,"height":80,"events":[
        {"kind":"button_down","button":"left","x":10,"y":10},{"kind":"button_up","button":"left","x":10,"y":10}]});
    let (code, v) = invoke(direct.to_string().as_bytes());
    assert_eq!(code, 3);
    assert_eq!(v["action_allowed"], false);
    assert_eq!(
        v["result"]["events"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["native_type"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        vec![1, 2]
    );
    let chord = json!({"id":"chord","method":"preview_native_input","width":100,"height":80,"events":[
        {"kind":"key_down","keycode":56,"x":10,"y":10},{"kind":"key_down","keycode":0,"x":10,"y":10},
        {"kind":"key_up","keycode":0,"x":10,"y":10},{"kind":"key_up","keycode":56,"x":10,"y":10}]});
    let (code, v) = invoke(chord.to_string().as_bytes());
    assert_eq!(code, 3);
    assert_eq!(v["action_allowed"], false);
    let events = v["result"]["events"].as_array().unwrap();
    assert_eq!(
        events
            .iter()
            .map(|x| x["native_type"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        vec![12, 10, 11, 12]
    );
    assert_eq!(
        events
            .iter()
            .map(|x| x["native_modifier_flags"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        vec![1 << 17, 1 << 17, 1 << 17, 0]
    );
}

#[test]
fn tagged_preview_rejects_invalid_requests() {
    for (tag, events) in [
        (0, json!([{"kind":"move","x":10,"y":10}])),
        (
            1,
            json!([{"kind":"key_down","keycode":0,"x":10,"y":10},{"kind":"key_up","keycode":0,"x":10,"y":10}]),
        ),
        (
            1,
            json!([{"kind":"button_up","button":"left","x":10,"y":10}]),
        ),
    ] {
        let request = json!({"id":"tagged", "method":"preview_tagged_input", "width":100,"height":80,"synthetic_window_id":tag,"events":events});
        let (code, v) = invoke(request.to_string().as_bytes());
        assert_eq!(code, 1);
        assert_eq!(v["action_allowed"], false);
    }
}

#[test]
#[ignore = "requires window server; constructs only, never posts"]
fn tagged_preview_through_cli_never_posts() {
    let request = json!({"id":"tagged", "method":"preview_tagged_input", "width":100,"height":80,"synthetic_window_id":1193046,
        "events":[{"kind":"button_down","button":"left","x":10,"y":10},{"kind":"button_up","button":"left","x":10,"y":10}]});
    let (code, v) = invoke(request.to_string().as_bytes());
    assert_eq!(code, 3);
    assert_eq!(v["action_allowed"], false);
    assert_eq!(v["result"]["status"], "tagged_native_memory_only");
    for event in v["result"]["events"].as_array().unwrap() {
        assert_eq!(event["synthetic_window_fields"]["field_91"], 1193046);
        assert_eq!(event["synthetic_window_fields"]["field_92"], 1193046);
    }
}

#[cfg(unix)]
#[test]
fn isolation_unknown_is_preserved_without_authorizing_input() {
    use std::os::unix::fs::PermissionsExt;
    let d = tmpdir();
    let helper = d.join("helper");
    fs::write(&helper,"#!/bin/sh\nprintf '%s' '{\"status\":\"unknown\",\"reason\":\"focusUnavailable\",\"action_allowed\":false,\"input_posted\":false}'\nexit 1\n").unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
    let req = json!({"id":"test","method":"sample_isolation","isolation_helper":helper});
    let (code, v) = invoke(req.to_string().as_bytes());
    assert_eq!(code, 3);
    assert_eq!(v["status"], "unknown");
    assert_eq!(v["result"]["reason"], "focusUnavailable");
    assert_eq!(v["action_allowed"], false);
    fs::remove_dir_all(d).unwrap();
}

#[cfg(unix)]
#[test]
fn isolation_partial_does_not_become_full_proof() {
    use std::os::unix::fs::PermissionsExt;
    let d = tmpdir();
    let helper = d.join("helper");
    let result = json!({"status":"sampled_partial","focus_scope":"front_app_only","system_focus_sampled":false,"timing_within_limit":true,"action_allowed":false,"input_posted":false,"samples":10,"foreground_unchanged":true,"focus_unchanged":true,"cursor_unchanged":true,"window_order_unchanged":true});
    fs::write(&helper, format!("#!/bin/sh\nprintf '%s' '{}'\n", result)).unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
    let req = json!({"id":"test","method":"sample_isolation","isolation_helper":helper});
    let (code, v) = invoke(req.to_string().as_bytes());
    assert_eq!(code, 3);
    assert_eq!(v["action_allowed"], false);
    assert_eq!(v["result"]["status"], "sampled_partial");
    assert_eq!(v["result"]["system_focus_sampled"], false);
    fs::remove_dir_all(d).unwrap();
}

#[cfg(unix)]
#[test]
fn isolation_mixed_focus_is_unknown_and_bad_claims_are_rejected() {
    use std::os::unix::fs::PermissionsExt;
    let d = tmpdir();
    let helper = d.join("helper");
    let mut value = json!({"status":"sampled_partial","focus_scope":"mixed","system_focus_sampled":false,"timing_within_limit":true,"action_allowed":false,"input_posted":false,"samples":10,"foreground_unchanged":true,"focus_unchanged":null,"cursor_unchanged":true,"window_order_unchanged":true});
    let run = |value: &Value| {
        fs::write(&helper, format!("#!/bin/sh\nprintf '%s' '{}'\n", value)).unwrap();
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
        let req = json!({"id":"x","method":"sample_isolation","isolation_helper":helper});
        invoke(req.to_string().as_bytes())
    };
    let (code, v) = run(&value);
    assert_eq!(code, 3);
    assert!(v["result"]["focus_unchanged"].is_null());
    value["focus_unchanged"] = true.into();
    assert_eq!(run(&value).0, 1);
    value["focus_scope"] = "system".into();
    value["system_focus_sampled"] = true.into();
    value["timing_within_limit"] = false.into();
    assert_eq!(run(&value).0, 3);
    value["status"] = "sampled".into();
    assert_eq!(run(&value).0, 1);
    fs::remove_dir_all(d).unwrap();
}

#[test]
fn combined_observation_preserves_failure_and_refuses_overwrite() {
    let d = tmpdir();
    let image = d.join("frame.png");
    let req = json!({"id":"joint","method":"observe_window","pid":1,"window_id":1,"image":image,
      "capture_helper":"/no-such-capture","ax_helper":"/no-such-ax"});
    let (code, v) = invoke(req.to_string().as_bytes());
    assert_eq!(code, 1);
    assert_eq!(v["status"], "observation_incomplete");
    assert_eq!(v["action_allowed"], false);
    assert_eq!(v["result"]["consistency"], "incomplete");
    let record = d.join("frame.png.binding.json");
    assert!(record.exists());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&record).unwrap().permissions().mode() & 0o077,
            0
        );
    }
    let before = fs::read(&record).unwrap();
    let (code, v) = invoke(req.to_string().as_bytes());
    assert_eq!(code, 1);
    assert_eq!(v["action_allowed"], false);
    assert_eq!(fs::read(&record).unwrap(), before);
    fs::remove_dir_all(d).unwrap();
}

#[cfg(unix)]
#[test]
fn focus_notifications_are_review_only_and_malformed_reports_stop() {
    use std::os::unix::fs::PermissionsExt;
    let d = tmpdir();
    let helper = d.join("notify-helper");
    let mut report = json!({"status":"sampled","action_allowed":false,"input_posted":false,
        "registration":{"focused_element":true,"focused_window":true,"deactivated":true},
        "counts":{"focused_element":0,"focused_window":0,"deactivated":1},
        "frontmost_same_at_end":true,"foreground_identity":{"pid":10,"started_seconds":123,"started_microseconds":4},"foreground_identity_at_end":{"pid":10,"started_seconds":123,"started_microseconds":4},"duration_seconds":1.1});
    let run = |value: &Value| {
        fs::write(&helper, format!("#!/bin/sh\nprintf '%s' '{}'\n", value)).unwrap();
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
        let req = json!({"id":"notify","method":"sample_focus_notifications","notification_helper":helper});
        invoke(req.to_string().as_bytes())
    };
    let (code, value) = run(&report);
    assert_eq!(code, 3);
    assert_eq!(value["action_allowed"], false);
    assert_eq!(value["result"]["counts"]["deactivated"], 1);
    report["registration"]["deactivated"] = false.into();
    assert_eq!(run(&report).0, 1);
    report["status"] = "sampled_partial".into();
    assert_eq!(run(&report).0, 3);
    report["input_posted"] = true.into();
    assert_eq!(run(&report).0, 1);
    fs::remove_dir_all(d).unwrap();
}

#[cfg(unix)]
#[test]
fn session_status_rejects_unsafe_or_missing_flags() {
    use std::os::unix::fs::PermissionsExt;
    let d = tmpdir();
    let helper = d.join("session-helper");
    for (body, code) in [
        (
            r#"{"status":"unknown","action_allowed":false,"input_posted":false,"dictionary_available":true,"on_console":true,"login_done":true,"note":"unverified"}"#,
            3,
        ),
        (
            r#"{"status":"unknown","action_allowed":false,"input_posted":false,"dictionary_available":false,"on_console":true,"login_done":null,"note":"unverified"}"#,
            1,
        ),
        (
            r#"{"status":"unknown","action_allowed":true,"input_posted":false,"dictionary_available":true,"on_console":true,"login_done":true,"note":"unverified"}"#,
            1,
        ),
        (
            r#"{"status":"unknown","action_allowed":false,"input_posted":false,"dictionary_available":true,"other":null,"login_done":true,"note":"unverified"}"#,
            1,
        ),
    ] {
        fs::write(&helper, format!("#!/bin/sh\nprintf '%s\\n' '{body}'\n")).unwrap();
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
        let request = json!({"id":"session","method":"session_status","session_helper":helper});
        let (actual, result) = invoke(request.to_string().as_bytes());
        assert_eq!(actual, code);
        assert_eq!(result["action_allowed"], false);
    }
    fs::remove_dir_all(d).unwrap();
}
