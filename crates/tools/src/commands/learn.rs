//! `learn` — move reviewer `Patterns` lines into `.context/error-memory.md`.
//!
//! The reviewer cannot write that file (read-only agent), so the dispatcher runs
//! `opencode-tools learn --report <review-report.md>` after each report. Atomic write +
//! cross-process lock; the same report is never counted twice. Output: pretty JSON.

use clap::Args as ClapArgs;
use opencode_core::{clock, fsx, git, learn};
use serde_json::json;
use std::path::PathBuf;

#[derive(ClapArgs)]
pub struct Args {
    /// Review report(s) to learn from (`.context/review-reports/*.md`).
    #[arg(long, required = true, num_args = 1..)]
    report: Vec<PathBuf>,
    /// Task label (default: derived from the report file name, e.g. `layer-3/task-02`).
    #[arg(long)]
    task: Option<String>,
    /// Promote an entry to a Standing Rule when its Count reaches this value.
    #[arg(long, default_value_t = 2)]
    threshold: u32,
    /// Show what would change without writing.
    #[arg(long)]
    dry_run: bool,
    /// Repo root (a worktree path is resolved to its main repo). Default: auto-detect.
    #[arg(long)]
    repo: Option<PathBuf>,
}

fn fail(msg: &str) -> ! {
    eprintln!("⚠ learn: {msg}");
    std::process::exit(1);
}

const SKELETON: &str = "# Error Memory\n\n## Standing Rules\n\n## Entries\n";

pub fn run(args: Args) -> anyhow::Result<()> {
    if args.threshold == 0 {
        fail("--threshold phải ≥ 1");
    }
    let repo = git::repo_root(args.repo.as_deref());
    let file = repo.join(".context").join("error-memory.md");
    let date = clock::now_iso().chars().take(10).collect::<String>();

    let mut reports = Vec::new();
    for path in &args.report {
        let text = std::fs::read_to_string(path)
            .unwrap_or_else(|e| fail(&format!("không đọc được {}: {e}", path.display())));
        let name = path.file_name().map_or_else(
            || path.to_string_lossy().to_string(),
            |n| n.to_string_lossy().to_string(),
        );
        reports.push((name, text));
    }

    let result = fsx::with_lock(&file, || {
        let mut memory = match std::fs::read_to_string(&file) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => SKELETON.to_string(),
            Err(e) => return Err(e.into()),
        };
        let mut summary = Vec::new();
        let mut changed = false;
        for (name, text) in &reports {
            let (findings, mut warnings) = learn::parse_patterns(text);
            let task = args
                .task
                .clone()
                .unwrap_or_else(|| learn::task_from_report_name(name));
            let ctx = learn::Ctx {
                report: name,
                task: &task,
                date: &date,
                threshold: args.threshold,
            };
            let (next, mut out) = learn::apply(&memory, &findings, &ctx);
            if next != memory {
                changed = true;
                memory = next;
            }
            out.warnings.append(&mut warnings);
            if findings.is_empty() {
                out.warnings.push("report không có dòng Patterns".into());
            }
            summary.push(json!({
                "report": name,
                "task": task,
                "findings": findings.len(),
                "added": out.added,
                "bumped": out.bumped,
                "promoted": out.promoted,
                "skipped": out.skipped,
                "warnings": out.warnings,
            }));
        }
        if changed && !args.dry_run {
            fsx::atomic_write(&file, memory.as_bytes())?;
        }
        if !args.dry_run {
            // metrics: one row per finding, once per report (best-effort)
            for (name, text) in &reports {
                if !super::metrics::has_report(&repo, name) {
                    let task = args
                        .task
                        .clone()
                        .unwrap_or_else(|| learn::task_from_report_name(name));
                    let rows = opencode_core::metrics::finding_rows(
                        name,
                        &task,
                        &clock::now_iso(),
                        &learn::parse_patterns(text).0,
                    );
                    let _ = super::metrics::append_rows(&repo, &rows);
                }
            }
        }
        Ok((summary, changed))
    });
    match result {
        Ok((summary, changed)) => {
            let out = json!({
                "ok": true,
                "action": "learn",
                "dryRun": args.dry_run,
                "changed": changed,
                "reports": summary,
                "file": file.to_string_lossy(),
                "repo": repo.to_string_lossy(),
            });
            println!("{}", serde_json::to_string_pretty(&out)?);
            Ok(())
        }
        Err(e) => fail(&format!("lỗi ghi: {e}")),
    }
}
