//! The window identity document must state its limits and be reachable.
//! Offline: only reads files.
use std::{fs, path::PathBuf};

fn read(path: &str) -> String {
    fs::read_to_string(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(path))
        .unwrap_or_else(|e| panic!("cannot read {path}: {e}"))
}

#[test]
fn window_identity_doc_states_limits() {
    let doc = read("docs/WINDOW-IDENTITY.md");
    for needle in [
        "遮擋",
        "畫面新鮮度",
        "非原子",
        "螢幕比例",
        "evidence_version",
        "CGPreflightScreenCaptureAccess",
    ] {
        assert!(doc.contains(needle), "WINDOW-IDENTITY.md lacks {needle:?}");
    }
}

#[test]
fn window_identity_doc_is_linked() {
    for path in ["README.md", "docs/CAPABILITIES.md"] {
        assert!(
            read(path).contains("WINDOW-IDENTITY.md"),
            "{path} does not link WINDOW-IDENTITY.md"
        );
    }
}
