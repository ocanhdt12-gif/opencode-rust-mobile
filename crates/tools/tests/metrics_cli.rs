//! End-to-end: the real `opencode-tools` binary in a temp git repo.
use std::path::{Path, PathBuf};
use std::process::Command;

fn bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_opencode-tools"))
}

fn run(dir: &Path, args: &[&str]) -> (i32, String, String) {
    let o = Command::new(bin())
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    (
        o.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&o.stdout).into(),
        String::from_utf8_lossy(&o.stderr).into(),
    )
}

fn rows(dir: &Path) -> Vec<serde_json::Value> {
    std::fs::read_to_string(dir.join(".context/metrics/runs.jsonl"))
        .unwrap_or_default()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect()
}

#[test]
fn records_runs_findings_commands_and_reports() {
    let tmp = std::env::temp_dir().join(format!("metrics-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(tmp.join(".context/review-reports")).unwrap();
    assert!(
        Command::new("git")
            .args(["init", "-q"])
            .arg(&tmp)
            .status()
            .unwrap()
            .success()
    );

    // agent-live enter → leave records one run row (chat rows are not recorded)
    let (c, _, e) = run(
        &tmp,
        &[
            "agent-live",
            "enter",
            "--agent",
            "builder-1",
            "--role",
            "builder",
            "--task",
            "layer-1/task-01",
        ],
    );
    assert_eq!(c, 0, "{e}");
    run(
        &tmp,
        &[
            "agent-live",
            "enter",
            "--agent",
            "chat-ab12",
            "--role",
            "merger",
        ],
    );
    std::thread::sleep(std::time::Duration::from_millis(1100));
    run(&tmp, &["agent-live", "leave", "--agent", "builder-1"]);
    run(&tmp, &["agent-live", "leave", "--agent", "chat-ab12"]);
    run(&tmp, &["agent-live", "leave", "--agent", "does-not-exist"]); // no-op
    let r = rows(&tmp);
    assert_eq!(r.len(), 1, "{r:?}");
    assert_eq!(r[0]["kind"], "run");
    assert_eq!(r[0]["role"], "builder");
    assert_eq!(r[0]["task"], "layer-1/task-01");
    assert!(r[0]["secs"].as_i64().unwrap() >= 1);

    // clear records the still-running agents as "cleared"
    run(
        &tmp,
        &[
            "agent-live",
            "enter",
            "--agent",
            "reviewer-1",
            "--role",
            "reviewer",
            "--task",
            "layer-1/task-01",
        ],
    );
    run(&tmp, &["agent-live", "clear"]);
    let r = rows(&tmp);
    assert_eq!(r.len(), 2);
    assert_eq!(r[1]["status"], "cleared");

    // learn appends finding rows once per report
    let rep = tmp.join(".context/review-reports/layer-1-task-01-round-2-review.md");
    std::fs::write(
        &rep,
        "## Patterns\n- class: logic | repeat: yes | finding: f | prevention: p\n",
    )
    .unwrap();
    let rep_s = rep.to_str().unwrap();
    assert_eq!(run(&tmp, &["learn", "--report", rep_s]).0, 0);
    assert_eq!(run(&tmp, &["learn", "--report", rep_s]).0, 0); // again: no double count
    let f: Vec<_> = rows(&tmp)
        .into_iter()
        .filter(|x| x["kind"] == "finding")
        .collect();
    assert_eq!(f.len(), 1);
    assert_eq!(f[0]["round"], 2);
    assert_eq!(f[0]["task"], "layer-1/task-01");
    // dry-run records nothing for a new report
    let rep2 = tmp.join(".context/review-reports/layer-1-task-02-round-1-review.md");
    std::fs::write(&rep2, "class: perf | prevention: q\n").unwrap();
    run(
        &tmp,
        &["learn", "--report", rep2.to_str().unwrap(), "--dry-run"],
    );
    assert_eq!(
        rows(&tmp).iter().filter(|x| x["kind"] == "finding").count(),
        1
    );

    // time passes the exit code through and records the command
    let (c, _, e) = run(
        &tmp,
        &[
            "metrics",
            "time",
            "--task",
            "layer-1/task-01",
            "--name",
            "falsy",
            "--",
            "sh",
            "-c",
            "exit 7",
        ],
    );
    assert_eq!(c, 7);
    assert!(e.contains("falsy"), "{e}");
    let cmd: Vec<_> = rows(&tmp)
        .into_iter()
        .filter(|x| x["kind"] == "cmd")
        .collect();
    assert_eq!(cmd.len(), 1);
    assert_eq!(cmd[0]["exit"], 7);
    assert_eq!(cmd[0]["name"], "falsy");

    // note validates the level and stores only the given fields
    assert_eq!(run(&tmp, &["metrics", "note", "--level", "EXTREME"]).0, 1);
    let (c, _, e) = run(
        &tmp,
        &[
            "metrics",
            "note",
            "--task",
            "layer-1/task-01",
            "--level",
            "STRICT",
            "--strict-reason",
            "auth",
            "--diff-files",
            "4",
            "--diff-lines",
            "120",
            "--retry",
        ],
    );
    assert_eq!(c, 0, "{e}");
    let note = rows(&tmp)
        .into_iter()
        .find(|x| x["kind"] == "note")
        .unwrap();
    assert_eq!(note["level"], "STRICT");
    assert_eq!(note["diffLines"], 120);
    assert_eq!(note["retry"], true);
    assert!(note.get("waitSec").is_none());

    // report: markdown and json
    let (c, md, _) = run(&tmp, &["metrics", "report"]);
    assert_eq!(c, 0);
    assert!(
        md.contains("# Số liệu chạy") && md.contains("falsy") && md.contains("| logic | 1 | 1 |"),
        "{md}"
    );
    let (_, js, _) = run(&tmp, &["metrics", "report", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&js).unwrap();
    assert_eq!(v["runs"], 2);

    let _ = std::fs::remove_dir_all(&tmp);
}
