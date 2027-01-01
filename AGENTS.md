# AGENTS.md — TKMD AI Agent Operating Instructions

This file instructs AI agents (Codex, Claude Code, Gemini CLI, Hermes, Cursor, Windsurf, Aider) on how to operate within a project managed by **`tkmd` (`tk`)**.

---

## 1. Core Principles

- **Zero Daemons, Pure Markdown**: Tasks live as atomic Markdown files (`tasks/tk-XXX-*.md`) with YAML frontmatter.
- **Harness Engineering**: Autonomous claims are backed by Definition of Done (`--dod`) checklists and automated verification commands (`--eval`).
- **Human-in-the-Loop Sign-Off**: **AI agents MUST NOT mark tasks as `done` (`tk d`).** Agents must submit finished work to `pending-close` (`tk r`) for human review. Note: the interactive terminal check is a workflow harness, not authentication (an agent that allocates a pseudo-terminal can satisfy the terminal check). See [docs/design.md#trust-model](docs/design.md#trust-model).
- **Session Traceability**: Agents must always attach their active session ID (`-s <session_id>`) so humans can resume their context in 1 keystroke via `tk u <id>`.
- **Permanent Deliverables**: Tasks are ephemeral; knowledge is permanent. Format all deliverable notes, specifications, and reports as Obsidian clickable `[[wikilinks]]`.

---

## 2. MCP Server Configuration

`tkmd` includes a built-in JSON-RPC Model Context Protocol (MCP) server. Configure it in your agent settings:

### Claude Desktop / Claude Code (`~/.claude/config.json` or `claude.json`)
```json
{
  "mcpServers": {
    "tkmd": {
      "command": "tk",
      "args": ["mcp"]
    }
  }
}
```

### Codex / Gemini CLI (`mcp_servers` configuration)
```json
{
  "mcpServers": {
    "tkmd": {
      "command": "tk",
      "args": ["mcp"]
    }
  }
}
```

---

## 3. Standard Agent Lifecycle

```mermaid
sequenceDiagram
    autonumber
    actor Human
    participant tk as tk CLI / MCP
    actor Agent as AI Agent

    tk->>Agent: 1. Discover ready tasks (`tk ls` / `task_list`)
    Agent->>tk: 2. Claim task with Session ID (`tk c <id> -o <name> -s <sid>`)
    Agent->>Agent: 3. Implement feature / bug fix / artifact
    Agent->>tk: 4. Run automated test (`tk eval <id>`)
    tk-->>Agent: Exit 0 (Verification Passed)
    Agent->>tk: 5. Submit for sign-off (`tk r <id> -a <name> -n "Summary with [[wikilink]]"`)
    Note over tk: Status: pending-close
    Human->>tk: 6. Human verifies & approves (`tk d <id>`)
    Note over tk: Status: done (Cascade unblocks dependents)
```

### Step 1: Discover Work
Check unassigned or ready tasks:
```bash
tk ls
tk ls --owner <agent-name> --status ready
```
*(MCP equivalent: `task_list({ status: "ready" })`)*

### Step 2: Claim Task & Register Session
Claim the task and register your session ID:
```bash
tk c 1 -o <agent-name> -s "<session-id>"
```
*(MCP equivalent: `task_claim({ id: "tk-001", owner: "<agent-name>", session_id: "<session-id>" })`)*

### Step 3: Implement & Document
When creating deliverable documents, write them to your project's docs/knowledge directory and link them in the task card:
- Example: `[[specs/auth-architecture|Auth Architecture Spec]]`

### Step 4: Run Automated Verification (`eval`)
Verify your implementation against the task's automated acceptance command:
```bash
tk eval 1 -a <agent-name>
```
*(MCP equivalent: `task_eval({ id: "tk-001", actor: "<agent-name>" })`)*

### Step 5: Submit for Human Review (`pending-close`)
Once `--eval` passes and all `--dod` items are fulfilled:
```bash
tk r 1 -a <agent-name> -s "<session-id>" -n "Implemented auth middleware. Tests pass in [[specs/auth-summary]]."
```
*(MCP equivalent: `task_submit_review({ id: "tk-001", actor: "<agent-name>", note: "..." })`)*

> [!CAUTION]
> Do not attempt to run `tk d` or `task_complete` on `human`-gated tasks. Non-human actors are intercepted by `tkmd`'s guardrail hook and routed to `pending-close`. Because `tkmd` runs as the same OS user, the terminal check is a workflow harness, not authentication; an agent that allocates a pseudo-terminal can satisfy it. See [docs/design.md#trust-model](docs/design.md#trust-model).

### Step 6: Agent-to-Agent Orchestration Primitives

- **Approval tiers (`--approver human | reviewer | eval`)**: Tasks default to `human`. Set `--approver reviewer` on `tk a` or `tk set` to let a configured reviewer close `pending-close` -> `done` via `tk d -a <reviewer>` or MCP `task_approve` / `task_complete`. The reviewer must appear in global `[policy].reviewers` (`~/.config/tkmd/config.toml` only, ignored in repo `.tkmd.toml`), must be distinct from both `owner` and `receipt.submitted_by`, and the receipt must be fresh and passing.
- **Rejection loop (`tk reject` / `tk rej` / MCP `task_reject`)**: Return a `pending-close` task to `in-progress` (or `ready` with owner cleared when `--unassign` is set) with required feedback:
  ```bash
  tk rej 1 -a codex -n "Add edge-case test before resubmitting"
  tk rej 1 -a codex -n "Requeue for another agent" --unassign
  ```
  Rejection invalidates `receipt` and `eval_status`, appends structured feedback to `## Execution Log`, and writes a `rejected` event to `.events.jsonl`.
- **Clean handoff (`tk handoff` / `tk ho` / MCP `task_handoff`)**: Transfer ownership while preserving prior session history in `sessions`:
  ```bash
  tk ho 1 -o codex -a claude -s "codex-sess-2" -n "Context in [[specs/auth-summary]]"
  ```
  Handoff records the prior owner/session in `sessions`, updates `session_id` only when provided, appends context to `## Execution Log`, and writes a `handoff` event to `.events.jsonl`.

---

## 4. Dependencies, Durations, and Critical Path (CPM)

### Adding Dependencies and Durations
Tasks can specify sub-day durations (`est:15m`, `dur:2h`, `~45s`) and prerequisites (`needs:1,2`):
```bash
tk a p1 Refactor SQL schema +backend @hermes est:45m needs:1
```

### Mathematical Scheduling Engine
Agents should consult the Critical Path Method (CPM) and Design Structure Matrix (DSM) before prioritizing work:
```bash
tk dep --cpm       # Terminal schedule table (Dur, ES, EF, LS, LF, Buffer)
tk dep summary     # Plain-text technical schedule summary
tk dep --cpm --json # Machine-readable schedule for parsing
tk dep --dsm       # Dependency Structure Matrix (checks for cyclic deadlocks)
tk dep --mermaid   # Colored Mermaid dependency DAG
tk dep --gantt     # Mermaid Gantt chart with critical path in red (:crit)
tk dep --aon       # Activity-on-Node diagram with schedule buffers
```
*(MCP equivalent: `task_cpm()` returns `project_duration_display`, `critical_path`, and per-task `buffer_seconds`)*

---

## 5. Shell and Hook Etiquette

- **Non-Interactive Shells**: When using `tk` inside automated scripts or subagents, avoid commands that invoke interactive `$EDITOR` or `fzf` without batch flags. Use `tk set` to update properties programmatically.
- **Stop Hook Check**: Before terminating an agent turn, ensure you have no tasks lingering in `in-progress`. Either evaluate and submit with `tk r`, or hand the task back for a human to reset.
- **Atomic Concurrency**: `tkmd` uses POSIX `flock` and atomic writes. Multiple agents may safely read and write simultaneously.

---

## 6. Code Invariants Over Comments

Do not use prose comments to explain rules the compiler, linter, or test suite can enforce:
- **Encode invariants in types and scoped APIs** (for example, `#[must_use]` on `CardLock`, newtypes for sanitized text, scoped lock helpers, or state enums carrying required fields) instead of warning comments at call sites.
- **Enforce mechanical rules with Clippy** (`undocumented_unsafe_blocks` crate-wide, `print_stdout` in `src/store/` and `src/mcp.rs`).
- **Enforce comment limits in `tests/invariants.rs`**: max 2 consecutive comment lines, no `/* ... */` block comments, and no review/issue archaeology markers (`RED (`, `RED:`, `Sourcery`, `Codex F`, `issue #`, `PR #`, `Round 8`, `bug-bash`).
- **Put regression history in commit messages and test names**, not comments in source or test files.
- **Reserve comments for what types, linters, and tests cannot express**: `// SAFETY:` invariants on FFI, Clap `--help` strings, and genuinely external OS/platform quirks.
