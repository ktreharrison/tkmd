//! Process-level stress tests: many real `tk` processes racing on one store, the way several
//! agents sharing a vault do. Each test gets an isolated HOME and vault, and stdin is never a
//! terminal, so every process is an untrusted (agent) caller.

use std::collections::HashSet;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const TK: &str = env!("CARGO_BIN_EXE_tk");

struct Sandbox {
    root: PathBuf,
}

impl Sandbox {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("tkmd-it-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::create_dir_all(root.join("vault")).unwrap();
        Self { root }
    }

    fn vault(&self) -> PathBuf {
        self.root.join("vault")
    }

    fn cmd(&self, args: &[&str]) -> Command {
        let mut c = Command::new(TK);
        c.args(args)
            .current_dir(self.vault())
            .env("HOME", self.root.join("home"))
            .env("USER", "tester")
            .env("TASKMD_DIR", self.vault())
            .env("NO_COLOR", "1");
        for var in [
            "AGY_CONVERSATION_ID",
            "ANTIGRAVITY_CONVERSATION_ID",
            "CLAUDE_SESSION_ID",
            "CODEX_THREAD_ID",
            "CODEX_SESSION_ID",
            "HERMES_SESSION_ID",
            "OPENCODE_SESSION_ID",
            "PI_SESSION_ID",
            "GEMINI_SESSION_ID",
            "KIRO_SESSION_ID",
            "AGENT_SESSION_ID",
            "SESSION_ID",
        ] {
            c.env_remove(var);
        }
        c.stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        c
    }

    fn tk(&self, args: &[&str]) -> Output {
        self.cmd(args).output().expect("failed to run tk")
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.tk(args);
        assert!(
            out.status.success(),
            "tk {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).to_string()
    }

    /// Run `n` copies of a command at once (all spawned before any is awaited).
    fn race(&self, n: usize, args_for: impl Fn(usize) -> Vec<String>) -> Vec<Output> {
        let children: Vec<_> = (0..n)
            .map(|i| {
                let args = args_for(i);
                let refs: Vec<&str> = args.iter().map(String::as_str).collect();
                self.cmd(&refs).spawn().expect("spawn tk")
            })
            .collect();
        children
            .into_iter()
            .map(|c| c.wait_with_output().unwrap())
            .collect()
    }

    fn cards(&self) -> Vec<(PathBuf, String)> {
        let mut v: Vec<_> = std::fs::read_dir(self.vault())
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.extension().is_some_and(|x| x == "md")
                    && p.file_name()
                        .and_then(|f| f.to_str())
                        .is_some_and(|f| f.starts_with("tk-"))
            })
            .map(|p| {
                let s = std::fs::read_to_string(&p).unwrap();
                (p, s)
            })
            .collect();
        v.sort();
        v
    }

    fn field(card: &str, key: &str) -> Option<String> {
        let fm = card.strip_prefix("---\n")?.split("\n---").next()?;
        fm.lines()
            .find_map(|l| l.strip_prefix(&format!("{}: ", key)))
            .map(|v| v.trim().trim_matches('\'').trim_matches('"').to_string())
    }

    fn card(&self, id: &str) -> String {
        self.cards()
            .into_iter()
            .find(|(_, s)| Self::field(s, "id").as_deref() == Some(id))
            .unwrap_or_else(|| panic!("card {} not found", id))
            .1
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// The `blocked_by` list from a card's frontmatter.
fn blocked_by(card: &str) -> Vec<String> {
    let fm = card.split("\n---").next().unwrap_or("");
    let mut out = Vec::new();
    let mut inside = false;
    for line in fm.lines() {
        if line.starts_with("blocked_by:") {
            inside = true;
        } else if inside && line.starts_with("- ") {
            out.push(line[2..].trim().to_string());
        } else if inside {
            break;
        }
    }
    out
}

fn assert_valid_card(s: &str) {
    assert!(s.starts_with("---\n"), "card lost its frontmatter:\n{}", s);
    assert!(Sandbox::field(s, "id").is_some(), "card has no id:\n{}", s);
    assert!(
        Sandbox::field(s, "status").is_some(),
        "card has no status:\n{}",
        s
    );
}

/// RED (predicted): `next_id` scans and writes without a store lock, so racing adds reuse ids.
#[test]
fn concurrent_adds_get_unique_ids() {
    let sb = Sandbox::new("adds");
    let n = 16;
    let outs = sb.race(n, |i| vec!["add".into(), format!("p1 parallel task {}", i)]);
    for o in &outs {
        assert!(
            o.status.success(),
            "add failed: {}",
            String::from_utf8_lossy(&o.stderr)
        );
    }
    let cards = sb.cards();
    assert_eq!(cards.len(), n, "expected {} card files", n);
    let ids: HashSet<String> = cards
        .iter()
        .map(|(_, s)| Sandbox::field(s, "id").unwrap())
        .collect();
    assert_eq!(
        ids.len(),
        n,
        "duplicate task ids: {:?}",
        cards.iter().map(|(p, _)| p).collect::<Vec<_>>()
    );
}

#[test]
fn concurrent_claims_exactly_one_agent_wins() {
    let sb = Sandbox::new("claims");
    sb.ok(&["add", "p1 contested task"]);
    let outs = sb.race(16, |i| {
        vec!["c".into(), "1".into(), "-o".into(), format!("agent{}", i)]
    });
    let winners: Vec<usize> = outs
        .iter()
        .enumerate()
        .filter(|(_, o)| o.status.success())
        .map(|(i, _)| i)
        .collect();
    assert_eq!(
        winners.len(),
        1,
        "expected exactly one successful claim, got {:?}",
        winners
    );
    let card = sb.card("tk-001");
    assert_valid_card(&card);
    assert_eq!(
        Sandbox::field(&card, "owner").as_deref(),
        Some(format!("agent{}", winners[0]).as_str())
    );
    assert_eq!(
        Sandbox::field(&card, "status").as_deref(),
        Some("in-progress")
    );
}

#[test]
fn concurrent_updates_to_different_fields_are_not_lost() {
    let sb = Sandbox::new("updates");
    sb.ok(&["add", "p1 shared card"]);
    let edits: Vec<Vec<&str>> = vec![
        vec!["set", "1", "-t", "renamed card"],
        vec!["set", "1", "-p", "p0"],
        vec!["set", "1", "--due", "2026-12-01"],
        vec!["set", "1", "--dod", "first,second"],
        vec!["set", "1", "--eval", "true"],
    ];
    let children: Vec<_> = edits.iter().map(|a| sb.cmd(a).spawn().unwrap()).collect();
    for c in children {
        let o = c.wait_with_output().unwrap();
        assert!(
            o.status.success(),
            "set failed: {}",
            String::from_utf8_lossy(&o.stderr)
        );
    }
    let card = sb.card("tk-001");
    assert_valid_card(&card);
    assert_eq!(
        Sandbox::field(&card, "title").as_deref(),
        Some("renamed card")
    );
    assert_eq!(Sandbox::field(&card, "priority").as_deref(), Some("P0"));
    assert_eq!(Sandbox::field(&card, "due").as_deref(), Some("2026-12-01"));
    assert_eq!(Sandbox::field(&card, "eval").as_deref(), Some("true"));
    assert!(
        card.contains("- first") && card.contains("- second"),
        "dod lost:\n{}",
        card
    );
}

#[test]
fn concurrent_submits_leave_a_valid_card_and_event_log() {
    let sb = Sandbox::new("submits");
    sb.ok(&["add", "p1 reviewed card"]);
    let outs = sb.race(12, |i| {
        vec!["r".into(), "1".into(), "-a".into(), format!("agent{}", i)]
    });
    assert!(outs.iter().all(|o| o.status.success()));
    let card = sb.card("tk-001");
    assert_valid_card(&card);
    assert_eq!(
        Sandbox::field(&card, "status").as_deref(),
        Some("pending-close")
    );
    let events = std::fs::read_to_string(sb.vault().join(".events.jsonl")).unwrap();
    let mut n = 0;
    for line in events.lines() {
        serde_json::from_str::<serde_json::Value>(line)
            .unwrap_or_else(|e| panic!("corrupt event line {:?}: {}", line, e));
        n += 1;
    }
    assert!(
        n >= 13,
        "expected the add plus 12 submits, got {} events",
        n
    );
}

#[test]
fn agents_cannot_close_work_from_the_cli() {
    let sb = Sandbox::new("noclose");
    sb.ok(&["add", "p1 agent work"]);
    sb.ok(&["r", "1", "-a", "claude"]);
    for args in [
        vec!["d", "1"],
        vec!["d", "1", "-y"],
        vec!["d", "1", "-a", "tester"],
        vec!["d", "--pending"],
    ] {
        let o = sb.tk(&args);
        assert!(
            !o.status.success(),
            "tk {:?} should not close from a non-terminal",
            args
        );
    }
    assert_eq!(
        Sandbox::field(&sb.card("tk-001"), "status").as_deref(),
        Some("pending-close")
    );
}

#[test]
fn non_tty_yes_policy_allows_human_runners_and_blocks_agent_env() {
    let sb = Sandbox::new("nonttyyes");
    sb.ok(&["add", "p1 raycast task"]);
    sb.ok(&["r", "1", "-a", "claude"]);

    let cfg = sb.root.join("home/.config/tkmd/config.toml");
    let text = std::fs::read_to_string(&cfg)
        .unwrap()
        .replace("allow_non_tty_yes = false", "allow_non_tty_yes = true");
    std::fs::write(&cfg, text).unwrap();

    // Without `-y`, non-TTY still cannot close.
    assert!(!sb.tk(&["d", "1"]).status.success());

    // Even with `-y` and `allow_non_tty_yes = true`, an agent session env var blocks sign-off.
    let mut agent_cmd = sb.cmd(&["d", "1", "-y"]);
    agent_cmd.env("CLAUDE_SESSION_ID", "agent-session-123");
    let agent_out = agent_cmd.output().unwrap();
    assert!(
        !agent_out.status.success(),
        "agent env var must block -y in non-TTY"
    );
    assert_eq!(
        Sandbox::field(&sb.card("tk-001"), "status").as_deref(),
        Some("pending-close")
    );

    // Issue #24: a harness not on the original fixed list (here, Kiro Crew's own
    // `KIRO_SESSION_ID`) must be recognized too, not silently fall through to the human-runner
    // branch below.
    let mut kiro_cmd = sb.cmd(&["d", "1", "-y"]);
    kiro_cmd.env("KIRO_SESSION_ID", "sess-abc123");
    let kiro_out = kiro_cmd.output().unwrap();
    assert!(
        !kiro_out.status.success(),
        "KIRO_SESSION_ID must block -y in non-TTY, like any other recognized agent session var"
    );
    assert_eq!(
        Sandbox::field(&sb.card("tk-001"), "status").as_deref(),
        Some("pending-close")
    );

    // Clean human runner (Raycast / Obsidian) with `-y` closes the task.
    sb.ok(&["d", "1", "-y"]);
    assert_eq!(
        Sandbox::field(&sb.card("tk-001"), "status").as_deref(),
        Some("done")
    );
}

/// RED (predicted): evals have no timeout, and now run under the card lock, so one hung eval
/// would block every other agent on that card forever.
#[test]
fn hung_eval_times_out_and_releases_the_lock() {
    let sb = Sandbox::new("hung");
    sb.ok(&["add", "p1 slow check"]);
    sb.ok(&["set", "1", "--eval", "sleep 30"]);
    // Configure a short timeout through the generated config.
    let cfg = sb.root.join("home/.config/tkmd/config.toml");
    let text = std::fs::read_to_string(&cfg).unwrap();
    assert!(
        text.contains("eval_timeout_secs = 600"),
        "default timeout should be written:\n{}",
        text
    );
    let text = text.replace("eval_timeout_secs = 600", "eval_timeout_secs = 2");
    std::fs::write(&cfg, text).unwrap();

    let start = Instant::now();
    let slow = sb.cmd(&["eval", "1", "-a", "agentA"]).spawn().unwrap();
    thread::sleep(Duration::from_millis(300));
    let other = sb.tk(&["c", "1", "-o", "agentB"]);
    let slow_out = slow.wait_with_output().unwrap();
    let elapsed = start.elapsed();

    assert!(
        elapsed < Duration::from_secs(10),
        "eval did not time out ({:?})",
        elapsed
    );
    assert!(!slow_out.status.success(), "timed-out eval must fail");
    assert!(
        String::from_utf8_lossy(&slow_out.stdout).contains("timed out")
            || String::from_utf8_lossy(&slow_out.stderr).contains("timed out"),
        "timeout should be reported"
    );
    assert!(
        other.status.success(),
        "lock was not released: {}",
        String::from_utf8_lossy(&other.stderr)
    );
}

/// Mixed workload: agents add, claim, update and submit at once. Every card must stay valid.
#[test]
fn mixed_agent_workload_keeps_every_card_valid() {
    let sb = Sandbox::new("mixed");
    for i in 0..8 {
        sb.ok(&["add", &format!("p1 seed {}", i)]);
    }
    let outs = sb.race(32, |i| match i % 4 {
        0 => vec!["add".into(), format!("p2 extra {}", i)],
        1 => vec![
            "c".into(),
            format!("{}", i % 8 + 1),
            "-o".into(),
            format!("agent{}", i),
        ],
        2 => vec![
            "set".into(),
            format!("{}", i % 8 + 1),
            "--due".into(),
            "2026-12-24".into(),
        ],
        _ => vec![
            "r".into(),
            format!("{}", i % 8 + 1),
            "-a".into(),
            format!("agent{}", i),
        ],
    });
    // Refused claims are fine; crashes and corrupt cards are not.
    for o in &outs {
        let err = String::from_utf8_lossy(&o.stderr);
        assert!(!err.contains("panicked"), "tk panicked: {}", err);
        assert!(!err.contains("Invalid YAML"), "corrupt card: {}", err);
    }
    let cards = sb.cards();
    let ids: HashSet<String> = cards
        .iter()
        .map(|(_, s)| Sandbox::field(s, "id").unwrap())
        .collect();
    assert_eq!(ids.len(), cards.len(), "duplicate ids after mixed workload");
    for (_, s) in &cards {
        assert_valid_card(s);
    }
}

/// RED (predicted): an unparsable config is silently replaced by defaults, which would also
/// silently drop every `[policy]` guardrail.
#[test]
fn invalid_config_is_reported_not_ignored() {
    let sb = Sandbox::new("badcfg");
    sb.ok(&["add", "p1 first"]);
    let cfg = sb.root.join("home/.config/tkmd/config.toml");
    std::fs::write(&cfg, "mode = \"cli\"\n[policy\nrequire_eval = true\n").unwrap();
    let o = sb.tk(&["ls"]);
    assert!(
        !o.status.success(),
        "tk should refuse to run with a broken config"
    );
    assert!(
        String::from_utf8_lossy(&o.stderr).contains("config"),
        "error should name the config file"
    );
}

#[test]
fn agents_cannot_turn_on_auto_accept() {
    let sb = Sandbox::new("noauto");
    sb.ok(&["add", "p1 checked work"]);
    sb.ok(&["set", "1", "--eval", "true"]);
    let o = sb.tk(&["auto", "1"]);
    assert!(
        !o.status.success(),
        "a non-terminal caller must not approve an eval"
    );
    assert!(Sandbox::field(&sb.card("tk-001"), "approved_eval").is_none());
    // Revoking is always allowed.
    sb.ok(&["auto", "1", "--off"]);
}

// ---- Agent ergonomics: what a non-terminal caller sees ----

#[test]
fn piped_output_has_no_color_codes() {
    let sb = Sandbox::new("nocolor");
    sb.ok(&["add", "p1 plain output"]);
    for args in [vec!["ls"], vec!["s", "1"], vec!["r"]] {
        let mut c = sb.cmd(&args);
        c.env_remove("NO_COLOR");
        let out = c.output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            !text.contains('\x1b'),
            "tk {:?} wrote ANSI codes to a pipe:\n{}",
            args,
            text
        );
    }
}

#[test]
fn unreadable_card_is_reported_not_hidden() {
    let sb = Sandbox::new("corrupt");
    sb.ok(&["add", "p1 good card"]);
    std::fs::write(
        sb.vault().join("tk-002-broken.md"),
        "---\nid: tk-002\nstatus: [broken\n---\nbody\n",
    )
    .unwrap();
    let o = sb.tk(&["ls"]);
    assert!(o.status.success(), "one bad card must not break listing");
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("tk-002-broken.md"),
        "bad card should be named on stderr, got: {}",
        err
    );
}

#[test]
fn lock_files_are_hidden() {
    let sb = Sandbox::new("hiddenlock");
    sb.ok(&["add", "p1 locked"]);
    sb.ok(&["c", "1", "-o", "claude"]);
    let visible: Vec<_> = std::fs::read_dir(sb.vault())
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.ends_with(".lock") && !n.starts_with('.'))
        .collect();
    assert!(visible.is_empty(), "visible lock files: {:?}", visible);
}

// ---- Findings from the independent Codex review ----

/// RED (Codex F4): a background child kept the eval's output open past the timeout, and the
/// eval then passed.
#[test]
fn background_eval_child_cannot_outlive_the_timeout() {
    let sb = Sandbox::new("bgtimeout");
    sb.ok(&["add", "p1 sneaky check"]);
    let cfg = sb.root.join("home/.config/tkmd/config.toml");
    let text = std::fs::read_to_string(&cfg)
        .unwrap()
        .replace("eval_timeout_secs = 600", "eval_timeout_secs = 1");
    std::fs::write(&cfg, text).unwrap();
    sb.ok(&["set", "1", "--eval", "sleep 6 &"]);
    let start = Instant::now();
    let o = sb.tk(&["eval", "1", "-a", "agent"]);
    let took = start.elapsed();
    assert!(
        took < Duration::from_secs(4),
        "eval outlived its 1s timeout: {:?}",
        took
    );
    assert!(!o.status.success(), "a timed-out eval must not pass");
}

#[cfg(unix)]
unsafe extern "C" {
    fn flock(fd: i32, operation: i32) -> i32;
}

/// RED (Codex F3): three `tk dep` commands validated against the same old graph and together
/// committed a cycle. Deterministic: hold every card lock, start all three, then release.
#[cfg(unix)]
#[test]
fn concurrent_dependency_edges_cannot_form_a_cycle() {
    use std::os::unix::io::AsRawFd;
    let sb = Sandbox::new("depcycle");
    for t in ["p1 a", "p1 b", "p1 c"] {
        sb.ok(&["add", t]);
    }
    let locks: Vec<std::fs::File> = sb
        .cards()
        .iter()
        .map(|(p, _)| {
            let stem = p.file_stem().unwrap().to_string_lossy().to_string();
            let f = std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(p.with_file_name(format!(".{}.lock", stem)))
                .unwrap();
            assert_eq!(unsafe { flock(f.as_raw_fd(), 2) }, 0);
            f
        })
        .collect();
    let children: Vec<_> = [
        ["dep", "1", "--needs", "2"],
        ["dep", "2", "--needs", "3"],
        ["dep", "3", "--needs", "1"],
    ]
    .iter()
    .map(|a| sb.cmd(a).spawn().unwrap())
    .collect();
    thread::sleep(Duration::from_millis(300));
    drop(locks);
    let ok = children
        .into_iter()
        .filter(|_| true)
        .map(|c| c.wait_with_output().unwrap())
        .filter(|o| o.status.success())
        .count();
    assert!(
        ok <= 2,
        "all three edges committed: the graph now has a cycle"
    );
    let edges: usize = sb.cards().iter().map(|(_, s)| blocked_by(s).len()).sum();
    assert!(edges <= 2, "{} blocked_by edges written: a cycle", edges);
}

/// RED (Codex F6): `tk r` said "pending-close" when the task had auto-accepted into done.
#[test]
fn review_reports_auto_acceptance_truthfully() {
    let sb = Sandbox::new("automsg");
    sb.ok(&["add", "p1 routine"]);
    sb.ok(&["set", "1", "--eval", "true"]);
    let (path, card) = sb.cards().remove(0);
    std::fs::write(
        &path,
        card.replacen("eval: 'true'", "eval: 'true'\napproved_eval: 'true'", 1),
    )
    .unwrap();
    let out = sb.ok(&["r", "1", "-a", "agent"]);
    assert_eq!(
        Sandbox::field(&sb.card("tk-001"), "status").as_deref(),
        Some("done")
    );
    assert!(
        !out.contains("pending-close"),
        "review printed pending-close for a done task:\n{}",
        out
    );
    assert!(
        out.contains("Auto-accepted"),
        "review should say it auto-accepted:\n{}",
        out
    );
}

#[test]
fn task_note_cli_accepts_flags_after_the_text() {
    let sb = Sandbox::new("note-cli");
    sb.ok(&["add", "p1 card with a note"]);
    sb.ok(&[
        "note", "1", "built", "X", "instead", "of", "Y", "-a", "claude",
    ]);
    let (_, text) = sb.cards().into_iter().next().unwrap();
    assert!(
        text.contains("Note by `claude`: built X instead of Y"),
        "note not appended as expected:\n{}",
        text
    );
    assert!(!text.contains("-a claude"));
}

// ---- Round 8: angles the existing races (n=12-32) don't reach ----
//
// `CardLock::acquire_exclusive` (src/store/lock.rs) implements its exclusive lock as
// create-lock-unlink-on-drop: a waiter that wakes from `flock()` must re-check that the inode
// it just locked still matches the path on disk, because the previous holder unlinks the path
// *before* releasing the flock, and any process can `open(..., O_CREAT)` a fresh inode at that
// now-vacant path without waiting for anyone. A loser whose check fails goes around the loop
// again (bounded at 1024 attempts) rather than racing straight back in. At n=12-32 contenders this
// retry loop is essentially never exercised more than once or twice per process; the two tests
// below push the same lock path far harder than any existing test does, from two different
// angles, and check the lock file's own on-disk state afterward, not just the resulting cards.

/// New angle: a single batch far above the existing max (32, in `mixed_agent_workload`). All
/// `tk add` calls serialize on one store-wide lock file (`.lock` in the vault root) for id
/// allocation, so 100 of them racing on it is a much harder stress test of the unlink/recreate
/// handoff above than the existing n=16/32 add races, which never see it under real pressure.
#[test]
fn high_concurrency_adds_stay_unique_and_leave_no_stale_lock_file() {
    let sb = Sandbox::new("highn");
    let n = 100;
    let outs = sb.race(n, |i| vec!["add".into(), format!("p1 scale task {}", i)]);
    let failures: Vec<String> = outs
        .iter()
        .filter(|o| !o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stderr).to_string())
        .collect();
    assert!(
        failures.is_empty(),
        "{} of {} adds failed under n={} contention (first failure: {})",
        failures.len(),
        n,
        n,
        failures.first().cloned().unwrap_or_default()
    );

    let cards = sb.cards();
    assert_eq!(
        cards.len(),
        n,
        "expected {} card files, got {}",
        n,
        cards.len()
    );
    let ids: HashSet<String> = cards
        .iter()
        .map(|(_, s)| Sandbox::field(s, "id").unwrap())
        .collect();
    assert_eq!(
        ids.len(),
        n,
        "duplicate task ids at n={}: {} unique out of {} cards",
        n,
        ids.len(),
        cards.len()
    );

    // Every one of the n adds opened, locked and (on success) unlinked the same store-wide
    // `.lock` file. Once every process has exited, nothing should still be holding or have
    // abandoned a copy of it: a stale file here means some acquirer's lock was never cleanly
    // handed off (e.g. it fell through the retry loop without the matching `CardLock` whose
    // `Drop` unlinks the file).
    let leftover_locks: Vec<_> = std::fs::read_dir(sb.vault())
        .unwrap()
        .map(|e| e.expect("failed to read a vault directory entry while scanning for stale locks"))
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|name| name.ends_with(".lock"))
        .collect();
    assert!(
        leftover_locks.is_empty(),
        "stale lock file(s) left on disk after n={} adds settled: {:?}",
        n,
        leftover_locks
    );
}

/// New angle: a sustained run of separate bursts rather than one batch. Five successive waves
/// of 20 concurrent adds (100 total, spread over time instead of one spawn-everything-at-once
/// call) probe whether the lock lifecycle (create, lock, unlink-on-drop) and id allocation stay
/// correct over *repeated* cold-start/full-drain cycles against a directory that already holds
/// cards from earlier waves, not just within one contention episode. `Sandbox::race` waits for
/// every child before returning, so waves never literally overlap in time -- this is about
/// repetition over time, not concurrent waves; a single one-shot batch of the same total size
/// can't show a defect that only appears once `next_id()` has to scan a directory other waves
/// already populated (e.g. an id counter that skips or reuses a number once `tasks/` already
/// holds cards from earlier waves).
#[test]
fn sustained_add_bursts_never_skip_or_reuse_ids() {
    let sb = Sandbox::new("sustained");
    let waves = 5;
    let per_wave = 20;
    let total = waves * per_wave;

    let mut failures = 0usize;
    for w in 0..waves {
        let outs = sb.race(per_wave, |i| {
            vec!["add".into(), format!("p1 wave {} task {}", w, i)]
        });
        failures += outs.iter().filter(|o| !o.status.success()).count();
    }
    assert_eq!(
        failures, 0,
        "{} adds failed across {} waves of {} each",
        failures, waves, per_wave
    );

    let cards = sb.cards();
    assert_eq!(
        cards.len(),
        total,
        "expected {} cards after {} waves, got {}",
        total,
        waves,
        cards.len()
    );
    let ids: HashSet<String> = cards
        .iter()
        .map(|(_, s)| Sandbox::field(s, "id").unwrap())
        .collect();
    assert_eq!(
        ids.len(),
        total,
        "duplicate ids across waves: {} unique out of {} cards",
        ids.len(),
        cards.len()
    );

    // Ids must be exactly tk-001..tk-100, contiguous: nothing skipped (a counter that over-reads
    // its own in-flight siblings) and nothing reused (a counter that under-reads them).
    let mut nums: Vec<u32> = ids
        .iter()
        .filter_map(|id| id.strip_prefix("tk-").and_then(|n| n.parse::<u32>().ok()))
        .collect();
    nums.sort_unstable();
    let expected: Vec<u32> = (1..=total as u32).collect();
    assert_eq!(
        nums, expected,
        "ids are not a contiguous 1..={} run across {} waves",
        total, waves
    );

    // Same stale-lock-file check as above, now after repeated create/lock/unlink cycles spread
    // across five separate waves instead of a single batch.
    let leftover_locks: Vec<_> = std::fs::read_dir(sb.vault())
        .unwrap()
        .map(|e| e.expect("failed to read a vault directory entry while scanning for stale locks"))
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|name| name.ends_with(".lock"))
        .collect();
    assert!(
        leftover_locks.is_empty(),
        "stale lock file(s) left on disk after {} waves: {:?}",
        waves,
        leftover_locks
    );
}

#[test]
fn read_commands_emit_valid_json_and_compact_ls() {
    let sb = Sandbox::new("json-read-cmds");
    sb.ok(&[
        "add",
        "p1",
        "json test task",
        "--details",
        "Long body details should be omitted in compact mode.",
        "--dod",
        "item one",
    ]);
    sb.ok(&["claim", "1", "-o", "claude", "-s", "sess-1"]);
    sb.ok(&["review", "1", "-a", "claude", "-n", "ready"]);
    // Add a second task in `ready` status so `review --json` proves it filters to `pending-close`.
    sb.ok(&["add", "p2", "ready task not in review"]);

    // ls --json --compact omits body and returns compact summary fields
    let ls_out = sb.ok(&["ls", "--json", "--compact"]);
    let ls_json: serde_json::Value = serde_json::from_str(&ls_out).expect("valid ls compact json");
    let arr = ls_json.as_array().expect("ls json is array");
    assert_eq!(arr.len(), 2);
    assert_eq!(arr[0]["id"], "tk-001");
    assert_eq!(arr[0]["status"], "pending-close");
    assert!(
        arr[0].get("body").is_none(),
        "compact summary must omit body: {ls_json}"
    );

    // show --json returns full card including body
    let show_out = sb.ok(&["show", "1", "--json"]);
    let show_json: serde_json::Value = serde_json::from_str(&show_out).expect("valid show json");
    assert_eq!(show_json["id"], "tk-001");
    assert!(
        show_json["body"]
            .as_str()
            .unwrap()
            .contains("Long body details")
    );

    // review --json lists only pending-close cards (excludes ready tk-002)
    let rev_out = sb.ok(&["review", "--json"]);
    let rev_json: serde_json::Value = serde_json::from_str(&rev_out).expect("valid review json");
    let rev_arr = rev_json.as_array().expect("review json is array");
    assert_eq!(rev_arr.len(), 1);
    assert_eq!(rev_arr[0]["id"], "tk-001");

    // stats --json returns structured telemetry
    let stats_out = sb.ok(&["stats", "--json"]);
    let stats_json: serde_json::Value = serde_json::from_str(&stats_out).expect("valid stats json");
    assert_eq!(stats_json["total"], 2);
    assert_eq!(stats_json["active_review_wait_count"], 1);
    assert_eq!(stats_json["completed_review_wait_count"], 0);

    // history --json returns event entries with delta
    let hist_out = sb.ok(&["history", "1", "--json"]);
    let hist_json: serde_json::Value = serde_json::from_str(&hist_out).expect("valid history json");
    let hist_arr = hist_json.as_array().expect("history json is array");
    assert!(hist_arr.len() >= 3);
    assert!(hist_arr[0].get("delta").is_some());
}

#[test]
fn dod_check_cli_toggles_individual_items() {
    let sb = Sandbox::new("dod-cli");
    sb.ok(&[
        "add",
        "p1",
        "dod toggle task",
        "--dod",
        "first criterion",
        "--dod",
        "second criterion",
    ]);

    sb.ok(&["dod", "1", "1", "-a", "claude"]);
    let (_, text) = sb.cards().into_iter().next().unwrap();
    assert!(text.contains("- [x] first criterion"), "card:\n{text}");
    assert!(text.contains("- [ ] second criterion"), "card:\n{text}");

    sb.ok(&["check", "1", "1", "--uncheck", "-a", "claude"]);
    let (_, text2) = sb.cards().into_iter().next().unwrap();
    assert!(text2.contains("- [ ] first criterion"), "card:\n{text2}");
}

#[test]
fn store_free_commands_run_without_creating_config_and_init_protects_overwrite() {
    let sb = Sandbox::new("store-free-init");
    let global_cfg = sb.root.join("home/.config/tkmd/config.toml");
    let target = sb.vault().to_string_lossy().to_string();

    let run_global = |args: &[&str]| {
        sb.cmd(args)
            .env_remove("TASKMD_DIR")
            .output()
            .expect("failed to run tk")
    };

    let banner = run_global(&["banner"]);
    assert!(banner.status.success(), "banner failed: {:?}", banner);
    assert!(String::from_utf8_lossy(&banner.stdout).contains("tkmd"));
    assert!(
        !global_cfg.exists(),
        "tk banner must not create global config"
    );

    let comp = run_global(&["completions", "bash"]);
    assert!(comp.status.success(), "completions failed: {:?}", comp);
    assert!(!comp.stdout.is_empty());
    assert!(
        !global_cfg.exists(),
        "tk completions must not create global config"
    );

    let init1 = run_global(&["init", "--cli", "--path", &target, "--owner", "tester"]);
    assert!(
        init1.status.success(),
        "first init failed: {}",
        String::from_utf8_lossy(&init1.stderr)
    );
    assert!(global_cfg.is_file(), "first init must write global config");

    let init2 = run_global(&["init", "--cli", "--path", &target, "--owner", "tester"]);
    assert!(
        !init2.status.success(),
        "second init without --force must fail"
    );
    let stderr2 = String::from_utf8_lossy(&init2.stderr);
    assert!(
        stderr2.contains("--force"),
        "expected --force hint in stderr, got: {stderr2}"
    );

    let init3 = run_global(&[
        "init", "--cli", "--path", &target, "--owner", "tester", "--force",
    ]);
    assert!(
        init3.status.success(),
        "init --force failed: {}",
        String::from_utf8_lossy(&init3.stderr)
    );
}

#[test]
fn cpm_cli_renders_footer_and_dep_tree_matches_uppercase_id() {
    let sb = Sandbox::new("cpm-tree-cli");
    sb.ok(&["add", "p1", "first", "dur:1h"]);
    sb.ok(&["add", "p1", "second", "dur:2h", "needs:1"]);
    sb.ok(&["add", "p1", "third", "dur:1h"]);
    sb.ok(&["add", "p1", "fourth", "dur:1h", "needs:3"]);

    let cpm = sb.ok(&["dep", "--cpm"]);
    assert!(cpm.contains("tk-001"), "cpm:\n{cpm}");
    assert!(cpm.contains("tk-002"), "cpm:\n{cpm}");
    assert!(cpm.contains("Duration:"), "cpm:\n{cpm}");
    assert!(cpm.contains("Summary:"), "cpm:\n{cpm}");

    let tree = sb.ok(&["dep", "--tree", "TK-002"]);
    assert!(tree.contains("tk-002"), "tree:\n{tree}");
    assert!(tree.contains("tk-001"), "tree:\n{tree}");
    assert!(!tree.contains("tk-003"), "tree:\n{tree}");
    assert!(!tree.contains("tk-004"), "tree:\n{tree}");
}
