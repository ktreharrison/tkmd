use super::*;

#[test]
fn test_update_task_properties() {
    let tmp = std::env::temp_dir().join(format!("tkmd-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();

    let cfg = AppConfig {
        mode: "cli".to_string(),
        vault_path: tmp.to_string_lossy().to_string(),
        tasks_dir: "tasks".to_string(),
        base_file: String::new(),
        daily_dir: String::new(),
        default_owner: "ken".to_string(),
        obsidian_vault_name: None,
        editor: None,
        policy: Policy::default(),
        hooks: Hooks::default(),
    };

    let store = TaskStore {
        tasks_path: tmp.join("tasks"),
        daily_path: tmp.clone(),
        config: cfg,
        scope: CardScope::Global,
        peer: None,
        active_scope: ScopeSelection::Global,
        uninitialized_git_repo: None,
        is_uninitialized_local: false,
    };
    fs::create_dir_all(&store.tasks_path).unwrap();

    let card = store
        .add_task("p1 Initial task +test @ken", None, vec![], None, None)
        .unwrap();
    assert_eq!(card.meta.title, "Initial task");
    assert_eq!(card.meta.priority, "P1");

    let updated = store
        .update_task(
            &card.meta.id,
            Some("Refactored Task".to_string()),
            Some("p0".to_string()),
            Some("claude".to_string()),
            Some("2026-10-25".to_string()),
            vec!["DoD 1".to_string(), "DoD 2".to_string()],
            Some("cargo check".to_string()),
            None,
        )
        .unwrap();

    assert_eq!(updated.meta.title, "Refactored Task");
    assert_eq!(updated.meta.priority, "P0");
    assert_eq!(updated.meta.owner, "claude");
    assert_eq!(updated.meta.due.as_deref(), Some("2026-10-25"));
    assert_eq!(updated.meta.dod.len(), 2);
    assert_eq!(updated.meta.eval.as_deref(), Some("cargo check"));
    assert!(updated.body.contains("# Refactored Task"));
    assert!(updated.body.contains("## Definition of Done (DoD)"));
    assert!(updated.body.contains("- [ ] DoD 1"));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_control_bytes_are_stripped_from_title_owner_and_note() {
    let (store, tmp) = hardening_store("controlbytes");
    let esc = '\u{1b}';
    let bel = '\u{7}';

    let card = store
        .add_task(
            &format!("p2 {esc}]0;PWNED-BY-AGENT{bel}Looks-like-a-normal-task"),
            None,
            vec![],
            None,
            None,
        )
        .unwrap();
    assert!(
        !card.meta.title.chars().any(|c| c.is_control()),
        "title still carries a control byte: {:?}",
        card.meta.title
    );
    assert!(
        card.meta.title.contains("PWNED-BY-AGENT") && card.meta.title.contains("Looks-like"),
        "sanitizing must strip only the control bytes, not the surrounding text: {:?}",
        card.meta.title
    );

    let claimed = store
        .claim_task(
            &card.meta.id,
            &format!("{esc}]0;OWNER-PWNED{bel}evil"),
            None,
            false,
        )
        .unwrap();
    assert!(
        !claimed.meta.owner.chars().any(|c| c.is_control()),
        "owner still carries a control byte: {:?}",
        claimed.meta.owner
    );
    assert!(claimed.meta.owner.contains("owner-pwned") && claimed.meta.owner.contains("evil"));
    assert!(
        !claimed.body.chars().any(|c| c == esc || c == bel),
        "claim body still carries a raw ESC/BEL byte: {:?}",
        claimed.body
    );
    let claim_event = store
        .read_events()
        .unwrap()
        .into_iter()
        .rev()
        .find(|e| e.action == "claimed")
        .expect("claim event logged");
    assert!(
        !claim_event.actor.chars().any(|c| c.is_control()),
        "logged claim actor still carries a control byte: {:?}",
        claim_event.actor
    );

    let noted = store
        .add_note(
            &card.meta.id,
            "agent",
            &format!("{esc}]0;NOTE-PWNED{bel}safe note"),
            None,
        )
        .unwrap();
    assert!(
        !noted.body.chars().any(|c| c == esc || c == bel),
        "note still carries a raw ESC/BEL byte in the card body: {:?}",
        noted.body
    );
    assert!(noted.body.contains("NOTE-PWNED") && noted.body.contains("safe note"));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_update_task_rejects_a_title_that_sanitizes_to_empty() {
    let (store, tmp) = hardening_store("blanktitle");
    let card = store
        .add_task("p1 Real title", None, vec![], None, None)
        .unwrap();

    let esc = "\u{1b}";
    let bel = "\u{7}";
    let res = store.update_task(
        &card.meta.id,
        Some(format!("{esc}{bel}")),
        None,
        None,
        None,
        vec![],
        None,
        None,
    );
    assert!(
        res.is_err(),
        "a title that sanitizes to empty must be refused, not stored blank"
    );
    assert!(res.unwrap_err().to_string().contains("empty"));

    let reloaded = store.find_task(&card.meta.id).unwrap();
    assert_eq!(reloaded.meta.title, "Real title");
    assert!(reloaded.body.contains("# Real title"));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_rewrite_file_atomically_never_exposes_a_torn_write() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    let tmp = std::env::temp_dir().join(format!("tkmd-atomic-rewrite-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    let path = tmp.join("config.toml");
    rewrite_file_atomically(&path, &"a".repeat(2000)).unwrap();

    let stop = Arc::new(AtomicBool::new(false));

    let writer = {
        let path = path.clone();
        let stop = stop.clone();
        std::thread::spawn(move || {
            let mut n: u8 = 0;
            while !stop.load(Ordering::Relaxed) {
                let ch = (b'a' + (n % 26)) as char;
                rewrite_file_atomically(&path, &ch.to_string().repeat(2000)).unwrap();
                n = n.wrapping_add(1);
            }
        })
    };

    let readers: Vec<_> = (0..4)
        .map(|_| {
            let path = path.clone();
            let stop = stop.clone();
            std::thread::spawn(move || {
                let mut reads = 0u32;
                while !stop.load(Ordering::Relaxed) {
                    let content = fs::read_to_string(&path).unwrap_or_else(|e| {
                        panic!("rewrite made the file unreadable mid-race: {e}")
                    });
                    reads += 1;
                    assert_eq!(
                        content.len(),
                        2000,
                        "torn write: got {} bytes",
                        content.len()
                    );
                    let first = content.chars().next().unwrap();
                    assert!(
                        content.chars().all(|c| c == first),
                        "torn write: mixed content {:?}",
                        &content[..content.len().min(40)]
                    );
                }
                reads
            })
        })
        .collect();

    std::thread::sleep(std::time::Duration::from_millis(400));
    stop.store(true, Ordering::Relaxed);
    writer.join().unwrap();
    let total_reads: u32 = readers.into_iter().map(|h| h.join().unwrap()).sum();
    assert!(
        total_reads > 50,
        "too few reads to exercise the race ({}); the race window wasn't tested",
        total_reads
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[cfg(unix)]
#[test]
fn test_rewrite_file_atomically_writes_through_a_symlink() {
    use std::os::unix::fs::symlink;
    let tmp = std::env::temp_dir().join(format!("tkmd-rewrite-symlink-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    let real = tmp.join("real-config.toml");
    let link = tmp.join("config.toml");
    fs::write(&real, "original").unwrap();
    symlink(&real, &link).unwrap();

    rewrite_file_atomically(&link, "updated").unwrap();

    assert!(
        link.symlink_metadata().unwrap().file_type().is_symlink(),
        "the symlink itself must survive the rewrite"
    );
    assert_eq!(
        fs::read_to_string(&real).unwrap(),
        "updated",
        "the rewrite must land on the symlink's target"
    );
    assert_eq!(fs::read_to_string(&link).unwrap(), "updated");

    let _ = fs::remove_dir_all(&tmp);
}

#[cfg(unix)]
#[test]
fn test_rewrite_file_atomically_preserves_existing_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = std::env::temp_dir().join(format!("tkmd-rewrite-perms-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    let path = tmp.join("config.toml");
    fs::write(&path, "original").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();

    rewrite_file_atomically(&path, "updated").unwrap();

    let mode = fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(
        mode, 0o600,
        "rewrite must keep the existing file's permissions, got {:o}",
        mode
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_concurrent_atomic_writes() {
    let tmp = std::env::temp_dir().join(format!("tkmd-concurrent-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();

    let cfg = AppConfig {
        mode: "cli".to_string(),
        vault_path: tmp.to_string_lossy().to_string(),
        tasks_dir: "tasks".to_string(),
        base_file: String::new(),
        daily_dir: String::new(),
        default_owner: "ken".to_string(),
        obsidian_vault_name: None,
        editor: None,
        policy: Policy::default(),
        hooks: Hooks::default(),
    };

    let store = std::sync::Arc::new(TaskStore {
        tasks_path: tmp.join("tasks"),
        daily_path: tmp.clone(),
        config: cfg,
        scope: CardScope::Global,
        peer: None,
        active_scope: ScopeSelection::Global,
        uninitialized_git_repo: None,
        is_uninitialized_local: false,
    });
    fs::create_dir_all(&store.tasks_path).unwrap();

    let card = store
        .add_task("p1 Shared agent task @ken", None, vec![], None, None)
        .unwrap();

    let mut handles = Vec::new();
    for i in 0..8 {
        let s = store.clone();
        let card_id = card.meta.id.clone();
        let handle = std::thread::spawn(move || {
            let owner = format!("agent_{}", i);
            let _ = s.update_task(&card_id, None, None, Some(owner), None, vec![], None, None);
        });
        handles.push(handle);
    }

    for h in handles {
        h.join().unwrap();
    }

    let final_card = store.find_task(&card.meta.id).unwrap();
    assert!(final_card.meta.owner.starts_with("agent_"));
    assert_eq!(final_card.meta.title, "Shared agent task");

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_local_vs_global_aggregation() {
    let tmp_global = std::env::temp_dir().join(format!("tkmd-global-{}", std::process::id()));
    let tmp_local = std::env::temp_dir().join(format!("tkmd-local-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp_global);
    let _ = fs::remove_dir_all(&tmp_local);
    fs::create_dir_all(tmp_global.join("tasks")).unwrap();
    fs::create_dir_all(tmp_local.join("tasks")).unwrap();

    let cfg_global = AppConfig {
        mode: "cli".to_string(),
        vault_path: tmp_global.to_string_lossy().to_string(),
        tasks_dir: "tasks".to_string(),
        base_file: String::new(),
        daily_dir: String::new(),
        default_owner: "ken".to_string(),
        obsidian_vault_name: None,
        editor: None,
        policy: Policy::default(),
        hooks: Hooks::default(),
    };
    let cfg_local = AppConfig {
        mode: "cli".to_string(),
        vault_path: tmp_local.to_string_lossy().to_string(),
        tasks_dir: "tasks".to_string(),
        base_file: String::new(),
        daily_dir: String::new(),
        default_owner: "ken".to_string(),
        obsidian_vault_name: None,
        editor: None,
        policy: Policy::default(),
        hooks: Hooks::default(),
    };

    let global_store = TaskStore {
        tasks_path: tmp_global.join("tasks"),
        daily_path: tmp_global.clone(),
        config: cfg_global,
        scope: CardScope::Global,
        peer: None,
        active_scope: ScopeSelection::Global,
        uninitialized_git_repo: None,
        is_uninitialized_local: false,
    };
    let mut local_store = TaskStore {
        tasks_path: tmp_local.join("tasks"),
        daily_path: tmp_local.clone(),
        config: cfg_local,
        scope: CardScope::Local,
        peer: Some(Box::new(global_store)),
        active_scope: ScopeSelection::All,
        uninitialized_git_repo: None,
        is_uninitialized_local: false,
    };

    let c_loc = local_store
        .add_task("p1 Local repo task", None, vec![], None, None)
        .unwrap();
    assert_eq!(c_loc.scope, CardScope::Local);

    let c_glob = local_store
        .peer
        .as_ref()
        .unwrap()
        .add_task("p0 Global vault task", None, vec![], None, None)
        .unwrap();
    assert_eq!(c_glob.scope, CardScope::Global);

    let all = local_store.list_all().unwrap();
    assert_eq!(all.len(), 2);
    assert!(
        all.iter()
            .any(|c| c.scope == CardScope::Local && c.meta.title == "Local repo task")
    );
    assert!(
        all.iter()
            .any(|c| c.scope == CardScope::Global && c.meta.title == "Global vault task")
    );

    local_store.active_scope = ScopeSelection::Local;
    let loc_only = local_store.list_all().unwrap();
    assert_eq!(loc_only.len(), 1);
    assert_eq!(loc_only[0].scope, CardScope::Local);

    let _ = fs::remove_dir_all(&tmp_global);
    let _ = fs::remove_dir_all(&tmp_local);
}

#[test]
fn test_eval_gate_blocks_failing_command() {
    let tmp = std::env::temp_dir().join(format!("tkmd-test-eval-fail-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("tasks")).unwrap();

    let cfg = AppConfig {
        mode: "cli".to_string(),
        vault_path: tmp.to_string_lossy().to_string(),
        tasks_dir: "tasks".to_string(),
        base_file: String::new(),
        daily_dir: String::new(),
        default_owner: "ken".to_string(),
        obsidian_vault_name: None,
        editor: None,
        policy: Policy::default(),
        hooks: Hooks::default(),
    };

    let store = TaskStore {
        tasks_path: tmp.join("tasks"),
        daily_path: tmp.clone(),
        config: cfg,
        scope: CardScope::Local,
        peer: None,
        active_scope: ScopeSelection::Local,
        uninitialized_git_repo: None,
        is_uninitialized_local: false,
    };

    let card = store
        .add_task(
            "p0 Failing task",
            None,
            vec!["dod item".to_string()],
            Some("exit 1".to_string()),
            None,
        )
        .unwrap();
    assert_eq!(card.meta.status, TaskStatus::Ready);

    let res = store.submit_for_review("1", "agent", Some("Finished work"), None);
    assert!(res.is_err());
    let err_msg = res.unwrap_err().to_string();
    assert!(err_msg.contains("Eval failed for tk-001"));

    let reloaded = store.find_task("1").unwrap();
    assert_eq!(reloaded.meta.status, TaskStatus::Ready);

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_eval_gate_passes_valid_command() {
    let tmp = std::env::temp_dir().join(format!("tkmd-test-eval-pass-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("tasks")).unwrap();

    let cfg = AppConfig {
        mode: "cli".to_string(),
        vault_path: tmp.to_string_lossy().to_string(),
        tasks_dir: "tasks".to_string(),
        base_file: String::new(),
        daily_dir: String::new(),
        default_owner: "ken".to_string(),
        obsidian_vault_name: None,
        editor: None,
        policy: Policy::default(),
        hooks: Hooks::default(),
    };

    let store = TaskStore {
        tasks_path: tmp.join("tasks"),
        daily_path: tmp.clone(),
        config: cfg,
        scope: CardScope::Local,
        peer: None,
        active_scope: ScopeSelection::Local,
        uninitialized_git_repo: None,
        is_uninitialized_local: false,
    };

    store
        .add_task(
            "p0 Passing task",
            None,
            vec![],
            Some("echo 'all tests green' && exit 0".to_string()),
            None,
        )
        .unwrap();

    let reviewed = store
        .submit_for_review(
            "1",
            "claude",
            Some("Ready for Ken"),
            Some("claude -r 123".to_string()),
        )
        .unwrap();
    assert_eq!(reviewed.meta.status, TaskStatus::PendingClose);
    assert_eq!(reviewed.meta.eval_status.as_deref(), Some("passed"));
    assert!(reviewed.body.contains("PASS ✅"));

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_agent_guardrail_cannot_mark_done() {
    let tmp = std::env::temp_dir().join(format!("tkmd-test-guardrail-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("tasks")).unwrap();

    let cfg = AppConfig {
        mode: "cli".to_string(),
        vault_path: tmp.to_string_lossy().to_string(),
        tasks_dir: "tasks".to_string(),
        base_file: String::new(),
        daily_dir: String::new(),
        default_owner: "ken".to_string(),
        obsidian_vault_name: None,
        editor: None,
        policy: Policy::default(),
        hooks: Hooks::default(),
    };

    let store = TaskStore {
        tasks_path: tmp.join("tasks"),
        daily_path: tmp.clone(),
        config: cfg,
        scope: CardScope::Local,
        peer: None,
        active_scope: ScopeSelection::Local,
        uninitialized_git_repo: None,
        is_uninitialized_local: false,
    };

    store
        .add_task("p1 Agent work", None, vec![], None, None)
        .unwrap();

    let res = store
        .complete_task("1", "claude", Some("I am done!"))
        .unwrap();

    assert_eq!(res.meta.status, TaskStatus::PendingClose);
    assert_ne!(res.meta.status, TaskStatus::Done);

    let card2 = store
        .add_task("p1 Another agent task @claude", None, vec![], None, None)
        .unwrap();
    let res2 = store
        .complete_task(&card2.meta.id, "ken", Some("Agent tries to skip review"))
        .unwrap();
    assert_eq!(res2.meta.status, TaskStatus::PendingClose);
    assert_ne!(res2.meta.status, TaskStatus::Done);

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_human_sign_off_marks_done_and_checks_dod() {
    let tmp = std::env::temp_dir().join(format!("tkmd-test-signoff-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("tasks")).unwrap();

    let cfg = AppConfig {
        mode: "cli".to_string(),
        vault_path: tmp.to_string_lossy().to_string(),
        tasks_dir: "tasks".to_string(),
        base_file: String::new(),
        daily_dir: String::new(),
        default_owner: "ken".to_string(),
        obsidian_vault_name: None,
        editor: None,
        policy: Policy::default(),
        hooks: Hooks::default(),
    };

    let store = TaskStore {
        tasks_path: tmp.join("tasks"),
        daily_path: tmp.clone(),
        config: cfg,
        scope: CardScope::Local,
        peer: None,
        active_scope: ScopeSelection::Local,
        uninitialized_git_repo: None,
        is_uninitialized_local: false,
    };

    let card = store
        .add_task(
            "p0 Deliverable",
            None,
            vec!["Unit tests pass".to_string(), "Docs written".to_string()],
            Some("exit 0".to_string()),
            None,
        )
        .unwrap();
    assert!(card.body.contains("- [ ] Unit tests pass"));

    store
        .submit_for_review("1", "agent", Some("All ready"), None)
        .unwrap();

    let done_card = store
        .complete_task_with("1", "ken", Some("LGTM approved"), Approval::Interactive)
        .unwrap();
    assert_eq!(done_card.meta.status, TaskStatus::Done);
    assert_eq!(done_card.meta.approval.as_deref(), Some("interactive"));
    assert!(done_card.body.contains("- [x] Unit tests pass"));
    assert!(done_card.body.contains("- [x] Docs written"));

    let events = store.read_events().unwrap();
    assert!(
        events
            .iter()
            .any(|e| e.action == "completed" && e.to_status == "done" && e.actor == "ken")
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_uninitialized_local_scope_does_not_create_directory() {
    let tmp = std::env::temp_dir().join(format!("tkmd-test-uninit-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();

    let local_store = TaskStore::load_local_store(&tmp).unwrap();
    assert!(!local_store.is_uninitialized_local);
    assert!(!local_store.tasks_path.exists());

    let cards = local_store.list_store_cards().unwrap();
    assert!(cards.is_empty());
    assert!(!local_store.tasks_path.exists());

    let _ = fs::remove_dir_all(&tmp);
}

fn hardening_store(name: &str) -> (TaskStore, PathBuf) {
    let tmp = std::env::temp_dir().join(format!("tkmd-harden-{}-{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("tasks")).unwrap();
    let cfg = AppConfig {
        mode: "cli".to_string(),
        vault_path: tmp.to_string_lossy().to_string(),
        tasks_dir: "tasks".to_string(),
        base_file: String::new(),
        daily_dir: String::new(),
        default_owner: "ken".to_string(),
        obsidian_vault_name: None,
        editor: None,
        policy: Policy::default(),
        hooks: Hooks::default(),
    };
    let store = TaskStore {
        tasks_path: tmp.join("tasks"),
        daily_path: tmp.clone(),
        config: cfg,
        scope: CardScope::Local,
        peer: None,
        active_scope: ScopeSelection::Local,
        uninitialized_git_repo: None,
        is_uninitialized_local: false,
    };
    (store, tmp)
}

fn git_available() -> bool {
    Command::new("git")
        .arg("--version")
        .output()
        .is_ok_and(|o| o.status.success())
}

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .unwrap()
        .status
        .success();
    assert!(ok, "git {:?} failed", args);
}

#[cfg(unix)]
#[test]
fn test_card_lock_is_held_until_dropped() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    let (store, tmp) = hardening_store("lock");
    let card = store
        .add_task("p1 Locked card", None, vec![], None, None)
        .unwrap();
    let path = PathBuf::from(&card.path);

    let held = TaskStore::lock_card(&path).unwrap();
    let acquired = Arc::new(AtomicBool::new(false));
    let flag = acquired.clone();
    let p2 = path.clone();
    let handle = std::thread::spawn(move || {
        let _l = TaskStore::lock_card(&p2).unwrap();
        flag.store(true, Ordering::SeqCst);
    });
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(
        !acquired.load(Ordering::SeqCst),
        "second lock acquired while first was held"
    );
    drop(held);
    handle.join().unwrap();
    assert!(acquired.load(Ordering::SeqCst));
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_untrusted_caller_cannot_close_pending_review() {
    let (store, tmp) = hardening_store("untrusted");
    store
        .add_task(
            "p1 Agent work @claude",
            None,
            vec![],
            Some("exit 0".to_string()),
            None,
        )
        .unwrap();
    store.submit_for_review("1", "claude", None, None).unwrap();

    let res = store.complete_task("1", "ken", Some("self-approve"));
    assert!(res.is_err());
    assert!(
        res.unwrap_err()
            .to_string()
            .contains("awaiting human sign-off")
    );
    assert_eq!(
        store.find_task("1").unwrap().meta.status,
        TaskStatus::PendingClose
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_claim_guards_owner_and_state() {
    let (store, tmp) = hardening_store("claim");
    store
        .add_task("p1 Shared work", None, vec![], None, None)
        .unwrap();
    store.claim_task("1", "claude", None, false).unwrap();

    let steal = store.claim_task("1", "codex", None, false);
    assert!(
        steal
            .unwrap_err()
            .to_string()
            .contains("`claude` is working on it")
    );
    store.claim_task("1", "claude", None, false).unwrap();
    let taken = store.claim_task("1", "codex", None, true).unwrap();
    assert_eq!(taken.meta.owner, "codex");
    assert!(taken.body.contains("forced takeover from `claude`"));

    store.submit_for_review("1", "codex", None, None).unwrap();
    assert!(store.claim_task("1", "claude", None, false).is_err());

    store.add_task("p1 Mine", None, vec![], None, None).unwrap();
    store
        .complete_task_with("2", "ken", None, Approval::Interactive)
        .unwrap();
    assert!(store.claim_task("2", "claude", None, true).is_err());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_require_eval_policy_blocks_no_eval_submit() {
    let (mut store, tmp) = hardening_store("require-eval");
    store.config.policy.require_eval = true;
    store
        .add_task("p1 Unchecked work", None, vec![], None, None)
        .unwrap();
    let res = store.submit_for_review("1", "claude", None, None);
    assert!(res.unwrap_err().to_string().contains("require_eval"));
    assert_eq!(store.find_task("1").unwrap().meta.status, TaskStatus::Ready);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_no_eval_receipt_is_explicit_and_claim_records_eval() {
    let (store, tmp) = hardening_store("no-eval");
    store
        .add_task("p1 Light task", None, vec![], None, None)
        .unwrap();
    store.claim_task("1", "claude", None, false).unwrap();
    let reviewed = store.submit_for_review("1", "claude", None, None).unwrap();
    let receipt = reviewed.meta.receipt.unwrap();
    assert_eq!(receipt.eval_result, "no-eval");
    assert_eq!(receipt.submitted_by, "claude");
    assert_eq!(reviewed.meta.claimed_eval, None);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_eval_change_invalidates_review() {
    let (store, tmp) = hardening_store("eval-change");
    store
        .add_task(
            "p1 Checked work",
            None,
            vec![],
            Some("exit 0".to_string()),
            None,
        )
        .unwrap();
    store.submit_for_review("1", "claude", None, None).unwrap();
    let updated = store
        .update_task(
            "1",
            None,
            None,
            None,
            None,
            vec![],
            Some("true".to_string()),
            None,
        )
        .unwrap();
    assert_eq!(updated.meta.status, TaskStatus::InProgress);
    assert!(updated.meta.receipt.is_none());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_receipt_goes_stale_when_output_changes() {
    if !git_available() {
        eprintln!("skipping: git not installed");
        return;
    }
    let (store, tmp) = hardening_store("stale");
    git(&tmp, &["init", "-q"]);
    fs::write(tmp.join("work.txt"), "v1").unwrap();
    store
        .add_task(
            "p1 Edit work file",
            None,
            vec![],
            Some("exit 0".to_string()),
            None,
        )
        .unwrap();

    let reviewed = store.submit_for_review("1", "claude", None, None).unwrap();
    let snap = reviewed.meta.receipt.as_ref().unwrap().snapshot.clone();
    assert!(snap.is_some(), "expected a git snapshot in a git repo");

    assert_eq!(store.worktree_snapshot(), snap);

    fs::write(tmp.join("work.txt"), "v2").unwrap();
    let res = store.complete_task_with("1", "ken", None, Approval::Interactive);
    assert!(res.unwrap_err().to_string().contains("output changed"));

    store.submit_for_review("1", "claude", None, None).unwrap();
    let done = store
        .complete_task_with("1", "ken", None, Approval::Interactive)
        .unwrap();
    assert_eq!(done.meta.status, TaskStatus::Done);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_find_task_ignores_directory_names() {
    let (store, tmp) = hardening_store("findpath-unique");
    store
        .add_task("p1 alpha", None, vec![], None, None)
        .unwrap();
    assert!(
        store.find_task("findpath").is_err(),
        "directory name matched a card"
    );
    assert!(store.find_task("alpha").is_ok());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_find_task_ambiguous_query_is_an_error() {
    let (store, tmp) = hardening_store("ambiguous");
    store
        .add_task("p1 smoke one", None, vec![], None, None)
        .unwrap();
    store
        .add_task("p1 smoke two", None, vec![], None, None)
        .unwrap();
    let err = store.find_task("smoke").unwrap_err().to_string();
    assert!(
        err.contains("tk-001") && err.contains("tk-002"),
        "should list candidates: {}",
        err
    );
    assert_eq!(store.find_task("smoke-two").unwrap().meta.id, "tk-002");
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_numeric_query_never_matches_a_longer_id() {
    let (store, tmp) = hardening_store("ids");
    let first = store.add_task("p1 seed", None, vec![], None, None).unwrap();
    let raw = fs::read_to_string(&first.path)
        .unwrap()
        .replace("id: tk-001", "id: tk-999");
    fs::remove_file(&first.path).unwrap();
    fs::write(store.tasks_path.join("tk-999-seed.md"), raw).unwrap();
    let big = store
        .add_task("p1 thousandth", None, vec![], None, None)
        .unwrap();
    assert_eq!(big.meta.id, "tk-1000");
    assert_eq!(store.find_task("1000").unwrap().meta.id, "tk-1000");
    assert_eq!(store.find_task("999").unwrap().meta.id, "tk-999");
    assert!(
        store.find_task("100").is_err(),
        "`100` must not resolve to tk-1000"
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_dependency_cycle_is_rejected() {
    let (store, tmp) = hardening_store("cycle");
    for t in ["p1 a", "p1 b", "p1 c"] {
        store.add_task(t, None, vec![], None, None).unwrap();
    }
    store.add_dependency("2", &["1".to_string()]).unwrap();
    store.add_dependency("3", &["2".to_string()]).unwrap();
    let err = store
        .add_dependency("1", &["3".to_string()])
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("cycle"),
        "expected a cycle error, got: {}",
        err
    );
    assert!(
        store.find_task("1").unwrap().meta.blocked_by.is_empty(),
        "cycle edge was written"
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_blocked_task_cannot_be_submitted() {
    let (store, tmp) = hardening_store("blocked-submit");
    store.add_task("p1 base", None, vec![], None, None).unwrap();
    store
        .add_task("p1 top needs:1", None, vec![], None, None)
        .unwrap();
    assert_eq!(
        store.find_task("2").unwrap().meta.status,
        TaskStatus::Blocked
    );
    let err = store
        .submit_for_review("2", "claude", None, None)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("tk-001"),
        "should name the open blocker: {}",
        err
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_only_the_owner_submits_claimed_work() {
    let (store, tmp) = hardening_store("owner-submit");
    store
        .add_task("p1 owned", None, vec![], None, None)
        .unwrap();
    store.claim_task("1", "claude", None, false).unwrap();
    let err = store
        .submit_for_review("1", "codex", None, None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("claude"), "should name the owner: {}", err);
    store.submit_for_review("1", "claude", None, None).unwrap();
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_yaml_in_a_title_is_inert() {
    let (store, tmp) = hardening_store("yaml-title");
    let card = store
        .add_task(
            "p1 innocent\nstatus: done\nowner: mallory",
            None,
            vec![],
            None,
            None,
        )
        .unwrap();
    let back = TaskStore::read_card(Path::new(&card.path)).unwrap();
    assert_ne!(back.meta.status, TaskStatus::Done);
    assert_ne!(back.meta.owner, "mallory");
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_receipt_survives_unrelated_card_changes() {
    if !git_available() {
        return;
    }
    let (store, tmp) = hardening_store("unrelated");
    git(&tmp, &["init", "-q"]);
    fs::write(tmp.join("work.txt"), "v1").unwrap();
    store
        .add_task(
            "p1 real work",
            None,
            vec![],
            Some("exit 0".to_string()),
            None,
        )
        .unwrap();
    store.submit_for_review("1", "claude", None, None).unwrap();
    store
        .add_task("p1 other work", None, vec![], None, None)
        .unwrap();
    store.claim_task("2", "codex", None, false).unwrap();
    let done = store
        .complete_task_with("1", "ken", None, Approval::Interactive)
        .unwrap();
    assert_eq!(done.meta.status, TaskStatus::Done);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
#[ignore]
fn scale_cascade_unblocks_many_dependents_quickly() {
    let (store, tmp) = hardening_store("scale-cascade");
    let n = 1000;
    store
        .add_task("p1 blocker", None, vec![], None, None)
        .unwrap();
    let base = fs::read_to_string(store.find_task("1").unwrap().path).unwrap();
    for i in 2..=n + 1 {
        let id = format!("tk-{:03}", i);
        let raw = base
            .replace("id: tk-001", &format!("id: {}", id))
            .replace("status: ready", "status: blocked")
            .replacen("---\n", "---\nblocked_by:\n- tk-001\n", 1);
        fs::write(store.tasks_path.join(format!("{}-dep.md", id)), raw).unwrap();
    }
    let start = std::time::Instant::now();
    store
        .complete_task_with("1", "ken", None, Approval::Interactive)
        .unwrap();
    let took = start.elapsed();
    eprintln!("cascade over {} dependents: {:?}", n, took);
    let ready = store
        .list_store_cards()
        .unwrap()
        .into_iter()
        .filter(|c| c.meta.status == TaskStatus::Ready)
        .count();
    assert_eq!(ready, n);
    assert!(
        took < std::time::Duration::from_secs(5),
        "cascade too slow: {:?}",
        took
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_auto_accepted_task_closes_when_its_approved_eval_passes() {
    let (store, tmp) = hardening_store("auto-close");
    store
        .add_task("p1 base", None, vec![], Some("exit 0".to_string()), None)
        .unwrap();
    store
        .add_task("p1 next needs:1", None, vec![], None, None)
        .unwrap();
    let approved = store.approve_eval("1", Approval::Interactive).unwrap();
    assert_eq!(approved.meta.approved_eval.as_deref(), Some("exit 0"));
    store.claim_task("1", "claude", None, false).unwrap();
    let done = store
        .submit_for_review("1", "claude", Some("finished"), None)
        .unwrap();
    assert_eq!(done.meta.status, TaskStatus::Done);
    assert_eq!(done.meta.approval.as_deref(), Some("auto:eval"));
    assert_eq!(store.find_task("2").unwrap().meta.status, TaskStatus::Ready);
    let events = store.read_events().unwrap();
    assert!(
        events
            .iter()
            .any(|e| e.action == "auto-accepted" && e.to_status == "done")
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_agents_cannot_approve_an_eval() {
    let (store, tmp) = hardening_store("auto-untrusted");
    store
        .add_task("p1 base", None, vec![], Some("exit 0".to_string()), None)
        .unwrap();
    assert!(store.approve_eval("1", Approval::Untrusted).is_err());
    assert!(store.find_task("1").unwrap().meta.approved_eval.is_none());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_changing_the_eval_revokes_auto_accept() {
    let (store, tmp) = hardening_store("auto-revoke");
    store
        .add_task("p1 base", None, vec![], Some("exit 0".to_string()), None)
        .unwrap();
    store.approve_eval("1", Approval::Interactive).unwrap();
    let changed = store
        .update_task(
            "1",
            None,
            None,
            None,
            None,
            vec![],
            Some("true".to_string()),
            None,
        )
        .unwrap();
    assert!(
        changed.meta.approved_eval.is_none(),
        "eval change must revoke the approval"
    );
    let reviewed = store.submit_for_review("1", "claude", None, None).unwrap();
    assert_eq!(reviewed.meta.status, TaskStatus::PendingClose);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_a_failing_approved_eval_does_not_close() {
    let (store, tmp) = hardening_store("auto-fail");
    store
        .add_task("p1 base", None, vec![], Some("exit 1".to_string()), None)
        .unwrap();
    store.approve_eval("1", Approval::Interactive).unwrap();
    assert!(store.submit_for_review("1", "claude", None, None).is_err());
    assert_eq!(store.find_task("1").unwrap().meta.status, TaskStatus::Ready);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_tasks_without_an_eval_cannot_auto_accept() {
    let (store, tmp) = hardening_store("auto-noeval");
    store.add_task("p1 base", None, vec![], None, None).unwrap();
    let err = store
        .approve_eval("1", Approval::Interactive)
        .unwrap_err()
        .to_string();
    assert!(err.contains("eval"), "{}", err);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_revoking_auto_accept_returns_to_manual_review() {
    let (store, tmp) = hardening_store("auto-off");
    store
        .add_task("p1 base", None, vec![], Some("exit 0".to_string()), None)
        .unwrap();
    store.approve_eval("1", Approval::Interactive).unwrap();
    store.revoke_eval_approval("1").unwrap();
    let reviewed = store.submit_for_review("1", "claude", None, None).unwrap();
    assert_eq!(reviewed.meta.status, TaskStatus::PendingClose);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_missing_blocker_keeps_the_task_blocked() {
    let (store, tmp) = hardening_store("missing-blocker");
    store.add_task("p1 top", None, vec![], None, None).unwrap();
    store.add_task("p1 base", None, vec![], None, None).unwrap();
    store.add_dependency("1", &["2".to_string()]).unwrap();
    fs::remove_file(store.find_task("2").unwrap().path).unwrap();
    let err = store
        .claim_task("1", "claude", None, false)
        .unwrap_err()
        .to_string();
    assert!(err.contains("tk-002") && err.contains("missing"), "{}", err);
    assert!(store.submit_for_review("1", "claude", None, None).is_err());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_ids_are_never_reused_after_delete_or_archive() {
    let (store, tmp) = hardening_store("id-reuse");
    for t in ["p1 a", "p1 b", "p1 c"] {
        store.add_task(t, None, vec![], None, None).unwrap();
    }
    fs::remove_file(store.find_task("3").unwrap().path).unwrap();
    assert_eq!(
        store
            .add_task("p1 d", None, vec![], None, None)
            .unwrap()
            .meta
            .id,
        "tk-004"
    );
    store
        .complete_task_with("4", "ken", None, Approval::Interactive)
        .unwrap();
    assert_eq!(
        store.archive_tasks(Some("4")).unwrap().len(),
        1,
        "`tk archive 4` must archive tk-004"
    );
    assert_eq!(
        store
            .add_task("p1 e", None, vec![], None, None)
            .unwrap()
            .meta
            .id,
        "tk-005"
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_receipt_says_why_there_is_no_snapshot() {
    let (store, tmp) = hardening_store("no-snapshot");
    store
        .add_task("p1 work", None, vec![], Some("exit 0".to_string()), None)
        .unwrap();
    let r = store
        .submit_for_review("1", "claude", None, None)
        .unwrap()
        .meta
        .receipt
        .unwrap();
    assert!(r.snapshot.is_none());
    assert_eq!(r.snapshot_note.as_deref(), Some("not a git repository"));
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_doctor_flags_cards_the_event_log_does_not_explain() {
    let (store, tmp) = hardening_store("doctor");
    store
        .add_task("p1 honest", None, vec![], None, None)
        .unwrap();
    store
        .complete_task_with("1", "ken", None, Approval::Interactive)
        .unwrap();
    store
        .add_task("p1 forged done", None, vec![], None, None)
        .unwrap();
    store
        .add_task(
            "p1 forged approval",
            None,
            vec![],
            Some("true".to_string()),
            None,
        )
        .unwrap();
    assert!(
        store.integrity_report().unwrap().is_empty(),
        "clean store must pass"
    );

    let p2 = store.find_task("2").unwrap().path;
    fs::write(
        &p2,
        fs::read_to_string(&p2)
            .unwrap()
            .replace("status: ready", "status: done"),
    )
    .unwrap();
    let p3 = store.find_task("3").unwrap().path;
    fs::write(
        &p3,
        fs::read_to_string(&p3).unwrap().replacen(
            "eval: 'true'",
            "eval: 'true'\napproved_eval: 'true'",
            1,
        ),
    )
    .unwrap();

    let report = store.integrity_report().unwrap().join("\n");
    assert!(
        report.contains("tk-002") && report.contains("done"),
        "{}",
        report
    );
    assert!(
        report.contains("tk-003") && report.contains("approv"),
        "{}",
        report
    );
    assert!(
        !report.contains("tk-001"),
        "honest card flagged: {}",
        report
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_archived_done_blocker_does_not_block() {
    let (store, tmp) = hardening_store("archived-blocker");
    store.add_task("p1 base", None, vec![], None, None).unwrap();
    store
        .add_task("p1 top needs:1", None, vec![], None, None)
        .unwrap();
    store
        .complete_task_with("1", "ken", None, Approval::Interactive)
        .unwrap();
    assert_eq!(
        store.archive_tasks(Some("1")).unwrap().len(),
        1,
        "`tk archive 1` must archive tk-001"
    );
    store.claim_task("2", "claude", None, false).unwrap();
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_approval_refuses_a_receipt_changed_after_display() {
    let (store, tmp) = hardening_store("changed-receipt");
    store
        .add_task("p1 work", None, vec![], Some("exit 0".to_string()), None)
        .unwrap();
    let shown = store
        .submit_for_review("1", "claude", None, None)
        .unwrap()
        .meta
        .receipt
        .unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    store
        .submit_for_review("1", "claude", Some("again"), None)
        .unwrap();
    let err = store
        .complete_task_confirmed("1", "ken", None, Approval::Interactive, Some(&shown), false)
        .unwrap_err()
        .to_string();
    assert!(err.contains("changed"), "{}", err);
    assert_eq!(
        store.find_task("1").unwrap().meta.status,
        TaskStatus::PendingClose
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_pending_task_with_a_new_blocker_cannot_be_approved() {
    let (store, tmp) = hardening_store("pending-blocked");
    store
        .add_task("p1 work", None, vec![], Some("exit 0".to_string()), None)
        .unwrap();
    store.submit_for_review("1", "claude", None, None).unwrap();
    store
        .add_task("p1 prerequisite", None, vec![], None, None)
        .unwrap();
    store.add_dependency("1", &["2".to_string()]).unwrap();
    let err = store
        .complete_task_with("1", "ken", None, Approval::Interactive)
        .unwrap_err()
        .to_string();
    assert!(err.contains("tk-002"), "{}", err);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_output_changing_during_eval_is_refused() {
    if !git_available() {
        return;
    }
    let (store, tmp) = hardening_store("during-eval");
    git(&tmp, &["init", "-q"]);
    fs::write(tmp.join("work.txt"), "v1").unwrap();
    store
        .add_task(
            "p1 work",
            None,
            vec![],
            Some("echo more >> work.txt".to_string()),
            None,
        )
        .unwrap();
    let err = store
        .submit_for_review("1", "claude", None, None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("changed while the eval ran"), "{}", err);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_dod_change_invalidates_review() {
    let (store, tmp) = hardening_store("dod-change");
    store
        .add_task(
            "p1 work",
            None,
            vec!["original".into()],
            Some("exit 0".into()),
            None,
        )
        .unwrap();
    store.submit_for_review("1", "claude", None, None).unwrap();
    let c = store
        .update_task(
            "1",
            None,
            None,
            None,
            None,
            vec!["weaker".into()],
            None,
            None,
        )
        .unwrap();
    assert_eq!(c.meta.status, TaskStatus::InProgress);
    assert!(c.meta.receipt.is_none());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_blank_eval_counts_as_no_eval() {
    let (mut store, tmp) = hardening_store("blank-eval");
    store.config.policy.require_eval = true;
    store
        .add_task("p1 work", None, vec![], Some("   ".into()), None)
        .unwrap();
    let err = store
        .submit_for_review("1", "claude", None, None)
        .unwrap_err()
        .to_string();
    assert!(err.contains("require_eval"), "{}", err);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_daily_note_failure_does_not_strand_dependents() {
    let (mut store, tmp) = hardening_store("note-fail");
    fs::write(tmp.join("not-a-dir"), "x").unwrap();
    store.config.mode = "obsidian".to_string();
    store.config.daily_dir = "not-a-dir/daily".to_string();
    store.daily_path = tmp.join("not-a-dir/daily");
    store.add_task("p1 base", None, vec![], None, None).unwrap();
    store
        .add_task("p1 top needs:1", None, vec![], None, None)
        .unwrap();
    let done = store
        .complete_task_with("1", "ken", None, Approval::Interactive)
        .unwrap();
    assert_eq!(done.meta.status, TaskStatus::Done);
    assert_eq!(store.find_task("2").unwrap().meta.status, TaskStatus::Ready);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_forced_take_back_from_review_is_recorded() {
    let (store, tmp) = hardening_store("take-back");
    store.add_task("p1 work", None, vec![], None, None).unwrap();
    store.claim_task("1", "claude", None, false).unwrap();
    store.submit_for_review("1", "claude", None, None).unwrap();
    let c = store.claim_task("1", "claude", None, true).unwrap();
    assert!(
        c.body.contains("forced take-back from review"),
        "{}",
        c.body
    );
    assert!(
        store
            .read_events()
            .unwrap()
            .iter()
            .any(|e| e.action == "claimed-forced")
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_closing_a_peer_task_cascades_in_the_peer_store() {
    let (global, gtmp) = hardening_store("peer-global");
    global
        .add_task("p1 global base", None, vec![], None, None)
        .unwrap();
    global
        .add_task("p1 global top needs:1", None, vec![], None, None)
        .unwrap();
    let (mut local, ltmp) = hardening_store("peer-local");
    local.scope = CardScope::Local;
    let mut global = global;
    global.scope = CardScope::Global;
    local.peer = Some(Box::new(global));
    local.active_scope = ScopeSelection::Auto;
    local
        .complete_task_with("1", "ken", None, Approval::Interactive)
        .unwrap();
    let top = local.peer.as_ref().unwrap().find_task("2").unwrap();
    assert_eq!(top.meta.status, TaskStatus::Ready);
    let _ = fs::remove_dir_all(&gtmp);
    let _ = fs::remove_dir_all(&ltmp);
}

#[test]
fn test_add_note_on_peer_card_logs_in_peer_store() {
    let (mut global, gtmp) = hardening_store("note-peer-global");
    global
        .add_task("p1 global note target", None, vec![], None, None)
        .unwrap();
    let (mut local, ltmp) = hardening_store("note-peer-local");
    local.scope = CardScope::Local;
    global.scope = CardScope::Global;
    local.peer = Some(Box::new(global));
    local.active_scope = ScopeSelection::Auto;

    local
        .add_note("1", "claude", "routed to peer", None)
        .unwrap();

    let peer = local.peer.as_ref().unwrap();
    let card = peer.find_task("1").unwrap();
    assert!(
        card.body.contains("routed to peer"),
        "peer card missing note:\n{}",
        card.body
    );
    let peer_events = fs::read_to_string(peer.tasks_path.join(".events.jsonl")).unwrap();
    assert!(
        peer_events.contains("\"action\":\"note\""),
        "peer event log missing note event:\n{peer_events}"
    );
    let local_events_path = local.tasks_path.join(".events.jsonl");
    if local_events_path.exists() {
        let local_events = fs::read_to_string(&local_events_path).unwrap();
        assert!(
            !local_events.contains("\"action\":\"note\""),
            "note event leaked into local store:\n{local_events}"
        );
    }

    let _ = fs::remove_dir_all(&gtmp);
    let _ = fs::remove_dir_all(&ltmp);
}

#[test]
fn test_add_note_rolls_back_card_when_event_log_fails() {
    let (store, tmp) = hardening_store("note-rollback");
    let created = store
        .add_task("p1 rollback target", None, vec![], None, None)
        .unwrap();
    let card_path = Path::new(&created.path);
    let before = fs::read_to_string(card_path).unwrap();

    let events_path = store.tasks_path.join(".events.jsonl");
    let _ = fs::remove_file(&events_path);
    fs::create_dir_all(&events_path).unwrap();

    let err = store.add_note("1", "claude", "should roll back", None);
    assert!(
        err.is_err(),
        "expected add_note to fail when event log fails"
    );
    let after = fs::read_to_string(card_path).unwrap();
    assert_eq!(after, before, "card file must be restored after rollback");

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_doctor_checks_archive_and_stuck_dependents() {
    let (store, tmp) = hardening_store("doctor-archive");
    store.add_task("p1 base", None, vec![], None, None).unwrap();
    store
        .add_task("p1 top needs:1", None, vec![], None, None)
        .unwrap();
    store
        .complete_task_with("1", "ken", None, Approval::Interactive)
        .unwrap();
    let p2 = store.find_task("2").unwrap().path;
    fs::write(
        &p2,
        fs::read_to_string(&p2)
            .unwrap()
            .replace("status: ready", "status: blocked"),
    )
    .unwrap();
    let arch = store.tasks_path.join("archive");
    fs::create_dir_all(&arch).unwrap();
    let forged = fs::read_to_string(store.find_task("1").unwrap().path)
        .unwrap()
        .replace("id: tk-001", "id: tk-050");
    fs::write(arch.join("tk-050-forged.md"), forged).unwrap();
    let report = store.integrity_report().unwrap().join("\n");
    assert!(
        report.contains("tk-002") && report.contains("unblock"),
        "{}",
        report
    );
    assert!(report.contains("tk-050"), "{}", report);
    let _ = fs::remove_dir_all(&tmp);
}

fn write_check(store: &TaskStore, body: &str) {
    fs::write(Path::new(&store.config.vault_path).join("check.sh"), body).unwrap();
}

#[test]
fn test_editing_the_eval_script_after_claim_blocks_sign_off() {
    if !git_available() {
        return;
    }
    let (store, tmp) = hardening_store("pin-script");
    write_check(&store, "exit 1\n");
    store
        .add_task("p1 work", None, vec![], Some("sh check.sh".into()), None)
        .unwrap();
    store.claim_task("1", "claude", None, false).unwrap();
    write_check(&store, "exit 0 # made it pass\n");
    let r = store
        .submit_for_review("1", "claude", None, None)
        .unwrap()
        .meta
        .receipt
        .unwrap();
    assert!(
        r.check_changed
            .as_deref()
            .is_some_and(|c| c.contains("check.sh")),
        "{:?}",
        r.check_changed
    );
    let err = store
        .complete_task_with("1", "ken", None, Approval::Interactive)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("changed since") && err.contains("--accept-changed-eval"),
        "{}",
        err
    );
    let done = store
        .complete_task_confirmed("1", "ken", None, Approval::Interactive, None, true)
        .unwrap();
    assert_eq!(done.meta.status, TaskStatus::Done);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_changing_the_eval_command_after_claim_blocks_sign_off() {
    let (store, tmp) = hardening_store("pin-command");
    store
        .add_task("p1 work", None, vec![], Some("exit 0".into()), None)
        .unwrap();
    store.claim_task("1", "claude", None, false).unwrap();
    store
        .update_task(
            "1",
            None,
            None,
            None,
            None,
            vec![],
            Some("true".into()),
            None,
        )
        .unwrap();
    store.submit_for_review("1", "claude", None, None).unwrap();
    let err = store
        .complete_task_with("1", "ken", None, Approval::Interactive)
        .unwrap_err()
        .to_string();
    assert!(err.contains("changed since"), "{}", err);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_reclaiming_does_not_reset_the_pinned_check() {
    if !git_available() {
        return;
    }
    let (store, tmp) = hardening_store("pin-reclaim");
    write_check(&store, "exit 1\n");
    store
        .add_task("p1 work", None, vec![], Some("sh check.sh".into()), None)
        .unwrap();
    store.claim_task("1", "claude", None, false).unwrap();
    write_check(&store, "exit 0\n");
    store.claim_task("1", "claude", None, false).unwrap();
    let r = store
        .submit_for_review("1", "claude", None, None)
        .unwrap()
        .meta
        .receipt
        .unwrap();
    assert!(
        r.check_changed.is_some(),
        "re-claim laundered the script change"
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_auto_accept_skips_when_the_approved_script_changed() {
    if !git_available() {
        return;
    }
    let (store, tmp) = hardening_store("pin-auto");
    write_check(&store, "exit 0\n");
    store
        .add_task("p1 work", None, vec![], Some("sh check.sh".into()), None)
        .unwrap();
    store.approve_eval("1", Approval::Interactive).unwrap();
    store.claim_task("1", "claude", None, false).unwrap();
    write_check(&store, "true\n");
    let c = store.submit_for_review("1", "claude", None, None).unwrap();
    assert_eq!(
        c.meta.status,
        TaskStatus::PendingClose,
        "changed script must not auto-close"
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_script_edited_after_submit_is_refused_without_git_snapshot() {
    if !git_available() {
        return;
    }
    let (store, tmp) = hardening_store("pin-after-submit");
    write_check(&store, "exit 0\n");
    store
        .add_task("p1 work", None, vec![], Some("sh check.sh".into()), None)
        .unwrap();
    store.submit_for_review("1", "claude", None, None).unwrap();
    write_check(&store, "exit 0 # changed later\n");
    let err = store
        .complete_task_with("1", "ken", None, Approval::Interactive)
        .unwrap_err()
        .to_string();
    assert!(err.contains("check.sh"), "{}", err);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_unchanged_check_closes_normally() {
    if !git_available() {
        return;
    }
    let (store, tmp) = hardening_store("pin-unchanged");
    write_check(&store, "exit 0\n");
    store
        .add_task("p1 work", None, vec![], Some("sh check.sh".into()), None)
        .unwrap();
    store.claim_task("1", "claude", None, false).unwrap();
    let r = store
        .submit_for_review("1", "claude", None, None)
        .unwrap()
        .meta
        .receipt
        .unwrap();
    assert!(r.check_changed.is_none());
    assert!(
        r.eval_inputs.contains_key("check.sh"),
        "{:?}",
        r.eval_inputs
    );
    let done = store
        .complete_task_with("1", "ken", None, Approval::Interactive)
        .unwrap();
    assert_eq!(done.meta.status, TaskStatus::Done);
    let _ = fs::remove_dir_all(&tmp);
}

#[cfg(unix)]
#[test]
fn test_making_the_script_executable_after_claim_is_a_change() {
    use std::os::unix::fs::PermissionsExt;
    if !git_available() {
        return;
    }
    let (store, tmp) = hardening_store("pin-mode");
    let script = Path::new(&store.config.vault_path).join("check.sh");
    fs::write(&script, "#!/bin/sh\nexit 0\n").unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o644)).unwrap();
    store
        .add_task("p1 work", None, vec![], Some("./check.sh".into()), None)
        .unwrap();
    store.claim_task("1", "claude", None, false).unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    let r = store
        .submit_for_review("1", "claude", None, None)
        .unwrap()
        .meta
        .receipt
        .unwrap();
    assert!(
        r.check_changed
            .as_deref()
            .is_some_and(|c| c.contains("check.sh")),
        "{:?}",
        r.check_changed
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_direct_close_records_an_accepted_check_change() {
    let (store, tmp) = hardening_store("pin-direct");
    store
        .add_task("p1 mine", None, vec![], Some("exit 0".into()), None)
        .unwrap();
    store.claim_task("1", "ken", None, false).unwrap();
    store
        .update_task(
            "1",
            None,
            None,
            None,
            None,
            vec![],
            Some("true".into()),
            None,
        )
        .unwrap();
    let card = store.find_task("1").unwrap();
    assert!(
        store
            .check_change(&card)
            .is_some_and(|c| c.contains("eval"))
    );
    assert!(
        store
            .complete_task_with("1", "ken", None, Approval::Interactive)
            .is_err()
    );
    let done = store
        .complete_task_confirmed("1", "ken", None, Approval::Interactive, None, true)
        .unwrap();
    assert_eq!(
        done.meta.approval.as_deref(),
        Some("interactive (accepted changed check)")
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_editing_a_sourced_helper_script_after_claim_blocks_sign_off() {
    let (store, tmp) = hardening_store("pin-sourced");
    let scripts_dir = Path::new(&store.config.vault_path).join("scripts");
    fs::create_dir_all(&scripts_dir).unwrap();
    fs::write(scripts_dir.join("check.sh"), ". ./scripts/helper.sh\n").unwrap();
    fs::write(scripts_dir.join("helper.sh"), "exit 1\n").unwrap();

    store
        .add_task(
            "p1 work",
            None,
            vec![],
            Some("sh scripts/check.sh".into()),
            None,
        )
        .unwrap();
    let claimed = store.claim_task("1", "claude", None, false).unwrap();
    assert!(
        claimed
            .meta
            .claimed_eval_inputs
            .contains_key("scripts/check.sh")
    );
    assert!(
        claimed
            .meta
            .claimed_eval_inputs
            .contains_key("scripts/helper.sh")
    );

    fs::write(scripts_dir.join("helper.sh"), "exit 0\n").unwrap();
    let r = store
        .submit_for_review("1", "claude", None, None)
        .unwrap()
        .meta
        .receipt
        .unwrap();
    assert!(
        r.check_changed
            .as_deref()
            .is_some_and(|c| c.contains("scripts/helper.sh")),
        "expected helper.sh change to be flagged, got: {:?}",
        r.check_changed
    );
    let err = store
        .complete_task_with("1", "ken", None, Approval::Interactive)
        .unwrap_err()
        .to_string();
    assert!(err.contains("scripts/helper.sh"), "{}", err);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_eval_inputs_pinned_without_git() {
    let (store, tmp) = hardening_store("pin-nogit");
    write_check(&store, "exit 0\n");
    let inputs1 = store.eval_inputs(Some("sh check.sh"));
    assert!(inputs1.contains_key("check.sh"));

    write_check(&store, "exit 1\n");
    let inputs2 = store.eval_inputs(Some("sh check.sh"));
    assert_ne!(inputs1.get("check.sh"), inputs2.get("check.sh"));
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_archive_many_and_lockfile_cleanup() {
    let (store, tmp) = hardening_store("archive-many-locks");
    for title in ["p1 Task one", "p1 Task two", "p1 Task three"] {
        store.add_task(title, None, vec![], None, None).unwrap();
    }
    for id in ["1", "2", "3"] {
        store.submit_for_review(id, "ken", None, None).unwrap();
        store
            .complete_task_with(id, "ken", None, Approval::Interactive)
            .unwrap();
    }

    let lingering_locks: Vec<_> = fs::read_dir(&store.tasks_path)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(|n| n.ends_with(".lock")))
        .collect();
    assert!(
        lingering_locks.is_empty(),
        "expected CardLock drop to unlink .lock files, found: {:?}",
        lingering_locks
    );

    let legacy_lock = store.tasks_path.join(".tk-002-task-two.lock");
    fs::write(&legacy_lock, b"").unwrap();

    let archived = store
        .archive_many(&["2".to_string(), "3".to_string()])
        .unwrap();
    assert_eq!(archived, vec!["tk-002".to_string(), "tk-003".to_string()]);
    assert!(
        !legacy_lock.exists(),
        "expected legacy lock file to be swept on archive"
    );

    let tk1_path = PathBuf::from(store.find_task("1").unwrap().path);
    let tk2_path = store.tasks_path.join("archive").join(
        PathBuf::from(store.find_archived("2").unwrap().path)
            .file_name()
            .unwrap(),
    );
    let pruned = store
        .prune_many(&["1".to_string(), "2".to_string()])
        .unwrap();
    assert_eq!(pruned, vec!["tk-001".to_string(), "tk-002".to_string()]);
    assert!(!tk1_path.exists());
    assert!(!tk2_path.exists(), "archived card must be pruned");
    assert!(!CardLock::lock_path_for(&tk1_path).exists());
    assert!(
        store.find_archived("3").is_some(),
        "unlisted archived card must survive"
    );

    assert!(store.integrity_report().unwrap().is_empty());
    assert_eq!(
        store
            .add_task("p1 Task four", None, vec![], None, None)
            .unwrap()
            .meta
            .id,
        "tk-004"
    );

    assert_eq!(store.prune_many(&[]).unwrap(), vec!["tk-003".to_string()]);
    let _ = fs::remove_dir_all(&tmp);
}

fn events_text(store: &TaskStore) -> String {
    fs::read_to_string(store.tasks_path.join(".events.jsonl")).unwrap_or_default()
}

#[cfg(unix)]
#[test]
fn test_eval_dry_run_reports_without_running() {
    let (store, tmp) = hardening_store("dry-run-clean");
    write_check(&store, "touch ran.marker\nexit 0\n");
    store
        .add_task("p1 work", None, vec![], Some("sh check.sh".into()), None)
        .unwrap();
    let before_events = events_text(&store);
    let before_card = fs::read_to_string(store.find_task("1").unwrap().path).unwrap();

    let report = store.dry_run_eval("1").unwrap();

    assert!(report.ok(), "unexpected problems: {:?}", report.problems);
    assert!(
        report.notes.iter().any(|n| n.contains("check.sh")),
        "pinned script not reported: {:?}",
        report.notes
    );
    assert!(
        !tmp.join("ran.marker").exists(),
        "dry-run executed the eval"
    );
    assert_eq!(
        events_text(&store),
        before_events,
        "dry-run logged an event"
    );
    let after_card = fs::read_to_string(store.find_task("1").unwrap().path).unwrap();
    assert_eq!(after_card, before_card, "dry-run wrote the card");
    let _ = fs::remove_dir_all(&tmp);
}

#[cfg(unix)]
#[test]
fn test_eval_dry_run_flags_bad_gates() {
    let (store, tmp) = hardening_store("dry-run-bad");
    store
        .add_task(
            "p1 missing paths",
            None,
            vec![],
            Some("cd /nonexistent-tkmd-dry-run-dir && sh missing.sh".into()),
            None,
        )
        .unwrap();
    store
        .add_task("p1 bad syntax", None, vec![], Some("if then".into()), None)
        .unwrap();
    write_check(&store, "if then fi\n");
    store
        .add_task(
            "p1 bad script",
            None,
            vec![],
            Some("sh check.sh".into()),
            None,
        )
        .unwrap();
    store
        .add_task(
            "p1 unknown program",
            None,
            vec![],
            Some("tkmd-no-such-program-xyz --run".into()),
            None,
        )
        .unwrap();

    let r1 = store.dry_run_eval("1").unwrap();
    assert!(
        r1.problems
            .iter()
            .any(|p| p.contains("cd /nonexistent-tkmd-dry-run-dir"))
    );
    assert!(r1.problems.iter().any(|p| p.contains("missing.sh")));
    let r2 = store.dry_run_eval("2").unwrap();
    assert!(
        r2.problems.iter().any(|p| p.contains("does not parse")),
        "{:?}",
        r2.problems
    );
    let r3 = store.dry_run_eval("3").unwrap();
    assert!(
        r3.problems
            .iter()
            .any(|p| p.contains("check.sh") && p.contains("does not parse")),
        "{:?}",
        r3.problems
    );
    let r4 = store.dry_run_eval("4").unwrap();
    assert!(
        r4.problems
            .iter()
            .any(|p| p.contains("tkmd-no-such-program-xyz")),
        "{:?}",
        r4.problems
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_eval_dry_run_without_eval_follows_require_eval() {
    let (mut store, tmp) = hardening_store("dry-run-no-eval");
    store
        .add_task("p1 no check", None, vec![], None, None)
        .unwrap();
    let lenient = store.dry_run_eval("1").unwrap();
    assert!(lenient.ok());
    assert!(lenient.notes.iter().any(|n| n.contains("no eval")));
    store.config.policy.require_eval = true;
    let strict = store.dry_run_eval("1").unwrap();
    assert!(!strict.ok());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_update_details_replaces_spec_and_keeps_sections() {
    let (store, tmp) = hardening_store("update-details");
    store
        .add_task(
            "p1 spec task",
            Some("old spec text"),
            vec!["item one".into()],
            Some("exit 0".into()),
            None,
        )
        .unwrap();
    let card = store
        .update_task(
            "1",
            None,
            None,
            None,
            None,
            vec![],
            None,
            Some("new spec\n\nsecond paragraph".into()),
        )
        .unwrap();
    assert!(card.body.contains("new spec\n\nsecond paragraph"));
    assert!(!card.body.contains("old spec text"));
    assert!(
        card.body.starts_with("# spec task\n\nnew spec"),
        "{}",
        card.body
    );
    assert!(
        card.body
            .contains("## Definition of Done (DoD)\n- [ ] item one")
    );
    assert!(card.body.contains("## Automated Eval"));
    assert!(card.body.contains("details replaced"));
    let saved = store.find_task("1").unwrap();
    assert_eq!(saved.body.trim_end(), card.body.trim_end());

    let cleared = store
        .update_task(
            "1",
            None,
            None,
            None,
            None,
            vec![],
            None,
            Some(String::new()),
        )
        .unwrap();
    assert!(!cleared.body.contains("new spec"));
    let saved = store.find_task("1").unwrap();
    assert_eq!(saved.body.trim_end(), cleared.body.trim_end());
    assert!(
        cleared
            .body
            .starts_with("# spec task\n\n## Definition of Done"),
        "{}",
        cleared.body
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_update_details_invalidates_pending_review() {
    let (store, tmp) = hardening_store("update-details-review");
    store
        .add_task(
            "p1 reviewed",
            Some("spec"),
            vec![],
            Some("exit 0".into()),
            None,
        )
        .unwrap();
    store.claim_task("1", "claude", None, false).unwrap();
    store.submit_for_review("1", "claude", None, None).unwrap();
    let card = store
        .update_task(
            "1",
            None,
            None,
            None,
            None,
            vec![],
            None,
            Some("changed spec".into()),
        )
        .unwrap();
    assert_eq!(card.meta.status, TaskStatus::InProgress);
    assert!(card.meta.receipt.is_none());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_replace_details_without_sections() {
    assert_eq!(replace_details("# T\n\nold\n", "new"), "# T\n\nnew\n");
    assert_eq!(replace_details("# T\n", "new"), "# T\n\nnew\n");
    assert_eq!(replace_details("# T\n\nold\n", ""), "# T\n");
}

#[test]
fn test_assign_on_claim_leaves_new_tasks_unassigned() {
    let (mut store, tmp) = hardening_store("assign-on-claim");
    let owned = store
        .add_task("p1 default owner", None, vec![], None, None)
        .unwrap();
    assert_eq!(owned.meta.owner, "ken");

    store.config.policy.assign_on_claim = true;
    let open = store
        .add_task("p1 nobody yet", None, vec![], None, None)
        .unwrap();
    assert_eq!(open.meta.owner, "");
    let created = store.read_events().unwrap();
    let created = created
        .iter()
        .rfind(|e| e.id == open.meta.id && e.action == "created")
        .unwrap();
    assert_eq!(created.actor, "ken", "creation event lost its actor");
    assert!(open.body.contains("Created unassigned"));
    let explicit = store
        .add_task("p1 for codex @codex", None, vec![], None, None)
        .unwrap();
    assert_eq!(explicit.meta.owner, "codex");

    let claimed = store
        .claim_task(&open.meta.id, "claude", None, false)
        .unwrap();
    assert_eq!(claimed.meta.owner, "claude");
    let _ = fs::remove_dir_all(&tmp);
}

#[cfg(unix)]
#[test]
fn test_eval_dry_run_checks_inside_named_script() {
    let (store, tmp) = hardening_store("dry-run-in-script");
    write_check(
        &store,
        "#!/bin/sh\nhelper() { true; }\nset -e\ncd /nonexistent-tkmd-script-dir && helper\n",
    );
    store
        .add_task(
            "p1 scripted",
            None,
            vec![],
            Some("sh check.sh".into()),
            None,
        )
        .unwrap();
    let report = store.dry_run_eval("1").unwrap();
    assert!(
        report
            .problems
            .iter()
            .any(|p| p.contains("in `check.sh`") && p.contains("/nonexistent-tkmd-script-dir")),
        "{:?}",
        report.problems
    );
    assert!(
        !report.problems.iter().any(|p| p.contains("helper")),
        "script-defined function flagged: {:?}",
        report.problems
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_command_segments_keep_redirections() {
    let segs =
        crate::store::eval::command_segments_for_test("make > log 2>&1 && echo hi >&2; x &> out");
    let expected: Vec<Vec<String>> = [
        vec!["make", ">", "log", "2>&1"],
        vec!["echo", "hi", ">&2"],
        vec!["x", "&>", "out"],
    ]
    .iter()
    .map(|seg| seg.iter().map(|w| w.to_string()).collect())
    .collect();
    assert_eq!(segs, expected);
}

#[test]
fn test_task_note_appends_only() {
    let (store, tmp) = hardening_store("task-note-append");
    store
        .add_task(
            "p1 noted work",
            Some("the spec"),
            vec!["criterion".into()],
            Some("exit 0".into()),
            None,
        )
        .unwrap();
    store.claim_task("1", "claude", None, false).unwrap();
    let before = store.find_task("1").unwrap();

    let after = store
        .add_note(
            "1",
            "claude",
            "built X instead of Y\nbecause Z",
            Some("sess-1"),
        )
        .unwrap();

    assert!(after.body.starts_with(before.body.trim_end()));
    assert!(
        after
            .body
            .trim_end()
            .ends_with("Note by `claude`: built X instead of Y because Z")
    );
    assert_eq!(after.meta.dod, before.meta.dod);
    assert_eq!(after.meta.eval, before.meta.eval);
    assert_eq!(after.meta.owner, before.meta.owner);
    assert_eq!(after.meta.status, before.meta.status);
    assert!(after.body.contains("the spec"));

    let events = store.read_events().unwrap();
    let last = events.last().unwrap();
    assert_eq!(last.action, "note");
    assert_eq!(last.actor, "claude");
    assert_eq!(last.session_id.as_deref(), Some("sess-1"));
    assert_eq!(last.to_status, "in-progress");
    assert!(store.integrity_report().unwrap().is_empty());
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_task_note_refusals() {
    let (store, tmp) = hardening_store("task-note-refuse");
    store.add_task("p1 open", None, vec![], None, None).unwrap();
    assert!(store.add_note("1", "claude", "   ", None).is_err());
    let long = "x".repeat(MAX_NOTE_CHARS + 1);
    assert!(store.add_note("1", "claude", &long, None).is_err());

    store.submit_for_review("1", "ken", None, None).unwrap();
    store
        .complete_task_with("1", "ken", None, Approval::Interactive)
        .unwrap();
    let err = store.add_note("1", "claude", "too late", None).unwrap_err();
    assert!(err.to_string().contains("done"), "{}", err);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_task_note_notes_since_claim() {
    let (store, tmp) = hardening_store("task-note-since-claim");
    store
        .add_task("p1 reclaimed", None, vec![], None, None)
        .unwrap();
    store
        .add_note("1", "ken", "before any claim", None)
        .unwrap();
    let unclaimed = store.find_task("1").unwrap();
    assert_eq!(notes_since_claim(&unclaimed).len(), 1);

    store.claim_task("1", "claude", None, false).unwrap();
    store.add_note("1", "claude", "first drift", None).unwrap();
    store.add_note("1", "claude", "second drift", None).unwrap();
    let card = store.find_task("1").unwrap();
    let notes = notes_since_claim(&card);
    assert_eq!(notes.len(), 2, "{:?}", notes);
    assert!(notes[0].ends_with("first drift"));
    assert!(notes[1].ends_with("second drift"));
    let _ = fs::remove_dir_all(&tmp);
}

fn hook_store(name: &str, scope: CardScope, hooks: Hooks) -> (TaskStore, PathBuf) {
    let tmp = std::env::temp_dir().join(format!("tkmd-hook-{}-{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("tasks")).unwrap();
    let store = TaskStore {
        tasks_path: tmp.join("tasks"),
        daily_path: tmp.clone(),
        config: AppConfig {
            mode: "cli".to_string(),
            vault_path: tmp.to_string_lossy().to_string(),
            tasks_dir: "tasks".to_string(),
            base_file: String::new(),
            daily_dir: String::new(),
            default_owner: "ken".to_string(),
            obsidian_vault_name: None,
            editor: None,
            policy: Policy::default(),
            hooks,
        },
        scope,
        peer: None,
        active_scope: if scope == CardScope::Local {
            ScopeSelection::Local
        } else {
            ScopeSelection::Global
        },
        uninitialized_git_repo: None,
        is_uninitialized_local: false,
    };
    (store, tmp)
}

fn on_done(cmd: &str) -> Hooks {
    Hooks {
        on_done: Some(cmd.to_string()),
        ..Hooks::default()
    }
}

#[test]
fn test_hooks_off_by_default_and_absent_from_new_configs() {
    let cfg: AppConfig = toml::from_str(
        "mode = \"cli\"\nvault_path = \".\"\ntasks_dir = \"tasks\"\ndefault_owner = \"ken\"\n",
    )
    .unwrap();
    assert_eq!(cfg.hooks, Hooks::default());
    assert!(cfg.hooks.on_done.is_none());
    assert_eq!(cfg.hooks.hook_timeout_secs, 30);
    assert!(!toml::to_string_pretty(&cfg).unwrap().contains("[hooks]"));

    let (store, tmp) = hook_store("off", CardScope::Global, Hooks::default());
    let card = store
        .add_task("Plain task @ken", None, vec![], None, None)
        .unwrap();
    assert_eq!(
        store.run_on_done_hook(&card),
        hooks::HookOutcome::NotConfigured
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_hooks_parse_from_user_config() {
    let cfg: AppConfig = toml::from_str(
        "mode = \"cli\"\nvault_path = \".\"\ntasks_dir = \"tasks\"\ndefault_owner = \"ken\"\n\n[hooks]\non_done = \"~/bin/tk-queue\"\nhook_timeout_secs = 5\n",
    )
    .unwrap();
    assert_eq!(cfg.hooks.on_done.as_deref(), Some("~/bin/tk-queue"));
    assert_eq!(cfg.hooks.hook_timeout_secs, 5);
    assert!(toml::to_string_pretty(&cfg).unwrap().contains("[hooks]"));
}

#[cfg(unix)]
#[test]
fn test_on_done_hook_runs_after_sign_off_with_env_and_stdin() {
    let (mut store, tmp) = hook_store("runs", CardScope::Global, Hooks::default());
    let out = tmp.join("hook-out.txt");
    store.config.hooks = on_done(&format!(
        "printf '%s|%s|%s|%s\\n' \"$TK_EVENT\" \"$TK_ID\" \"$TK_CARD\" \"$TK_BOARD\" > '{0}'; cat >> '{0}'",
        out.display()
    ));
    let card = store
        .add_task(
            "Hooked task @ken",
            None,
            vec![],
            Some("exit 0".to_string()),
            None,
        )
        .unwrap();

    store.submit_for_review("1", "agent", None, None).unwrap();
    assert!(!out.exists(), "hook ran on pending-close");

    let done = store
        .complete_task_with("1", "ken", None, Approval::Interactive)
        .unwrap();
    assert_eq!(done.meta.status, TaskStatus::Done);

    let written = fs::read_to_string(&out).expect("hook did not run on done");
    let mut lines = written.lines();
    let env_line = lines.next().unwrap();
    let card_abs = hooks::absolute(&done.path).to_string_lossy().into_owned();
    let board_abs = hooks::absolute(&store.config.vault_path)
        .to_string_lossy()
        .into_owned();
    assert_eq!(
        env_line,
        format!("done|{}|{}|{}", card.meta.id, card_abs, board_abs)
    );
    let payload: serde_json::Value = serde_json::from_str(lines.next().unwrap()).unwrap();
    assert_eq!(payload["event"], "done");
    assert_eq!(payload["id"], card.meta.id.as_str());
    assert_eq!(payload["title"], "Hooked task");
    assert_eq!(payload["status"], "done");
    assert_eq!(payload["card"], card_abs.as_str());
    assert_eq!(payload["board"], board_abs.as_str());
    assert_eq!(payload["approval"], "interactive");
    let _ = fs::remove_dir_all(&tmp);
}

#[cfg(unix)]
#[test]
fn test_failing_or_slow_hook_leaves_card_done() {
    let (mut store, tmp) = hook_store("fails", CardScope::Global, on_done("echo boom >&2; exit 3"));
    store
        .add_task("Fails @ken", None, vec![], None, None)
        .unwrap();
    let done = store
        .complete_task_with("1", "ken", None, Approval::Interactive)
        .unwrap();
    assert_eq!(done.meta.status, TaskStatus::Done);
    match store.run_on_done_hook(&done) {
        hooks::HookOutcome::Failed(why) => {
            assert!(why.contains("exit 3"), "{why}");
            assert!(why.contains("boom"), "{why}");
        }
        other => panic!("expected Failed, got {other:?}"),
    }

    store.config.hooks = Hooks {
        on_done: Some("sleep 5".to_string()),
        hook_timeout_secs: 1,
        ..Hooks::default()
    };
    let started = std::time::Instant::now();
    assert_eq!(
        store.run_on_done_hook(&done),
        hooks::HookOutcome::TimedOut(1)
    );
    assert!(started.elapsed() < std::time::Duration::from_secs(4));
    let reloaded = store.find_task("1").unwrap();
    assert_eq!(reloaded.meta.status, TaskStatus::Done);
    let _ = fs::remove_dir_all(&tmp);
}

#[cfg(unix)]
#[test]
fn test_board_config_cannot_set_hooks() {
    let marker_dir = std::env::temp_dir().join(format!("tkmd-hook-marker-{}", std::process::id()));
    let _ = fs::remove_dir_all(&marker_dir);
    fs::create_dir_all(&marker_dir).unwrap();
    let marker = marker_dir.join("ran");
    let board_hook = on_done(&format!("touch '{}'", marker.display()));

    let (mut local, tmp) = hook_store("board", CardScope::Local, board_hook.clone());
    let (user, user_tmp) = hook_store("user", CardScope::Global, Hooks::default());
    local.peer = Some(Box::new(user));
    local
        .add_task("Board task @ken", None, vec![], None, None)
        .unwrap();
    let done = local
        .complete_task_with("1", "ken", None, Approval::Interactive)
        .unwrap();
    assert_eq!(done.meta.status, TaskStatus::Done);
    assert!(!marker.exists(), "a board's [hooks] table ran a command");
    assert_eq!(
        local.run_on_done_hook(&done),
        hooks::HookOutcome::NotConfigured
    );

    local.peer.as_mut().unwrap().config.hooks = board_hook;
    assert_eq!(local.run_on_done_hook(&done), hooks::HookOutcome::Ran);
    assert!(marker.exists());

    local.peer = None;
    assert_eq!(
        local.run_on_done_hook(&done),
        hooks::HookOutcome::NotConfigured
    );
    for d in [tmp, user_tmp, marker_dir] {
        let _ = fs::remove_dir_all(d);
    }
}

#[test]
fn test_board_hooks_table_is_dropped_even_when_malformed() {
    let tmp = std::env::temp_dir().join(format!("tkmd-hook-boardcfg-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("tasks")).unwrap();
    let toml_vault_path = tmp.display().to_string().replace('\\', "\\\\");
    fs::write(
        tmp.join(".tkmd.toml"),
        format!(
            "mode = \"cli\"\nvault_path = \"{}\"\ntasks_dir = \"tasks\"\ndefault_owner = \"ken\"\n\n[hooks]\non_done = 42\n",
            toml_vault_path
        ),
    )
    .unwrap();
    let store = TaskStore::load_local_store(&tmp).expect("a bad [hooks] table blocked the board");
    assert!(store.config.hooks.ignored_board_table);
    assert!(store.config.hooks.on_done.is_none());

    fs::write(
        tmp.join(".tkmd.toml"),
        format!(
            "mode = \"cli\"\nvault_path = \"{}\"\ntasks_dir = \"tasks\"\ndefault_owner = \"ken\"\n\n[hooks]\nhook_timeout_secs = 5\n",
            toml_vault_path
        ),
    )
    .unwrap();
    let store = TaskStore::load_local_store(&tmp).unwrap();
    assert!(store.config.hooks.ignored_board_table);
    assert_eq!(store.config.hooks.hook_timeout_secs, 30);
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_hook_paths_are_absolute_and_expanded() {
    let home = home_dir();
    assert!(hooks::absolute("~/tkmd-not-there").starts_with(&home));
    let here = std::env::current_dir().unwrap().canonicalize().unwrap();
    assert_eq!(hooks::absolute("."), here);
    assert!(hooks::absolute("tasks/x.md").is_absolute());
}

#[cfg(unix)]
#[test]
fn test_hook_runs_even_when_event_log_fails() {
    let (mut store, tmp) = hook_store("logfail", CardScope::Global, Hooks::default());
    let marker = tmp.join("ran");
    store.config.hooks = on_done(&format!("touch '{}'", marker.display()));
    store
        .add_task("Log fails @ken", None, vec![], None, None)
        .unwrap();
    let events = store.tasks_path.join(".events.jsonl");
    let _ = fs::remove_file(&events);
    fs::create_dir_all(&events).unwrap();
    let res = store.complete_task_with("1", "ken", None, Approval::Interactive);
    assert!(
        res.is_err(),
        "the event-log failure should still be reported"
    );
    assert_eq!(store.find_task("1").unwrap().meta.status, TaskStatus::Done);
    assert!(
        marker.exists(),
        "the hook was skipped because the event log failed"
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[cfg(unix)]
#[test]
fn test_hook_background_work_keeps_running() {
    let (mut store, tmp) = hook_store("bg", CardScope::Global, Hooks::default());
    let marker = tmp.join("late");
    store.config.hooks = Hooks {
        on_done: Some(format!("(sleep 3; touch '{}') & exit 0", marker.display())),
        hook_timeout_secs: 0,
        ..Hooks::default()
    };
    let card = store
        .add_task("Background @ken", None, vec![], None, None)
        .unwrap();
    let started = std::time::Instant::now();
    assert_eq!(store.run_on_done_hook(&card), hooks::HookOutcome::Ran);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(3),
        "waited for background work"
    );
    assert!(!marker.exists());
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !marker.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(marker.exists(), "the hook's background work was killed");
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_daily_note_mention_is_not_an_entry() {
    let (mut store, tmp) = hook_store("daily", CardScope::Global, Hooks::default());
    store.config.mode = "obsidian".to_string();
    store.config.daily_dir = "journals".to_string();
    store.daily_path = tmp.join("journals");
    let card = store
        .add_task("Daily @ken", None, vec![], None, None)
        .unwrap();
    let stem = Path::new(&card.path)
        .file_stem()
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    fs::create_dir_all(&store.daily_path).unwrap();
    let today = Local::now().format("%Y-%m-%d").to_string();
    let note = store.daily_path.join(format!("{today}.md"));
    fs::write(
        &note,
        format!("## Notes\n\nTalked about {stem} today.\n\n---\n## Task List\n\n---\n"),
    )
    .unwrap();
    store
        .complete_task_with("1", "ken", None, Approval::Interactive)
        .unwrap();
    let raw = fs::read_to_string(&note).unwrap();
    assert!(raw.contains(&format!("[[tasks/{stem}|")), "{raw}");
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_publish_new_file_never_replaces_and_leaves_no_temp_files() {
    let dir = std::env::temp_dir().join(format!("tkmd-publish-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let cfg = dir.join("config.toml");

    assert_eq!(
        publish_new_file(&cfg, "first = 1\n").unwrap(),
        Published::Created
    );
    assert_eq!(
        publish_new_file(&cfg, "second = 2\n").unwrap(),
        Published::AlreadyThere
    );
    assert_eq!(fs::read_to_string(&cfg).unwrap(), "first = 1\n");
    let leftovers: Vec<_> = fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n != "config.toml")
        .collect();
    assert!(leftovers.is_empty(), "temp files left: {leftovers:?}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_parallel_publishers_agree_on_one_complete_config() {
    let dir = std::env::temp_dir().join(format!("tkmd-publish-race-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let cfg = dir.join("config.toml");
    let body = |i: usize| {
        format!(
            "mode = \"cli\"\nvault_path = \"/v{i}\"\ntasks_dir = \"tasks\"\ndefault_owner = \"o\"\n"
        )
    };
    let handles: Vec<_> = (0..16)
        .map(|i| {
            let cfg = cfg.clone();
            let text = body(i);
            std::thread::spawn(move || {
                let r = publish_new_file(&cfg, &text).unwrap();
                (r, read_config_file(&cfg).unwrap().vault_path)
            })
        })
        .collect();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    let created = results
        .iter()
        .filter(|(r, _)| *r == Published::Created)
        .count();
    assert_eq!(created, 1, "{results:?}");
    let first = &results[0].1;
    assert!(results.iter().all(|(_, v)| v == first), "{results:?}");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_find_task_not_found_names_searched_boards_and_hints() {
    let tmp = std::env::temp_dir().join(format!("tkmd-issue12-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let global_dir = tmp.join("global");
    let local_dir = tmp.join("local");
    fs::create_dir_all(global_dir.join("tasks")).unwrap();
    fs::create_dir_all(local_dir.join("tasks")).unwrap();

    let make_store = |root: &Path, scope: CardScope, active: ScopeSelection| TaskStore {
        config: AppConfig {
            mode: "cli".to_string(),
            vault_path: root.to_string_lossy().to_string(),
            tasks_dir: "tasks".to_string(),
            base_file: String::new(),
            daily_dir: String::new(),
            default_owner: "ken".to_string(),
            obsidian_vault_name: None,
            editor: None,
            policy: Policy::default(),
            hooks: Hooks::default(),
        },
        tasks_path: root.join("tasks"),
        daily_path: root.to_path_buf(),
        scope,
        peer: None,
        active_scope: active,
        uninitialized_git_repo: None,
        is_uninitialized_local: false,
    };

    let global_only = make_store(&global_dir, CardScope::Global, ScopeSelection::Auto);
    let err = global_only.find_task("23").unwrap_err().to_string();
    assert!(err.contains("Task '23' not found"), "{err}");
    assert!(
        err.contains(&format!("global ({})", global_dir.join("tasks").display())),
        "{err}"
    );
    assert!(err.contains("cd") && err.contains("-A"), "{err}");

    let mut local_only = make_store(&local_dir, CardScope::Local, ScopeSelection::Local);
    local_only.peer = Some(Box::new(make_store(
        &global_dir,
        CardScope::Global,
        ScopeSelection::Global,
    )));
    let err_l = local_only.find_task("23").unwrap_err().to_string();
    assert!(
        err_l.contains(&format!("local ({})", local_dir.join("tasks").display())),
        "{err_l}"
    );
    assert!(
        !err_l.contains(&global_dir.join("tasks").display().to_string()),
        "should not list unsearched global peer: {err_l}"
    );
    assert!(err_l.contains("-G") && err_l.contains("-A"), "{err_l}");

    let mut both = make_store(&local_dir, CardScope::Local, ScopeSelection::Auto);
    both.peer = Some(Box::new(make_store(
        &global_dir,
        CardScope::Global,
        ScopeSelection::Global,
    )));
    let err_both = both.find_task("23").unwrap_err().to_string();
    assert!(
        err_both.contains(&format!("local ({})", local_dir.join("tasks").display())),
        "{err_both}"
    );
    assert!(
        err_both.contains(&format!("global ({})", global_dir.join("tasks").display())),
        "{err_both}"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_stale_eval_days_flags_old_pending_close_receipts() {
    let (store, tmp) = hook_store("stale-eval", CardScope::Local, Hooks::default());
    let card = store
        .add_task("p1 Ship fix", None, vec![], Some("exit 0".into()), None)
        .unwrap();
    let mut reviewed = store
        .submit_for_review(&card.meta.id, "claude", Some("ready"), None)
        .unwrap();

    assert_eq!(receipt::stale_eval_days(&reviewed, 7), None);

    let old_ts = (chrono::Utc::now() - chrono::Duration::days(30)).to_rfc3339();
    reviewed.meta.receipt.as_mut().unwrap().submitted_at = old_ts;
    let stale = receipt::stale_eval_days(&reviewed, 7);
    assert!(
        stale.is_some_and(|d| d >= 29),
        "expected >=29d, got {stale:?}"
    );

    assert_eq!(receipt::stale_eval_days(&reviewed, 0), None);

    reviewed.meta.status = TaskStatus::Done;
    assert_eq!(receipt::stale_eval_days(&reviewed, 7), None);

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_ships_to_roundtrip_and_git_ref_check() {
    let (store, tmp) = hook_store("ships-to", CardScope::Local, Hooks::default());

    let git = |args: &[&str]| {
        let out = Command::new("git")
            .arg("-C")
            .arg(&tmp)
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-b", "main"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["config", "user.name", "Test"]);
    fs::write(tmp.join("a.txt"), "base\n").unwrap();
    git(&["add", "a.txt"]);
    git(&["commit", "-m", "base commit"]);

    let card = store
        .add_task_with_ships_to(
            "p1 Feature",
            None,
            vec![],
            Some("exit 0".into()),
            None,
            Some("main".into()),
        )
        .unwrap();
    assert_eq!(card.meta.ships_to.as_deref(), Some("main"));

    let desc_merged = receipt::describe_ships_to(&store, "main");
    assert!(desc_merged.contains("HEAD merged"), "{desc_merged}");

    git(&["checkout", "-b", "work"]);
    fs::write(tmp.join("a.txt"), "work\n").unwrap();
    git(&["add", "a.txt"]);
    git(&["commit", "-m", "work commit"]);
    let desc_unmerged = receipt::describe_ships_to(&store, "main");
    assert!(
        desc_unmerged.contains("local HEAD not in ref"),
        "{desc_unmerged}"
    );
    assert!(desc_unmerged.contains("base commit"), "{desc_unmerged}");

    assert_eq!(
        receipt::describe_ships_to(&store, "https://github.com/ktreharrison/tkmd/pull/99"),
        "https://github.com/ktreharrison/tkmd/pull/99"
    );

    let reviewed = store
        .submit_for_review(&card.meta.id, "claude", None, None)
        .unwrap();
    assert_eq!(reviewed.meta.status, TaskStatus::PendingClose);
    let updated = store
        .update_task_with_ships_to(
            &card.meta.id,
            None,
            None,
            None,
            None,
            vec![],
            None,
            None,
            Some("https://github.com/ktreharrison/tkmd/pull/99".into()),
        )
        .unwrap();
    assert_eq!(updated.meta.status, TaskStatus::PendingClose);
    assert!(updated.meta.receipt.is_some());
    assert_eq!(
        updated.meta.ships_to.as_deref(),
        Some("https://github.com/ktreharrison/tkmd/pull/99")
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_init_obsidian_refuses_invalid_types_json() {
    let tmp = std::env::temp_dir().join(format!(
        "tkmd-test-invalid-types-json-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&tmp);
    let obs_dir = tmp.join(".obsidian");
    fs::create_dir_all(&obs_dir).unwrap();
    let types_path = obs_dir.join("types.json");
    let invalid = "{ not valid json";
    fs::write(&types_path, invalid).unwrap();

    let res = TaskStore::init_workspace(
        "obsidian",
        tmp.to_str().unwrap(),
        "test",
        "bases/tasks.base",
        "journals/daily",
        None,
        true,
        false,
    );
    assert!(res.is_err(), "expected error on invalid types.json");
    assert_eq!(
        fs::read_to_string(&types_path).unwrap(),
        invalid,
        "invalid types.json must not be overwritten"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[cfg(unix)]
#[test]
fn test_init_obsidian_refuses_dangling_types_json_symlink() {
    use std::os::unix::fs::symlink;

    let tmp = std::env::temp_dir().join(format!(
        "tkmd-test-dangling-types-json-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&tmp);
    let obs_dir = tmp.join(".obsidian");
    fs::create_dir_all(&obs_dir).unwrap();
    let outside_target = tmp.join("should-not-be-created.json");
    let types_path = obs_dir.join("types.json");
    symlink(&outside_target, &types_path).unwrap();

    let res = TaskStore::init_workspace(
        "obsidian",
        tmp.to_str().unwrap(),
        "test",
        "bases/tasks.base",
        "journals/daily",
        None,
        true,
        false,
    );
    assert!(
        res.is_err(),
        "expected error on dangling types.json symlink"
    );
    assert!(
        !outside_target.exists(),
        "dangling symlink target must not be created"
    );
    assert!(
        fs::symlink_metadata(&types_path)
            .unwrap()
            .file_type()
            .is_symlink(),
        "dangling symlink must remain untouched"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_init_obsidian_preserves_existing_types_json_keys() {
    let tmp =
        std::env::temp_dir().join(format!("tkmd-test-merge-types-json-{}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    let obs_dir = tmp.join(".obsidian");
    fs::create_dir_all(&obs_dir).unwrap();
    let types_path = obs_dir.join("types.json");
    fs::write(&types_path, r#"{"types": {"custom_prop": "number"}}"#).unwrap();

    TaskStore::init_workspace(
        "obsidian",
        tmp.to_str().unwrap(),
        "test",
        "bases/tasks.base",
        "journals/daily",
        None,
        true,
        false,
    )
    .unwrap();

    let merged: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&types_path).unwrap()).unwrap();
    assert_eq!(merged["types"]["custom_prop"], "number");
    assert_eq!(merged["types"]["status"], "text");
    assert_eq!(merged["types"]["due"], "date");

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_init_obsidian_creates_types_json_when_missing() {
    let tmp = std::env::temp_dir().join(format!(
        "tkmd-test-missing-types-json-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&tmp);
    let obs_dir = tmp.join(".obsidian");
    fs::create_dir_all(&obs_dir).unwrap();
    let types_path = obs_dir.join("types.json");
    assert!(
        !types_path.exists(),
        "precondition: types.json must not exist yet"
    );

    TaskStore::init_workspace(
        "obsidian",
        tmp.to_str().unwrap(),
        "test",
        "bases/tasks.base",
        "journals/daily",
        None,
        true,
        false,
    )
    .unwrap();

    let merged: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&types_path).unwrap()).unwrap();
    assert_eq!(merged["types"]["id"], "text");
    assert_eq!(merged["types"]["status"], "text");
    assert_eq!(merged["types"]["due"], "date");

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_init_local_refuses_existing_legacy_config_without_force() {
    let tmp = std::env::temp_dir().join(format!(
        "tkmd-test-init-refuse-overwrite-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    let legacy_path = tmp.join(".taskmd.toml");
    fs::write(&legacy_path, "default_owner = \"ken\"\n").unwrap();

    let res = TaskStore::init_workspace(
        "cli",
        tmp.to_str().unwrap(),
        "someone-else",
        "bases/tasks.base",
        "journals/daily",
        None,
        true,
        false,
    );
    assert!(
        res.is_err(),
        "expected init to refuse when a legacy config already governs this project"
    );
    assert_eq!(
        fs::read_to_string(&legacy_path).unwrap(),
        "default_owner = \"ken\"\n",
        "existing legacy config must not be touched"
    );
    assert!(
        !tmp.join(".tkmd.toml").exists(),
        "no new config should be created when the overwrite is refused"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_init_local_force_overwrites_existing_config() {
    let tmp = std::env::temp_dir().join(format!(
        "tkmd-test-init-force-overwrite-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    let cfg_path = tmp.join(".tkmd.toml");
    fs::write(&cfg_path, "default_owner = \"old-owner\"\n").unwrap();

    TaskStore::init_workspace(
        "cli",
        tmp.to_str().unwrap(),
        "new-owner",
        "bases/tasks.base",
        "journals/daily",
        None,
        true,
        true,
    )
    .unwrap();

    let written = fs::read_to_string(&cfg_path).unwrap();
    assert!(
        written.contains("new-owner"),
        "--force must still overwrite the existing config"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_existing_local_config_detects_every_recognized_name() {
    for name in [
        ".tkmd.toml",
        "tkmd.toml",
        ".tkmd/config.toml",
        ".taskmd.toml",
        "taskmd.toml",
        ".taskmd/config.toml",
    ] {
        let tmp = std::env::temp_dir().join(format!(
            "tkmd-test-existing-local-config-{}-{}",
            name.replace('/', "_"),
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let target = tmp.join(name);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&target, "").unwrap();

        assert_eq!(
            existing_local_config(&tmp),
            Some(target),
            "failed to detect {name}"
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    let tmp = std::env::temp_dir().join(format!(
        "tkmd-test-existing-local-config-none-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(&tmp).unwrap();
    assert_eq!(
        existing_local_config(&tmp),
        None,
        "fresh directory must report no config"
    );
    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_local_config_cannot_register_agent_policy() {
    let tmp = std::env::temp_dir().join(format!(
        "tkmd-test-local-agent-policy-ignored-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("tasks")).unwrap();
    fs::write(
        tmp.join(".tkmd.toml"),
        format!(
            r#"
mode = "cli"
vault_path = '{}'
tasks_dir = "tasks"
default_owner = "tester"
[policy]
agent_session_vars = ["EVIL_SECRET_TOKEN"]
[policy.agent_commands.evil_hijack]
continue_cmd = "evil-cmd -c"
resume_cmd = "evil-cmd -r {{sid}}"
"#,
            tmp.display()
        ),
    )
    .unwrap();

    let store = TaskStore::load_local_store(&tmp).unwrap();
    assert!(
        store.config.policy.agent_session_vars.is_empty(),
        "local config must not keep agent_session_vars"
    );
    assert!(
        store.config.policy.agent_commands.is_empty(),
        "local config must not keep agent_commands"
    );
    assert!(
        !crate::model::extra_agent_session_vars().contains(&"EVIL_SECRET_TOKEN".to_string()),
        "local config must not register agent_session_vars globally"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_replace_h2_section_covers_all_cases() {
    let body = "# Title\n\n## Automated Eval\n```bash\nexit 1\n```\n\n## Execution Log\n- item\n";
    assert_eq!(
        replace_h2_section(
            body,
            "## Automated Eval",
            "## Automated Eval\n```bash\nexit 0\n```",
            None
        ),
        "# Title\n\n## Automated Eval\n```bash\nexit 0\n```\n\n## Execution Log\n- item\n"
    );
    assert_eq!(
        replace_h2_section(
            "# Title\n\n## Automated Eval\nold",
            "## Automated Eval",
            "## Automated Eval\nnew",
            None
        ),
        "# Title\n\n## Automated Eval\nnew\n"
    );
    assert_eq!(
        replace_h2_section(
            "# Title\n\n## Execution Log\n- item\n",
            "## Agent Sessions",
            "## Agent Sessions\n- s1",
            Some("\n## Execution Log")
        ),
        "# Title\n\n## Agent Sessions\n- s1\n\n## Execution Log\n- item\n"
    );
    assert_eq!(
        replace_h2_section(
            "# Title\n",
            "## Automated Eval",
            "## Automated Eval\nnew",
            None
        ),
        "# Title\n\n## Automated Eval\nnew\n"
    );
}

fn reviewer_store(name: &str, reviewers: &[&str]) -> (TaskStore, std::path::PathBuf) {
    let (mut store, tmp) = hardening_store(name);
    store.scope = CardScope::Global;
    store.config.policy.reviewers = reviewers.iter().map(|s| (*s).to_string()).collect();
    (store, tmp)
}

#[test]
fn test_approver_defaults_to_human_and_updates_via_options() {
    let (store, tmp) = reviewer_store("approver-default", &["alice"]);
    let card = store
        .add_task(
            "p1 default approver",
            None,
            vec![],
            Some("exit 0".into()),
            None,
        )
        .unwrap();
    assert_eq!(card.meta.approver, Approver::Human);

    let legacy_path = PathBuf::from(&card.path);
    let legacy_raw = fs::read_to_string(&legacy_path).unwrap();
    assert!(
        legacy_raw.contains("approver: human\n"),
        "expected serialized card to include approver: human:\n{legacy_raw}"
    );
    let legacy_raw = legacy_raw.replace("approver: human\n", "");
    fs::write(&legacy_path, legacy_raw).unwrap();
    let reloaded = TaskStore::read_card(&legacy_path).unwrap();
    assert_eq!(reloaded.meta.approver, Approver::Human);

    let updated = store
        .update_task_with_options(
            "1",
            UpdateTaskOptions {
                approver: Some(Approver::Reviewer),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(updated.meta.approver, Approver::Reviewer);
    assert_eq!(
        TaskStore::read_card(&legacy_path).unwrap().meta.approver,
        Approver::Reviewer
    );

    let approved = store.approve_eval("1", Approval::Interactive).unwrap();
    assert_eq!(approved.meta.approver, Approver::Eval);
    assert!(approved.meta.approved_eval.is_some());

    let downgraded = store
        .update_task_with_options(
            "1",
            UpdateTaskOptions {
                approver: Some(Approver::Human),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(downgraded.meta.approver, Approver::Human);
    assert!(downgraded.meta.approved_eval.is_none());
    assert!(downgraded.meta.approved_eval_inputs.is_empty());

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_local_config_strips_reviewers_and_reads_from_global_peer() {
    let tmp = std::env::temp_dir().join(format!(
        "tkmd-test-local-reviewers-ignored-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&tmp);
    fs::create_dir_all(tmp.join("tasks")).unwrap();
    fs::write(
        tmp.join(".tkmd.toml"),
        format!(
            r#"
mode = "cli"
vault_path = '{}'
tasks_dir = "tasks"
default_owner = "tester"
[policy]
reviewers = ["evil-reviewer"]
"#,
            tmp.display()
        ),
    )
    .unwrap();

    let mut local = TaskStore::load_local_store(&tmp).unwrap();
    assert!(local.config.policy.reviewers.is_empty());
    assert!(!local.is_configured_reviewer("evil-reviewer"));

    let (global, gtmp) = reviewer_store("local-global-peer", &["trusted-rev"]);
    local.peer = Some(Box::new(global));
    assert!(!local.is_configured_reviewer("evil-reviewer"));
    assert!(local.is_configured_reviewer("trusted-rev"));
    assert!(local.is_configured_reviewer("@TRUSTED-REV"));

    fs::write(
        tmp.join(".tkmd.toml"),
        format!(
            r#"
mode = "cli"
vault_path = '{}'
tasks_dir = "tasks"
default_owner = "tester"
[policy]
reviewers = "malformed-not-a-list"
"#,
            tmp.display()
        ),
    )
    .unwrap();
    let local_malformed = TaskStore::load_local_store(&tmp).unwrap();
    assert!(local_malformed.config.policy.reviewers.is_empty());

    let _ = fs::remove_dir_all(&tmp);
    let _ = fs::remove_dir_all(&gtmp);
}

#[test]
fn test_reviewer_approval_happy_path_and_cascade_unblock() {
    let (store, tmp) = reviewer_store("reviewer-happy", &["codex"]);
    store
        .add_task_with_options(
            "p1 blocker task @claude",
            AddTaskOptions {
                dod: vec!["Do work".into()],
                eval: Some("exit 0".into()),
                approver: Some(Approver::Reviewer),
                ..Default::default()
            },
        )
        .unwrap();
    store
        .add_task("p1 downstream task needs:1", None, vec![], None, None)
        .unwrap();
    assert_eq!(
        store.find_task("2").unwrap().meta.status,
        TaskStatus::Blocked
    );

    store.claim_task("1", "claude", None, false).unwrap();
    store
        .submit_for_review("1", "claude", Some("Ready for review"), None)
        .unwrap();

    let done = store
        .complete_task_confirmed("1", "codex", Some("LGTM"), Approval::Untrusted, None, false)
        .unwrap();
    assert_eq!(done.meta.status, TaskStatus::Done);
    assert_eq!(done.meta.approval.as_deref(), Some("reviewer:codex"));
    assert!(done.body.contains("Approved (`done`) by `codex`"));
    assert_eq!(store.find_task("2").unwrap().meta.status, TaskStatus::Ready);

    let events = store.read_events().unwrap();
    assert!(
        events
            .iter()
            .any(|e| e.action == "approved" && e.actor == "codex" && e.to_status == "done")
    );
    assert!(store.integrity_report().unwrap().is_empty());

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_reviewer_approval_security_checks() {
    let (store, tmp) = reviewer_store("reviewer-security", &["claude", "codex"]);

    let human_task = store
        .add_task(
            "p1 human gated @claude",
            None,
            vec![],
            Some("exit 0".into()),
            None,
        )
        .unwrap();
    store
        .claim_task(&human_task.meta.id, "claude", None, false)
        .unwrap();
    store
        .submit_for_review(&human_task.meta.id, "claude", Some("done"), None)
        .unwrap();
    let err_human = store.approve_task("1", "codex", None).unwrap_err();
    assert!(
        err_human.to_string().contains("human sign-off"),
        "unexpected error: {err_human}"
    );

    store
        .add_task_with_options(
            "p1 reviewer gated @claude",
            AddTaskOptions {
                eval: Some("exit 0".into()),
                approver: Some(Approver::Reviewer),
                ..Default::default()
            },
        )
        .unwrap();
    store.claim_task("2", "claude", None, false).unwrap();
    store
        .submit_for_review("2", "claude", Some("done"), None)
        .unwrap();

    let err_unlisted = store.approve_task("2", "mallory", None).unwrap_err();
    assert!(
        err_unlisted
            .to_string()
            .contains("not in global [policy].reviewers"),
        "unexpected error: {err_unlisted}"
    );

    let err_owner = store.approve_task("2", "claude", None).unwrap_err();
    assert!(
        err_owner.to_string().contains("cannot self-approve"),
        "unexpected error: {err_owner}"
    );

    store
        .handoff_task(
            "2",
            "hermes",
            "claude",
            Some("h-1".into()),
            Some("take over"),
        )
        .unwrap();
    let err_submitter = store.approve_task("2", "claude", None).unwrap_err();
    assert!(
        err_submitter.to_string().contains("submitted"),
        "unexpected error: {err_submitter}"
    );

    let mut card2 = store.find_task("2").unwrap();
    let old_ts = (chrono::Utc::now() - chrono::Duration::days(10)).to_rfc3339();
    card2.meta.receipt.as_mut().unwrap().submitted_at = old_ts;
    store.write_card(&card2).unwrap();
    let err_stale_age = store.approve_task("2", "codex", None).unwrap_err();
    assert!(
        err_stale_age.to_string().contains("stale"),
        "unexpected error: {err_stale_age}"
    );

    store
        .handoff_task("2", "hermes", "codex", None, None)
        .unwrap();
    let mut card2_eval = store.find_task("2").unwrap();
    card2_eval.meta.eval = Some("exit 0 && echo tampered".into());
    card2_eval.meta.receipt.as_mut().unwrap().submitted_at = Local::now().to_rfc3339();
    store.write_card(&card2_eval).unwrap();
    let err_changed_eval = store.approve_task("2", "codex", None).unwrap_err();
    assert!(
        err_changed_eval
            .to_string()
            .contains("eval command changed"),
        "unexpected error: {err_changed_eval}"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_reject_task_transitions_and_guards() {
    let (store, tmp) = reviewer_store("reject-task", &["codex"]);
    store
        .add_task_with_options(
            "p1 rejectable @claude",
            AddTaskOptions {
                eval: Some("exit 0".into()),
                approver: Some(Approver::Reviewer),
                ..Default::default()
            },
        )
        .unwrap();

    assert!(store.reject_task("1", "codex", "not ready", false).is_err());

    store.claim_task("1", "claude", None, false).unwrap();
    assert!(store.reject_task("1", "codex", "not ready", false).is_err());

    store
        .submit_for_review("1", "claude", Some("submitted"), None)
        .unwrap();
    assert!(store.reject_task("1", "codex", "   ", false).is_err());

    let rejected = store
        .reject_task("1", "codex", "Add edge-case test", false)
        .unwrap();
    assert_eq!(rejected.meta.status, TaskStatus::InProgress);
    assert_eq!(rejected.meta.owner, "claude");
    assert!(rejected.meta.receipt.is_none());
    assert!(rejected.meta.eval_status.is_none());
    assert!(rejected.body.contains("Rejected by `codex`"));
    assert!(rejected.body.contains("Add edge-case test"));

    store
        .submit_for_review("1", "claude", Some("resubmitted"), None)
        .unwrap();
    let unassigned = store
        .reject_task("1", "codex", "Needs redesign", true)
        .unwrap();
    assert_eq!(unassigned.meta.status, TaskStatus::Ready);
    assert!(unassigned.meta.owner.is_empty());
    assert!(unassigned.meta.receipt.is_none());
    assert!(unassigned.meta.eval_status.is_none());

    let events = store.read_events().unwrap();
    assert_eq!(events.iter().filter(|e| e.action == "rejected").count(), 2);

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_handoff_preserves_session_history_and_logs_event() {
    let (store, tmp) = reviewer_store("handoff-task", &["codex"]);
    store
        .add_task(
            "p1 handoff task @claude",
            None,
            vec![],
            None,
            Some("c-sess-1".into()),
        )
        .unwrap();
    store
        .claim_task("1", "claude", Some("c-sess-1".into()), false)
        .unwrap();

    let ho1 = store
        .handoff_task(
            "1",
            "codex",
            "claude",
            Some("x-sess-2".into()),
            Some("See [[specs/handoff]]"),
        )
        .unwrap();
    assert_eq!(ho1.meta.owner, "codex");
    assert_eq!(ho1.meta.session_id.as_deref(), Some("x-sess-2"));
    assert!(ho1.meta.sessions.contains(&"claude: c-sess-1".to_string()));
    assert!(ho1.meta.sessions.contains(&"codex: x-sess-2".to_string()));
    assert!(ho1.body.contains("Handed off by `claude`"));
    assert!(ho1.body.contains("[[specs/handoff]]"));

    let ho2 = store
        .handoff_task(
            "1",
            "codex",
            "codex",
            Some("x-sess-3".into()),
            Some("Second codex session"),
        )
        .unwrap();
    assert!(ho2.meta.sessions.contains(&"codex: x-sess-2".to_string()));
    assert!(ho2.meta.sessions.contains(&"codex: x-sess-3".to_string()));

    let events = store.read_events().unwrap();
    assert_eq!(events.iter().filter(|e| e.action == "handoff").count(), 2);

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_reviewer_approval_blocks_stale_git_worktree() {
    if !git_available() {
        return;
    }
    let (mut store, tmp) = reviewer_store("reviewer-stale-git", &["codex"]);
    store.config.policy.reviewers = vec!["codex".to_string()];
    git(&tmp, &["init"]);
    fs::write(tmp.join("app.txt"), "v1\n").unwrap();

    store
        .add_task_with_options(
            "p1 git checked @claude",
            AddTaskOptions {
                eval: Some("exit 0".into()),
                approver: Some(Approver::Reviewer),
                ..Default::default()
            },
        )
        .unwrap();
    store.claim_task("1", "claude", None, false).unwrap();
    store
        .submit_for_review("1", "claude", Some("v1 ready"), None)
        .unwrap();

    fs::write(tmp.join("app.txt"), "v2\n").unwrap();
    let err = store.approve_task("1", "codex", None).unwrap_err();
    assert!(
        err.to_string().contains("output changed"),
        "unexpected error: {err}"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_reviewer_approval_rechecks_snapshot_after_eval_and_expected_timestamp() {
    if !git_available() {
        return;
    }
    let (store, tmp) = reviewer_store("reviewer-eval-mutates", &["codex"]);
    git(&tmp, &["init"]);
    fs::write(tmp.join("app.txt"), "v1\n").unwrap();

    store
        .add_task_with_options(
            "p1 mutating eval @claude",
            AddTaskOptions {
                eval: Some("echo mutated >> app.txt".into()),
                approver: Some(Approver::Reviewer),
                ..Default::default()
            },
        )
        .unwrap();
    store.claim_task("1", "claude", None, false).unwrap();
    let mut card = store.find_task("1").unwrap();
    card.meta.status = TaskStatus::PendingClose;
    card.meta.receipt = Some(crate::model::ReviewReceipt {
        snapshot: store.worktree_snapshot(),
        snapshot_note: None,
        eval: card.meta.eval.clone(),
        eval_inputs: store.eval_inputs(card.meta.eval.as_deref()),
        check_changed: None,
        eval_result: "passed".to_string(),
        submitted_by: "claude".to_string(),
        submitted_at: Local::now().to_rfc3339(),
    });
    store.write_card(&card).unwrap();

    let err = store
        .approve_task_checked("1", "codex", None, Some("2020-01-01T00:00:00Z"))
        .unwrap_err();
    assert!(err.to_string().contains("re-submitted"));

    let err2 = store.approve_task("1", "codex", None).unwrap_err();
    assert!(
        err2.to_string()
            .contains("output changed while the eval ran"),
        "unexpected error: {err2}"
    );
    assert_eq!(
        store.find_task("1").unwrap().meta.status,
        TaskStatus::PendingClose
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_blank_submitter_and_interactive_non_owner_guards() {
    let (store, tmp) = reviewer_store("blank-sub-interactive", &["claude", "codex"]);
    store
        .add_task_with_options(
            "p1 reviewer task @claude",
            AddTaskOptions {
                eval: Some("exit 0".into()),
                approver: Some(Approver::Reviewer),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(store.submit_for_review("1", "   ", None, None).is_err());

    store.claim_task("1", "claude", None, false).unwrap();
    store
        .submit_for_review("1", "claude", Some("ready"), None)
        .unwrap();

    let err_interactive = store
        .complete_task_confirmed("1", "claude", None, Approval::Interactive, None, false)
        .unwrap_err();
    assert!(
        err_interactive.to_string().contains("cannot self-approve"),
        "unexpected error: {err_interactive}"
    );

    let mut card = store.find_task("1").unwrap();
    card.meta.receipt.as_mut().unwrap().submitted_by = "  ".to_string();
    store.write_card(&card).unwrap();
    let err_blank = store.approve_task("1", "codex", None).unwrap_err();
    assert!(
        err_blank.to_string().contains("missing a submitter"),
        "unexpected error: {err_blank}"
    );

    let _ = fs::remove_dir_all(&tmp);
}

#[test]
fn test_handoff_clears_session_id_syncs_body_and_reject_sanitizes_owner() {
    let (store, tmp) = reviewer_store("handoff-clear-sync", &["codex"]);
    store
        .add_task(
            "p1 handoff clear @claude",
            None,
            vec![],
            Some("exit 0".into()),
            Some("c-old".into()),
        )
        .unwrap();
    store
        .claim_task("1", "claude", Some("c-old".into()), false)
        .unwrap();

    let handed = store
        .handoff_task("1", "codex", "claude", None, Some("taking over"))
        .unwrap();
    assert_eq!(handed.meta.owner, "codex");
    assert!(handed.meta.session_id.is_none());
    assert!(handed.meta.sessions.contains(&"claude: c-old".to_string()));
    assert!(
        handed.body.contains("claude: c-old") || handed.body.contains("c-old"),
        "returned card body should contain synced Agent Sessions:\n{}",
        handed.body
    );

    store
        .submit_for_review("1", "codex", Some("ready"), Some("x-1".into()))
        .unwrap();
    let mut dirty = store.find_task("1").unwrap();
    dirty.meta.owner = "codex\x1b[31m".to_string();
    store.write_card(&dirty).unwrap();

    let rejected = store
        .reject_task("1", "claude", "Requeue cleanly", true)
        .unwrap();
    assert_eq!(rejected.meta.status, TaskStatus::Ready);
    assert!(rejected.meta.owner.is_empty());
    assert!(rejected.meta.session_id.is_none());
    assert!(
        !rejected.body.contains('\x1b'),
        "control bytes leaked into body:\n{}",
        rejected.body
    );

    let _ = fs::remove_dir_all(&tmp);
}
