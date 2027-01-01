# tkmd: Technical Design Document

This document describes the architecture and design of `tkmd`.
`tkmd` is a single-binary program management engine and AI agent governance system.
It stores tasks in local Markdown files.

> **TL;DR (Architecture in 5 seconds):** Tasks live as plain `.md` files with YAML frontmatter plus an append-only `.events.jsonl` ledger. Cross-platform file locks (`flock` on Unix, `LockFileEx` via `File::lock` on Windows) serialize concurrent writers with zero daemons. Agents work via CLI or stdio MCP, pass any configured `eval` check (or require one on every task via `require_eval = true`), and stop at `pending-close` until human sign-off (`tk d`) or a pre-approved check (`tk auto`) closes the card.

---

## 1. Problem Description

Software development teams use autonomous AI coding agents (Claude Code, Codex, Hermes, Gemini CLI).
Standard issue trackers cause three problems in multi-agent workflows:

1. **Loss of Session State**: When an agent session stops, its working memory disappears. The user cannot easily find the correct session log.
2. **Unverified Task Completion**: AI models frequently mark tasks done when tests fail. Standard issue trackers do not run automated verification commands.
3. **Schedule Deadlocks**: Multiple agents work on dependent tasks at the same time. If dependencies have circular references, work stops.

`tkmd` solves these problems.
It runs as a local static executable without a background daemon.
It uses plain Markdown files as the single source of truth for humans and AI agents.

### Binary Names and Collision Avoidance

The short command name `tk` is already used by two tools:
- **`wedow/ticket`**: A Git-based issue tracker that uses `tk`.
- **Grafana Tanka (`grafana/tanka`)**: A Kubernetes tool that installs `/opt/homebrew/bin/tk`.

To prevent name collisions, the package name and primary executable is **`tkmd`**.
The package also installs a second executable named **`tk`** for short daily commands.
If you already use Grafana Tanka or `ticket`, use `tkmd` directly or configure an alias.

---

## 2. System Architecture

```
┌────────────────────────────────────────────────────────┐
│                      Human User                        │
│           (CLI · Obsidian Kanban · Helix · fzf)        │
└───────────────┬────────────────────────▲───────────────┘
                │                        │
     `tk a` / `tk c` / `tk d`    `tk ls` / `tk dep`
                │                        │
┌───────────────▼────────────────────────┴───────────────┐
│               tkmd Engine (`tk` / `tkmd`)              │
│               Single Static Rust Executable            │
│                                                        │
│  ┌──────────────────┐  ┌────────────────────────────┐  │
│  │ Single-Host      │  │  Deterministic Math        │  │
│  │ POSIX flock      │  │  • CPM Critical Path       │  │
│  │ + Atomic Renames │  │  • DSM Matrix (Deadlocks)  │  │
│  └────────┬─────────┘  │  • Second Precision (u64)  │  │
│           │            └─────────────▲──────────────┘  │
└───────────┼──────────────────────────┼─────────────────┘
            │                          │
┌───────────▼──────────────────────────┴─────────────────┐
│               Local Filesystem Storage                 │
│   • `tasks/tk-XXX.md`      (YAML Frontmatter + Specs)  │
│   • `tasks/.events.jsonl`  (Append-Only Event Ledger)  │
│   • `bases/tasks.base`     (Obsidian 1.14 Kanban)      │
└───────────▲────────────────────────────────────────────┘
            │
    `tk mcp` (Stdio JSON-RPC)
            │
┌───────────┴────────────────────────────────────────────┐
│                    AI Agents                           │
│        (Codex · Claude Code · Hermes · Gemini)         │
└────────────────────────────────────────────────────────┘
```

### Local Storage and Concurrency

- **Atomic File Operations**: Each task is stored in a separate Markdown card (`tasks/tk-001-*.md`). Writes use temporary files and atomic rename operations (`std::fs::rename`). This prevents partial writes.
- **Single-Host Advisory Locking**: To coordinate multiple CLI processes on one machine, `tkmd` uses POSIX advisory file locking (`flock`). The lock applies to one file and releases immediately after write operations.
- **Append-Only Event Ledger**: Every state change, claim, test result, and review is written to `tasks/.events.jsonl`. This file provides a full audit log for flow metrics.

### Backlog Scopes

`tkmd` supports two separate task scopes:

1. **Local Repository (`./tasks/`)**: Initialized with `tk init -L`. Tasks are stored in the project repository and tracked in Git. The CLI detects this directory automatically.
2. **Global Vault (`~/Documents/tasks` or `~/.local/share/tkmd/tasks`)**: Stores cross-project initiatives and central tasks.
3. **Scope Selection**: Use `-L` for project scope, `-G` for global vault, and `-A` to show both scopes together.

---

## 3. Human Verification and Review Gates

```mermaid
sequenceDiagram
    autonumber
    actor Human as Engineer (Human)
    participant Engine as tkmd / tk
    actor Agent as Subagent (AI)

    Human->>Engine: tk a p0 Build auth service --dod "[[spec|Auth Spec]]" --eval "cargo test"
    Note over Engine: Status: ready

    Agent->>Engine: tk c 1 -o subagent -s "claude -r 8y93805"
    Note over Engine: Status: in-progress (Session ID saved)

    Agent->>Agent: Modifies code, runs local checks

    Agent->>Engine: tk eval 1
    Engine-->>Agent: Exit Code 0: Automated check passed

    Agent->>Engine: tk r 1 -a subagent -n "Implemented. Tests pass in [[auth-spec]]."
    Note over Engine: Status: pending-close (Review Required)

    Human->>Engine: tk (Sees pending sign-off in dashboard)
    Human->>Engine: tk u 1 (Optional: resumes subagent terminal session)
    Human->>Engine: tk d 1
    Note over Engine: Status: done (Unblocks downstream tasks)
```

### Review Gate: `pending-close`

AI agents cannot close tasks directly during autonomous execution. `tkmd` enforces a review transition:

- When an agent finishes work, it runs `tk eval <id>` to execute the card's shell test.
- If the test returns exit code 0, the agent runs `tk r <id>` (`tk review`). This moves the task to `pending-close`.
- **Review Guardrail**: If an agent runs `tk d` or calls the MCP `task_complete` tool on an unreviewed task, `tkmd` moves the task to `pending-close` instead. If the task is already in `pending-close`, the call fails.
- **Review Receipt**: `tk r` records a receipt on the card: a git tree hash of the working tree (task cards excluded), the eval command and its result, who submitted, and when. Approval is refused if the output or the eval command changed after the receipt was written. Outside a git repo the snapshot is not recorded and not checked.
- **Claim Guard**: `tk c` refuses tasks that are `pending-close`, `done` or `archived`, and tasks another owner has `in-progress`. `--force` takes a task over and records the takeover in the log.

#### Human Sign-Off

Who is calling does not come from the `--actor` name. Approval is decided by how `tk done` runs:
- **Untrusted callers** (MCP, scripts, and agents whose shell has no terminal): can submit for review, can never mark `done`.
- **Pinned check**: the first claim pins the eval command and an in-process content fingerprint + executable bit of each workspace file it names (and any helper scripts those files source or reference). Re-claiming does not reset the pin, and pinning works even without `git` on `PATH`. If the check changed by sign-off time, `tk d` refuses and says what changed; pass `--accept-changed-eval` to accept it knowingly. Name the check's script in the eval (`sh scripts/check.sh`) so it is pinned.
- **Interactive sign-off**: `tk d <id>` with stdin and stderr attached to a terminal shows the receipt, any warnings (no eval ran, eval changed after claim), and asks for confirmation. Pass `-y` / `--yes` (`tk d 1 -y`) to skip the `[y/N]` prompt at the terminal.
- **Non-TTY human runners** (Raycast, Obsidian shell plugins): set `allow_non_tty_yes = true` under `[policy]` in `config.toml` to allow `tk d <id> -y` and `tk auto <id> -y` when no AI agent session environment variables are present.
- **Auto-accept** (`tk auto <ids>`, terminal only or `-y` with `allow_non_tty_yes`): you approve a task's eval in advance. When the owner submits and that exact eval passes, the task closes as `auto:eval`. Changing the eval revokes the approval. Use it for routine work with a trustworthy check; keep manual sign-off for judgement calls.
- **Bulk sign-off** (`tk d --pending` or `tk d --pending -y`): one summary, one confirmation for everything waiting.
- An agent can no longer close a task as your proxy. Approve the check with `tk auto`, or close it yourself at the terminal.
- This is a workflow harness, not authentication. An agent runs as your OS user, and one that allocates its own pseudo-terminal can pass the terminal check.

- **Approval tiers (`approver: human | reviewer | eval`)**: Tasks default to `human` sign-off.
  - `human`: only a person at an interactive terminal (`tk d`) or approved non-TTY runner closes the task.
  - `reviewer`: a configured reviewer listed in global `[policy].reviewers` may approve `pending-close` -> `done` via `tk d -a <reviewer>` or MCP (`task_approve` / `task_complete`) only when `actor != owner`, `actor != receipt.submitted_by` (strict separation of duties), and the receipt is fresh and passing (including snapshot, eval command, pinned inputs, and `stale_eval_days` age check). Interactive terminal sign-off by `default_owner` (`tk d <id>`) remains an explicit human override.
  - `eval`: used with `tk auto` so a human-approved eval closes the task automatically when submitted passing. Setting `--approver eval` without `tk auto` never bypasses human approval.
- **Rejection loop (`tk reject` / `tk rej` / MCP `task_reject`)**: Moves a `pending-close` task back to `in-progress` (or `ready` with cleared `owner` when `--unassign` is passed). Requires non-empty feedback, invalidates `receipt` and `eval_status`, appends feedback to `## Execution Log`, and appends a `rejected` event to `.events.jsonl`.
- **Clean handoff (`tk handoff` / `tk ho` / MCP `task_handoff`)**: Transfers `owner` to the next agent or human on an open task, preserves prior session history in `sessions`, updates `session_id` only when explicitly passed (without leaking caller environment variables), appends context/wikilinks to `## Execution Log`, and appends a `handoff` event to `.events.jsonl`.

```toml
[policy]
require_eval = true            # no-eval tasks cannot reach pending-close
eval_timeout_secs = 600        # kill a hung eval (and its children); 0 = no limit
allow_non_tty_yes = false      # set true to allow `tk d -y` / `tk auto -y` in Raycast/Obsidian when no agent env vars exist
assign_on_claim = false        # set true to leave new tasks unassigned unless `@owner` is given; `tk c` assigns them
stale_eval_days = 7            # warn at sign-off (and block reviewer approval) when a receipt is at least N days old; 0 disables
agent_session_vars = []        # extra agent-session env vars (global config only)
reviewers = []                 # reviewer handles allowed to approve `approver: reviewer` tasks (global config only)

# [policy.agent_commands.my-agent]   # custom resume/continue templates (global config only)
# continue_cmd = "my-agent -c"
# resume_cmd = "my-agent --resume {sid}"
```

Like `[hooks]`, `reviewers`, `agent_session_vars`, and `agent_commands` are honored only in the user's global config (`~/.config/tkmd/config.toml`), never in a repo-local `.tkmd.toml`, so a cloned repository cannot grant reviewer authority, persist secret env var values into task cards, or hijack `tk u` commands.

#### Hooks: run a command after sign-off

`[hooks] on_done` runs a shell command each time a card becomes `done`: a human sign-off, or an auto-accept the human approved with `tk auto`. Submitting for review (`pending-close`) never runs it. Use it to tell another system: a Slack webhook, a desktop notification, or a queue file that an agent turns into a note later.

```toml
# ~/.config/tkmd/config.toml (the user config; a board's .tkmd.toml cannot set hooks)
[hooks]
on_done = "~/bin/tk-queue"   # unset by default: nothing runs
hook_timeout_secs = 30       # kill a hung hook (and its children); 0 = no limit
```

- **Input**: environment variables `TK_EVENT=done`, `TK_ID`, `TK_TITLE`, `TK_OWNER`, `TK_STATUS`, `TK_APPROVAL`, `TK_CARD` (the card's path) and `TK_BOARD` (the board's root), plus one JSON line on stdin with the same fields and a `timestamp`. Both paths are absolute, with `~/` expanded. The command runs in the board's root.
- **After the card is saved**: the card is already `done` and its lock released. The hook runs even if writing the event log or unblocking dependants fails afterwards; `tk d` still reports that error. A hook that fails or times out prints a warning; it never undoes the sign-off. `tk d` reports `on_done hook ran` on success.
- **Background work keeps running**: tkmd waits for the hook's shell, not for what it starts. Once the shell exits (and after a 2-second grace for its output), `tk d` moves on and leaves background jobs such as `curl ... &` running. The timeout kills the hook's whole process tree only while the shell itself is still running. Redirect a background job's output (`>/dev/null 2>&1`) so it does not write to a closed pipe.
- **User config only**: boards are shared and cloned, so a `[hooks]` table in a board's `.tkmd.toml` is dropped unread (a malformed one cannot stop the board loading) and `tk d` warns that it was ignored. Otherwise anyone who can edit a board could make your next `tk d` run their command.
- **Not a delivery queue**: tkmd runs the hook once and does not retry. The card's execution log and `.events.jsonl` remain the record; a hook that needs guaranteed delivery should write to its own queue.

Example, queueing sign-offs for an agent to log later:

```sh
#!/bin/sh
# ~/bin/tk-queue: append each sign-off to a queue file
mkdir -p ~/.local/state/tkmd && cat >> ~/.local/state/tkmd/done-queue.jsonl
```

Because the first claim pins the check, run `tk eval --dry-run <id>` before `tk c`. It runs the shell's syntax check on the eval and on any script the eval runs, checks that programs, scripts and absolute `cd` targets exist, and lists the files the claim will pin. It runs nothing and writes no card, receipt or event.

Concurrent agents are serialized with an advisory `flock` per card on Unix, plus a store-wide lock for id allocation and dependency edits. On Windows, `CardLock` uses `File::lock` (`LockFileEx`) with atomic `create_new` and transient delete-pending retry.

#### Trust model

tkmd protects against agents that are sloppy or over-eager but work through `tk` and MCP: an agent that marks its own work done, claims another agent's task, submits stale output, or loops on a hung check. It does **not** protect against an agent that deliberately attacks the store, because cards and the event log are plain files the agent can write:

| An agent can | Prevented? | Detected? |
|---|---|---|
| Close its own work through `tk d` or MCP | Yes | — |
| Edit a card to `status: done` or add `approved_eval` | No | Yes, `tk doctor` |
| Fake a terminal to answer the sign-off prompt | No | No |
| Change the eval command, or a file it names (e.g. `scripts/check.sh`), after claiming | Yes: sign-off is refused unless the human passes `--accept-changed-eval`; `tk auto` skips the auto-close | — |
| Change tests the eval runs without naming them (e.g. `cargo test` and `tests/`) | No | Partly: the receipt snapshot covers changes after submit |
| Edit `.events.jsonl` as well as the card | No | No |
| Pass another agent's name to `--owner`/`--actor`, or `force` through MCP | No | The event log records it |
| Change a gitignored file the eval depends on | No | No: the snapshot covers tracked and untracked, not ignored, files |

Multi-file updates (a card plus its event, or both ends of a dependency) are not atomic: a crash between the writes can leave them out of step. `tk doctor` reports the cases it can see. On Windows, timed-out evals kill their process tree via `taskkill /T /F /PID`.

For adversarial settings, take the store out of the agent's reach: give agents MCP only, and run `tk mcp` as a separate OS user (or in a sandbox) that owns the task directory, so the agent cannot write cards or events. Approve with `tk auto` only evals the agent cannot change, such as a CI job or a test suite outside its working tree.

Run `tk doctor` to check every card against the event log.


### Session Resumption (`tk u <id>`)

When an agent claims a task (`tk c <id>`), it records its active session command:
```bash
tk c 02 -o hermes -s "hermes -r 8y9380573586"
```
The human user can resume that exact conversation with one command:
```bash
tk u 02
```
`tkmd` runs the recorded command. This connects the user directly to the agent terminal session.

---

## 4. Schedule Algorithms: CPM and DSM

`tkmd` calculates project schedules mathematically with graph algorithms in Rust.

### Sub-Day Durations

Tasks declare duration estimates with short tokens (`dur:45m`, `est:2h`, `~15s`).
The engine stores and calculates all durations in integer seconds (`u64`).

### Critical Path Method (CPM)

Run `tk dep --cpm` to calculate the schedule:
- **Forward Pass**: Calculates Early Start (ES) and Early Finish (EF).
- **Backward Pass**: Calculates Late Start (LS) and Late Finish (LF).
- **Schedule Buffer**: Calculates available buffer time (`LS - ES`). Tasks with zero buffer form the Critical Path.

```
🎯 CRITICAL PATH & SCHEDULE ANALYSIS (CPM)
Mathematical schedule calculated from dependencies and durations.

  ID      Dur   ES    EF    Buffer Condition  Owner      Title
  ──────────────────────────────────────────────────────────────────────────────
  tk-001  45m   0s    45m   0s     CRITICAL   @data-eng  Build database schema
  tk-002  30m   45m   1h15m 0s     CRITICAL   @api-eng   Implement auth service
  tk-003  20m   0s    20m   55m    BUFFER:55m @frontend  Design login page
  ──────────────────────────────────────────────────────────────────────────────

  Project Duration: 1h15m
  Critical Path:    tk-001 ➔ tk-002
  Summary:          2 of 3 tasks on critical path (zero buffer).
```

### Dependency Structure Matrix (DSM)

To detect circular dependencies before work begins, run `tk dep --dsm`.
The engine builds an $N \times N$ matrix:

```
📐 DEPENDENCY STRUCTURE MATRIX (DSM)
Read each ROW: "This task needs Column [#] to complete first"

  #   ID       1  2  3  Task Title (Status)
  ────────────────────────────────────────────────────────
   1  tk-001   ·        Build database schema (done)
   2  tk-002   X  ·     Implement auth service (in-progress)
   3  tk-003      X  ·  End-to-end integration test (blocked)
  ────────────────────────────────────────────────────────
  Legend: X = Prerequisite | · = Self
  ✓ Clean Execution Order: No circular dependencies or deadlocks detected.
```
Any mark above the diagonal indicates a circular dependency or feedback loop.

---

## 5. Telemetry and Metrics

Every task update appends a JSON record to `tasks/.events.jsonl`:

```json
{"timestamp":"2026-10-18T18:12:40Z","id":"tk-001","action":"pending-close","actor":"hermes","session_id":"8y9380573586","from_status":"in-progress","to_status":"pending-close","eval_passed":true,"title":"Build database schema"}
```

Run `tk st` to calculate workflow metrics in memory:
- **Work in Progress (WIP) and Throughput**: Active task counts and completion rates.
- **Cycle Time and Lead Time**: Implementation time compared to total queue time.
- **Review Latency**: Time spent in `pending-close` waiting for human sign-off.
- **Verification Rate**: Percentage of tasks with passing automated `eval` tests.

Users can query `tasks/.events.jsonl` directly with DuckDB:

```bash
duckdb -c "SELECT actor, count(*) as completed FROM read_json_auto('tasks/.events.jsonl') WHERE action = 'completed' GROUP BY actor;"
```

---

## 6. Model Context Protocol (MCP) Server

`tkmd mcp` provides a Model Context Protocol server over `stdio`.
It supports both newline-delimited JSON and `Content-Length` framing.

Primary MCP tools:
- `task_list`: Filter tasks by status, owner, priority, or project.
- `task_claim`: Assign an agent and record a session ID.
- `task_eval`: Run automated shell test commands.
- `task_submit_review`: Move a task to `pending-close` with notes and artifact links.
- `task_approve`: Approve a `pending-close` task whose `approver` is `reviewer`, enforcing global `[policy].reviewers`, separation of duties (`actor != owner` and `actor != submitted_by`), and a fresh passing receipt.
- `task_reject`: Return a `pending-close` task to `in-progress` (or `ready` with owner cleared when `unassign: true`), invalidating receipt and `eval_status` and appending feedback.
- `task_handoff`: Transfer task ownership to another owner while preserving prior session history in `sessions` and appending handoff context.
- `task_note`: Append a note to a task's execution log (for example, why the work differs from the spec). It cannot change the spec, DoD, eval, owner or status; `tk d` shows notes added since the claim.
- `task_dod_check`: Check or uncheck an individual Definition of Done item by 1-based index (mirrors `tk dod <id> <index> [--uncheck]`).
- `task_list` returns compact summaries (no body) unless `detail: "full"`; `limit` caps the count. `task_get` returns one full card.
- `task_cpm`: Return project duration, critical path sequence, and task buffers.

Agents use typed MCP tool calls to read and update task states. This maintains deterministic coordination across different AI models.
