#![deny(clippy::print_stdout)]

pub mod config;
pub mod doctor;
pub mod eval;
pub mod hooks;
pub mod lock;
pub mod receipt;
#[cfg(test)]
mod tests;

pub use config::{
    AppConfig, Approval, Hooks, Policy, ScopeSelection, detect_editor, detect_git_root,
    detect_installed_editors, detect_local_store, detect_obsidian_vault,
};
pub use lock::CardLock;

use crate::model::{
    CardScope, TaskCard, TaskFrontmatter, TaskStatus, agent_continue_cmd, agent_resume_cmd,
    is_human, register_agent_policy, set_human_owner,
};
use crate::todotxt::parse_todotxt;
use anyhow::{Context, Result, bail};
use chrono::{Datelike, Local};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub struct TaskStore {
    pub config: AppConfig,
    pub tasks_path: PathBuf,
    pub daily_path: PathBuf,
    pub scope: CardScope,
    pub peer: Option<Box<TaskStore>>,
    pub active_scope: ScopeSelection,
    pub uninitialized_git_repo: Option<PathBuf>,
    pub is_uninitialized_local: bool,
}

/// Whether [`publish_new_file`] created the file or found one another process created first.
#[derive(Debug, PartialEq, Eq)]
enum Published {
    Created,
    AlreadyThere,
}

/// Create `path` with `contents` unless it already exists, so that a reader never sees it
/// half-written. On a first run several `tk` processes (parallel agents) can all find no config
/// and write the default; with a plain `fs::write` another process could read the file after it
/// was truncated and before it was written, and fail with "missing field `vault_path`".
fn publish_new_file(path: &Path, contents: &str) -> std::io::Result<Published> {
    use std::io::{ErrorKind, Write};
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    // Unique per attempt, so two writers never share (and truncate) one temporary file.
    let tmp = path.with_extension(format!(
        "toml.tmp-{}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed),
        nanos
    ));
    let written = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .and_then(|mut f| f.write_all(contents.as_bytes()));
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    // A hard link publishes the complete file in one step and fails if the target exists.
    let linked = fs::hard_link(&tmp, path);
    let _ = fs::remove_file(&tmp);
    match linked {
        Ok(()) => Ok(Published::Created),
        Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(Published::AlreadyThere),
        // No hard links here (some network or FAT filesystems): create it in place, still never
        // replacing an existing file. Readers retry on an empty file to cover the brief gap.
        Err(_) => match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
        {
            Ok(mut f) => f
                .write_all(contents.as_bytes())
                .map(|()| Published::Created),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => Ok(Published::AlreadyThere),
            Err(e) => Err(e),
        },
    }
}

/// Replace an existing file's contents atomically: write a temp file in the same directory,
/// then rename it over `path`. `rename` replaces the destination in one step, so a concurrent
/// reader always sees either the complete old file or the complete new one, never the
/// half-written state a plain `fs::write` (open + truncate + write) can leave behind (issue #22).
fn rewrite_file_atomically(path: &Path, contents: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);

    // Write through a symlink at `path` rather than replacing the link itself: `rename`
    // repoints whatever directory entry it is given, so without resolving first, a symlinked
    // config (a common dotfiles setup) would have the symlink replaced by a plain file,
    // leaving the real target untouched (sourcery: "config symlinks are replaced").
    let real_path = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let tmp = real_path.with_extension(format!(
        "toml.tmp-{}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed),
        nanos
    ));
    let written = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .and_then(|mut f| f.write_all(contents.as_bytes()));
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    // Carry over the existing file's permissions (e.g. a hardened 0600) instead of letting the
    // fresh temp file's umask-derived mode win after the rename (sourcery: "private config
    // becomes readable"). Best effort: a failure here still lets the write through.
    if let Ok(meta) = fs::metadata(&real_path) {
        let _ = fs::set_permissions(&tmp, meta.permissions());
    }
    let renamed = fs::rename(&tmp, &real_path);
    if renamed.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    renamed
}

/// Any config file name tkmd recognizes (current or legacy), found directly in `root` --
/// never a parent directory. Used by `init_workspace` to detect a config that already
/// governs this exact directory before writing a fresh default one over it (issue #13).
/// Unlike [`config::detect_local_store`], this never walks upward: a parent project's config
/// is not this project's config, and must not block or be confused with it.
fn existing_local_config(root: &Path) -> Option<PathBuf> {
    [
        ".tkmd.toml",
        "tkmd.toml",
        ".tkmd/config.toml",
        ".taskmd.toml",
        "taskmd.toml",
        ".taskmd/config.toml",
    ]
    .into_iter()
    .map(|name| root.join(name))
    .find(|p| p.is_file())
}

/// Read and parse a config file. An empty file is one another process is still creating
/// (see [`publish_new_file`]), so wait briefly for its contents before parsing.
fn read_config_file(path: &Path) -> Result<AppConfig> {
    let mut raw = String::new();
    for _ in 0..50 {
        raw = fs::read_to_string(path).with_context(|| format!("Failed reading {:?}", path))?;
        if !raw.trim().is_empty() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    toml::from_str(&raw).with_context(|| format!("Invalid tkmd config {:?}", path))
}

/// The user's home directory for expanding a leading `~/` in a config path: `$HOME` first (also
/// covers git-bash/MSYS on Windows, where it's often set too), then `%USERPROFILE%` (Windows'
/// own name for it). Falls back to "." so a missing home dir degrades to "look here" instead of
/// panicking -- real gap found by this project's own windows-latest CI run (issues #20/#17's
/// round-7 bug-bash): every `~/...` expansion in this file only ever checked `HOME`, which
/// Windows does not set by default, so `~/...` config paths silently resolved against "."
/// instead of the user's actual profile directory.
pub(crate) fn home_dir() -> String {
    std::env::var("HOME")
        .or_else(|_| std::env::var("USERPROFILE"))
        .unwrap_or_else(|_| ".".to_string())
}

impl TaskStore {
    pub fn config_file_path() -> PathBuf {
        let home = home_dir();
        let modern = PathBuf::from(&home).join(".config/tkmd/config.toml");
        if modern.is_file() {
            return modern;
        }
        let legacy = PathBuf::from(&home).join(".config/taskmd/config.toml");
        if legacy.is_file() {
            return legacy;
        }
        modern
    }

    pub fn load_global_store() -> Result<Self> {
        let cfg_path = Self::config_file_path();

        let config: AppConfig = if cfg_path.exists() {
            read_config_file(&cfg_path)?
        } else {
            let def = AppConfig::default();
            if let Some(parent) = cfg_path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            match publish_new_file(&cfg_path, &toml::to_string_pretty(&def).unwrap_or_default()) {
                // Another process created the config first: use it, not our default.
                Ok(Published::AlreadyThere) => read_config_file(&cfg_path)?,
                // Best effort: the default also works in memory if the write failed.
                Ok(Published::Created) | Err(_) => def,
            }
        };

        let mut config = config;
        set_human_owner(&config.default_owner);
        register_agent_policy(
            &config.policy.agent_session_vars,
            &config.policy.agent_commands,
        );
        // Check for runtime environment variable override (TASKMD_DIR or TASKMD_PATH)
        if let Ok(env_path) = std::env::var("TASKMD_DIR").or_else(|_| std::env::var("TASKMD_PATH"))
        {
            config.vault_path = env_path;
            config.tasks_dir = String::new();
        }

        let home = home_dir();
        let expanded_vault = if config.vault_path.starts_with("~/") {
            format!("{}/{}", home, &config.vault_path[2..])
        } else {
            config.vault_path.clone()
        };

        let vault = PathBuf::from(&expanded_vault);
        let tasks_path = if config.tasks_dir.is_empty() {
            vault.clone()
        } else {
            vault.join(&config.tasks_dir)
        };
        let daily_path = if config.daily_dir.is_empty() {
            vault.clone()
        } else {
            vault.join(&config.daily_dir)
        };
        fs::create_dir_all(&tasks_path)?;

        Ok(Self {
            config,
            tasks_path,
            daily_path,
            scope: CardScope::Global,
            peer: None,
            active_scope: ScopeSelection::Global,
            uninitialized_git_repo: None,
            is_uninitialized_local: false,
        })
    }

    /// Register agent policy (`agent_session_vars` and `agent_commands`) strictly from the
    /// operator's global user config, never from a repo-local `.tkmd.toml`.
    fn register_global_agent_policy() {
        let cfg_path = Self::config_file_path();
        if cfg_path.exists()
            && let Ok(cfg) = read_config_file(&cfg_path)
        {
            register_agent_policy(&cfg.policy.agent_session_vars, &cfg.policy.agent_commands);
        }
    }

    pub fn load_local_store(root: &Path) -> Result<Self> {
        let user = std::env::var("USER").unwrap_or_else(|_| "owner".to_string());
        let cfg_file = if root.join(".tkmd.toml").is_file() {
            Some(root.join(".tkmd.toml"))
        } else if root.join("tkmd.toml").is_file() {
            Some(root.join("tkmd.toml"))
        } else if root.join(".tkmd/config.toml").is_file() {
            Some(root.join(".tkmd/config.toml"))
        } else if root.join(".taskmd.toml").is_file() {
            Some(root.join(".taskmd.toml"))
        } else if root.join("taskmd.toml").is_file() {
            Some(root.join("taskmd.toml"))
        } else if root.join(".taskmd/config.toml").is_file() {
            Some(root.join(".taskmd/config.toml"))
        } else {
            None
        };

        let config: AppConfig = if let Some(p) = cfg_file {
            let raw = fs::read_to_string(&p)
                .with_context(|| format!("Failed reading local config {:?}", p))?;
            // A board cannot set hooks. Drop its [hooks] table before parsing, so a malformed
            // one cannot stop the board from loading, and remember it was there to warn.
            let mut table: toml::Table =
                toml::from_str(&raw).with_context(|| format!("Invalid tkmd config {:?}", p))?;
            let had_hooks = table.remove("hooks").is_some();
            let mut cfg: AppConfig = toml::Value::Table(table)
                .try_into()
                .with_context(|| format!("Invalid tkmd config {:?}", p))?;
            cfg.hooks.ignored_board_table = had_hooks;
            // Agent policy is honored only in the global user config, never in a repo-local
            // board config (prevents secret exfiltration and command hijacking via cloned repos).
            cfg.policy.agent_session_vars.clear();
            cfg.policy.agent_commands.clear();
            cfg
        } else {
            AppConfig {
                mode: "cli".to_string(),
                vault_path: root.to_string_lossy().to_string(),
                tasks_dir: "tasks".to_string(),
                base_file: String::new(),
                daily_dir: String::new(),
                default_owner: user,
                obsidian_vault_name: None,
                editor: Some(detect_editor()),
                policy: Policy::default(),
                hooks: Hooks::default(),
            }
        };

        set_human_owner(&config.default_owner);
        Self::register_global_agent_policy();
        let root_path = PathBuf::from(&config.vault_path);
        let tasks_path = if config.tasks_dir.is_empty() {
            root_path.clone()
        } else {
            root_path.join(&config.tasks_dir)
        };
        let daily_path = if config.daily_dir.is_empty() {
            root_path.clone()
        } else {
            root_path.join(&config.daily_dir)
        };
        Ok(Self {
            config,
            tasks_path,
            daily_path,
            scope: CardScope::Local,
            peer: None,
            active_scope: ScopeSelection::Local,
            uninitialized_git_repo: None,
            is_uninitialized_local: false,
        })
    }

    pub fn load_with_scope(scope_sel: ScopeSelection) -> Result<Self> {
        let global = Self::load_global_store()?;
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let global_vault = PathBuf::from(&global.config.vault_path);
        let local_root = detect_local_store(&cwd, &global_vault);

        match scope_sel {
            ScopeSelection::Global => {
                let mut store = global;
                store.active_scope = ScopeSelection::Global;
                Ok(store)
            }
            ScopeSelection::Local => {
                let is_uninit = local_root.is_none();
                let root = if let Some(r) = local_root {
                    r
                } else if let Some(gr) = detect_git_root(&cwd) {
                    gr
                } else {
                    cwd.clone()
                };
                let mut local = Self::load_local_store(&root)?;
                local.peer = Some(Box::new(global));
                local.active_scope = ScopeSelection::Local;
                local.is_uninitialized_local = is_uninit;
                Ok(local)
            }
            ScopeSelection::All => {
                if let Some(r) = local_root.or_else(|| detect_git_root(&cwd)) {
                    let mut local = Self::load_local_store(&r)?;
                    local.peer = Some(Box::new(global));
                    local.active_scope = ScopeSelection::All;
                    Ok(local)
                } else {
                    let mut store = global;
                    store.active_scope = ScopeSelection::All;
                    Ok(store)
                }
            }
            ScopeSelection::Auto => {
                if let Some(r) = local_root {
                    let mut local = Self::load_local_store(&r)?;
                    local.peer = Some(Box::new(global));
                    local.active_scope = ScopeSelection::Auto;
                    Ok(local)
                } else {
                    let mut store = global;
                    store.active_scope = ScopeSelection::Auto;
                    store.uninitialized_git_repo = detect_git_root(&cwd);
                    Ok(store)
                }
            }
        }
    }

    #[allow(dead_code)]
    pub fn load() -> Result<Self> {
        Self::load_with_scope(ScopeSelection::Auto)
    }

    pub fn open_in_editor(&self, target: &Path) -> Result<()> {
        let ed = self
            .config
            .editor
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(detect_editor);
        let parts: Vec<&str> = ed.split_whitespace().collect();
        if let Some((bin, args)) = parts.split_first() {
            Command::new(bin).args(args).arg(target).status()?;
        }
        Ok(())
    }

    /// Initialize either an Obsidian Vault setup (recommended) or a Standalone CLI setup.
    ///
    /// Refuses to run when a config already governs the target, local or global, unless
    /// `force` is set (issue #13): without this check, a fresh default config silently wins
    /// over whatever `default_owner`/`hooks`/etc. was already configured there, local or
    /// machine-wide.
    pub fn init_workspace(
        mode: &str,
        target_path: &str,
        owner: &str,
        base_file: &str,
        daily_dir: &str,
        editor: Option<String>,
        is_local: bool,
        force: bool,
    ) -> Result<(AppConfig, PathBuf)> {
        let expanded = if let Some(stripped) = target_path.strip_prefix("~/") {
            let home = home_dir();
            format!("{}/{}", home, stripped)
        } else {
            target_path.to_string()
        };
        let root = PathBuf::from(&expanded);

        if !force {
            let existing = if is_local {
                existing_local_config(&root)
            } else {
                let global = Self::config_file_path();
                global.is_file().then_some(global)
            };
            if let Some(existing_path) = existing {
                bail!(
                    "{:?} already configures {}; refusing to overwrite it with a fresh default \
                     config. Back it up and remove it, or re-run with --force to overwrite it.",
                    existing_path,
                    if is_local {
                        "this project"
                    } else {
                        "every project on this machine"
                    }
                );
            }
        }

        let tasks_dir = "tasks".to_string();
        fs::create_dir_all(root.join(&tasks_dir))?;

        let vault_name = if mode == "obsidian" {
            root.file_name()
                .and_then(|s| s.to_str())
                .map(|s| s.to_string())
        } else {
            None
        };

        if mode == "obsidian" {
            // 1. Ensure bases/tasks.base exists
            let base_path = root.join(base_file);
            if let Some(parent) = base_path.parent() {
                fs::create_dir_all(parent)?;
            }
            if !base_path.exists() {
                let base_yaml = format!(
                    r#"filters:
  and:
    - file.inFolder("tasks")
    - type == "task"
views:
  - type: cards
    name: Kanban Board
    groupBy:
      property: status
      direction: ASC
    order:
      - file.name
      - priority
      - owner
      - session_id
      - sessions
      - eval_status
      - project
      - due
    sort:
      - property: priority
        direction: ASC
  - type: table
    name: Pending Close (Sign-Off Queue)
    filters:
      and:
        - status == "pending-close"
    order:
      - id
      - file.name
      - owner
      - session_id
      - sessions
      - eval_status
      - dod
      - updated
    sort:
      - property: priority
        direction: ASC
  - type: table
    name: {owner}'s Queue
    filters:
      and:
        - owner == "{owner}"
        - status != "done"
    order:
      - id
      - file.name
      - priority
      - status
      - dod
      - due
    sort:
      - property: priority
        direction: ASC
  - type: table
    name: Agent Queues
    filters:
      and:
        - owner != "{owner}"
        - status != "done"
    order:
      - id
      - file.name
      - owner
      - session_id
      - sessions
      - priority
      - status
      - eval_status
      - eval
    sort:
      - property: priority
        direction: ASC
  - type: table
    name: Completed Tasks
    filters:
      and:
        - status == "done"
    order:
      - id
      - file.name
      - owner
      - eval_status
      - updated
    sort:
      - property: updated
        direction: DESC
"#,
                    owner = owner
                );
                fs::write(&base_path, base_yaml)?;
            }

            // 2. Safely merge property types into .obsidian/types.json if .obsidian exists
            let obs_dir = root.join(".obsidian");
            if obs_dir.exists() {
                let types_path = obs_dir.join("types.json");
                let _types_lock = Self::lock_card(&types_path)?;
                let mut existed = false;
                let mut root_json: serde_json::Value = match fs::symlink_metadata(&types_path) {
                    Ok(meta) => {
                        if meta.file_type().is_symlink() && fs::metadata(&types_path).is_err() {
                            bail!(
                                "Existing {:?} is a dangling symlink; refusing to overwrite it",
                                types_path
                            );
                        }
                        existed = true;
                        let raw = fs::read_to_string(&types_path)
                            .with_context(|| format!("Failed to read existing {:?}", types_path))?;
                        let parsed: serde_json::Value =
                            serde_json::from_str(&raw).with_context(|| {
                                format!(
                                    "Existing {:?} contains invalid JSON; refusing to overwrite it",
                                    types_path
                                )
                            })?;
                        if !parsed.is_object() {
                            bail!(
                                "Existing {:?} is not a JSON object; refusing to overwrite it",
                                types_path
                            );
                        }
                        if let Some(types_val) = parsed.get("types")
                            && !types_val.is_object()
                        {
                            bail!(
                                "Existing {:?} has a non-object `types` field; refusing to overwrite it",
                                types_path
                            );
                        }
                        parsed
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        serde_json::json!({"types": {}})
                    }
                    Err(e) => {
                        return Err(e).with_context(|| {
                            format!("Failed to inspect existing {:?}", types_path)
                        });
                    }
                };

                let mut changed = !existed;
                if root_json.get("types").is_none() {
                    root_json["types"] = serde_json::json!({});
                    changed = true;
                }
                if let Some(types_obj) = root_json["types"].as_object_mut() {
                    let defaults = [
                        ("id", "text"),
                        ("status", "text"),
                        ("priority", "text"),
                        ("owner", "text"),
                        ("session_id", "text"),
                        ("project", "text"),
                        ("due", "date"),
                        ("dod", "multitext"),
                        ("eval", "text"),
                        ("eval_status", "text"),
                    ];
                    for (k, v) in defaults {
                        if !types_obj.contains_key(k) {
                            types_obj
                                .insert(k.to_string(), serde_json::Value::String(v.to_string()));
                            changed = true;
                        }
                    }
                }
                if changed {
                    let serialized = serde_json::to_string_pretty(&root_json)?;
                    rewrite_file_atomically(&types_path, &serialized)
                        .with_context(|| format!("Failed to write {:?}", types_path))?;
                }
            }
        }

        let cfg = AppConfig {
            mode: mode.to_string(),
            vault_path: expanded,
            tasks_dir,
            base_file: if mode == "obsidian" {
                base_file.to_string()
            } else {
                String::new()
            },
            daily_dir: if mode == "obsidian" {
                daily_dir.to_string()
            } else {
                String::new()
            },
            default_owner: owner.to_string(),
            obsidian_vault_name: vault_name,
            editor: editor.or_else(|| Some(detect_editor())),
            policy: Policy::default(),
            hooks: Hooks::default(),
        };

        let cfg_path = if is_local {
            root.join(".tkmd.toml")
        } else {
            Self::config_file_path()
        };
        if let Some(parent) = cfg_path.parent() {
            fs::create_dir_all(parent)?;
        }
        rewrite_file_atomically(&cfg_path, &toml::to_string_pretty(&cfg)?)?;

        Ok((cfg, cfg_path))
    }

    pub fn list_store_cards(&self) -> Result<Vec<TaskCard>> {
        let mut cards = Vec::new();
        if !self.tasks_path.exists() {
            return Ok(cards);
        }
        for entry in fs::read_dir(&self.tasks_path)? {
            let entry = entry?;
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) != Some("md") {
                continue;
            }
            let fname = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if fname.starts_with('.') || fname.eq_ignore_ascii_case("readme.md") {
                continue;
            }
            match Self::read_card(&path) {
                Ok(mut card) => {
                    card.scope = self.scope;
                    cards.push(card);
                }
                Err(e) => warn_unreadable_card(&path, &e),
            }
        }
        cards.sort_by(|a, b| a.meta.id.cmp(&b.meta.id));
        Ok(cards)
    }

    pub fn list_all(&self) -> Result<Vec<TaskCard>> {
        let mut cards = self.list_store_cards()?;
        if self.active_scope == ScopeSelection::All
            && let Some(ref peer) = self.peer
        {
            let mut peer_cards = peer.list_store_cards()?;
            cards.append(&mut peer_cards);
            cards.sort_by(|a, b| a.meta.id.cmp(&b.meta.id));
        }
        Ok(cards)
    }

    pub fn read_card(path: &Path) -> Result<TaskCard> {
        let raw = fs::read_to_string(path)?;
        if !raw.starts_with("---\n") && !raw.starts_with("---\r\n") {
            bail!("Missing YAML frontmatter in {:?}", path);
        }
        let end_idx = raw[4..]
            .find("\n---")
            .context("Unclosed YAML frontmatter")?
            + 4;
        let yaml_str = &raw[4..end_idx];
        let body = raw[end_idx + 4..]
            .trim_start_matches(['\r', '\n'])
            .to_string();

        let meta: TaskFrontmatter = serde_yaml::from_str(yaml_str)
            .with_context(|| format!("Invalid YAML in {:?}", path))?;

        Ok(TaskCard {
            meta,
            body,
            path: path.to_string_lossy().to_string(),
            scope: CardScope::default(),
        })
    }

    /// Acquire an advisory exclusive lock on a task card to serialize concurrent agent updates.
    pub fn lock_card(path: &Path) -> Result<CardLock> {
        CardLock::acquire_exclusive(path)
    }

    pub fn write_card(&self, card: &TaskCard) -> Result<()> {
        let mut c = card.clone();
        Self::sync_card_sessions(&mut c);
        let yaml = serde_yaml::to_string(&c.meta)?;
        let content = format!("---\n{}---\n\n{}\n", yaml, c.body.trim());

        // POSIX atomic write: write to sibling temp file, then atomic rename
        let target_path = Path::new(&c.path);
        let parent = target_path.parent().unwrap_or_else(|| Path::new("."));
        let file_stem = target_path
            .file_name()
            .and_then(|f| f.to_str())
            .unwrap_or("card");
        let tmp_path = parent.join(format!(".{}.tmp.{}", file_stem, std::process::id()));

        fs::write(&tmp_path, content)?;
        fs::rename(&tmp_path, target_path)?;
        Ok(())
    }

    /// Record or update an agent session entry on the card (`meta.session_id` + `meta.sessions`).
    pub fn record_session_on_card(card: &mut TaskCard, actor: &str, sid: Option<&str>) {
        let clean_actor = actor.trim().trim_start_matches('@').to_lowercase();
        let clean_sid = sid.map(str::trim).filter(|s| !s.is_empty());

        if let Some(s) = clean_sid {
            card.meta.session_id = Some(s.to_string());
        }

        // Determine which agent CLI owns this session
        let agent = if !is_human(&clean_actor) && clean_actor != "agent" {
            clean_actor
        } else if let Some(s) = clean_sid
            && let Some(first_word) = s.split_whitespace().next()
            && matches!(
                first_word.to_lowercase().as_str(),
                "agy" | "claude" | "codex" | "hermes" | "opencode" | "gemini" | "pi"
            )
        {
            first_word.to_lowercase()
        } else if !is_human(&card.meta.owner) && !card.meta.owner.eq_ignore_ascii_case("agent") {
            card.meta.owner.to_lowercase()
        } else {
            return;
        };

        let entry_str = if let Some(s) = clean_sid {
            format!("{}: {}", agent, s)
        } else {
            format!("{}: latest", agent)
        };

        // Update existing entry for the same agent or append a new agent session entry
        let agent_prefix = format!("{}:", agent);
        let prefix_latest = format!("{}: latest", agent);
        if let Some(existing) = card.meta.sessions.iter_mut().find(|e| {
            *e == &entry_str
                || (clean_sid.is_some() && (*e == &prefix_latest || e.starts_with(&agent_prefix)))
        }) {
            if clean_sid.is_some() || *existing == prefix_latest {
                *existing = entry_str;
            }
        } else if (!card
            .meta
            .sessions
            .iter()
            .any(|e| e.starts_with(&agent_prefix))
            || clean_sid.is_some())
            && !card.meta.sessions.contains(&entry_str)
        {
            card.meta.sessions.push(entry_str);
        }
    }

    /// Synchronize `meta.sessions` and the `## Agent Sessions` Markdown section inside `card.body`
    /// so a human viewing the `.md` file in Obsidian or `$EDITOR` always sees copy-pasteable
    /// `resume` and `continue` commands across every agent that touched the task.
    pub fn sync_card_sessions(card: &mut TaskCard) {
        let owner_copy = card.meta.owner.clone();
        let sid_copy = card.meta.session_id.clone();
        let sid_already_assigned = sid_copy.as_deref().is_some_and(|s| {
            card.meta.sessions.iter().any(|entry| {
                entry
                    .split_once(':')
                    .is_some_and(|(_, es)| es.trim() == s.trim())
            })
        });
        if !sid_already_assigned {
            Self::record_session_on_card(card, &owner_copy, sid_copy.as_deref());
        } else {
            Self::record_session_on_card(card, &owner_copy, None);
        }

        if card.meta.sessions.is_empty() {
            return;
        }

        let mut md_lines = Vec::new();
        md_lines.push("## Agent Sessions".to_string());
        for entry in &card.meta.sessions {
            let (agent, raw_sid) = entry
                .split_once(':')
                .map(|(a, s)| (a.trim(), s.trim()))
                .unwrap_or((card.meta.owner.as_str(), entry.as_str()));

            let resume_opt = agent_resume_cmd(agent, Some(raw_sid));
            let cont_opt = agent_continue_cmd(agent);

            match (resume_opt, cont_opt) {
                (Some(res), Some(cont)) if res != cont => {
                    md_lines.push(format!(
                        "- **@{}** (`{}`) — resume: `{}` · continue: `{}`",
                        agent, raw_sid, res, cont
                    ));
                }
                (Some(res), _) => {
                    md_lines.push(format!(
                        "- **@{}** (`{}`) — continue: `{}`",
                        agent, raw_sid, res
                    ));
                }
                _ => {
                    md_lines.push(format!("- **@{}**: `{}`", agent, raw_sid));
                }
            }
        }
        let section_block = md_lines.join("\n");

        if let Some(start_idx) = card.body.find("## Agent Sessions") {
            let after_header = &card.body[start_idx + "## Agent Sessions".len()..];
            if let Some(next_sec_rel) = after_header.find("\n## ") {
                let end_idx = start_idx + "## Agent Sessions".len() + next_sec_rel;
                card.body = format!(
                    "{}{}\n{}",
                    &card.body[..start_idx],
                    section_block,
                    &card.body[end_idx..]
                );
            } else {
                card.body = format!("{}{}\n", &card.body[..start_idx], section_block);
            }
        } else if let Some(exec_idx) = card.body.find("\n## Execution Log") {
            card.body = format!(
                "{}\n\n{}\n\n{}",
                card.body[..exec_idx].trim_end(),
                section_block,
                &card.body[exec_idx + 1..]
            );
        } else {
            card.body = format!("{}\n\n{}\n", card.body.trim_end(), section_block);
        }
    }

    /// Next free id. Counts live cards, archived cards and every id in the event log, so a
    /// deleted or archived task's id is never handed to a new task.
    pub fn next_id(&self) -> Result<String> {
        let num = |id: &str| id.strip_prefix("tk-").and_then(|n| n.parse::<u32>().ok());
        // File names carry the id (`tk-NNN-slug.md`), so no card needs to be parsed.
        let mut max_num = Self::max_id_in_dir(&self.tasks_path)
            .max(Self::max_id_in_dir(&self.tasks_path.join("archive")));
        if self.active_scope == ScopeSelection::All
            && let Some(peer) = &self.peer
        {
            max_num = max_num.max(Self::max_id_in_dir(&peer.tasks_path));
        }
        if let Ok(raw) = fs::read_to_string(self.tasks_path.join(".events.jsonl")) {
            for line in raw.lines() {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(line)
                    && let Some(n) = v.get("id").and_then(|i| i.as_str()).and_then(num)
                {
                    max_num = max_num.max(n);
                }
            }
        }
        Ok(format!("tk-{:03}", max_num + 1))
    }

    /// Auto-detect agent session ID from common environment variables if not explicitly passed.
    /// Checks extra names registered via global `[policy] agent_session_vars` first (issue #24),
    /// so an explicitly configured harness takes precedence over built-in variables.
    pub fn detect_env_session_id() -> Option<String> {
        for var in crate::model::extra_agent_session_vars() {
            if let Ok(val) = std::env::var(&var) {
                let t = val.trim();
                if !t.is_empty() {
                    return Some(t.to_string());
                }
            }
        }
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
            if let Ok(val) = std::env::var(var) {
                let t = val.trim();
                if !t.is_empty() {
                    return Some(t.to_string());
                }
            }
        }
        None
    }

    pub fn add_task(
        &self,
        raw_input: &str,
        details: Option<&str>,
        dod: Vec<String>,
        eval: Option<String>,
        session_id: Option<String>,
    ) -> Result<TaskCard> {
        self.add_task_with_ships_to(raw_input, details, dod, eval, session_id, None)
    }

    pub fn add_task_with_ships_to(
        &self,
        raw_input: &str,
        details: Option<&str>,
        dod: Vec<String>,
        eval: Option<String>,
        session_id: Option<String>,
        ships_to: Option<String>,
    ) -> Result<TaskCard> {
        let mut parsed = parse_todotxt(raw_input, &self.config.default_owner);
        if self.config.policy.assign_on_claim && parse_todotxt(raw_input, "").owner.is_empty() {
            parsed.owner = String::new();
        }
        parsed.title = sanitize_text(&parsed.title);
        parsed.owner = sanitize_text(&parsed.owner);
        if parsed.title.is_empty() {
            bail!("Task title cannot be empty");
        }
        // Serialize id allocation across processes: without this, racing agents reuse ids.
        fs::create_dir_all(&self.tasks_path)?;
        let _store_lock = Self::lock_card(&self.tasks_path)?;
        let id = self.next_id()?;
        let slug = slugify(&parsed.title);
        let filename = format!("{}-{}.md", id, slug);
        let full_path = self.tasks_path.join(&filename);
        let today = Local::now().format("%Y-%m-%d").to_string();

        let topic = parsed
            .tags
            .iter()
            .filter(|t| *t != "task")
            .cloned()
            .collect::<Vec<_>>();

        let eval_status = if eval.is_some() {
            Some("pending".to_string())
        } else {
            None
        };

        let resolved_session = session_id
            .filter(|s| !s.trim().is_empty())
            .or(parsed.session_id)
            .or_else(Self::detect_env_session_id);

        let initial_status = if !parsed.blocked_by.is_empty() {
            TaskStatus::Blocked
        } else {
            TaskStatus::Ready
        };

        let meta = TaskFrontmatter {
            id: id.clone(),
            title: parsed.title.clone(),
            kind: "task".to_string(),
            status: initial_status,
            priority: parsed.priority,
            owner: parsed.owner.clone(),
            topic,
            tags: parsed.tags,
            project: parsed.project,
            due: parsed.due,
            duration: parsed.duration,
            session_id: resolved_session,
            blocked_by: parsed.blocked_by,
            blocks: Vec::new(),
            sessions: Vec::new(),
            dod: dod.clone(),
            eval: eval.clone(),
            eval_status,
            claimed_eval: None,
            receipt: None,
            approval: None,
            ships_to: ships_to
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty()),
            approved_eval: None,
            claimed_eval_inputs: Default::default(),
            check_pinned_at: None,
            approved_eval_inputs: Default::default(),
            created: today.clone(),
            updated: today,
            _organized: true,
        };

        let mut sections = format!("# {}\n", meta.title);
        if let Some(d) = details
            && !d.trim().is_empty()
        {
            // Multiline variant: details is free-form, often multi-paragraph, text.
            sections.push_str(&format!("\n{}\n", sanitize_multiline_text(d.trim())));
        }
        if !dod.is_empty() {
            sections.push_str("\n## Definition of Done (DoD)\n");
            for item in &dod {
                sections.push_str(&format!("- [ ] {}\n", sanitize_text(item)));
            }
        }
        if let Some(ev) = &eval {
            sections.push_str(&format!("\n## Automated Eval\n```bash\n{}\n```\n", ev));
        }
        let session_note = meta
            .resume_command()
            .map(|cmd| format!(" (resume: `{}`)", cmd))
            .unwrap_or_default();
        let assignment = if meta.owner.is_empty() {
            "unassigned (the first claim assigns it)".to_string()
        } else {
            format!("and assigned to `{}`", meta.owner)
        };
        sections.push_str(&format!(
            "\n## Execution Log\n- Created {}{}.",
            assignment, session_note
        ));

        let mut card = TaskCard {
            meta,
            body: sections,
            path: full_path.to_string_lossy().to_string(),
            scope: self.scope,
        };
        Self::sync_card_sessions(&mut card);
        self.write_card(&card)?;
        // An unassigned task (`assign_on_claim`) is still created by someone.
        let creator = if card.meta.owner.is_empty() {
            self.config.default_owner.as_str()
        } else {
            card.meta.owner.as_str()
        };
        self.log_event(
            &card.meta.id,
            "created",
            creator,
            card.meta.session_id.as_deref(),
            None,
            "ready",
            None,
            &card.meta.title,
        )?;
        Ok(card)
    }

    /// Card files are named `<id>-<slug>.md`, so an id lookup reads one directory listing and
    /// parses one file instead of every card in the store.
    fn card_by_id_fast(&self, id: &str) -> Option<TaskCard> {
        let prefix = format!("{}-", id.to_lowercase());
        let exact = format!("{}.md", id.to_lowercase());
        for entry in fs::read_dir(&self.tasks_path).ok()?.flatten() {
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if !(name.ends_with(".md") && (name.starts_with(&prefix) || name == exact)) {
                continue;
            }
            if let Ok(mut card) = Self::read_card(&entry.path())
                && card.meta.id.eq_ignore_ascii_case(id)
            {
                card.scope = self.scope;
                return Some(card);
            }
        }
        None
    }

    /// An archived card (`tasks/archive/<id>-*.md`) here or in the peer store.
    fn find_archived(&self, id: &str) -> Option<TaskCard> {
        let id = normalize_id(id)?;
        let prefix = format!("{}-", id);
        let mut dirs = vec![self.tasks_path.join("archive")];
        if let Some(peer) = &self.peer {
            dirs.push(peer.tasks_path.join("archive"));
        }
        for dir in dirs {
            for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
                let name = entry.file_name().to_string_lossy().to_lowercase();
                if name.starts_with(&prefix)
                    && name.ends_with(".md")
                    && let Ok(card) = Self::read_card(&entry.path())
                    && card.meta.id.eq_ignore_ascii_case(&id)
                {
                    return Some(card);
                }
            }
        }
        None
    }

    /// Status of a blocker by id: live card, then archive. `None` means no card exists.
    fn blocker_status(&self, id: &str) -> Option<TaskStatus> {
        self.find_task(id)
            .ok()
            .map(|c| c.meta.status)
            .or_else(|| self.find_archived(id).map(|_| TaskStatus::Archived))
    }

    /// Highest `tk-NNN` number among card file names in `dir` (no card parsing).
    fn max_id_in_dir(dir: &Path) -> u32 {
        let Ok(entries) = fs::read_dir(dir) else {
            return 0;
        };
        entries
            .flatten()
            .filter_map(|e| {
                let name = e.file_name().to_string_lossy().to_string();
                let id = name.splitn(3, '-').take(2).collect::<Vec<_>>().join("-");
                id.strip_prefix("tk-")
                    .and_then(|n| n.trim_end_matches(".md").parse::<u32>().ok())
            })
            .max()
            .unwrap_or(0)
    }

    /// Search only this store for a task matching `query`.
    /// Returns `Ok(None)` when absent; returns `Err` when a non-id fragment matches multiple cards.
    fn find_task_in_store(&self, query: &str) -> Result<Option<TaskCard>> {
        let q = query.trim().to_lowercase();
        let digits = q.strip_prefix("tk-").unwrap_or(&q);
        let id_query = digits.parse::<u32>().ok().map(|n| format!("tk-{:03}", n));

        if let Some(id) = &id_query
            && let Some(card) = self.card_by_id_fast(id)
        {
            return Ok(Some(card));
        }
        let cards = self.list_store_cards()?;
        if let Some(id) = &id_query {
            // Slow path: a card whose file name no longer starts with its id.
            if let Some(card) = cards
                .into_iter()
                .find(|c| c.meta.id.eq_ignore_ascii_case(id))
            {
                return Ok(Some(card));
            }
        } else if !q.is_empty() {
            let mut matches: Vec<TaskCard> = cards
                .into_iter()
                .filter(|c| {
                    Path::new(&c.path)
                        .file_stem()
                        .and_then(|f| f.to_str())
                        .is_some_and(|f| f.to_lowercase().contains(&q))
                })
                .collect();
            match matches.len() {
                0 => {}
                1 => return Ok(Some(matches.remove(0))),
                _ => bail!(
                    "'{}' matches {} tasks: {}. Use an id",
                    query,
                    matches.len(),
                    matches
                        .iter()
                        .map(|c| format!("{} ({})", c.meta.id, c.meta.title))
                        .collect::<Vec<_>>()
                        .join(", ")
                ),
            }
        }

        Ok(None)
    }

    /// Resolve a task by id (`7`, `tk-7`, `tk-007`) or by a unique fragment of its file name.
    /// Ids match exactly. A name fragment matching several cards is an error listing them,
    /// so `tk d smoke` can never close the wrong task.
    pub fn find_task(&self, query: &str) -> Result<TaskCard> {
        if let Some(card) = self.find_task_in_store(query)? {
            return Ok(card);
        }

        let mut searched = vec![format!("{} ({})", self.scope, self.tasks_path.display())];

        if (self.active_scope == ScopeSelection::Auto || self.active_scope == ScopeSelection::All)
            && let Some(ref peer) = self.peer
        {
            if let Some(card) = peer.find_task_in_store(query)? {
                return Ok(card);
            }
            searched.push(format!("{} ({})", peer.scope, peer.tasks_path.display()));
        }

        let hint = match self.active_scope {
            ScopeSelection::Local => {
                "Try -G for the global vault, -A for all scopes, or cd into another board."
            }
            ScopeSelection::Global => {
                "If the task is in a repo-local board, cd into that repo or run with -A from inside it."
            }
            ScopeSelection::Auto | ScopeSelection::All if searched.len() == 1 => {
                "If the task is in a repo-local board, cd into that repo (with ./tasks) or run with -A from inside it."
            }
            ScopeSelection::Auto | ScopeSelection::All => {
                "If the task lives in another repo-local board, cd into that repo."
            }
        };

        bail!(
            "Task '{}' not found (searched: {}). {}",
            query,
            searched.join(", "),
            hint
        )
    }

    /// Claim a task -> `in-progress`.
    /// Refuses tasks under review or closed, and tasks another owner is working on, unless `force`.
    pub fn claim_task(
        &self,
        query: &str,
        owner: &str,
        session_id: Option<String>,
        force: bool,
    ) -> Result<TaskCard> {
        // The graph lock keeps a claim from passing the blocker check while `tk dep` is adding
        // a new blocker to the same task.
        fs::create_dir_all(&self.tasks_path)?;
        let _graph_lock = Self::lock_card(&self.tasks_path)?;
        let found = self.find_task(query)?;
        let _lock = Self::lock_card(Path::new(&found.path))?;
        let mut card = Self::read_card(Path::new(&found.path))?;
        card.scope = found.scope;
        let prev = card.meta.status.as_str().to_string();
        let today = Local::now().format("%Y-%m-%d").to_string();
        let now_ts = Local::now().format("%Y-%m-%d %H:%M").to_string();
        let new_owner = sanitize_text(owner.trim().trim_start_matches('@')).to_lowercase();

        match card.meta.status {
            TaskStatus::Done | TaskStatus::Archived => {
                bail!("Cannot claim {}: it is already `{}`", card.meta.id, prev);
            }
            TaskStatus::PendingClose if !force => {
                bail!(
                    "Cannot claim {}: it is awaiting sign-off (`pending-close`). Use --force to take it back into work",
                    card.meta.id
                );
            }
            TaskStatus::InProgress
                if !force && !card.meta.owner.eq_ignore_ascii_case(&new_owner) =>
            {
                bail!(
                    "Cannot claim {}: `{}` is working on it. Use --force to take it over",
                    card.meta.id,
                    card.meta.owner
                );
            }
            _ => {}
        }

        let open = self.open_blockers(&card)?;
        if !open.is_empty() {
            bail!(
                "Cannot claim {} — Blocked by open task(s): {}",
                card.meta.id,
                open.join(", ")
            );
        }

        let takeover = if force && !card.meta.owner.eq_ignore_ascii_case(&new_owner) {
            format!(
                " (forced takeover from `{}`, was `{}`)",
                card.meta.owner, prev
            )
        } else if force && prev == "pending-close" {
            " (forced take-back from review)".to_string()
        } else {
            String::new()
        };
        card.meta.status = TaskStatus::InProgress;
        card.meta.owner = new_owner.clone();
        // A new claim starts a new attempt: any earlier review receipt no longer applies.
        card.meta.receipt = None;
        // Pin the check on a fresh claim only. Re-claiming work already in progress or under
        // review keeps the original pin, so "edit the script, re-claim" cannot launder a change.
        if !matches!(prev.as_str(), "in-progress" | "pending-close")
            || card.meta.check_pinned_at.is_none()
        {
            card.meta.claimed_eval = card.meta.eval.clone();
            card.meta.claimed_eval_inputs = self.eval_inputs(card.meta.eval.as_deref());
            card.meta.check_pinned_at = Some(Local::now().to_rfc3339());
        }
        let resolved_sid = session_id
            .filter(|s| !s.trim().is_empty())
            .or_else(Self::detect_env_session_id);
        Self::record_session_on_card(&mut card, &new_owner, resolved_sid.as_deref());
        card.meta.updated = today;
        let session_note = card
            .meta
            .resume_command()
            .map(|cmd| format!(" — resume: `{}`", cmd))
            .unwrap_or_default();
        card.body = format!(
            "{}\n- `{}`: Claimed by `{}` (`in-progress`){}{}.",
            card.body.trim_end(),
            now_ts,
            new_owner,
            takeover,
            session_note
        );

        Self::sync_card_sessions(&mut card);
        self.write_card(&card)?;
        self.log_event(
            &card.meta.id,
            if takeover.is_empty() {
                "claimed"
            } else {
                "claimed-forced"
            },
            &new_owner,
            card.meta.session_id.as_deref(),
            Some(&prev),
            "in-progress",
            None,
            &card.meta.title,
        )?;
        Ok(card)
    }

    /// Blockers in `card.blocked_by` that are not done or archived. A blocker whose card cannot
    /// be found stays blocking (reported as missing): unknown is not the same as done.
    pub(crate) fn open_blockers(&self, card: &TaskCard) -> Result<Vec<String>> {
        if card.meta.blocked_by.is_empty() {
            return Ok(Vec::new());
        }
        let mut open = Vec::new();
        for bid in &card.meta.blocked_by {
            let status = self.blocker_status(bid);
            match status {
                Some(TaskStatus::Done | TaskStatus::Archived) => {}
                Some(_) => open.push(bid.clone()),
                None => open.push(format!(
                    "{} (missing: its card was deleted; remove it from blocked_by)",
                    bid
                )),
            }
        }
        Ok(open)
    }

    /// The peer store that owns `card`, when it was found through this store's peer. Lifecycle
    /// transitions run in the owning store so its cascade and event log see them.
    pub(crate) fn owning_peer(&self, card: &TaskCard) -> Option<&TaskStore> {
        let peer = self.peer.as_deref()?;
        (card.scope != self.scope && Path::new(&card.path).starts_with(&peer.tasks_path))
            .then_some(peer)
    }

    /// Follow-ups for a completed task: the daily-note entry (Obsidian mode) and the user's
    /// `on_done` hook. The completion is already committed, so a failure here is a warning,
    /// never an error that skips work after it. Reports go to stderr (stdout is MCP's channel).
    pub(crate) fn note_completion(&self, card: &TaskCard, note: Option<&str>) {
        match self.log_to_daily_note(card, note) {
            Ok(Some(file)) => eprintln!(
                "  {}: logged to daily note {}",
                card.meta.id,
                file.display()
            ),
            Ok(None) => {}
            Err(e) => eprintln!(
                "warning: {} is done, but the daily note was not updated: {:#}",
                card.meta.id, e
            ),
        }
        self.warn_ignored_board_hooks();
        match self.run_on_done_hook(card) {
            hooks::HookOutcome::NotConfigured => {}
            hooks::HookOutcome::Ran => eprintln!("  {}: on_done hook ran", card.meta.id),
            hooks::HookOutcome::Failed(why) => eprintln!(
                "warning: {} is done, but the on_done hook failed ({})",
                card.meta.id, why
            ),
            hooks::HookOutcome::TimedOut(secs) => eprintln!(
                "warning: {} is done, but the on_done hook was killed after {}s ([hooks].hook_timeout_secs)",
                card.meta.id, secs
            ),
        }
    }

    /// A board config that sets `[hooks]` is ignored; say so instead of failing silently.
    fn warn_ignored_board_hooks(&self) {
        if self.scope == CardScope::Local && self.config.hooks.ignored_board_table {
            eprintln!(
                "warning: [hooks] in this board's config is ignored; tkmd reads hooks only from {}",
                Self::config_file_path().display()
            );
        }
    }

    /// Promote `blocked` tasks whose blockers are now all closed. Locks each card it rewrites.
    pub(crate) fn cascade_unblock(
        &self,
        completed_id: &str,
        today: &str,
        now_ts: &str,
    ) -> Result<()> {
        let all = self.list_all()?;
        // One status snapshot for the whole cascade: re-reading every card per dependent is quadratic.
        let open: std::collections::HashSet<String> = all
            .iter()
            .filter(|c| !matches!(c.meta.status, TaskStatus::Done | TaskStatus::Archived))
            .map(|c| c.meta.id.to_lowercase())
            .filter(|id| !id.eq_ignore_ascii_case(completed_id))
            .collect();
        let known: std::collections::HashSet<String> =
            all.iter().map(|c| c.meta.id.to_lowercase()).collect();
        // A blocker with no card stays blocking (unless another store resolves it as closed).
        let still_blocking = |bid: &String| {
            let b = bid.to_lowercase();
            if b == completed_id.to_lowercase() {
                return false;
            }
            if known.contains(&b) {
                return open.contains(&b);
            }
            !matches!(
                self.blocker_status(bid),
                Some(TaskStatus::Done | TaskStatus::Archived)
            )
        };
        for other in all {
            if !other
                .meta
                .blocked_by
                .iter()
                .any(|b| b.eq_ignore_ascii_case(completed_id))
            {
                continue;
            }
            let _lock = Self::lock_card(Path::new(&other.path))?;
            let Ok(mut other) = Self::read_card(Path::new(&other.path)).map(|mut c| {
                c.scope = other.scope;
                c
            }) else {
                continue;
            };
            if other.meta.status != TaskStatus::Blocked {
                continue;
            }
            let remaining_blockers = other
                .meta
                .blocked_by
                .iter()
                .filter(|bid| still_blocking(bid))
                .count();

            if remaining_blockers == 0 {
                let other_prev = other.meta.status.as_str().to_string();
                other.meta.status = TaskStatus::Ready;
                other.meta.updated = today.to_string();
                other.body = format!(
                    "{}\n- `{}`: Auto-unblocked -> `ready` (blocker `{}` completed).",
                    other.body.trim_end(),
                    now_ts,
                    completed_id
                );
                if let Err(e) = self.write_card(&other) {
                    eprintln!(
                        "warning: could not unblock {}: {:#}. Run `tk doctor`",
                        other.meta.id, e
                    );
                    continue;
                }
                let _ = self.log_event(
                    &other.meta.id,
                    "unblocked",
                    "system",
                    other.meta.session_id.as_deref(),
                    Some(&other_prev),
                    "ready",
                    None,
                    &other.meta.title,
                );
            }
        }
        Ok(())
    }

    /// Update properties on a task card (title, priority, owner, due, dod, eval, details).
    /// `new_details` replaces the text between the `# Title` line and the first `## ` section;
    /// like a DoD change, new details invalidate a pending review.
    #[allow(dead_code, clippy::too_many_arguments)]
    pub fn update_task(
        &self,
        query: &str,
        new_title: Option<String>,
        new_priority: Option<String>,
        new_owner: Option<String>,
        new_due: Option<String>,
        new_dod: Vec<String>,
        new_eval: Option<String>,
        new_details: Option<String>,
    ) -> Result<TaskCard> {
        self.update_task_with_ships_to(
            query,
            new_title,
            new_priority,
            new_owner,
            new_due,
            new_dod,
            new_eval,
            new_details,
            None,
        )
    }

    /// Like [`update_task`], with optional `new_ships_to` (`Some("")` clears it).
    #[allow(clippy::too_many_arguments)]
    pub fn update_task_with_ships_to(
        &self,
        query: &str,
        new_title: Option<String>,
        new_priority: Option<String>,
        new_owner: Option<String>,
        new_due: Option<String>,
        new_dod: Vec<String>,
        new_eval: Option<String>,
        new_details: Option<String>,
        new_ships_to: Option<String>,
    ) -> Result<TaskCard> {
        let mut card = self.find_task(query)?;
        let _lock = Self::lock_card(Path::new(&card.path))?;
        let orig_scope = card.scope;
        card = Self::read_card(Path::new(&card.path))?;
        card.scope = orig_scope;
        let today = Local::now().format("%Y-%m-%d").to_string();
        let now_ts = Local::now().format("%Y-%m-%d %H:%M").to_string();

        let mut changes = Vec::new();

        if let Some(title) = new_title {
            let title = sanitize_text(&title);
            if title.is_empty() {
                bail!("Task title cannot be empty");
            }
            let old_title = card.meta.title.clone();
            card.meta.title = title.clone();
            let old_h1 = format!("# {}", old_title);
            let new_h1 = format!("# {}", title);
            if card.body.contains(&old_h1) {
                card.body = card.body.replace(&old_h1, &new_h1);
            }
            changes.push(format!("title -> '{}'", title));
        }

        if let Some(p) = new_priority {
            let prio = match p.to_lowercase().as_str() {
                "p0" | "(a)" | "a" => "P0",
                "p1" | "(b)" | "b" => "P1",
                "p2" | "(c)" | "c" => "P2",
                _ => "P1",
            };
            card.meta.priority = prio.to_string();
            changes.push(format!("priority -> {}", prio));
        }

        if let Some(o) = new_owner {
            let clean_owner = sanitize_text(o.trim().trim_start_matches('@'));
            card.meta.owner = clean_owner.clone();
            changes.push(format!("owner -> @{}", clean_owner));
        }

        if let Some(d) = new_due {
            card.meta.due = Some(d.clone());
            changes.push(format!("due -> {}", d));
        }

        if !new_dod.is_empty() {
            card.meta.dod = new_dod.clone();
            let dod_lines: Vec<String> = new_dod
                .iter()
                .map(|item| format!("- [ ] {}", sanitize_text(item)))
                .collect();
            let new_dod_block = format!("## Definition of Done (DoD)\n{}", dod_lines.join("\n"));
            if let Some(dod_idx) = card.body.find("## Definition of Done (DoD)") {
                let after = &card.body[dod_idx + "## Definition of Done (DoD)".len()..];
                if let Some(next_h2) = after.find("\n## ") {
                    let end_idx = dod_idx + "## Definition of Done (DoD)".len() + next_h2;
                    card.body = format!(
                        "{}{}\n{}",
                        &card.body[..dod_idx],
                        new_dod_block,
                        &card.body[end_idx..]
                    );
                } else {
                    card.body = format!("{}{}\n", &card.body[..dod_idx], new_dod_block);
                }
            } else {
                card.body = format!("{}\n\n{}\n", card.body.trim_end(), new_dod_block);
            }
            changes.push(format!("updated {} DoD item(s)", new_dod.len()));
            if card.meta.status == TaskStatus::PendingClose {
                card.meta.status = TaskStatus::InProgress;
                card.meta.receipt = None;
                changes
                    .push("status -> in-progress (review invalidated by DoD change)".to_string());
            }
        }

        if let Some(e) = new_eval {
            card.meta.eval = Some(e.clone());
            card.meta.eval_status = None;
            let eval_block = format!("## Automated Eval\n```bash\n{}\n```", e);
            if let Some(eval_idx) = card.body.find("## Automated Eval") {
                let after = &card.body[eval_idx + "## Automated Eval".len()..];
                if let Some(next_h2) = after.find("\n## ") {
                    let end_idx = eval_idx + "## Automated Eval".len() + next_h2;
                    card.body = format!(
                        "{}{}\n{}",
                        &card.body[..eval_idx],
                        eval_block,
                        &card.body[end_idx..]
                    );
                } else {
                    card.body = format!("{}{}\n", &card.body[..eval_idx], eval_block);
                }
            } else {
                card.body = format!("{}\n\n{}\n", card.body.trim_end(), eval_block);
            }
            changes.push(format!("eval -> '{}'", e));
            if card.meta.approved_eval.as_deref().is_some_and(|a| a != e) {
                card.meta.approved_eval = None;
                changes.push("auto-accept revoked (eval changed)".to_string());
            }
            // Changing the check invalidates any review built on the old one.
            if card.meta.status == TaskStatus::PendingClose {
                card.meta.status = TaskStatus::InProgress;
                card.meta.receipt = None;
                changes
                    .push("status -> in-progress (review invalidated by eval change)".to_string());
            }
        }

        if let Some(details) = new_details {
            card.body = replace_details(&card.body, &sanitize_multiline_text(&details));
            changes.push("details replaced".to_string());
            if card.meta.status == TaskStatus::PendingClose {
                card.meta.status = TaskStatus::InProgress;
                card.meta.receipt = None;
                changes.push(
                    "status -> in-progress (review invalidated by details change)".to_string(),
                );
            }
        }

        if let Some(ships_to) = new_ships_to {
            let trimmed = ships_to.trim().to_string();
            if trimmed.is_empty() {
                card.meta.ships_to = None;
                changes.push("ships_to cleared".to_string());
            } else {
                card.meta.ships_to = Some(trimmed.clone());
                changes.push(format!("ships_to -> '{}'", trimmed));
            }
        }

        if changes.is_empty() {
            bail!(
                "No updates specified. Use --title, --priority, --owner, --due, --dod, --eval, --details, or --ships-to"
            );
        }

        card.meta.updated = today;
        let change_summary = changes.join(", ");
        card.body = format!(
            "{}\n- `{}`: Updated properties: {}.",
            card.body.trim_end(),
            now_ts,
            change_summary
        );

        self.write_card(&card)?;
        Ok(card)
    }

    /// Append a note to a card's execution log, and nothing else: spec, DoD, eval, owner and
    /// status are untouched. Lets agents explain drift ("built X instead of Y because ...")
    /// without editing what they are judged against. Refused on done and archived cards.
    pub fn add_note(
        &self,
        query: &str,
        actor: &str,
        note: &str,
        session_id: Option<&str>,
    ) -> Result<TaskCard> {
        let note = sanitize_text(&note.split_whitespace().collect::<Vec<_>>().join(" "));
        if note.is_empty() {
            bail!("Note cannot be empty");
        }
        if note.chars().count() > MAX_NOTE_CHARS {
            bail!("Note is longer than {} characters", MAX_NOTE_CHARS);
        }
        let found = self.find_task(query)?;
        let _lock = Self::lock_card(Path::new(&found.path))?;
        let mut card = Self::read_card(Path::new(&found.path))?;
        card.scope = found.scope;
        if matches!(card.meta.status, TaskStatus::Done | TaskStatus::Archived) {
            bail!(
                "{} is `{}`; notes are only accepted on open tasks",
                card.meta.id,
                card.meta.status.as_str()
            );
        }
        let actor = sanitize_text(actor.trim().trim_start_matches('@'));
        let now_ts = Local::now().format("%Y-%m-%d %H:%M").to_string();
        card.body = format!(
            "{}\n- `{}`: {}`{}`: {}",
            card.body.trim_end(),
            now_ts,
            NOTE_MARKER,
            actor,
            note
        );
        card.meta.updated = Local::now().format("%Y-%m-%d").to_string();
        self.write_card(&card)?;
        let status = card.meta.status.as_str().to_string();
        self.log_event(
            &card.meta.id,
            "note",
            &actor,
            session_id,
            Some(&status),
            &status,
            None,
            &card.meta.title,
        )?;
        Ok(card)
    }

    /// Check or uncheck a 1-based DoD checklist item inside `## Definition of Done (DoD)`.
    pub fn set_dod_item_checked(
        &self,
        query: &str,
        index_1based: usize,
        checked: bool,
        actor: &str,
    ) -> Result<TaskCard> {
        if index_1based == 0 {
            bail!("DoD item index must be >= 1");
        }
        let found = self.find_task(query)?;
        let _lock = Self::lock_card(Path::new(&found.path))?;
        let original_raw = fs::read_to_string(&found.path)
            .with_context(|| format!("Failed to read task file {:?}", found.path))?;
        let mut card = Self::read_card(Path::new(&found.path))?;
        card.scope = found.scope;

        if matches!(card.meta.status, TaskStatus::Done | TaskStatus::Archived) {
            bail!(
                "{} is `{}`; DoD items can only be toggled on open tasks",
                card.meta.id,
                card.meta.status.as_str()
            );
        }

        const HEADER: &str = "## Definition of Done (DoD)";
        let Some(dod_idx) = card.body.find(HEADER) else {
            bail!("Task {} has no DoD checklist section", card.meta.id);
        };
        let section_start = dod_idx + HEADER.len();
        let after = &card.body[section_start..];
        let section_end = after
            .find("\n## ")
            .map(|rel| section_start + rel)
            .unwrap_or(card.body.len());

        let section = &card.body[section_start..section_end];
        let mut updated_lines: Vec<String> = Vec::new();
        let mut current_idx = 0usize;
        let mut matched_text: Option<String> = None;

        for line in section.split('\n') {
            let trimmed = line.trim_start();
            let rest = trimmed
                .strip_prefix("- [ ] ")
                .or_else(|| trimmed.strip_prefix("- [x] "))
                .or_else(|| trimmed.strip_prefix("- [X] "));
            if let Some(item_text) = rest {
                current_idx += 1;
                if current_idx == index_1based {
                    let indent = &line[..line.len() - trimmed.len()];
                    let mark = if checked { "x" } else { " " };
                    updated_lines.push(format!("{indent}- [{mark}] {item_text}"));
                    matched_text = Some(item_text.to_string());
                    continue;
                }
            }
            updated_lines.push(line.to_string());
        }

        if matched_text.is_none() {
            bail!(
                "DoD item {} out of range (task {} has {} item(s))",
                index_1based,
                card.meta.id,
                current_idx
            );
        }

        // Keep frontmatter `dod` checklist state in sync with the body for review summaries/JSON.
        if let Some(meta_item) = card.meta.dod.get_mut(index_1based - 1) {
            let plain = meta_item
                .trim_start()
                .strip_prefix("[x] ")
                .or_else(|| meta_item.trim_start().strip_prefix("[X] "))
                .or_else(|| meta_item.trim_start().strip_prefix("[ ] "))
                .or_else(|| meta_item.trim_start().strip_prefix("✓ "))
                .unwrap_or(meta_item.trim_start())
                .to_string();
            *meta_item = if checked {
                format!("[x] {plain}")
            } else {
                plain
            };
        }

        let from_status = card.meta.status.as_str().to_string();
        let mut invalidated_review = false;
        if card.meta.status == TaskStatus::PendingClose {
            card.meta.status = TaskStatus::InProgress;
            card.meta.receipt = None;
            invalidated_review = true;
        }

        let new_section = updated_lines.join("\n");
        card.body = format!(
            "{}{}{}",
            &card.body[..section_start],
            new_section,
            &card.body[section_end..]
        );
        let actor = sanitize_text(actor.trim().trim_start_matches('@'));
        let now_ts = Local::now().format("%Y-%m-%d %H:%M").to_string();
        let verb = if checked { "checked" } else { "unchecked" };
        let review_note = if invalidated_review {
            " (status -> in-progress; review invalidated by DoD change)"
        } else {
            ""
        };
        card.body = format!(
            "{}\n- `{}`: DoD #{} {} by `{}`{}",
            card.body.trim_end(),
            now_ts,
            index_1based,
            verb,
            actor,
            review_note
        );
        card.meta.updated = Local::now().format("%Y-%m-%d").to_string();

        let target_store = self.owning_peer(&card).unwrap_or(self);
        target_store.write_card(&card)?;

        let to_status = card.meta.status.as_str().to_string();
        if let Err(err) = target_store.log_event(
            &card.meta.id,
            if checked { "dod-check" } else { "dod-uncheck" },
            &actor,
            None,
            Some(&from_status),
            &to_status,
            None,
            &card.meta.title,
        ) {
            let _ = rewrite_file_atomically(Path::new(&card.path), &original_raw);
            return Err(err);
        }
        Ok(card)
    }

    /// Add dependency: `dependent_id` will be blocked by `blocker_ids`.
    pub fn add_dependency(&self, dependent_id: &str, blocker_ids: &[String]) -> Result<TaskCard> {
        // One graph-wide lock: validation and every card write happen as one transaction, so
        // concurrent edges cannot each pass against the same old graph and form a cycle.
        fs::create_dir_all(&self.tasks_path)?;
        let _graph_lock = Self::lock_card(&self.tasks_path)?;
        let found = self.find_task(dependent_id)?;
        let today = Local::now().format("%Y-%m-%d").to_string();
        let now_ts = Local::now().format("%Y-%m-%d %H:%M").to_string();

        let mut blockers = Vec::new();
        for raw in blocker_ids {
            let blocker = self.find_task(raw)?;
            if blocker.meta.id.eq_ignore_ascii_case(&found.meta.id) {
                bail!("Task cannot depend on itself: {}", found.meta.id);
            }
            blockers.push(blocker);
        }

        // Refuse edges that would close a cycle: walk each blocker's own dependencies, loading
        // only the cards on the path (not the whole store).
        let mut deps_of: std::collections::HashMap<String, Vec<String>> =
            std::collections::HashMap::new();
        let target = found.meta.id.to_lowercase();
        for blocker in &blockers {
            let mut stack = vec![(
                blocker.meta.id.to_lowercase(),
                vec![blocker.meta.id.clone()],
            )];
            let mut seen = std::collections::HashSet::new();
            while let Some((node, path)) = stack.pop() {
                if node == target {
                    bail!(
                        "Dependency cycle: {} would wait on {}, which already waits on it ({} -> {})",
                        found.meta.id,
                        blocker.meta.id,
                        path.join(" -> "),
                        found.meta.id
                    );
                }
                if !seen.insert(node.clone()) {
                    continue;
                }
                let next = deps_of.entry(node.clone()).or_insert_with(|| {
                    self.find_task(&node)
                        .map(|c| c.meta.blocked_by.iter().map(|b| b.to_lowercase()).collect())
                        .unwrap_or_default()
                });
                for n in next.clone() {
                    let mut p = path.clone();
                    p.push(n.clone());
                    stack.push((n, p));
                }
            }
        }

        // Update each blocker's `blocks` array under its own lock (one card locked at a time).
        for blocker in &blockers {
            let _lock = Self::lock_card(Path::new(&blocker.path))?;
            let mut blocker_card = Self::read_card(Path::new(&blocker.path))?;
            blocker_card.scope = blocker.scope;
            if !blocker_card
                .meta
                .blocks
                .iter()
                .any(|b| b.eq_ignore_ascii_case(&found.meta.id))
            {
                blocker_card.meta.blocks.push(found.meta.id.clone());
                self.write_card(&blocker_card)?;
            }
        }

        let _lock = Self::lock_card(Path::new(&found.path))?;
        let mut dep_card = Self::read_card(Path::new(&found.path))?;
        dep_card.scope = found.scope;
        let mut added = Vec::new();
        for blocker in &blockers {
            if !dep_card
                .meta
                .blocked_by
                .iter()
                .any(|b| b.eq_ignore_ascii_case(&blocker.meta.id))
            {
                dep_card.meta.blocked_by.push(blocker.meta.id.clone());
                added.push(blocker.meta.id.clone());
            }
        }

        if !added.is_empty() {
            if dep_card.meta.status == TaskStatus::Ready {
                dep_card.meta.status = TaskStatus::Blocked;
            }
            dep_card.meta.updated = today;
            dep_card.body = format!(
                "{}\n- `{}`: Added dependency on: {}.",
                dep_card.body.trim_end(),
                now_ts,
                added.join(", ")
            );
            self.write_card(&dep_card)?;
        }

        Ok(dep_card)
    }

    /// Append the completion to today's daily note. Returns the note's path when the card is
    /// in it (written now, or already there), and `None` when this store keeps no daily notes.
    fn log_to_daily_note(&self, card: &TaskCard, note: Option<&str>) -> Result<Option<PathBuf>> {
        if card.scope == CardScope::Global
            && self.scope != CardScope::Global
            && let Some(ref peer) = self.peer
        {
            return peer.log_to_daily_note(card, note);
        }
        if self.config.mode == "cli" || self.config.daily_dir.trim().is_empty() {
            return Ok(None);
        }
        fs::create_dir_all(&self.daily_path)?;
        let now = Local::now();
        let today_str = now.format("%Y-%m-%d").to_string();
        let daily_file = self.daily_path.join(format!("{}.md", today_str));

        if !daily_file.exists() {
            let iso = now.iso_week();
            let day_name = now.format("%A").to_string();
            let template = format!(
                "---\ntype: daily\nstatus: active\ndate: {today}\nweek: {week:02}\ntags:\n  - daily-notes\n_organized: true\n---\n> [[W{week:02}-{year}]] · {day}\n\n## Notes\n\n\n---\n## Task List\n\n---\n## Earlier Notes\n\n>[!note]-\n> ```dataview\n> LIST\n> FROM \"journals/daily\"\n> WHERE date < this.date\n> SORT date DESC\n> LIMIT 5\n> ```\n\n---\n",
                today = today_str,
                week = iso.week(),
                year = iso.year(),
                day = day_name
            );
            fs::write(&daily_file, template)?;
        }

        let raw = fs::read_to_string(&daily_file)?;
        let stem = Path::new(&card.path)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(&card.meta.id);

        // Only this card's own entry counts, not its id or stem inside other text.
        if raw.contains(&format!("[[tasks/{stem}|")) {
            return Ok(Some(daily_file));
        }

        let extra = match note {
            Some(n) if !n.trim().is_empty() => format!(": {}", n.trim()),
            _ => String::new(),
        };
        let task_line = format!(
            "- [x] [[tasks/{stem}|{id}: {title}]] (`@{owner}`){extra} ✅ {today}",
            stem = stem,
            id = card.meta.id,
            title = card.meta.title,
            owner = card.meta.owner,
            extra = extra,
            today = today_str
        );

        let updated = if let Some(idx) = raw.find("## Task List") {
            let after_header = idx + "## Task List".len();
            let next_sep = raw[after_header..]
                .find("\n---")
                .map(|i| after_header + i)
                .unwrap_or(raw.len());
            let section = raw[after_header..next_sep].trim_end();
            format!(
                "{}{}\n{}\n\n{}",
                &raw[..after_header],
                if section.is_empty() { "\n" } else { section },
                task_line,
                raw[next_sep..].trim_start_matches('\n')
            )
        } else {
            format!("{}\n## Task List\n\n{}\n", raw.trim_end(), task_line)
        };

        fs::write(&daily_file, updated)?;
        Ok(Some(daily_file))
    }

    /// Fuzzy search across all task cards (`id`, `title`, `owner`, `project`, `tags`, `dod`, `session_id`, `body`).
    pub fn fuzzy_search(&self, query: &str) -> Result<Vec<TaskCard>> {
        let cards = self.list_all()?;
        let q = query.trim();
        if q.is_empty() {
            return Ok(cards);
        }
        let mut scored: Vec<(i64, TaskCard)> = cards
            .into_iter()
            .filter_map(|c| {
                let searchable = format!(
                    "{} {} @{} {} {} {} {}",
                    c.meta.id,
                    c.meta.title,
                    c.meta.owner,
                    c.meta.project.as_deref().unwrap_or(""),
                    c.meta.tags.join(" "),
                    c.meta.session_id.as_deref().unwrap_or(""),
                    c.body
                );
                // Give a 2x bonus if the match occurs in the primary header (id/title/owner/project/tags)
                let header = format!(
                    "{} {} @{} {} {}",
                    c.meta.id,
                    c.meta.title,
                    c.meta.owner,
                    c.meta.project.as_deref().unwrap_or(""),
                    c.meta.tags.join(" ")
                );
                let score = fuzzy_score(&header, q).map(|s| s * 2 + 50).or_else(|| {
                    // In full markdown body, require exact substring match for each token
                    let body_lower = searchable.to_lowercase();
                    let mut body_score = 0i64;
                    for tok in q.split_whitespace() {
                        let pat = tok.to_lowercase();
                        {
                            let pos = body_lower.find(&pat)?;
                            body_score += 100 - (pos.min(80) as i64);
                        }
                    }
                    Some(body_score)
                })?;
                Some((score, c))
            })
            .collect();
        scored.sort_by_key(|a| std::cmp::Reverse(a.0));
        Ok(scored.into_iter().map(|(_, c)| c).collect())
    }

    /// Archive completed tasks: moves `done` tasks to `tasks/archive/` and sets `status: archived`.
    /// Preserves full `.events.jsonl` history so DuckDB / `tk st` metrics are 100% intact.
    #[allow(dead_code)]
    pub fn archive_tasks(&self, id_filter: Option<&str>) -> Result<Vec<String>> {
        let ids: Vec<String> = id_filter.into_iter().map(str::to_string).collect();
        self.archive_many(&ids)
    }

    /// Archive completed tasks matching `ids` (or all `done` tasks when `ids` is empty).
    pub fn archive_many(&self, ids: &[String]) -> Result<Vec<String>> {
        let archive_dir = self.tasks_path.join("archive");
        fs::create_dir_all(&archive_dir)?;

        let wanted: Vec<String> = ids
            .iter()
            .flat_map(|s| s.split(','))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|fid| normalize_id(fid).unwrap_or_else(|| fid.to_string()))
            .collect();

        let all_cards = self.list_all()?;
        let mut archived = Vec::new();

        for mut card in all_cards {
            if card.meta.status != TaskStatus::Done {
                continue;
            }
            if !wanted.is_empty() && !wanted.iter().any(|w| card.meta.id.eq_ignore_ascii_case(w)) {
                continue;
            }

            let old_path = PathBuf::from(&card.path);
            let old_lock = CardLock::lock_path_for(&old_path);
            let filename = old_path.file_name().context("Invalid card filename")?;
            let new_path = archive_dir.join(filename);

            card.meta.status = TaskStatus::Archived;
            card.path = new_path.to_string_lossy().to_string();
            let _ = fs::rename(&old_path, &new_path);
            let _ = fs::remove_file(&old_lock);
            self.write_card(&card)?;

            let _ = self.log_event(
                &card.meta.id,
                "archived",
                &self.config.default_owner,
                card.meta.session_id.as_deref(),
                Some("done"),
                "archived",
                None,
                &card.meta.title,
            );
            archived.push(card.meta.id);
        }

        self.sweep_orphan_locks();
        Ok(archived)
    }

    /// Prune completed/archived task notes: deletes `.md` cards from disk while keeping `.events.jsonl` database completely intact!
    #[allow(dead_code)]
    pub fn prune_tasks(&self, id_filter: Option<&str>) -> Result<Vec<String>> {
        let ids: Vec<String> = id_filter.into_iter().map(str::to_string).collect();
        self.prune_many(&ids)
    }

    /// Prune completed/archived task notes matching `ids` (or all completed/archived when `ids` is empty).
    pub fn prune_many(&self, ids: &[String]) -> Result<Vec<String>> {
        let wanted: Vec<String> = ids
            .iter()
            .flat_map(|s| s.split(','))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|fid| normalize_id(fid).unwrap_or_else(|| fid.to_string()))
            .collect();

        let mut all_cards = self.list_all()?;
        all_cards.extend(self.list_archived_cards());
        let mut pruned = Vec::new();

        for card in all_cards {
            if card.meta.status != TaskStatus::Done && card.meta.status != TaskStatus::Archived {
                continue;
            }
            if !wanted.is_empty() && !wanted.iter().any(|w| card.meta.id.eq_ignore_ascii_case(w)) {
                continue;
            }

            let path = PathBuf::from(&card.path);
            let lock_path = CardLock::lock_path_for(&path);
            if path.exists() {
                let _ = fs::remove_file(&path);
            }
            let _ = fs::remove_file(&lock_path);

            let _ = self.log_event(
                &card.meta.id,
                "pruned",
                &self.config.default_owner,
                card.meta.session_id.as_deref(),
                Some(card.meta.status.as_str()),
                "deleted",
                None,
                &card.meta.title,
            );
            pruned.push(card.meta.id);
        }

        self.sweep_orphan_locks();
        Ok(pruned)
    }

    /// Cards in `tasks/archive/` (and the peer's archive under `-A`). `list_all` covers only live cards.
    fn list_archived_cards(&self) -> Vec<TaskCard> {
        let mut dirs = vec![self.tasks_path.join("archive")];
        if self.active_scope == ScopeSelection::All
            && let Some(peer) = &self.peer
        {
            dirs.push(peer.tasks_path.join("archive"));
        }
        let mut cards = Vec::new();
        for dir in dirs {
            for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
                let path = entry.path();
                if path.extension().is_some_and(|x| x == "md")
                    && let Ok(card) = Self::read_card(&path)
                {
                    cards.push(card);
                }
            }
        }
        cards.sort_by(|a, b| a.meta.id.cmp(&b.meta.id));
        cards
    }

    /// Remove any legacy `.tk-*.lock` files in `tasks/` and `tasks/archive/` whose `.md` card is gone.
    pub fn sweep_orphan_locks(&self) {
        for dir in [self.tasks_path.clone(), self.tasks_path.join("archive")] {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if let Some(stem) = name.strip_prefix('.').and_then(|s| s.strip_suffix(".lock"))
                    && stem.starts_with("tk-")
                    && !dir.join(format!("{stem}.md")).exists()
                {
                    let _ = fs::remove_file(&path);
                }
            }
        }
    }
}

/// Fast native Rust fuzzy-matcher (supports space-separated tokens, exact substring bonus,
/// word-boundary acronym jumps, and tight character proximity).
pub fn fuzzy_score(text: &str, query: &str) -> Option<i64> {
    let text_lower = text.to_lowercase();
    let mut total_score = 0i64;

    for token in query.split_whitespace() {
        let pat = token.to_lowercase();
        if pat.is_empty() {
            continue;
        }
        // Fast path: exact substring match gets a massive bonus
        if let Some(pos) = text_lower.find(&pat) {
            total_score += 200 - (pos.min(100) as i64);
            continue;
        }
        // Subsequence fuzzy match (e.g. "embscf" matches "EMBA Supply Chain formulas"):
        // Non-consecutive jumps must land on a word boundary or within 3 chars of the previous match.
        let t_chars: Vec<char> = text_lower.chars().collect();
        let p_chars: Vec<char> = pat.chars().collect();
        let mut t_idx = 0usize;
        let mut p_idx = 0usize;
        let mut prev_match_idx: Option<usize> = None;
        let mut token_score = 0i64;

        while t_idx < t_chars.len() && p_idx < p_chars.len() {
            if t_chars[t_idx] == p_chars[p_idx] {
                let is_word_boundary = t_idx == 0
                    || matches!(t_chars[t_idx - 1], ' ' | '-' | '_' | '/' | '[' | '@' | '+');
                let is_consecutive = prev_match_idx == Some(t_idx.saturating_sub(1));

                let allowed = if p_idx == 0 {
                    is_word_boundary
                } else {
                    is_consecutive || is_word_boundary
                };

                if allowed {
                    token_score += 10;
                    if is_consecutive {
                        token_score += 15;
                    }
                    if is_word_boundary {
                        token_score += 20;
                    }
                    prev_match_idx = Some(t_idx);
                    p_idx += 1;
                }
            }
            t_idx += 1;
        }
        if p_idx < p_chars.len() {
            return None; // Token did not match as tight/boundary subsequence
        }
        total_score += token_score;
    }

    Some(total_score)
}

/// Replace a card body's details: the text after the `# Title` line and before the first
/// `## ` section. Empty `details` removes the text. Sections and the log are kept as they are.
/// Longest note `add_note` accepts, in characters.
pub const MAX_NOTE_CHARS: usize = 2000;
/// Execution-log prefix that marks a note line.
const NOTE_MARKER: &str = "Note by ";

/// Notes added since the card was last claimed (all notes if it was never claimed), as
/// `` `timestamp`: Note by `actor`: text `` lines, oldest first.
pub fn notes_since_claim(card: &TaskCard) -> Vec<String> {
    let lines: Vec<&str> = card.body.lines().collect();
    let start = lines
        .iter()
        .rposition(|l| l.contains(": Claimed by `"))
        .map_or(0, |i| i + 1);
    lines[start..]
        .iter()
        .filter(|l| l.starts_with("- `") && l.contains(&format!(": {}`", NOTE_MARKER)))
        .map(|l| l.trim_start_matches("- ").to_string())
        .collect()
}

pub(crate) fn replace_details(body: &str, details: &str) -> String {
    let details = details.trim();
    let (head, rest) = match body
        .find("# ")
        .filter(|&i| i == 0 || body[..i].ends_with('\n'))
    {
        Some(h1) => {
            let line_end = body[h1..].find('\n').map_or(body.len(), |n| h1 + n);
            (&body[..line_end], &body[line_end..])
        }
        None => ("", body),
    };
    let tail = match rest.find("\n## ") {
        Some(i) => &rest[i + 1..],
        None if rest.trim_start().starts_with("## ") => rest.trim_start(),
        None => "",
    };
    let mut out = head.trim_end().to_string();
    if !details.is_empty() {
        if !out.is_empty() {
            out.push_str("\n\n");
        }
        out.push_str(details);
    }
    if !tail.is_empty() {
        out.push_str("\n\n");
        out.push_str(tail);
    } else {
        out.push('\n');
    }
    out
}

/// Strip control bytes (C0, C1, and DEL) from user-supplied text before it is stored.
/// A task's title/owner/note is plain free text that other agents or humans write over MCP
/// or the CLI, then later render raw to a terminal (`tk ls`/`tk show`/`tk h`); without this, a
/// raw ESC/BEL pair in that text becomes a live ANSI/OSC sequence (window-title rewrite,
/// clipboard write, ...) in whoever runs those commands next. `char::is_control()` covers every
/// byte this needs to remove and keeps every printable character, including non-ASCII, intact.
pub fn sanitize_text(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).collect()
}

/// Like [`sanitize_text`], but keeps `\n`/`\r`/`\t`: for text that is legitimately multi-line
/// (a whole card body) where only the dangerous bytes — ESC, BEL, other C0/C1 controls — need
/// to go, not the line structure itself. Stripping `\n` here would collapse a card's details,
/// DoD list, and log lines into one unreadable line.
pub fn sanitize_multiline_text(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
        .collect()
}

pub fn slugify(title: &str) -> String {
    let mut out = String::new();
    let mut prev_dash = false;
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !prev_dash && !out.is_empty() {
            out.push('-');
            prev_dash = true;
        }
    }
    let trimmed = out.trim_matches('-').to_string();
    trimmed
        .chars()
        .take(45)
        .collect::<String>()
        .trim_end_matches('-')
        .to_string()
}

/// `7`, `tk-7`, `TK-007` -> `tk-007`; `None` for anything that is not an id.
pub(crate) fn normalize_id(query: &str) -> Option<String> {
    let q = query.trim().to_lowercase();
    let digits = q.strip_prefix("tk-").unwrap_or(&q);
    digits.parse::<u32>().ok().map(|n| format!("tk-{:03}", n))
}

/// Report an unreadable card once per process on stderr (never stdout, which MCP uses).
fn warn_unreadable_card(path: &Path, err: &anyhow::Error) {
    use std::sync::{Mutex, OnceLock};
    static SEEN: OnceLock<Mutex<std::collections::HashSet<PathBuf>>> = OnceLock::new();
    let seen = SEEN.get_or_init(|| Mutex::new(std::collections::HashSet::new()));
    if seen
        .lock()
        .map(|mut s| s.insert(path.to_path_buf()))
        .unwrap_or(false)
    {
        let name = path.file_name().and_then(|f| f.to_str()).unwrap_or("?");
        eprintln!("warning: skipped unreadable card {}: {:#}", name, err);
    }
}
