use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::collections::HashSet;
use std::sync::{Mutex, OnceLock};

static HUMAN_OWNERS: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

pub fn set_human_owner(name: &str) {
    let n = name.trim().trim_start_matches('@').to_lowercase();
    if let Ok(mut set) = HUMAN_OWNERS.get_or_init(Default::default).lock() {
        set.insert(n);
    }
}

pub fn is_human(name: &str) -> bool {
    let n = name.trim().trim_start_matches('@').to_lowercase();
    matches!(n.as_str(), "ken" | "human" | "user" | "")
        || HUMAN_OWNERS
            .get()
            .and_then(|m| m.lock().ok().map(|set| set.contains(&n)))
            .unwrap_or(false)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AgentCommand {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub continue_cmd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_cmd: Option<String>,
}

static EXTRA_AGENT_SESSION_VARS: OnceLock<Mutex<Vec<String>>> = OnceLock::new();

static AGENT_COMMANDS: OnceLock<Mutex<BTreeMap<String, AgentCommand>>> = OnceLock::new();

pub fn register_agent_policy(session_vars: &[String], commands: &BTreeMap<String, AgentCommand>) {
    if let Ok(mut vars) = EXTRA_AGENT_SESSION_VARS
        .get_or_init(Default::default)
        .lock()
    {
        for name in session_vars {
            let n = name.trim().to_string();
            if !n.is_empty() && !vars.contains(&n) {
                vars.push(n);
            }
        }
    }
    if let Ok(mut map) = AGENT_COMMANDS.get_or_init(Default::default).lock() {
        for (name, cmd) in commands {
            let n = name.trim().trim_start_matches('@').to_lowercase();
            if !n.is_empty() {
                map.insert(n, cmd.clone());
            }
        }
    }
}

pub(crate) fn extra_agent_session_vars() -> Vec<String> {
    EXTRA_AGENT_SESSION_VARS
        .get()
        .and_then(|m| m.lock().ok().map(|v| v.clone()))
        .unwrap_or_default()
}

fn configured_agent_command(name: &str) -> Option<AgentCommand> {
    AGENT_COMMANDS
        .get()
        .and_then(|m| m.lock().ok().and_then(|map| map.get(name).cloned()))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TaskStatus {
    Inbox,
    Ready,
    InProgress,
    PendingClose,
    Blocked,
    Done,
    Archived,
}

impl TaskStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Inbox => "inbox",
            Self::Ready => "ready",
            Self::InProgress => "in-progress",
            Self::PendingClose => "pending-close",
            Self::Blocked => "blocked",
            Self::Done => "done",
            Self::Archived => "archived",
        }
    }

    #[allow(dead_code)]
    pub fn from_str_loose(s: &str) -> Self {
        match s.trim().to_lowercase().as_str() {
            "inbox" => Self::Inbox,
            "ready" | "todo" | "open" => Self::Ready,
            "in-progress" | "in_progress" | "doing" | "active" => Self::InProgress,
            "pending-close" | "pending_close" | "review" | "verify" => Self::PendingClose,
            "blocked" | "waiting" => Self::Blocked,
            "done" | "completed" | "closed" => Self::Done,
            "archived" => Self::Archived,
            _ => Self::Ready,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "kebab-case")]
pub enum Approver {
    #[default]
    Human,
    Reviewer,
    Eval,
}

impl Approver {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Human => "human",
            Self::Reviewer => "reviewer",
            Self::Eval => "eval",
        }
    }
}

impl std::fmt::Display for Approver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for Approver {
    type Err = anyhow::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_lowercase().as_str() {
            "human" => Ok(Self::Human),
            "reviewer" => Ok(Self::Reviewer),
            "eval" => Ok(Self::Eval),
            other => anyhow::bail!(
                "Invalid approver '{}': expected 'human', 'reviewer', or 'eval'",
                other
            ),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskFrontmatter {
    pub id: String,
    pub title: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub status: TaskStatus,
    pub priority: String,
    pub owner: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub topic: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub due: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_by: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocks: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sessions: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dod: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eval: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub eval_status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claimed_eval: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub claimed_eval_inputs: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_pinned_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<ReviewReceipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_eval: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub approved_eval_inputs: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<String>,
    #[serde(default)]
    pub approver: Approver,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ships_to: Option<String>,
    pub created: String,
    pub updated: String,
    #[serde(default = "default_true")]
    pub _organized: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReviewReceipt {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_note: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eval: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub eval_inputs: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_changed: Option<String>,
    pub eval_result: String,
    pub submitted_by: String,
    pub submitted_at: String,
}

pub fn agent_continue_cmd(agent: &str) -> Option<String> {
    let a = agent.trim().trim_start_matches('@').to_lowercase();
    if let Some(cmd) = configured_agent_command(&a).and_then(|c| c.continue_cmd) {
        return Some(cmd);
    }
    if is_human(&a) {
        return None;
    }
    match a.as_str() {
        "agy" | "antigravity" => Some("agy -c".to_string()),
        "claude" | "claude-code" => Some("claude -c".to_string()),
        "codex" => Some("codex resume --last".to_string()),
        "hermes" => Some("hermes -c".to_string()),
        "opencode" | "oc" => Some("opencode -c".to_string()),
        "gemini" => Some("gemini -r latest".to_string()),
        "pi" => Some("pi -c".to_string()),
        other => Some(format!("{} -c", other)),
    }
}

pub fn agent_resume_cmd(agent: &str, sid: Option<&str>) -> Option<String> {
    let a = agent.trim().trim_start_matches('@').to_lowercase();
    let raw = sid.map(str::trim).unwrap_or("");
    if raw.is_empty()
        || matches!(
            raw.to_lowercase().as_str(),
            "latest" | "last" | "continue" | "-c" | "--continue"
        )
    {
        return agent_continue_cmd(&a);
    }
    if raw.contains(' ') {
        return Some(raw.to_string());
    }
    if let Some(tpl) = configured_agent_command(&a).and_then(|c| c.resume_cmd) {
        return Some(tpl.replace("{sid}", raw));
    }
    if is_human(&a) {
        return None;
    }
    let cmd = match a.as_str() {
        "agy" | "antigravity" => format!("agy --conversation {}", raw),
        "claude" | "claude-code" => format!("claude -r {}", raw),
        "codex" => format!("codex resume {}", raw),
        "hermes" => format!("hermes -r {}", raw),
        "opencode" | "oc" => format!("opencode -s {}", raw),
        "gemini" => format!("gemini -r {}", raw),
        "pi" => format!("pi --session {}", raw),
        other => format!("{} -r {}", other, raw),
    };
    Some(cmd)
}

impl TaskFrontmatter {
    pub fn resume_command(&self) -> Option<String> {
        if let Some(ref sid) = self.session_id {
            let clean_sid = crate::store::sanitize_text(sid);
            if !clean_sid.is_empty() {
                if clean_sid.contains(' ') {
                    return Some(clean_sid);
                }
                for entry in self.sessions.iter().rev() {
                    if let Some((ag, rest)) = entry.split_once(':')
                        && rest.contains(&clean_sid)
                    {
                        return agent_resume_cmd(ag.trim(), Some(&clean_sid));
                    }
                }
                if let Some(cmd) = agent_resume_cmd(&self.owner, Some(&clean_sid)) {
                    return Some(cmd);
                }
            }
        }
        agent_continue_cmd(&self.owner)
    }

    pub fn continue_command(&self) -> Option<String> {
        if let Some(cmd) = agent_continue_cmd(&self.owner) {
            return Some(cmd);
        }
        for entry in self.sessions.iter().rev() {
            if let Some((ag, _)) = entry.split_once(':')
                && let Some(cmd) = agent_continue_cmd(ag.trim())
            {
                return Some(cmd);
            }
        }
        None
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[derive(Default)]
pub enum CardScope {
    Local,
    #[default]
    Global,
}

impl std::fmt::Display for CardScope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Local => write!(f, "local"),
            Self::Global => write!(f, "global"),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskCard {
    #[serde(flatten)]
    pub meta: TaskFrontmatter,
    pub body: String,
    pub path: String,
    #[serde(default)]
    pub scope: CardScope,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TaskEvent {
    pub timestamp: String,
    pub id: String,
    pub action: String,
    pub actor: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub from_status: Option<String>,
    pub to_status: String,
    pub eval_passed: Option<bool>,
    pub title: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_every_configured_owner_is_human() {
        set_human_owner("alice-owner");
        set_human_owner("bob-owner");
        assert!(is_human("alice-owner"));
        assert!(is_human("bob-owner"));
        assert!(!is_human("claude"));
    }

    #[test]
    fn test_resume_command_sanitizes_control_bytes() {
        let meta = TaskFrontmatter {
            id: "tk-001".to_string(),
            title: "test".to_string(),
            kind: "task".to_string(),
            status: TaskStatus::InProgress,
            priority: "P1".to_string(),
            owner: "claude".to_string(),
            topic: vec![],
            tags: vec![],
            project: None,
            due: None,
            duration: None,
            session_id: Some("claude -r \x1b[31mevil\x1b[0m".to_string()),
            blocked_by: vec![],
            blocks: vec![],
            sessions: vec![],
            dod: vec![],
            eval: None,
            eval_status: None,
            claimed_eval: None,
            claimed_eval_inputs: BTreeMap::new(),
            check_pinned_at: None,
            approved_eval: None,
            approved_eval_inputs: BTreeMap::new(),
            ships_to: None,
            receipt: None,
            approval: None,
            approver: Approver::Human,
            created: "2026-10-01".to_string(),
            updated: "2026-10-01".to_string(),
            _organized: true,
        };
        let cmd = meta.resume_command().expect("resume command");
        assert!(
            !cmd.contains('\x1b'),
            "resume_command must not emit raw ESC bytes: {cmd:?}"
        );
        assert!(cmd.starts_with("claude -r "));
    }

    #[test]
    fn registered_agent_command_overrides_generic_guess_for_tk_u() {
        register_agent_policy(
            &["TKMD_TEST_HARNESS_SESSION_ID".to_string()],
            &BTreeMap::from([(
                "indie-test-harness".to_string(),
                AgentCommand {
                    continue_cmd: Some("indie-test-harness -c".to_string()),
                    resume_cmd: Some("indie-test-harness -r {sid}".to_string()),
                },
            )]),
        );
        assert_eq!(
            agent_continue_cmd("indie-test-harness"),
            Some("indie-test-harness -c".to_string())
        );
        assert_eq!(
            agent_resume_cmd("indie-test-harness", Some("abc123")),
            Some("indie-test-harness -r abc123".to_string())
        );
        assert!(extra_agent_session_vars().contains(&"TKMD_TEST_HARNESS_SESSION_ID".to_string()));
        assert_eq!(
            agent_resume_cmd("some-other-unregistered-name", Some("abc123")),
            Some("some-other-unregistered-name -r abc123".to_string())
        );
    }

    #[test]
    fn partial_agent_command_falls_back_for_unset_operation() {
        register_agent_policy(
            &[],
            &BTreeMap::from([
                (
                    "partial-resume-only".to_string(),
                    AgentCommand {
                        continue_cmd: None,
                        resume_cmd: Some("custom-resume {sid}".to_string()),
                    },
                ),
                (
                    "partial-continue-only".to_string(),
                    AgentCommand {
                        continue_cmd: Some("custom-continue".to_string()),
                        resume_cmd: None,
                    },
                ),
            ]),
        );
        assert_eq!(
            agent_resume_cmd("partial-resume-only", Some("s1")),
            Some("custom-resume s1".to_string())
        );
        assert_eq!(
            agent_continue_cmd("partial-resume-only"),
            Some("partial-resume-only -c".to_string())
        );
        assert_eq!(
            agent_continue_cmd("partial-continue-only"),
            Some("custom-continue".to_string())
        );
        assert_eq!(
            agent_resume_cmd("partial-continue-only", Some("s2")),
            Some("partial-continue-only -r s2".to_string())
        );
    }
}
