//! Golden tests for `learn` (review `Patterns` → `.context/error-memory.md`).

use opencode_core::learn::{self, Ctx, MAX_RULES};

/// Same shape as the template's `.context/error-memory.md` (Rust templates).
const SKELETON: &str = "# Error Memory

## Purpose
Log errors.

## Format

```markdown
### Error {N}
- **Date:** YYYY-MM-DD
- **Class:** {missing-test | logic}
```

## Standing Rules

_Chưa có rule nào._ Rule được thêm khi một lỗi lặp lại.

> Ghi chú cũ.

## Entries

_Errors encountered during this project will be logged below._
";

fn ctx<'a>(report: &'a str, task: &'a str) -> Ctx<'a> {
    Ctx {
        report,
        task,
        date: "2026-12-28",
        threshold: 2,
    }
}

/// Number of real entries (after `## Entries`; the Format block also has an `### Error {N}`).
fn entries(text: &str) -> usize {
    text.split("## Entries")
        .nth(1)
        .map_or(0, |t| t.matches("\n### Error ").count())
}

fn findings(report: &str) -> Vec<learn::Finding> {
    learn::parse_patterns(report).0
}

const REPORT_A: &str = "# Review\n\n## Findings\n- [MAJOR] thiếu test\n\n## Patterns\n- class: missing-test | repeat: no | finding: thiếu test cho nhánh lỗi | prevention: Mỗi nhánh lỗi có 1 test.\n- class: authz-tenant | repeat: no | finding: quên lọc tenant | prevention: Mọi truy vấn lọc theo tenant.\n\n## Verdict\n❌ FAIL\n";

#[test]
fn parse_reads_patterns_in_any_heading_style_and_skips_placeholders() {
    let report = "**Patterns**\n1. `class: logic | repeat: yes | finding: a | prevention: b`\n* class: <missing-test | logic> | repeat: no | prevention: <x>\n- Class: perf | prevention: đo trước khi tối ưu\nvăn bản thường\n";
    let (f, w) = learn::parse_patterns(report);
    assert_eq!(f.len(), 2, "placeholder line must be ignored: {f:?}");
    assert_eq!(f[0].class, "logic");
    assert_eq!(f[0].repeat, Some(true));
    assert_eq!(f[0].finding, "a");
    assert_eq!(f[1].class, "perf");
    assert_eq!(f[1].repeat, None);
    assert!(w.is_empty());
}

#[test]
fn parse_warns_on_unknown_class_and_missing_prevention() {
    let report =
        "class: banana | repeat: no | prevention: p\nclass: logic | repeat: no | finding: f\n";
    let (f, w) = learn::parse_patterns(report);
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].class, "other");
    assert_eq!(w.len(), 2, "{w:?}");
}

#[test]
fn parse_keeps_pipe_inside_text_and_dedupes_within_report() {
    let report = "class: logic | finding: a | b | prevention: kiểm x | y\nclass: logic | prevention: kiểm x | y!\n";
    let f = findings(report);
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].finding, "a | b");
    assert_eq!(f[0].prevention, "kiểm x | y");
}

#[test]
fn task_from_report_name_cases() {
    assert_eq!(
        learn::task_from_report_name("layer-3-task-02-round-2-review.md"),
        "layer-3/task-02"
    );
    assert_eq!(
        learn::task_from_report_name(".context/review-reports/layer-10-task-04-round-5-review.md"),
        "layer-10/task-04"
    );
    assert_eq!(
        learn::task_from_report_name("feature-x-phase-1-task-01-round-1-review.md"),
        "feature-x-phase-1-task-01"
    );
}

#[test]
fn first_report_adds_entries_and_removes_placeholder_but_does_not_promote() {
    let name = "layer-1-task-01-round-1-review.md";
    let (text, out) = learn::apply(SKELETON, &findings(REPORT_A), &ctx(name, "layer-1/task-01"));
    assert_eq!(out.added.len(), 2);
    assert!(out.bumped.is_empty() && out.promoted.is_empty());
    assert!(text.contains("### Error 1"));
    assert!(text.contains("### Error 2"));
    assert!(text.contains("- **Count:** 1"));
    assert!(text.contains(&format!("- **Reports:** {name}")));
    assert!(!text.contains("_Errors encountered"), "placeholder must go");
    // Format block (before ## Entries) untouched, numbering starts at 1
    assert!(text.contains("### Error {N}"));
    assert!(text.contains("_Chưa có rule nào._"));
}

#[test]
fn second_report_bumps_count_and_promotes_to_standing_rule() {
    let (t1, _) = learn::apply(
        SKELETON,
        &findings(REPORT_A),
        &ctx("layer-1-task-01-round-1-review.md", "layer-1/task-01"),
    );
    let (t2, out) = learn::apply(
        &t1,
        &findings(REPORT_A),
        &ctx("layer-2-task-03-round-2-review.md", "layer-2/task-03"),
    );
    assert_eq!(out.bumped.len(), 2, "{out:?}");
    assert_eq!(out.promoted.len(), 2);
    assert!(t2.contains("- **Count:** 2"));
    assert!(t2.contains("- **Task:** layer-1/task-01, layer-2/task-03"));
    assert!(t2.contains("- [missing-test] Mỗi nhánh lỗi có 1 test. (×2)"));
    assert!(t2.contains("- [authz-tenant] Mọi truy vấn lọc theo tenant. (×2)"));
    assert!(!t2.contains("_Chưa có rule nào._"), "placeholder replaced");
    assert!(t2.contains("`opencode-tools learn`"));
    // rules sit inside ## Standing Rules, before ## Entries
    let rules = t2.find("- [missing-test]").unwrap();
    assert!(t2.find("## Standing Rules").unwrap() < rules);
    assert!(rules < t2.find("## Entries").unwrap());
    // still only two entries
    assert_eq!(entries(&t2), 2);
}

#[test]
fn same_report_twice_is_idempotent() {
    let c = ctx("layer-1-task-01-round-1-review.md", "layer-1/task-01");
    let (t1, _) = learn::apply(SKELETON, &findings(REPORT_A), &c);
    let (t2, out) = learn::apply(&t1, &findings(REPORT_A), &c);
    assert_eq!(t1, t2);
    assert_eq!(out.skipped.len(), 2);
    assert!(out.added.is_empty() && out.bumped.is_empty());
}

#[test]
fn bump_updates_existing_standing_rule_count() {
    let mut text = SKELETON.to_string();
    for (i, r) in ["r1", "r2", "r3"].iter().enumerate() {
        let (t, _) = learn::apply(
            &text,
            &findings(REPORT_A),
            &ctx(
                &format!("{r}-round-1-review.md"),
                &format!("layer-1/task-0{i}"),
            ),
        );
        text = t;
    }
    assert!(text.contains("(×3)"), "{text}");
    assert_eq!(
        text.matches("- [missing-test]").count(),
        1,
        "no duplicate rule"
    );
}

#[test]
fn repeat_yes_on_new_finding_starts_at_count_two_and_promotes() {
    let report = "class: scope | repeat: yes | finding: sửa file ngoài task | prevention: Chỉ sửa file trong task.\n";
    let (text, out) = learn::apply(
        SKELETON,
        &findings(report),
        &ctx("a-round-1-review.md", "t"),
    );
    assert_eq!(out.added.len(), 1);
    assert_eq!(out.promoted.len(), 1);
    assert!(text.contains("- **Count:** 2"));
    assert!(text.contains("- [scope] Chỉ sửa file trong task. (×2)"));
}

#[test]
fn standing_rules_are_capped() {
    let mut text = SKELETON.to_string();
    for i in 0..(MAX_RULES + 2) {
        let report = format!(
            "class: logic | repeat: yes | finding: f{i} | prevention: quy tắc số {i} khác nhau\n"
        );
        let (t, out) = learn::apply(
            &text,
            &findings(&report),
            &ctx(&format!("r{i}-round-1-review.md"), "t"),
        );
        text = t;
        if i >= MAX_RULES {
            assert!(
                out.warnings.iter().any(|w| w.contains("đủ")),
                "expected cap warning at {i}: {out:?}"
            );
        }
    }
    assert_eq!(text.matches("\n- [logic]").count(), MAX_RULES);
    // entries are still recorded even when the rule list is full
    assert_eq!(entries(&text), MAX_RULES + 2);
}

#[test]
fn creates_missing_sections() {
    let (text, out) = learn::apply(
        "# Error Memory\n",
        &findings("class: perf | prevention: đo trước khi tối ưu\n"),
        &ctx("x-round-1-review.md", "t"),
    );
    assert_eq!(out.added.len(), 1);
    assert!(text.contains("## Standing Rules"));
    assert!(text.contains("## Entries"));
    assert!(text.contains("### Error 1"));
}

#[test]
fn threshold_one_promotes_immediately() {
    let c = Ctx {
        threshold: 1,
        ..ctx("a-round-1-review.md", "t")
    };
    let (text, out) = learn::apply(SKELETON, &findings(REPORT_A), &c);
    assert_eq!(out.promoted.len(), 2);
    assert!(text.contains("(×1)"));
}
