use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn default_mode() -> String {
    "obsidian".to_string()
}

fn default_base_file() -> String {
    "bases/tasks.base".to_string()
}

pub fn detect_obsidian_vault() -> Option<PathBuf> {
    if let Ok(mut cwd) = std::env::current_dir() {
        loop {
            if cwd.join(".obsidian").is_dir() {
                return Some(cwd);
            }
            if !cwd.pop() {
                break;
            }
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        let home_path = PathBuf::from(home);
        for candidate in ["Documents", "Obsidian", "Notes", "vault"] {
            let p = home_path.join(candidate);
            if p.join(".obsidian").is_dir() {
                return Some(p);
            }
        }
    }
    None
}

pub fn detect_local_store(cwd: &Path, global_vault_path: &Path) -> Option<PathBuf> {
    let mut cur = cwd.to_path_buf();
    let global_canon = global_vault_path.canonicalize().ok();

    loop {
        if let Some(ref g) = global_canon {
            if let Ok(c) = cur.canonicalize()
                && c == *g
            {
                return None;
            }
        } else if cur == global_vault_path {
            return None;
        }

        if cur.join(".tkmd.toml").is_file()
            || cur.join("tkmd.toml").is_file()
            || cur.join(".tkmd/config.toml").is_file()
            || cur.join(".taskmd.toml").is_file()
            || cur.join("taskmd.toml").is_file()
            || cur.join(".taskmd/config.toml").is_file()
        {
            return Some(cur);
        }

        if cur.join(".git").exists() && cur.join("tasks").is_dir() {
            return Some(cur);
        }

        if !cur.pop() {
            break;
        }
    }
    None
}

pub fn detect_git_root(cwd: &Path) -> Option<PathBuf> {
    let mut cur = cwd.to_path_buf();
    loop {
        if cur.join(".git").exists() {
            return Some(cur);
        }
        if !cur.pop() {
            break;
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScopeSelection {
    Auto,
    Local,
    Global,
    All,
}

impl ScopeSelection {
    pub fn from_flags(local: bool, global: bool, all: bool) -> Self {
        if all {
            Self::All
        } else if local {
            Self::Local
        } else if global {
            Self::Global
        } else {
            Self::Auto
        }
    }
}

fn command_exists(bin: &str) -> bool {
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            if dir.join(bin).is_file() {
                return true;
            }
        }
    }
    false
}

pub fn detect_installed_editors() -> Vec<String> {
    let candidates = [
        "hx", "nvim", "zed", "code", "cursor", "vim", "micro", "nano",
    ];
    candidates
        .iter()
        .filter(|b| command_exists(b))
        .map(|s| s.to_string())
        .collect()
}

pub fn detect_editor() -> String {
    for env_key in ["VISUAL", "EDITOR"] {
        if let Ok(val) = std::env::var(env_key) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    detect_installed_editors()
        .into_iter()
        .next()
        .unwrap_or_else(|| "vim".to_string())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default = "default_mode")]
    pub mode: String,
    pub vault_path: String,
    pub tasks_dir: String,
    #[serde(default = "default_base_file")]
    pub base_file: String,
    #[serde(default)]
    pub daily_dir: String,
    pub default_owner: String,
    #[serde(default)]
    pub obsidian_vault_name: Option<String>,
    #[serde(default)]
    pub editor: Option<String>,
    #[serde(default)]
    pub policy: Policy,
    #[serde(default, skip_serializing_if = "Hooks::is_default")]
    pub hooks: Hooks,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hooks {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_done: Option<String>,
    #[serde(default = "default_hook_timeout")]
    pub hook_timeout_secs: u64,
    #[serde(skip)]
    pub ignored_board_table: bool,
}

impl Default for Hooks {
    fn default() -> Self {
        Self {
            on_done: None,
            hook_timeout_secs: default_hook_timeout(),
            ignored_board_table: false,
        }
    }
}

impl Hooks {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

fn default_hook_timeout() -> u64 {
    30
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Policy {
    #[serde(default)]
    pub require_eval: bool,
    #[serde(default = "default_eval_timeout")]
    pub eval_timeout_secs: u64,
    #[serde(default)]
    pub allow_non_tty_yes: bool,
    #[serde(default)]
    pub assign_on_claim: bool,
    #[serde(default = "default_stale_eval_days")]
    pub stale_eval_days: u64,
    #[serde(default)]
    pub agent_session_vars: Vec<String>,
    #[serde(default)]
    pub agent_commands: BTreeMap<String, crate::model::AgentCommand>,
    #[serde(default)]
    pub reviewers: Vec<String>,
}

impl Default for Policy {
    fn default() -> Self {
        Self {
            require_eval: false,
            eval_timeout_secs: default_eval_timeout(),
            allow_non_tty_yes: false,
            assign_on_claim: false,
            stale_eval_days: default_stale_eval_days(),
            agent_session_vars: Vec::new(),
            agent_commands: BTreeMap::new(),
            reviewers: Vec::new(),
        }
    }
}

fn default_eval_timeout() -> u64 {
    600
}

fn default_stale_eval_days() -> u64 {
    7
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Approval {
    Untrusted,
    Interactive,
}

impl Default for AppConfig {
    fn default() -> Self {
        let home = std::env::var("HOME").unwrap_or_else(|_| ".".to_string());
        let user = std::env::var("USER").unwrap_or_else(|_| "owner".to_string());
        let editor = Some(detect_editor());

        if let Some(vault) = detect_obsidian_vault() {
            let vault_name = vault
                .file_name()
                .and_then(|s| s.to_str())
                .map(|s| s.to_string());
            let base_file =
                if vault.join("bases").is_dir() || vault.join("bases/tasks.base").exists() {
                    "bases/tasks.base".to_string()
                } else {
                    "tasks.base".to_string()
                };
            Self {
                mode: "obsidian".to_string(),
                vault_path: vault.to_string_lossy().to_string(),
                tasks_dir: "tasks".to_string(),
                base_file,
                daily_dir: "journals/daily".to_string(),
                default_owner: user,
                obsidian_vault_name: vault_name,
                editor,
                policy: Policy::default(),
                hooks: Hooks::default(),
            }
        } else {
            Self {
                mode: "cli".to_string(),
                vault_path: format!("{}/.local/share/tkmd", home),
                tasks_dir: "tasks".to_string(),
                base_file: String::new(),
                daily_dir: String::new(),
                default_owner: user,
                obsidian_vault_name: None,
                editor,
                policy: Policy::default(),
                hooks: Hooks::default(),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::AgentCommand;

    #[test]
    fn default_policy_round_trips_through_toml() {
        let cfg = AppConfig::default();
        let text = toml::to_string_pretty(&cfg).expect("default config must serialize to TOML");
        assert!(!text.is_empty(), "serialized config must not be empty");
        let parsed: AppConfig = toml::from_str(&text).expect("round-tripped config must parse");
        assert!(parsed.policy.agent_session_vars.is_empty());
        assert!(parsed.policy.agent_commands.is_empty());
        assert!(parsed.policy.reviewers.is_empty());
    }

    #[test]
    fn reviewers_round_trip_when_populated() {
        let mut cfg = AppConfig::default();
        cfg.policy.reviewers = vec!["reviewer-a".to_string(), "reviewer-b".to_string()];
        let text = toml::to_string_pretty(&cfg).expect("populated config must serialize");
        let parsed: AppConfig = toml::from_str(&text).expect("round-tripped config must parse");
        assert_eq!(
            parsed.policy.reviewers,
            vec!["reviewer-a".to_string(), "reviewer-b".to_string()]
        );
    }

    #[test]
    fn agent_session_vars_and_commands_round_trip_when_populated() {
        let mut cfg = AppConfig::default();
        cfg.policy.agent_session_vars = vec!["TKMD_TEST_SESSION_ID".to_string()];
        cfg.policy.agent_commands.insert(
            "testharness".to_string(),
            AgentCommand {
                continue_cmd: Some("testharness -c".to_string()),
                resume_cmd: Some("testharness -r {sid}".to_string()),
            },
        );
        let text = toml::to_string_pretty(&cfg).expect("populated config must serialize");
        let parsed: AppConfig = toml::from_str(&text).expect("round-tripped config must parse");
        assert_eq!(
            parsed.policy.agent_session_vars,
            vec!["TKMD_TEST_SESSION_ID".to_string()]
        );
        let cmd = parsed
            .policy
            .agent_commands
            .get("testharness")
            .expect("agent_commands entry survives round trip");
        assert_eq!(cmd.continue_cmd.as_deref(), Some("testharness -c"));
        assert_eq!(cmd.resume_cmd.as_deref(), Some("testharness -r {sid}"));
    }
}
