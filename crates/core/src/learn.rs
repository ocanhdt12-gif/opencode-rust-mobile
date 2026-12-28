//! Learn from review reports: `Patterns` lines → `.context/error-memory.md`.
//!
//! The reviewer is read-only (it may only write `.context/review-reports/`), so it
//! cannot update the error memory itself. It ends each FAIL report (and each PASS
//! at round ≥ 2) with one line per CRITICAL/MAJOR finding:
//!
//! ```text
//! class: missing-test | repeat: no | finding: <short> | prevention: <one sentence>
//! ```
//!
//! `opencode-tools learn --report <file>` reads those lines and, deterministically:
//! 1. adds a new entry to `## Entries` (Count 1), or bumps `Count` of the entry that
//!    has the same class + same prevention;
//! 2. when `Count ≥ threshold` (default 2) promotes it to one line in
//!    `## Standing Rules` (`- [class] prevention (×N)`, at most [`MAX_RULES`]);
//! 3. is idempotent: the same report is never counted twice.
//!
//! Everything here is pure text in → text out so it can be tested without a repo.

use std::collections::HashSet;

/// Allowed values for `class:`. Anything else is stored as `other` (with a warning).
pub const CLASSES: [&str; 10] = [
    "missing-test",
    "logic",
    "api-contract",
    "authz-tenant",
    "data-migration",
    "lint-format",
    "docs-spec",
    "scope",
    "perf",
    "other",
];

/// Max number of auto-written lines under `## Standing Rules`.
pub const MAX_RULES: usize = 15;

const RULES_NOTE: &str = "_Rule do `opencode-tools learn` ghi khi một lỗi lặp lại (`Count ≥ 2`). Giữ ≤ 15 dòng, mỗi rule 1 câu._";
const PLACEHOLDER_RULES: &str = "_Chưa có rule nào._";
const PLACEHOLDER_ENTRIES: &str = "_Errors encountered";

/// One `Patterns` line of a review report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub class: String,
    pub repeat: Option<bool>,
    pub finding: String,
    pub prevention: String,
}

/// Context of one `learn` call.
#[derive(Debug, Clone)]
pub struct Ctx<'a> {
    /// Report file name (used for idempotence and traceability).
    pub report: &'a str,
    /// `layer-N/task-NN` (or any label).
    pub task: &'a str,
    /// `YYYY-MM-DD`.
    pub date: &'a str,
    /// Promote to a Standing Rule when `Count ≥ threshold`.
    pub threshold: u32,
}

/// What a `learn` call did (each item is `[class] prevention`).
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub added: Vec<String>,
    pub bumped: Vec<String>,
    pub promoted: Vec<String>,
    pub skipped: Vec<String>,
    pub warnings: Vec<String>,
}

/// `layer-3-task-02-round-2-review.md` → `layer-3/task-02`; otherwise the stem
/// without the `-round-N-review` suffix.
pub fn task_from_report_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let stem = base.strip_suffix(".md").unwrap_or(base);
    let stem = stem.split("-round-").next().unwrap_or(stem);
    if let Some(rest) = stem.strip_prefix("layer-")
        && let Some((layer, task)) = rest.split_once("-task-")
        && !layer.is_empty()
        && !task.is_empty()
    {
        return format!("layer-{layer}/task-{task}");
    }
    stem.to_string()
}

/// Lower-case alphanumerics separated by single spaces (dedupe key).
pub fn norm(s: &str) -> String {
    s.chars()
        .flat_map(|c| {
            if c.is_alphanumeric() {
                c.to_lowercase().collect::<Vec<_>>()
            } else {
                vec![' ']
            }
        })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn strip_marks(s: &str) -> &str {
    s.trim_start_matches(|c: char| matches!(c, '-' | '*' | '+' | '>' | '`') || c.is_whitespace())
}

fn clean_line(raw: &str) -> String {
    let mut s = strip_marks(raw);
    // numbered list: "1." / "2)"
    let digits = s.chars().take_while(char::is_ascii_digit).count();
    if digits > 0 {
        let rest = &s[digits..];
        if let Some(r) = rest.strip_prefix('.').or_else(|| rest.strip_prefix(')')) {
            s = strip_marks(r);
        }
    }
    s.trim_end_matches(|c: char| c == '`' || c == '*' || c.is_whitespace())
        .to_string()
}

fn split_fields(line: &str) -> Vec<(String, String)> {
    let mut fields: Vec<(String, String)> = Vec::new();
    for seg in line.split('|') {
        let seg = seg.trim();
        if let Some((k, v)) = seg.split_once(':') {
            let key = k.trim().to_lowercase();
            if matches!(
                key.as_str(),
                "class" | "repeat" | "finding" | "error" | "prevention"
            ) {
                fields.push((key, v.trim().to_string()));
                continue;
            }
        }
        if let Some(last) = fields.last_mut() {
            last.1.push_str(" | ");
            last.1.push_str(seg);
        }
    }
    fields
}

/// Extract `Patterns` lines from a review report (heading format does not matter).
pub fn parse_patterns(report: &str) -> (Vec<Finding>, Vec<String>) {
    let mut out = Vec::new();
    let mut warnings = Vec::new();
    let mut seen = HashSet::new();
    for raw in report.lines() {
        let line = clean_line(raw);
        if !line.to_lowercase().starts_with("class:") {
            continue;
        }
        let fields = split_fields(&line);
        let get = |k: &str| {
            fields
                .iter()
                .find(|(key, _)| key == k)
                .map(|(_, v)| v.trim().to_string())
        };
        let class = get("class").unwrap_or_default().to_lowercase();
        if class.starts_with('<') || class.is_empty() {
            continue; // template placeholder, not a real finding
        }
        let prevention = get("prevention").unwrap_or_default();
        if prevention.is_empty() || prevention.starts_with('<') {
            warnings.push(format!("bỏ qua dòng thiếu prevention: {line}"));
            continue;
        }
        let class = if CLASSES.contains(&class.as_str()) {
            class
        } else {
            warnings.push(format!("class '{class}' không hợp lệ → other"));
            "other".to_string()
        };
        let repeat = get("repeat")
            .map(|v| v.to_lowercase())
            .and_then(|v| match v.as_str() {
                "yes" | "true" | "có" | "co" => Some(true),
                "no" | "false" | "không" | "khong" => Some(false),
                _ => None,
            });
        let finding = get("finding").or_else(|| get("error")).unwrap_or_default();
        if seen.insert(format!("{class}|{}", norm(&prevention))) {
            out.push(Finding {
                class,
                repeat,
                finding,
                prevention,
            });
        }
    }
    (out, warnings)
}

// ───────────────────────── markdown editing ─────────────────────────

fn heading_idx(lines: &[String], prefix: &str) -> Option<usize> {
    lines
        .iter()
        .position(|l| l.trim_start().starts_with(prefix))
}

fn section_end(lines: &[String], start: usize) -> usize {
    lines
        .iter()
        .enumerate()
        .skip(start + 1)
        .find(|(_, l)| l.starts_with("## "))
        .map_or(lines.len(), |(i, _)| i)
}

fn block_end(lines: &[String], start: usize) -> usize {
    lines
        .iter()
        .enumerate()
        .skip(start + 1)
        .find(|(_, l)| l.starts_with("### ") || l.starts_with("## "))
        .map_or(lines.len(), |(i, _)| i)
}

fn last_content(lines: &[String], start: usize, end: usize) -> usize {
    (start..end)
        .rev()
        .find(|&i| !lines[i].trim().is_empty())
        .unwrap_or(start)
}

fn field_value(line: &str, field: &str) -> Option<String> {
    line.trim_start()
        .strip_prefix(&format!("- **{field}:**"))
        .map(|v| v.trim().to_string())
}

fn get_field(lines: &[String], start: usize, field: &str) -> Option<String> {
    let end = block_end(lines, start);
    lines[start..end].iter().find_map(|l| field_value(l, field))
}

fn set_field(lines: &mut Vec<String>, start: usize, field: &str, value: &str) {
    let end = block_end(lines, start);
    let text = format!("- **{field}:** {value}");
    if let Some(i) = (start..end).find(|&i| field_value(&lines[i], field).is_some()) {
        lines[i] = text;
    } else {
        let at = last_content(lines, start, end) + 1;
        lines.insert(at, text);
    }
}

fn entry_starts(lines: &[String]) -> Vec<usize> {
    let Some(h) = heading_idx(lines, "## Entries") else {
        return Vec::new();
    };
    lines
        .iter()
        .enumerate()
        .skip(h + 1)
        .filter(|(_, l)| l.trim_start().starts_with("### Error"))
        .map(|(i, _)| i)
        .collect()
}

fn next_entry_number(lines: &[String]) -> u32 {
    entry_starts(lines)
        .into_iter()
        .filter_map(|i| {
            let t = lines[i].trim_start().trim_start_matches("### Error").trim();
            let d: String = t.chars().take_while(char::is_ascii_digit).collect();
            d.parse::<u32>().ok()
        })
        .max()
        .unwrap_or(0)
        + 1
}

fn ensure_sections(lines: &mut Vec<String>) {
    if heading_idx(lines, "## Entries").is_none() {
        if lines.last().is_some_and(|l| !l.trim().is_empty()) {
            lines.push(String::new());
        }
        lines.push("## Entries".into());
        lines.push(String::new());
    }
    if heading_idx(lines, "## Standing Rules").is_none() {
        let at = heading_idx(lines, "## Entries").unwrap_or(lines.len());
        lines.splice(at..at, ["## Standing Rules".to_string(), String::new()]);
    }
}

fn promote(lines: &mut Vec<String>, class: &str, prevention: &str, count: u32, out: &mut Outcome) {
    let Some(h) = heading_idx(lines, "## Standing Rules") else {
        return;
    };
    let end = section_end(lines, h);
    let prefix = format!("- [{class}] {prevention} (×");
    if let Some(i) = (h..end).find(|&i| lines[i].starts_with(&prefix)) {
        lines[i] = format!("{prefix}{count})");
        return;
    }
    let rules = (h..end).filter(|&i| lines[i].starts_with("- [")).count();
    if rules >= MAX_RULES {
        out.warnings.push(format!(
            "Standing Rules đã đủ {MAX_RULES} dòng, chưa thêm [{class}] {prevention}; hãy gộp tay"
        ));
        return;
    }
    let mut at = (h..end)
        .rev()
        .find(|&i| lines[i].starts_with("- ["))
        .map(|i| i + 1);
    if at.is_none()
        && let Some(i) = (h..end).find(|&i| lines[i].starts_with(PLACEHOLDER_RULES))
    {
        lines[i] = RULES_NOTE.to_string();
        if lines.get(i + 1).is_none_or(|l| !l.trim().is_empty()) {
            lines.insert(i + 1, String::new());
        }
        at = Some(i + 2);
    }
    let at = at.unwrap_or_else(|| last_content(lines, h, end) + 1);
    lines.insert(at, format!("{prefix}{count})"));
    if lines
        .get(at + 1)
        .is_some_and(|l| !l.trim().is_empty() && !l.starts_with("- ["))
    {
        lines.insert(at + 1, String::new());
    }
    out.promoted.push(format!("[{class}] {prevention}"));
}

fn push_unique(csv: &str, item: &str) -> String {
    if csv.split(',').any(|x| x.trim() == item) {
        csv.to_string()
    } else if csv.trim().is_empty() {
        item.to_string()
    } else {
        format!("{csv}, {item}")
    }
}

/// Apply the findings of one report to the error-memory text.
pub fn apply(memory: &str, findings: &[Finding], ctx: &Ctx) -> (String, Outcome) {
    let mut lines: Vec<String> = memory.lines().map(str::to_string).collect();
    let mut out = Outcome::default();
    ensure_sections(&mut lines);

    for f in findings {
        let label = format!("[{}] {}", f.class, f.prevention);
        let key = format!("{}|{}", norm(&f.class), norm(&f.prevention));
        let existing = entry_starts(&lines).into_iter().find(|&s| {
            let c = get_field(&lines, s, "Class").unwrap_or_default();
            let p = get_field(&lines, s, "Prevention").unwrap_or_default();
            format!("{}|{}", norm(&c), norm(&p)) == key
        });
        let count = if let Some(s) = existing {
            let reports = get_field(&lines, s, "Reports").unwrap_or_default();
            if reports.split(',').any(|r| r.trim() == ctx.report) {
                out.skipped.push(format!("{label} (report đã được tính)"));
                continue;
            }
            let count = get_field(&lines, s, "Count")
                .and_then(|v| {
                    v.split_whitespace()
                        .next()
                        .and_then(|n| n.parse::<u32>().ok())
                })
                .unwrap_or(1)
                + 1;
            let tasks = push_unique(&get_field(&lines, s, "Task").unwrap_or_default(), ctx.task);
            set_field(&mut lines, s, "Count", &count.to_string());
            set_field(&mut lines, s, "Task", &tasks);
            set_field(&mut lines, s, "Reports", &push_unique(&reports, ctx.report));
            out.bumped.push(label.clone());
            count
        } else {
            if let Some(h) = heading_idx(&lines, "## Entries") {
                let end = section_end(&lines, h);
                if let Some(i) = (h..end).find(|&i| lines[i].starts_with(PLACEHOLDER_ENTRIES)) {
                    lines.remove(i);
                }
            }
            let n = next_entry_number(&lines);
            let count = if f.repeat == Some(true) { 2 } else { 1 };
            if lines.last().is_some_and(|l| !l.trim().is_empty()) {
                lines.push(String::new());
            }
            let error = if f.finding.is_empty() {
                "(reviewer không mô tả)"
            } else {
                f.finding.as_str()
            };
            lines.extend([
                format!("### Error {n}"),
                format!("- **Date:** {}", ctx.date),
                format!("- **Task:** {}", ctx.task),
                format!("- **Class:** {}", f.class),
                format!("- **Count:** {count}"),
                format!("- **Error:** {error}"),
                format!("- **Prevention:** {}", f.prevention),
                format!("- **Reports:** {}", ctx.report),
            ]);
            out.added.push(label.clone());
            count
        };
        if count >= ctx.threshold {
            promote(&mut lines, &f.class, &f.prevention, count, &mut out);
        }
    }

    let mut text = lines.join("\n");
    text.push('\n');
    (text, out)
}
