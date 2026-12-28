//! Golden tests for `metrics` (run rows, finding rows, summary, report).

use opencode_core::clock;
use opencode_core::learn::Finding;
use opencode_core::metrics::{self, parse_iso_ms, secs_between};
use serde_json::{Value, json};

#[test]
fn parse_iso_roundtrips_clock_output() {
    for ms in [
        0_i64,
        1_000,
        951_782_400_123,
        1_798_449_523_598,
        4_102_444_800_000,
    ] {
        assert_eq!(
            parse_iso_ms(&clock::iso_from_millis(ms)),
            Some(ms),
            "ms={ms}"
        );
    }
    // leap day + no millis + garbage
    assert_eq!(
        parse_iso_ms("2024-02-29T12:00:00Z"),
        Some(1_709_208_000_000)
    );
    for bad in [
        "",
        "2026-13-01T00:00:00Z",
        "2026-12-28 10:00:00",
        "2026-12-28T25:00:00Z",
        "x",
    ] {
        assert_eq!(parse_iso_ms(bad), None, "{bad}");
    }
}

#[test]
fn secs_between_is_never_negative() {
    assert_eq!(
        secs_between("2026-12-28T10:00:00.000Z", "2026-12-28T10:02:30.900Z"),
        Some(150)
    );
    assert_eq!(
        secs_between("2026-12-28T10:05:00Z", "2026-12-28T10:00:00Z"),
        Some(0)
    );
    assert_eq!(secs_between("nope", "2026-12-28T10:00:00Z"), None);
}

fn entry(agent: &str, role: &str, task: Option<&str>, since: &str) -> Value {
    json!({"agent": agent, "role": role, "phase": "building", "task": task, "since": since})
}

#[test]
fn run_row_from_leaving_agent_and_skips_chat_or_bad_entries() {
    let e = entry(
        "builder-1",
        "builder",
        Some("layer-1/task-01"),
        "2026-12-28T10:00:00.000Z",
    );
    let r = metrics::run_row(&e, "2026-12-28T10:30:00.000Z", "done").unwrap();
    assert_eq!(r["kind"], "run");
    assert_eq!(r["secs"], 1800);
    assert_eq!(r["task"], "layer-1/task-01");
    assert_eq!(r["status"], "done");
    // chat rows from the prompt hook are dashboard noise
    assert!(
        metrics::run_row(
            &entry("chat-ab12", "merger", None, "2026-12-28T10:00:00Z"),
            "2026-12-28T10:01:00Z",
            "done"
        )
        .is_none()
    );
    // no valid start → nothing to measure
    assert!(
        metrics::run_row(
            &entry("b", "builder", None, "garbage"),
            "2026-12-28T10:01:00Z",
            "done"
        )
        .is_none()
    );
    // task may be absent → null, still recorded
    assert!(
        metrics::run_row(
            &entry("b", "builder", None, "2026-12-28T10:00:00Z"),
            "2026-12-28T10:01:00Z",
            "done"
        )
        .unwrap()["task"]
            .is_null()
    );
}

#[test]
fn round_of_report_and_finding_rows() {
    assert_eq!(
        metrics::round_of_report("layer-3-task-02-round-2-review.md"),
        Some(2)
    );
    assert_eq!(metrics::round_of_report("whatever.md"), None);
    let f = vec![Finding {
        class: "logic".into(),
        repeat: Some(true),
        finding: "x".into(),
        prevention: "p".into(),
    }];
    let rows = metrics::finding_rows(
        "layer-3-task-02-round-2-review.md",
        "layer-3/task-02",
        "T",
        &f,
    );
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["round"], 2);
    assert_eq!(rows[0]["repeat"], true);
    assert_eq!(rows[0]["class"], "logic");
}

#[test]
fn parse_rows_skips_broken_and_non_object_lines() {
    let rows =
        metrics::parse_rows("{\"kind\":\"run\"}\n{half written\n[1,2]\n\n{\"kind\":\"cmd\"}\n");
    assert_eq!(rows.len(), 2);
}

fn run(agent: &str, role: &str, task: &str, a: &str, b: &str) -> Value {
    metrics::run_row(&entry(agent, role, Some(task), a), b, "done").unwrap()
}

#[test]
fn summarize_roles_rounds_idle_gaps_commands_findings() {
    let mut rows = vec![
        // task 1: 1 builder, 3 reviewer rounds; task 2: 1 builder, 1 reviewer
        run(
            "b1",
            "builder",
            "t1",
            "2026-12-28T08:00:00Z",
            "2026-12-28T08:30:00Z",
        ),
        run(
            "r1",
            "reviewer",
            "t1",
            "2026-12-28T08:30:00Z",
            "2026-12-28T08:40:00Z",
        ),
        run(
            "r2",
            "reviewer",
            "t1",
            "2026-12-28T08:40:00Z",
            "2026-12-28T08:50:00Z",
        ),
        run(
            "r3",
            "reviewer",
            "t1",
            "2026-12-28T08:50:00Z",
            "2026-12-28T09:00:00Z",
        ),
        // 2 h gap (machine asleep), then task 2 — plus an overlapping parallel run (no gap)
        run(
            "b2",
            "builder",
            "t2",
            "2026-12-28T11:00:00Z",
            "2026-12-28T11:20:00Z",
        ),
        run(
            "b3",
            "builder",
            "t2",
            "2026-12-28T11:05:00Z",
            "2026-12-28T11:10:00Z",
        ),
        run(
            "r4",
            "reviewer",
            "t2",
            "2026-12-28T11:20:00Z",
            "2026-12-28T11:25:00Z",
        ),
        // 3 min hole → below the 10-minute threshold, must not count
        run(
            "b4",
            "builder",
            "t3",
            "2026-12-28T11:28:00Z",
            "2026-12-28T11:30:00Z",
        ),
    ];
    rows.push(metrics::cmd_row(Some("t1"), "cargo clippy", "T", 100.04, 0));
    rows.push(metrics::cmd_row(Some("t1"), "cargo clippy", "T", 50.0, 101));
    rows.push(json!({"kind": "finding", "class": "logic", "repeat": true}));
    rows.push(json!({"kind": "finding", "class": "logic", "repeat": false}));
    rows.push(json!({"kind": "finding", "class": "scope"}));
    rows.push(json!({"kind": "note", "level": "STRICT", "waitSec": 600}));
    rows.push(json!({"kind": "note", "level": "STRICT"}));
    rows.push(json!({"kind": "note", "level": "FAST", "waitSec": 60}));

    let s = metrics::summarize(&rows, 10);
    assert_eq!(s["runs"], 8);
    assert_eq!(s["tasks"], 3);
    assert_eq!(s["byRole"]["reviewer"]["runs"], 4);
    assert_eq!(s["byRole"]["reviewer"]["secs"], 2100.0); // 3×10 min + 5 min
    assert_eq!(s["byRole"]["builder"]["runs"], 4);
    // review rounds: t1 has 3, t2 has 1 (t3 has no reviewer run)
    assert_eq!(s["reviewRoundsHistogram"]["3"], 1);
    assert_eq!(s["reviewRoundsHistogram"]["1"], 1);
    // one idle gap: 09:00 → 11:00 = 120 min
    assert_eq!(s["idleGaps"].as_array().unwrap().len(), 1);
    assert_eq!(s["idleGaps"][0]["mins"], 120);
    assert_eq!(s["idleSecs"], 7200);
    assert_eq!(s["spanSecs"], 3 * 3600 + 30 * 60); // 08:00 → 11:30
    // commands
    assert_eq!(s["commands"]["cargo clippy"]["count"], 2);
    assert_eq!(s["commands"]["cargo clippy"]["totalSecs"], 150.0);
    assert_eq!(s["commands"]["cargo clippy"]["maxSecs"], 100.0);
    assert_eq!(s["commands"]["cargo clippy"]["failed"], 1);
    // findings / levels / wait
    assert_eq!(s["findingsByClass"]["logic"]["count"], 2);
    assert_eq!(s["findingsByClass"]["logic"]["repeat"], 1);
    assert_eq!(s["findingsByClass"]["scope"]["repeat"], 0);
    assert_eq!(s["reviewLevels"]["STRICT"], 2);
    assert_eq!(s["waitSecs"], 660.0);
    assert_eq!(s["longestRuns"][0]["agent"], "b1");
}

#[test]
fn summarize_empty_and_report_render() {
    let s = metrics::summarize(&[], 10);
    assert_eq!(s["runs"], 0);
    assert!(metrics::render_report(&s).contains("Chưa có dòng nào"));

    let rows = vec![
        run(
            "b1",
            "builder",
            "t1",
            "2026-12-28T08:00:00Z",
            "2026-12-28T09:00:00Z",
        ),
        run(
            "r1",
            "reviewer",
            "t1",
            "2026-12-28T12:00:00Z",
            "2026-12-28T12:30:00Z",
        ),
        metrics::cmd_row(None, "cargo test", "T", 12.0, 0),
    ];
    let md = metrics::render_report(&metrics::summarize(&rows, 10));
    for needle in [
        "| builder | 1 | 1.0 giờ |",
        "| reviewer | 1 | 0.5 giờ |",
        "cargo test",
        "Khoảng trống",
        "180",
    ] {
        assert!(md.contains(needle), "thiếu {needle:?} trong:\n{md}");
    }
}
