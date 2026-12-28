//! Run metrics: one JSON line per event in `.context/metrics/runs.jsonl`.
//!
//! Why: after 55 tasks of a real project nobody could say *where the hours went* (builder vs
//! reviewer, compile vs agent time, which finding classes repeat, idle gaps). The data was
//! never recorded. These helpers record it as a side effect of tools the loop already calls
//! (`agent-live leave`, `learn`) plus two optional commands (`metrics time`, `metrics note`).
//!
//! Row kinds (field `kind`):
//! - `run`     — an agent finished: `agent, role, phase, task, start, end, secs, status`
//! - `cmd`     — one timed command: `task, name, start, secs, exit`
//! - `finding` — one reviewer finding: `report, task, round, class, repeat, finding, prevention`
//! - `note`    — free facts the loop knows: `task, role, round, level, strictReason, diffFiles,
//!   diffLines, waitSec, retry, status, tokensIn, tokensOut`
//!
//! Everything here is pure (values in, values out) so it is testable without a repo or a clock.

use crate::learn::Finding;
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;

/// Parse `YYYY-MM-DDTHH:MM:SS[.mmm]Z` into milliseconds since the Unix epoch.
pub fn parse_iso_ms(s: &str) -> Option<i64> {
    let s = s.trim().strip_suffix('Z')?;
    let (date, time) = s.split_once('T')?;
    let mut d = date.split('-');
    let (y, m, day): (i64, i64, i64) = (
        d.next()?.parse().ok()?,
        d.next()?.parse().ok()?,
        d.next()?.parse().ok()?,
    );
    if d.next().is_some() || !(1..=12).contains(&m) || !(1..=31).contains(&day) {
        return None;
    }
    let (hms, frac) = time.split_once('.').unwrap_or((time, "0"));
    let mut t = hms.split(':');
    let (h, mi, sec): (i64, i64, i64) = (
        t.next()?.parse().ok()?,
        t.next()?.parse().ok()?,
        t.next()?.parse().ok()?,
    );
    if t.next().is_some() || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    let milli: i64 = format!("{frac:0<3}")[..3].parse().ok()?;
    // days from civil (H. Hinnant), inverse of clock::civil_from_days
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    Some(((days * 86_400 + h * 3600 + mi * 60 + sec) * 1000) + milli)
}

/// Whole seconds between two ISO timestamps (never negative); `None` if either is invalid.
pub fn secs_between(start: &str, end: &str) -> Option<i64> {
    Some(((parse_iso_ms(end)? - parse_iso_ms(start)?) / 1000).max(0))
}

/// Dashboard noise that is not an agent run (`chat-<session>` rows from the prompt hook).
pub fn is_chat_agent(agent: &str) -> bool {
    agent.starts_with("chat-")
}

/// Row for an agent that left `agents-live.json`. `entry` is the state entry
/// (`agent, role, phase, task?, since`). `None` for chat rows or entries without a valid start.
pub fn run_row(entry: &Value, end: &str, status: &str) -> Option<Value> {
    let get = |k: &str| entry.get(k).and_then(Value::as_str);
    let agent = get("agent")?;
    if is_chat_agent(agent) {
        return None;
    }
    let start = get("since")?;
    let secs = secs_between(start, end)?;
    Some(json!({
        "kind": "run",
        "agent": agent,
        "role": get("role").unwrap_or(""),
        "phase": get("phase").unwrap_or(""),
        "task": get("task"),
        "start": start,
        "end": end,
        "secs": secs,
        "status": status,
    }))
}

/// Row for one timed command.
pub fn cmd_row(task: Option<&str>, name: &str, start: &str, secs: f64, exit: i32) -> Value {
    json!({
        "kind": "cmd",
        "task": task,
        "name": name,
        "start": start,
        "secs": (secs * 10.0).round() / 10.0,
        "exit": exit,
    })
}

/// `…-round-N-…` in a report file name → N.
pub fn round_of_report(name: &str) -> Option<u32> {
    let rest = name.split("-round-").nth(1)?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// Rows for the findings of one review report.
pub fn finding_rows(report: &str, task: &str, ts: &str, findings: &[Finding]) -> Vec<Value> {
    findings
        .iter()
        .map(|f| {
            json!({
                "kind": "finding",
                "ts": ts,
                "report": report,
                "task": task,
                "round": round_of_report(report),
                "class": f.class,
                "repeat": f.repeat,
                "finding": f.finding,
                "prevention": f.prevention,
            })
        })
        .collect()
}

/// Parse a JSONL body; bad lines are skipped (a half-written line must never break reporting).
pub fn parse_rows(text: &str) -> Vec<Value> {
    text.lines()
        .filter_map(|l| serde_json::from_str::<Value>(l.trim()).ok())
        .filter(Value::is_object)
        .collect()
}

fn kind(v: &Value) -> &str {
    v.get("kind").and_then(Value::as_str).unwrap_or("")
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn n(v: &Value, k: &str) -> f64 {
    v.get(k).and_then(Value::as_f64).unwrap_or(0.0)
}

/// Aggregate rows into the numbers the optimisation questions need.
///
/// `gap_min`: a stretch with no agent running for at least this many minutes counts as idle.
pub fn summarize(rows: &[Value], gap_min: i64) -> Value {
    // per role
    let mut by_role: BTreeMap<String, (u64, f64)> = BTreeMap::new();
    // per task: role → run count
    let mut by_task: BTreeMap<String, BTreeMap<String, u64>> = BTreeMap::new();
    let mut intervals: Vec<(i64, i64)> = Vec::new();
    let mut statuses: BTreeMap<String, u64> = BTreeMap::new();
    for r in rows.iter().filter(|r| kind(r) == "run") {
        let e = by_role.entry(s(r, "role").to_string()).or_default();
        e.0 += 1;
        e.1 += n(r, "secs");
        *statuses.entry(s(r, "status").to_string()).or_default() += 1;
        if let Some(t) = r.get("task").and_then(Value::as_str) {
            *by_task
                .entry(t.to_string())
                .or_default()
                .entry(s(r, "role").to_string())
                .or_default() += 1;
        }
        if let (Some(a), Some(b)) = (parse_iso_ms(s(r, "start")), parse_iso_ms(s(r, "end"))) {
            intervals.push((a, b.max(a)));
        }
    }
    // idle gaps = holes in the union of run intervals
    intervals.sort_unstable();
    let mut gaps = Vec::new();
    let mut idle_secs = 0i64;
    let mut busy_until: Option<i64> = None;
    for (a, b) in &intervals {
        if let Some(end) = busy_until
            && *a > end
        {
            let g = (a - end) / 1000;
            if g >= gap_min * 60 {
                idle_secs += g;
                gaps.push(json!({
                    "from": crate::clock::iso_from_millis(end),
                    "to": crate::clock::iso_from_millis(*a),
                    "mins": g / 60,
                }));
            }
        }
        busy_until = Some(busy_until.map_or(*b, |e| e.max(*b)));
    }
    let span_secs = match (intervals.first(), busy_until) {
        (Some((a, _)), Some(end)) => (end - a) / 1000,
        _ => 0,
    };

    // review rounds per task = number of reviewer runs; builder attempts likewise
    let mut rounds_hist: BTreeMap<u64, u64> = BTreeMap::new();
    for roles in by_task.values() {
        if let Some(c) = roles.get("reviewer") {
            *rounds_hist.entry(*c).or_default() += 1;
        }
    }

    // timed commands
    let mut cmds: BTreeMap<String, (u64, f64, f64, u64)> = BTreeMap::new();
    for r in rows.iter().filter(|r| kind(r) == "cmd") {
        let e = cmds.entry(s(r, "name").to_string()).or_default();
        e.0 += 1;
        e.1 += n(r, "secs");
        e.2 = e.2.max(n(r, "secs"));
        if n(r, "exit") != 0.0 {
            e.3 += 1;
        }
    }

    // findings
    let mut classes: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    for r in rows.iter().filter(|r| kind(r) == "finding") {
        let e = classes.entry(s(r, "class").to_string()).or_default();
        e.0 += 1;
        if r.get("repeat").and_then(Value::as_bool) == Some(true) {
            e.1 += 1;
        }
    }

    // notes → review level + wait
    let mut levels: BTreeMap<String, u64> = BTreeMap::new();
    let mut wait_secs = 0.0;
    for r in rows.iter().filter(|r| kind(r) == "note") {
        if let Some(l) = r.get("level").and_then(Value::as_str) {
            *levels.entry(l.to_string()).or_default() += 1;
        }
        wait_secs += n(r, "waitSec");
    }

    let mut longest: Vec<&Value> = rows.iter().filter(|r| kind(r) == "run").collect();
    longest.sort_by(|a, b| n(b, "secs").total_cmp(&n(a, "secs")));
    let longest: Vec<Value> = longest
        .into_iter()
        .take(5)
        .map(|r| json!({"agent": s(r, "agent"), "task": r.get("task"), "secs": n(r, "secs"), "status": s(r, "status")}))
        .collect();

    json!({
        "runs": by_role.values().map(|v| v.0).sum::<u64>(),
        "byRole": by_role.iter().map(|(k, v)| (k.clone(), json!({"runs": v.0, "secs": v.1}))).collect::<Map<_, _>>(),
        "statuses": statuses,
        "tasks": by_task.len(),
        "reviewRoundsHistogram": rounds_hist.iter().map(|(k, v)| (k.to_string(), json!(v))).collect::<Map<_, _>>(),
        "spanSecs": span_secs,
        "idleSecs": idle_secs,
        "idleGaps": gaps,
        "longestRuns": longest,
        "commands": cmds.iter().map(|(k, v)| (k.clone(), json!({
            "count": v.0, "totalSecs": (v.1 * 10.0).round() / 10.0,
            "avgSecs": (v.1 / v.0 as f64 * 10.0).round() / 10.0,
            "maxSecs": v.2, "failed": v.3,
        }))).collect::<Map<_, _>>(),
        "findingsByClass": classes.iter().map(|(k, v)| (k.clone(), json!({"count": v.0, "repeat": v.1}))).collect::<Map<_, _>>(),
        "reviewLevels": levels,
        "waitSecs": wait_secs,
    })
}

fn hours(secs: f64) -> String {
    format!("{:.1} giờ", secs / 3600.0)
}

/// Human-readable markdown of [`summarize`] output.
pub fn render_report(sum: &Value) -> String {
    let mut o = String::from("# Số liệu chạy\n\n");
    let runs = sum["runs"].as_u64().unwrap_or(0);
    if runs == 0 && sum["commands"].as_object().is_none_or(Map::is_empty) {
        o.push_str("Chưa có dòng nào trong `.context/metrics/runs.jsonl`.\n");
        return o;
    }
    let span = sum["spanSecs"].as_f64().unwrap_or(0.0);
    let idle = sum["idleSecs"].as_f64().unwrap_or(0.0);
    o.push_str(&format!(
        "- Số lượt agent: **{runs}** trên **{}** task\n- Khoảng thời gian: {} (không agent nào chạy ≥ ngưỡng: {}, {:.0}%)\n\n",
        sum["tasks"],
        hours(span),
        hours(idle),
        if span > 0.0 { idle / span * 100.0 } else { 0.0 }
    ));
    o.push_str("## Theo vai trò\n| Vai trò | Lượt | Giờ |\n|---|---|---|\n");
    if let Some(m) = sum["byRole"].as_object() {
        for (k, v) in m {
            o.push_str(&format!(
                "| {k} | {} | {} |\n",
                v["runs"],
                hours(v["secs"].as_f64().unwrap_or(0.0))
            ));
        }
    }
    if let Some(m) = sum["reviewRoundsHistogram"]
        .as_object()
        .filter(|m| !m.is_empty())
    {
        o.push_str("\n## Số vòng review mỗi task\n| Vòng | Số task |\n|---|---|\n");
        for (k, v) in m {
            o.push_str(&format!("| {k} | {v} |\n"));
        }
    }
    if let Some(m) = sum["commands"].as_object().filter(|m| !m.is_empty()) {
        o.push_str("\n## Thời gian từng lệnh\n| Lệnh | Lần | Tổng (s) | TB (s) | Lâu nhất (s) | Lỗi |\n|---|---|---|---|---|---|\n");
        for (k, v) in m {
            o.push_str(&format!(
                "| {k} | {} | {} | {} | {} | {} |\n",
                v["count"], v["totalSecs"], v["avgSecs"], v["maxSecs"], v["failed"]
            ));
        }
    }
    if let Some(m) = sum["findingsByClass"].as_object().filter(|m| !m.is_empty()) {
        o.push_str("\n## Finding theo loại\n| Loại | Số | Lặp lại |\n|---|---|---|\n");
        for (k, v) in m {
            o.push_str(&format!("| {k} | {} | {} |\n", v["count"], v["repeat"]));
        }
    }
    if let Some(m) = sum["reviewLevels"].as_object().filter(|m| !m.is_empty()) {
        let parts: Vec<String> = m.iter().map(|(k, v)| format!("{k}: {v}")).collect();
        o.push_str(&format!("\n## Mức soát\n{}\n", parts.join(" · ")));
    }
    if let Some(g) = sum["idleGaps"].as_array().filter(|g| !g.is_empty()) {
        o.push_str("\n## Khoảng trống không agent nào chạy\n| Từ | Đến | Phút |\n|---|---|---|\n");
        for x in g.iter().take(15) {
            o.push_str(&format!(
                "| {} | {} | {} |\n",
                x["from"], x["to"], x["mins"]
            ));
        }
    }
    o
}
