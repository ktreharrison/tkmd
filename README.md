<p align="center">
  <img src="assets/logo.svg" alt="tkmd logo" width="760">
</p>

<p align="center">
  <b>Deterministic Program Engine for Developers and AI Agents</b><br>
  <i>Local Markdown cards • Mathematical CPM &amp; DSM • Universal Stdio MCP</i>
</p>

---

**`tkmd` (`tk` / `tkmd`) is a single-binary, 100% local task engine and guardrail harness for developers working with AI coding agents.** It stores every task as a plain Markdown card (`tasks/tk-XXX-*.md`), schedules work mathematically with CPM and DSM, and prevents agents from closing tasks until configured shell checks pass (enforceable for all tasks via `require_eval = true`) and a human signs off.

<p align="center">
  <img src="assets/demo.gif" alt="tkmd interactive terminal recording" width="760">
</p>

---

## 1. Why `tkmd`?

AI coding agents move fast, but standard issue trackers leave three gaps in multi-agent workflows:

| Problem | How `tkmd` solves it |
| :--- | :--- |
| **Premature "done" claims** | Agents must pass any configured `eval` shell check (or require one on every task via `[policy] require_eval = true`) and submit to `pending-close` (`tk r`). By default only a human at a terminal (`tk d`) closes tasks, with opt-ins for pre-approved checks (`tk auto`) and non-TTY human runners (`allow_non_tty_yes = true`). Agents cannot close tasks as your proxy. Note: terminal sign-off is a workflow harness, not OS-level authentication (see [Human Sign-Off](docs/design.md#human-sign-off) and [Trust model](docs/design.md#trust-model)). |
| **Lost agent sessions** | Claiming a task (`tk c`) stores the agent's session ID. One command (`tk u <id>`) reopens that exact conversation. |
| **Parallel collisions & deadlocks** | Cross-platform advisory file locking (POSIX `flock` on Unix, `LockFileEx` via `File::lock` on Windows) prevents write collisions. `tk dep --dsm` detects circular dependencies, and `tk dep --cpm` identifies the zero-buffer critical path. |

**Privacy & ownership:** Zero cloud accounts, zero network calls, zero background daemons, and zero telemetry. Every card is plain Markdown; every event is append-only JSONL (`tasks/.events.jsonl`).

---

## 2. How It Works

### Multi-Agent Lifecycle

<p align="center">
  <img src="assets/lifecycle.svg" alt="tkmd architecture and multi-agent lifecycle" width="840">
</p>

1. **Plan without loops:** Decompose work into tasks and run `tk dep --dsm` to catch circular deadlocks before coding starts.
2. **Prioritize the critical path:** `tk dep --cpm` calculates early start (ES), late finish (LF), and schedule buffers. Assign agents to zero-buffer tasks first.
3. **Execute concurrently:** Multiple agents claim separate tasks (`tk c <id>`) with cross-platform file locking and no database daemon.
4. **Verify before review:** Agents run `tk eval <id>` and submit to `pending-close` (`tk r <id>`), writing a receipt tying the pass to the exact output.
5. **Sign off and cascade:** `tk d <id>` closes the task, promotes newly unblocked downstream tasks to `ready`, logs the Obsidian Daily Note entry (if enabled), and triggers your optional `on_done` hook.

### Two Modes & Two Scopes

- **Obsidian + CLI Mode (Recommended):** Syncs 1:1 with an Obsidian 1.14 `.base` Kanban board (`bases/tasks.base`), safely merges `.obsidian/types.json`, and logs completed tasks under `## Task List` in your Daily Note.
- **Standalone CLI Mode:** Pure Markdown cards with zero Obsidian dependency, opening in `$EDITOR` (`hx`, `nvim`, `micro`, `vim`).

| Flag | Scope | Behavior |
| :--- | :--- | :--- |
| *(default)* | Auto | Uses `./tasks` inside a repo with `.tkmd.toml` or `tasks/`; otherwise uses the global vault |
| `-L, --local` | Local | Target only the current repository's `./tasks` backlog |
| `-G, --global` | Global | Target only the central global vault |
| `-A, --all-scopes` | Merged | Combine local and global tasks (`tk-001L` / `tk-001G`) across dashboards, CPM, and stats |

---

## 3. Quickstart & Daily Workflow

### Install

```bash
# Option A: Standalone binary (no Rust required)
curl -fsSL https://raw.githubusercontent.com/ktreharrison/tkmd/main/install.sh | sh

# Option B: Cargo (installs both `tkmd` and `tk` into ~/.cargo/bin)
cargo install tkmd
# Or from a local clone:
cargo install --path .
```

Optional shell completions (Zsh script covers both `tkmd` and `tk`):

```bash
eval "$(tkmd completions zsh)"                                   # Zsh (add to ~/.zshrc)
source <(tkmd completions bash)                                 # Bash
tkmd completions fish > ~/.config/fish/completions/tkmd.fish    # Fish
```

### Initialize (`tk init`)

Run `tk init` interactively, or pass flags directly. `tk init` refuses to overwrite an existing config unless you pass `--force`.

```bash
# Obsidian 1.14 + CLI (creates bases/tasks.base with 5 views and merges .obsidian/types.json)
tk init --obsidian --path ~/Vault --base bases/tasks.base --daily journals/daily

# Standalone CLI (no Obsidian required)
tk init --cli --path ~/.local/share/tkmd

# Local repository backlog (writes .tkmd.toml and ./tasks/)
tk init -L
```

### First 60 Seconds

```bash
# Inside your project repo (after `tk init -L`, so `cargo test` runs at the repo root):
tk a p1 Fix auth timeout +api --eval "cargo test"   # Add task (status: ready)
tk c 1 -o claude -s "claude -r abc123"              # Claim & record session
tk eval 1                                           # Run automated verification
tk r 1 -a claude -n "Fixed timeout; tests pass"     # Submit for review (pending-close)
tk d 1                                              # Human sign-off at terminal (done)
tk u 1                                              # Reopen attached agent session anytime
```

### Daily Commands

| Command | Shortcut | Action |
| :--- | :--- | :--- |
| `tk` | `tk` | Responsive terminal dashboard + `pending-close` banner |
| `tk ls [--json [--compact]]` | `tk l` | List tasks; `--compact` emits metadata-only JSON summaries |
| `tk show <id> [--list] [--json]` | `tk s <id>` | Full card details, DoD checklist, session command, and log table (`--list` for bullets) |
| `tk watch` | `tk w` | Live auto-resizing dashboard |
| `tk add p1 Title +proj @owner due:tomorrow` | `tk a ...` | Create a task using `todo.txt` shorthand (`p0`/`p1`/`p2`, `dur:45m`, `needs:1,2`, `--approver human\|reviewer\|eval`) |
| `tk claim <id> -o <owner> -s <sid>` | `tk c <id>` | Claim task (`in-progress`) and attach agent session ID |
| `tk resume <id>` | `tk u <id>` | Resume attached AI session (`-p` prints command, `-c` continues latest) |
| `tk eval <id>` / `tk eval --dry-run <id>` | `tk eval` | Run `eval` command (`--dry-run` checks syntax, binaries, and pinned files without running) |
| `tk dod <id> <index> [--uncheck]` | `tk check` | Check or uncheck an individual DoD item (MCP: `task_dod_check`) |
| `tk note <id> "why X instead of Y"` | `tk note` | Append an execution log note without touching spec/DoD/eval (MCP: `task_note`) |
| `tk review [<id>] [--json]` | `tk r` | Submit task(s) to `pending-close`, or list pending sign-off queue |
| `tk reject <id> -a <actor> -n <feedback> [--unassign]` | `tk rej` | Return a `pending-close` task to `in-progress` (or `ready` with owner cleared), invalidating receipt and eval status |
| `tk handoff <id> -o <next-owner> [-a <actor>] [-s <sid>] [-n <note>]` | `tk ho` | Transfer ownership while preserving session history and appending handoff context |
| `tk done <ids>` / `tk done --pending` | `tk d` | Sign off at terminal (`-y` skips prompt; bulk sign-off summarizes once). Configured reviewers may close `approver: reviewer` tasks with `-a <reviewer>` |
| `tk auto <ids>` / `tk auto <ids> --off` | `tk auto` | Pre-approve an eval so passing submits close automatically |
| `tk set <id> -t -p -o --due --dod --eval -d --approver` | `tk set` | Update card fields directly from the CLI |
| `tk edit <id>` / `tk open [<id>]` | `tk e` / `tk o` | Open card in `$EDITOR`, or board/card in Obsidian |
| `tk find [query]` / `tk find -i` | `tk f` | Fuzzy search (`-i` opens interactive `fzf` + `bat` preview) |
| `tk tree` | `tk tree` | Render dependency DAG tree for active tasks |
| `tk dep [id] --needs [ids]` | `tk dep` | Dependencies, CPM (`--cpm [--json]`), summaries (`--short`/`--long`), DSM (`--dsm`), Gantt (`--gantt`), AON (`--aon`) |
| `tk history [id] [--json]` | `tk h` | Event audit log from `tasks/.events.jsonl` with step deltas |
| `tk stats [--json]` | `tk st` | Flow telemetry: Little's Law, MTTC, P50/P90/TPM90, active vs completed review waits |
| `tk doctor` | `tk doctor` | Verify every card matches the event log (exit 1 on drift) |
| `tk archive [id]` / `tk prune [id] [-f]` | `tk archive` | Move done cards to `tasks/archive/` or remove them (keeps `.events.jsonl`) |

### Connect AI Agents (MCP + Skill)

`tkmd mcp` (or `tk mcp`) runs a dual-framing JSON-RPC 2.0 MCP server over `stdio` (newline-delimited JSON and `Content-Length` headers) compatible with Claude Desktop, Codex, Gemini CLI, Cursor, Zed, OpenCode, and Pi:

```json
{
  "mcpServers": {
    "tkmd": {
      "command": "tkmd",
      "args": ["mcp"]
    }
  }
}
```

Install the bundled governance skill so agents consistently register sessions, run `eval`, and submit to `pending-close`:

```bash
mkdir -p ~/.agents/skills
cp -r skills/tkmd ~/.agents/skills/
```

---

## 4. Extending & Edge Cases

### Global Config (`~/.config/tkmd/config.toml`)

Customize enforcement, automation, and unlisted agent harnesses in your **global** user config:

```toml
[policy]
require_eval = true            # block no-eval tasks from reaching pending-close
eval_timeout_secs = 600        # kill hung eval trees; 0 = no limit
allow_non_tty_yes = false      # set true to allow `tk d -y` / `tk auto -y` for Raycast/Obsidian when no agent env var is set
assign_on_claim = false        # set true to leave new tasks unassigned until `tk c`
stale_eval_days = 7            # warn at sign-off when a receipt is at least N days old (0 disables)
agent_session_vars = []        # extra agent env vars (global config only)
reviewers = []                 # agents allowed to approve `approver: reviewer` tasks (global config only)

# [policy.agent_commands.my-agent]   # custom resume/continue templates (global config only)
# continue_cmd = "my-agent -c"
# resume_cmd = "my-agent --resume {sid}"

[hooks]
on_done = "~/bin/tk-queue"     # runs after a card becomes done (global config only)
hook_timeout_secs = 30
```

For security, `[hooks]`, `reviewers`, `agent_session_vars`, and `agent_commands` are honored **only** in `~/.config/tkmd/config.toml`, never in repo-local `.tkmd.toml`. Approval tiers (`human` default, `reviewer`, `eval`) control who may close a task. For `approver: reviewer`, the approving actor must be listed in global `[policy].reviewers`, must be distinct from both `owner` and `receipt.submitted_by`, and must verify a fresh passing receipt.

### Event Stream & Optional DuckDB Queries

`tk st` and `tk h` read `tasks/.events.jsonl` natively with zero external dependencies. If you have DuckDB installed, you can query it directly:

```bash
# Recent event transitions
duckdb -c "SELECT timestamp, id, action, actor, from_status, to_status, eval_passed FROM read_json_auto('~/Documents/tasks/.events.jsonl') ORDER BY timestamp DESC;"

# Agent review yield
duckdb -c "SELECT actor, count(*) as reviews, count(CASE WHEN eval_passed THEN 1 END) as passed FROM read_json_auto('~/Documents/tasks/.events.jsonl') WHERE action = 'pending-close' GROUP BY actor;"
```

### Binary Naming & Collisions

The short name `tk` is also used by `wedow/ticket` and Grafana Tanka (`grafana/tanka`). Installing `tkmd` co-installs both `tkmd` and `tk` with identical behavior; if `tk` is already taken on your machine, invoke `tkmd` directly or add an alias (for example `alias tkm="tkmd"`).

### Deep Dive

For architecture details, review receipts, the full trust model, and CPM/DSM internals, see [docs/design.md](docs/design.md).

---

## 5. License

Dual-licensed under either:

- **MIT License** ([LICENSE-MIT](LICENSE-MIT))
- **Apache License, Version 2.0** ([LICENSE-APACHE](LICENSE-APACHE))

Copyright &copy; 2026 Ken Harrison.
