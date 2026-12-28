//! `metrics` — run metrics in `.context/metrics/runs.jsonl` (see `opencode_core::metrics`).
//!
//! Recorded automatically (no agent effort): every agent run (`agent-live leave|clear` and the
//! Claude Code hook) and every reviewer finding (`learn`). Optional, by the dispatcher/builder:
//!   `metrics time --task T --name "cargo clippy" -- cargo clippy ...`  (times a command, passes
//!   its output and exit code through) and `metrics note ...` (level, diff size, wait, tokens).
//! `metrics report` turns the file into tables. Recording is best-effort: a failure here must
//! never block the loop.

use clap::{Args as ClapArgs, Subcommand};
use opencode_core::{clock, fsx, git, metrics};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::time::Instant;

#[derive(ClapArgs)]
pub struct Args {
    #[command(subcommand)]
    cmd: Cmd,
    /// Repo root (a worktree path is resolved to its main repo). Default: auto-detect.
    #[arg(long, global = true)]
    repo: Option<PathBuf>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run a command, record how long it took, keep its output and exit code.
    Time {
        #[arg(long)]
        task: Option<String>,
        /// Label in the report (default: first two words of the command).
        #[arg(long)]
        name: Option<String>,
        #[arg(trailing_var_arg = true, allow_hyphen_values = true, required = true)]
        command: Vec<String>,
    },
    /// Record facts the loop knows (review level, diff size, waiting time, tokens, retry).
    Note {
        #[arg(long)]
        task: Option<String>,
        #[arg(long)]
        role: Option<String>,
        #[arg(long)]
        round: Option<u32>,
        /// FAST | NORMAL | STRICT
        #[arg(long)]
        level: Option<String>,
        /// Which STRICT condition matched.
        #[arg(long)]
        strict_reason: Option<String>,
        #[arg(long)]
        diff_files: Option<u32>,
        #[arg(long)]
        diff_lines: Option<u32>,
        /// Seconds spent waiting (machine asleep, network, CI, human).
        #[arg(long)]
        wait_sec: Option<u32>,
        #[arg(long)]
        tokens_in: Option<u64>,
        #[arg(long)]
        tokens_out: Option<u64>,
        /// This run was an automatic re-run.
        #[arg(long)]
        retry: bool,
        /// done | interrupted | timeout
        #[arg(long)]
        status: Option<String>,
    },
    /// Summarise the file as markdown (or `--json`).
    Report {
        /// Minutes without any agent running that count as an idle gap.
        #[arg(long, default_value_t = 10)]
        gap_min: i64,
        #[arg(long)]
        json: bool,
    },
}

pub fn runs_file(repo: &Path) -> PathBuf {
    repo.join(".context").join("metrics").join("runs.jsonl")
}

/// Append rows (one JSON line each) under the file lock. Best-effort: errors are returned, callers ignore.
pub fn append_rows(repo: &Path, rows: &[Value]) -> anyhow::Result<()> {
    if rows.is_empty() {
        return Ok(());
    }
    let file = runs_file(repo);
    fsx::with_lock(&file, || {
        use std::io::Write;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&file)?;
        let mut buf = String::new();
        for r in rows {
            buf.push_str(&serde_json::to_string(r)?);
            buf.push('\n');
        }
        f.write_all(buf.as_bytes())?;
        Ok(())
    })
}

/// Has a finding row for this report been written already? (keeps `learn` idempotent)
pub fn has_report(repo: &Path, report: &str) -> bool {
    std::fs::read_to_string(runs_file(repo))
        .map(|t| {
            metrics::parse_rows(&t).iter().any(|r| {
                r.get("kind").and_then(Value::as_str) == Some("finding")
                    && r.get("report").and_then(Value::as_str) == Some(report)
            })
        })
        .unwrap_or(false)
}

/// Record the agents that disappeared between `before` and `after` as finished runs.
/// Best-effort and silent: never blocks the loop.
pub fn record_leaves(repo: &Path, before: &[Value], after: &[Value], status: &str) {
    let still: std::collections::HashSet<&str> = after
        .iter()
        .filter_map(|a| a.get("agent").and_then(Value::as_str))
        .collect();
    let now = clock::now_iso();
    let rows: Vec<Value> = before
        .iter()
        .filter(|a| {
            a.get("agent")
                .and_then(Value::as_str)
                .is_some_and(|n| !still.contains(n))
        })
        .filter_map(|a| metrics::run_row(a, &now, status))
        .collect();
    let _ = append_rows(repo, &rows);
}

fn fail(msg: &str) -> ! {
    eprintln!("⚠ metrics: {msg}");
    std::process::exit(1);
}

pub fn run(args: Args) -> anyhow::Result<()> {
    let repo = git::repo_root(args.repo.as_deref());
    match args.cmd {
        Cmd::Time {
            task,
            name,
            command,
        } => {
            let label = name.unwrap_or_else(|| {
                command
                    .iter()
                    .take(2)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" ")
            });
            let start = clock::now_iso();
            let t0 = Instant::now();
            let status = std::process::Command::new(&command[0])
                .args(&command[1..])
                .status();
            let secs = t0.elapsed().as_secs_f64();
            let code = match &status {
                Ok(s) => s.code().unwrap_or(1),
                Err(e) => {
                    eprintln!("⚠ metrics time: không chạy được `{}`: {e}", command[0]);
                    127
                }
            };
            let _ = append_rows(
                &repo,
                &[metrics::cmd_row(
                    task.as_deref(),
                    &label,
                    &start,
                    secs,
                    code,
                )],
            );
            eprintln!("⏱ {label}: {secs:.1}s (exit {code})");
            std::process::exit(code);
        }
        Cmd::Note {
            task,
            role,
            round,
            level,
            strict_reason,
            diff_files,
            diff_lines,
            wait_sec,
            tokens_in,
            tokens_out,
            retry,
            status,
        } => {
            if let Some(l) = level.as_deref()
                && !["FAST", "NORMAL", "STRICT"].contains(&l)
            {
                fail(&format!(
                    "--level chỉ nhận FAST|NORMAL|STRICT, nhận được {l}"
                ));
            }
            let mut m = Map::new();
            m.insert("kind".into(), json!("note"));
            m.insert("ts".into(), json!(clock::now_iso()));
            let mut put = |k: &str, v: Value| {
                if !v.is_null() {
                    m.insert(k.into(), v);
                }
            };
            put("task", json!(task));
            put("role", json!(role));
            put("round", json!(round));
            put("level", json!(level));
            put("strictReason", json!(strict_reason));
            put("diffFiles", json!(diff_files));
            put("diffLines", json!(diff_lines));
            put("waitSec", json!(wait_sec));
            put("tokensIn", json!(tokens_in));
            put("tokensOut", json!(tokens_out));
            put("status", json!(status));
            if retry {
                put("retry", json!(true));
            }
            append_rows(&repo, &[Value::Object(m)])?;
            println!(
                "{}",
                json!({"ok": true, "file": runs_file(&repo).to_string_lossy()})
            );
        }
        Cmd::Report { gap_min, json } => {
            let text = std::fs::read_to_string(runs_file(&repo)).unwrap_or_default();
            let sum = metrics::summarize(&metrics::parse_rows(&text), gap_min);
            if json {
                println!("{}", serde_json::to_string_pretty(&sum)?);
            } else {
                print!("{}", metrics::render_report(&sum));
            }
        }
    }
    Ok(())
}
