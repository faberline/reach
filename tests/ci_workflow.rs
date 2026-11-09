//! Offline checks of the Linux-only CI workflow. They read files only.
use std::{fs, path::PathBuf};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn workflow() -> String {
    fs::read_to_string(root().join(".github/workflows/ci.yml"))
        .expect(".github/workflows/ci.yml must exist")
}

#[test]
fn workflow_is_linux_only_and_unprivileged() {
    let text = workflow().to_lowercase();
    for needle in [
        "runs-on: ubuntu-latest",
        "permissions:",
        "contents: read",
        "pull_request:",
    ] {
        assert!(text.contains(needle), "ci.yml must contain {needle}");
    }
    for forbidden in [
        "macos",
        "windows",
        "self-hosted",
        concat!("secrets", "."),
        concat!("pull_request", "_target"),
        "write-all",
        "contents: write",
    ] {
        assert!(
            !text.contains(forbidden),
            "ci.yml must not contain {forbidden}"
        );
    }
}

#[test]
fn workflow_runs_phase_one_checks() {
    let text = workflow();
    for command in [
        "cargo fmt --all -- --check",
        "cargo clippy --locked --lib -- -D warnings",
        "cargo clippy --locked --lib --profile test -- -D warnings",
        "cargo test --locked --lib",
    ] {
        assert!(text.contains(command), "ci.yml must run {command}");
    }
}

#[test]
fn workflow_only_uses_first_party_actions() {
    let text = workflow();
    let uses = text
        .lines()
        .filter_map(|l| {
            l.trim()
                .strip_prefix("- uses:")
                .or_else(|| l.trim().strip_prefix("uses:"))
        })
        .map(str::trim)
        .collect::<Vec<_>>();
    assert!(!uses.is_empty(), "expected at least one action");
    for action in uses {
        assert!(
            action.starts_with("actions/"),
            "third-party action: {action}"
        );
    }
}

#[test]
fn build_doc_states_ci_scope() {
    let text = fs::read_to_string(root().join("docs/BUILD.md")).expect("docs/BUILD.md");
    for needle in ["## CI", "ubuntu-latest", "在本機執行", "#11"] {
        assert!(text.contains(needle), "docs/BUILD.md must mention {needle}");
    }
}
