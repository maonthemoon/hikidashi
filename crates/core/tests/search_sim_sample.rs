use hikidashi_core::sim::{self, Report};
use std::path::Path;

const SAMPLE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/search_sim/sample/cases.toml");

#[test]
fn sample_has_only_the_intentional_failure() {
    let mut out = Vec::new();
    let report = sim::run(Path::new(SAMPLE), None, Some("folder-alias"), &mut out).unwrap();
    let out = String::from_utf8(out).unwrap();
    assert_eq!(report, Report { ok: 12, ng: 0, known_ng: 1 }, "{out}");
    assert!(out.contains("OK folder-alias\n  spec: K71, K107\n  #1 folder \"b0_pac\""), "{out}");
    assert!(out.ends_with("OK 12 / NG 0 / known NG 1\n"), "{out}");
}

#[test]
fn only_runs_the_selected_case_and_shows_known_failures() {
    let mut out = Vec::new();
    let report = sim::run(Path::new(SAMPLE), Some("known-ng-example"), None, &mut out).unwrap();
    let out = String::from_utf8(out).unwrap();
    assert_eq!(report, Report { ok: 0, ng: 0, known_ng: 1 }, "{out}");
    assert!(out.starts_with("NG known-ng-example: \"定例会議.xlsx\" at rank 1\n"), "{out}");
    assert!(out.contains("  #1 ChatGPT \"kaigi\""), "{out}");
}
