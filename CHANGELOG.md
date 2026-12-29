# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [0.7.0] - 2026-12-29

### Added
- **Config-driven AI agent recognition and resume commands (#24, PR #42):** Added `[policy] agent_session_vars` and `[policy.agent_commands.<name>]` (`resume_cmd` / `continue_cmd` templates with `{sid}`), honored strictly from the global user config and cleared from repo-local `.tkmd.toml` to prevent secret exfiltration and command hijacking.
- **Compile-time and CI-enforced code invariants (PR #44, PR #45):** Added `#![deny(clippy::undocumented_unsafe_blocks)]` crate-wide, `#![deny(clippy::print_stdout)]` in `src/store/` and `src/mcp.rs`, `#[must_use]` on `CardLock`, and `tests/invariants.rs` enforcing a 2-line maximum comment block length (no `/* ... */` blocks) and forbidding review/issue archaeology markers across `src/` and `tests/`.

### Changed
- **Store-free CLI dispatch and internal simplification (PR #44):** Dispatched `tk init`, `tk banner`, and `tk completions` before `TaskStore::load_with_scope` (removing the eager-load config snapshot workaround). Deduplicated `CardLock` struct and `lock_path_for` across Unix/non-Unix, Markdown H2 section updates (`replace_h2_section`), open-card locked mutations (`mutate_open_card_locked`), CLI actor defaults (`default_actor`), `short_id`, and CPM table footers.
- **Documentation and design system refresh (PR #46):** Restructured `README.md` (Pyramid Principle + 4MAT), added `DESIGN.md` palette and `assets/lifecycle.svg`, harmonized `assets/logo.svg`, and synced `docs/design.md` with `v0.6.0+` `[policy]` options, Windows `CardLock` (`File::lock`/`LockFileEx`), and `task_dod_check`.
- **Comment cleanup and policy update (PR #45):** Stripped 900+ lines of non-essential comments across `src/` and `tests/`, keeping only Clap `--help` strings, `// SAFETY:` comments, and 4 single-line external OS-quirk notes, and updated `AGENTS.md` Section 6.

### Fixed
- **High-contention and Windows `CardLock` reliability (PR #43):** Raised the Unix lock retry bound from 64 to 1,024 with yield/sleep backoff, and added capped retry for transient Windows delete-pending `PermissionDenied` errors on `create_new`.
- **Peer-store routing and rollback on `TaskStore::add_note` (PR #44):** `add_note` now writes and logs events to the owning peer store, `mutate_open_card_locked` surfaces rollback errors if restoring the card fails, and `log_event` writes each JSONL line and trailing newline in a single `write_all` call under `O_APPEND`.
- **Wide Unicode/CJK column alignment in CLI tables (PR #44):** Unified truncation on `analytics::truncate_vis` and padded `color_owner`, `format_title_cell` (including sanitized project badges), and CPM Tier 2 owner cells by display columns (`analytics::display_width` / `analytics::pad_vis`).
- **Case-insensitive normalized ID matching in `tk dep --tree <id>` (PR #44):** `task_id_matches` normalizes both query and card IDs so `TK-002` matches `tk-002`.

## [0.6.0] - 2026-12-27

### Added
- **`--json` across read commands and `--compact` on `tk ls --json` (#33):** `show`, `review`, `stats`, and `history` now accept `--json` (backed by `StatsReport`, `HistoryEntryJson`, `print_stats_json`, and `print_history_json`). `tk ls --json --compact` reuses MCP `card_summary` to omit card bodies. Multi-ID `review --json` pre-validates IDs and still emits already-committed entries if a later item fails.
- **Individual DoD item check-off (#34):** Added `tk dod <id> <index> [--uncheck] [-a <actor>]` (alias `check`), MCP tool `task_dod_check` (with checked `usize::try_from` index conversion), and `TaskStore::set_dod_item_checked`. Toggling syncs both Markdown checkboxes and frontmatter `dod`, invalidates `pending-close` reviews back to `in-progress`, rejects `done`/`archived` tasks, logs events to the owning peer store, and rolls back card writes if event logging fails.
- **Existing-config overwrite protection on `tk init` (#13):** Added `existing_local_config` (checking `.tkmd.toml`, `tkmd.toml`, `.tkmd/config.toml`, `.taskmd.toml`, `taskmd.toml`, and `.taskmd/config.toml`) and a `--force` flag on `tk init`. Local and global `init` refuse to overwrite an existing config unless `--force` is passed.
- **Cross-platform `CardLock` advisory locking and Windows CI (#39):** Implemented exclusive advisory file locking for non-Unix targets using `create_new` lock files, added `windows-latest` to the CI test matrix, and added higher-scale concurrency stress tests (`high_concurrency_adds_stay_unique_and_leave_no_stale_lock_file`, `sustained_add_bursts_never_skip_or_reuse_ids`; #38).

### Changed
- **`TaskStore::init_workspace` signature (#13):** Added an 8th parameter `force: bool`.
- **`CpmAnalysis` fields (#15, #17):** Added `has_cycle: bool` and `cycle_edges: Vec<(String, String)>`.
- **`AGENTS.md` (#14, #18):** Clarified that the interactive terminal check is a workflow harness rather than authentication (linking to the trust model) and fixed the Step 5 MCP tool example (`task_submit_review` / `note`).
- **CI and release workflows (#28):** Pinned GitHub Actions in `.github/workflows/ci.yml` and `.github/workflows/release.yml` to full commit SHAs and restricted CI `GITHUB_TOKEN` permissions to `contents: read`.

### Fixed
- **Windows startup stack overflow (#31):** Both `tk` and `tkmd` now run their CLI bodies on a thread with an 8 MiB stack, plus Windows path/hook/receipt fixes uncovered by the new `windows-latest` CI job.
- **All remaining stdout/stderr control-byte leaks (#20):** Sanitized `resume_command()` for space-containing session IDs and routed remaining title, owner, and actor prints (AON, `--cpm`, `--gantt`, `--mermaid`, `review`, `note`, `update`, `done_message`, `stats`, `fzf`, `hook`, `export`, `tree`, `cli_approval`) through `sanitize_text`.
- **Wide Unicode/CJK owner alignment in Gantt:** Added display-width helpers (`char_display_width`, `display_width`, `pad_vis`) so wide characters in owners do not shift columns.
- **`.obsidian/types.json` hardening on `tk init` (#27):** Rejects invalid JSON, non-object JSON, non-object `types` fields, and dangling symlinks (via `symlink_metadata`), locks read-merge-write, skips rewriting when unchanged, and writes via `rewrite_file_atomically`.
- **`tk dep --cpm --json` ANSI escape leak (#35):** `generate_cpm_summary_long` now emits plain text without `\x1b` escape codes, and `print_json_value` only colorizes JSON when `force_color` (`--color`) is explicitly passed.
- **CPM critical-path arrows for independent parallel tasks (#36):** Added `format_critical_path` (with DFS over all maximal directed paths) so `➔` only connects actual `blocked_by` edges, preserves branching/diamond edges, and separates independent parallel critical tasks with `, `.
- **`tk stats` Sign-Off Bottleneck wait time (#37):** Extracted `compute_stats_from_data` to separate active `pending-close` wait age from historical completed sign-off wait time in both Section 2 and Section 6.
- **FFI safety documentation (#29):** Added `// SAFETY:` comments documenting ABI and call-site invariants on all `unsafe` FFI blocks and call sites (`flock`, `kill`, `ioctl`).
- **Sanitization closes the gaps a PR review found in the #20 fix below.** Details, DoD text, and note/review/completion actors are now sanitized at write time too (previously only title/owner/`add_note`'s note were). `tk show`'s body print, and the shared `truncate_str`/`truncate_vis` table-cell renderers `tk ls`/`tk h`/the Gantt/AON/DSM views already route title/owner/actor through, now also sanitize at render time — closing the gap for a card written before this PR, or hand-edited outside `tk`, not only new writes.
- **The CPM cycle check no longer reports a valid schedule as circular.** The id-position heuristic copied from `--dsm` flagged *any* lower-id task depending on a later-id one, even with no path back. `has_cycle`/`cycle_edges` are now computed from Kahn's-algorithm reachability (a byproduct of the existing topological sort, not a second scan), which only fires on an actual cycle and runs in O(V+E) instead of O(n²).
- **CPM's tie-break queue is a `BTreeSet`, not a `VecDeque`.** A task that only became ready after an earlier pop could still land after an unrelated, higher-ID task that was already queued; popping the lowest ready ID every time makes the ordering match the tie-break rule, not just "deterministic but not ID-sorted in every case."
- **`tk init`'s atomic config rewrite now resolves a symlink before writing (so it updates the real target, not the symlink itself) and carries over the existing file's permissions** (so a hardened `chmod 600` config isn't widened back to the process umask's default).
- **`tk u`'s resume-command tokenizer now understands a backslash escape**, inside double quotes (an escaped `"`) and outside any quotes (an escaped space), instead of treating `\` as an ordinary character.
- **`tk set`'s title update refuses a title that sanitizes to empty**, matching `tk add`'s existing check, instead of silently storing a blank title and heading.
- **`tk ls`/`tk show` no longer pass a raw ESC/BEL byte in a title, owner, or note straight to the terminal (#20).** A task's title/owner/note is sanitized (control bytes stripped) wherever it is written — `tk a`, `tk c -o`, `tk set`, `tk note`, and MCP `task_add`/`task_claim` — so a card can no longer carry a live ANSI/OSC sequence (window-title rewrite, clipboard write, ...) for whoever reads it next.
- **`tk u` no longer breaks on a resume command that needs shell-style quoting (#21).** It tokenized the stored session string with `str::split_whitespace()`, so a quoted binary path or argument containing a space (the exact shape `AGENTS.md`'s and `docs/design.md`'s own examples use once more than one word is involved) failed with a misleading "No such file or directory". It now respects `'...'`/`"..."` grouping, without handing the string to a shell.
- **`tk init`'s config rewrite is now atomic (#22).** Rewriting an *existing* `.tkmd.toml`/global config used a plain `fs::write` (truncate then write), so a concurrent `tk ls` could read it mid-write and fail with "missing field `vault_path`" — reproduced at an ~8% hit rate under real concurrent writers. It now writes a temp file and renames it over the target, the same pattern first-time config creation and card writes already use.
- **`task_cpm` / `tk dep --cpm`'s `critical_path` order is now stable across repeated calls on unchanged data (#19).** Several mutually independent, equal-duration tasks were ordered by a fresh `HashMap`'s randomized iteration order on every call. Tied tasks now sort by task ID.
- **`tk dep --cpm`/`--json`/`--gantt`/`--aon`/`summary` and MCP `task_cpm` now flag the same cycle `tk dep --dsm` already detects (#15, #17).** A task depending on one `--dsm` would place in a later column previously produced a confident, "zero buffer" schedule with no hint anything was wrong. `CpmAnalysis` gained `has_cycle`/`cycle_edges`, and every human-readable view prepends the same `⚠️ Circular Deadlocks Detected` warning `--dsm` already shows.
- **An agent harness identified only by `KIRO_SESSION_ID` is now recognized as an agent (#24, narrow fix).** It fell through `detect_env_session_id`'s fixed list, so `[policy] allow_non_tty_yes = true` (meant for non-TTY *human* runners like Raycast) silently also let that harness bypass the human sign-off gate with `-y`, and `tk u` generated an unrunnable resume command for it. `KIRO_SESSION_ID` is added to the list. Whether a hardcoded, enumerated list is the right long-term mechanism is tracked on the issue, not changed here.
- **`tk d --help`'s `-a`/`--actor` line no longer says "(log context only)" (#16).** Passing an actor that doesn't match the task's owner hard-fails the command; the text now says so, matching `tk r --help`'s wording for the same flag.
- **`AGENTS.md`'s Step 5 MCP example now calls the MCP tool that actually exists (#14).** It documented `task_review({ ..., notes })`; the live tool is `task_submit_review({ ..., note })` (singular).

### Security
- **Dependency bumps (PR #25):** Updated `serde_json` `1.0.154` -> `1.0.157` (RUSTSEC-2026-0649, RUSTSEC-2026-0650, RUSTSEC-2026-0659) and `serde` `1.0.229` -> `1.0.230`.

## [0.5.0] - 2026-12-20

### Added
- **`[policy] stale_eval_days`** (default `7`, `0` disables; #11): `pending-close` cards whose review receipt (`receipt.submitted_at`) is at least `stale_eval_days` old are flagged with `[stale: Nd]` in `tk ls` and `tk r`, and show a stale-eval warning in `tk show`, `tk r`, and the `tk d` sign-off prompt.
- **`ships_to` landing target (`tk add --ships-to`, `tk set --ships-to`; #11)**: optional `ships_to` field on task cards recording where the change lands (a git ref like `origin/main`, or a PR/CR URL). Shown in `tk show`, `tk r`, `tk d` sign-off, and MCP `task_list` summaries. For git refs inside a git workspace, checks whether local `HEAD` is an ancestor (`HEAD merged` vs `local HEAD not in ref (unmerged or rebased)`) and prints the ref's latest commit. Updating `ships_to` (`--ships-to ""` clears it) does not invalidate a `pending-close` receipt.
- `TaskStore::add_task_with_ships_to`, `TaskStore::update_task_with_ships_to`, `receipt::receipt_age_days`, `receipt::stale_eval_days`, and `receipt::describe_ships_to`.

### Changed
- **`"Task not found"` names every board searched (#12)**: `TaskStore::find_task` lists the searched scopes and paths (`local (<path>)`, `global (<path>)`) and prints a scope-specific hint (`cd`, `-G`, or `-A`).
- `TaskFrontmatter` has a new public `ships_to: Option<String>` field and `Policy` has a new public `stale_eval_days: u64` field. Code constructing either struct with a literal must include the new field.

### Fixed
- **First run with parallel agents no longer fails with "missing field `vault_path`".** When several `tk` processes started at once with no user config, each wrote the default `~/.config/tkmd/config.toml` with a plain write, and another process could read it in between being emptied and written. The default is now written to a unique temporary file and published with a hard link, which never replaces an existing config (where links are unsupported, it is created with `create_new`, and readers wait briefly for an empty file to fill). A process that loses the race uses the config that won, not its own default. It made `concurrent_adds_get_unique_ids` fail now and then (3 of 60 runs before, 0 of 60 after).

## [0.4.0] - 2026-11-10

### Added
- **`[hooks] on_done`** (default: unset) runs a shell command after each card becomes `done`, including auto-accepts; `pending-close` never runs it. The command gets `TK_EVENT`, `TK_ID`, `TK_TITLE`, `TK_OWNER`, `TK_STATUS`, `TK_APPROVAL`, `TK_CARD` and `TK_BOARD`, plus the event as one JSON line on stdin, and runs in the board's root. It runs after the card is saved, even if writing the event log or unblocking dependants fails: a failure or a timeout (`hook_timeout_secs`, default 30, `0` = no limit) prints a warning and the card stays done. Background jobs the hook starts keep running after it exits. Hooks are read only from the user config (`~/.config/tkmd/config.toml`); a `[hooks]` table in a board's `.tkmd.toml` is dropped unread (even if malformed) and reported as ignored, so a shared board cannot make `tk d` run its command.

### Changed
- `AppConfig` has a new public `hooks: Hooks` field. Code that builds `AppConfig` with a struct literal must add `hooks: Hooks::default()`.
- Evals and hooks never wait on an output pipe that an escaped process (`setsid`) holds open: after the command finishes or is killed, tkmd stops waiting after 250 ms. On Windows, a timeout now ends the whole process tree (`taskkill /T`), not just the direct child.

### Fixed
- **A daily-note entry is detected by its link**, `[[tasks/<card>|`, not by the card's file name appearing anywhere in the note, so a mention in other text no longer stops the entry from being written.
- **`tk d` no longer claims a Daily Note entry it did not write.** It printed "logged to today's Daily Note!" on every sign-off, including CLI-mode boards, which keep no daily notes, and after a failed write. It now prints `logged to daily note <path>` only when the card is in the note.

## [0.3.0] - 2026-11-07

### Added
- **`tk eval --dry-run <ids>`** checks an eval without running it: shell syntax of the command and of any script it runs (`sh check.sh`), that programs, scripts and absolute `cd` targets exist (inside the named script too), and which files the first claim will pin. It writes no card, receipt or event and exits `1` when it finds a problem. The first claim pins the check, so this is the step before `tk c`.
- **`tk set <id> -d "<text>"`** replaces a card's details (the text between `# Title` and the first `## ` section), matching `tk add -d`. `-d ""` clears it. Like a DoD change, it sends a `pending-close` task back to `in-progress`.
- **`tk note <id> <text>` and MCP `task_note`** append one line to a card's execution log and log a `note` event. They never touch the spec, DoD, eval, owner or status, refuse done and archived cards, and cap notes at 2,000 characters. `tk d` lists notes added since the claim, so an agent can explain why its work differs from the spec without editing the spec. `tk h` shows `✎ note` events.
- **`[policy] assign_on_claim`** (default `false`): new tasks without `@owner` stay unassigned until the first `tk c` assigns them, and `tk ls` shows `—` for them. With the default, new tasks still belong to the configured owner.

### Changed
- `TaskStore::update_task` takes a final `new_details: Option<String>` argument.

## [0.2.3] - 2026-11-01

### Added
- `tk archive`, `tk prune`, `tk eval`, `tk c` and `tk r` accept several IDs (`tk archive 2 3`, or `tk archive 2,3`), matching `tk d`. Before this, `tk archive 2 3` failed with `unexpected argument '3'`.
- `TaskStore::archive_many`, `prune_many` and `sweep_orphan_locks`. `archive_tasks` and `prune_tasks` stay as single-ID wrappers.

### Fixed
- **`tk prune` reaches `tasks/archive/`**: `prune_many` now inspects `tasks/archive/` as well as active cards, so archived cards can be deleted from disk without touching `.events.jsonl`.
- **No more leftover `.tk-*.lock` files**: `CardLock` deletes its lock file on drop while it still holds `LOCK_EX`. Before, every card that was ever locked left an empty `.lock` file in `tasks/`.
- `acquire_exclusive` checks that the locked file is still the one at the lock path (device and inode). If another process deleted it in between, it retries, so two processes never hold locks on different files for the same card.
- `tk archive` and `tk prune` delete the card's lock file. They also sweep orphan `.tk-*.lock` files in both `tasks/` and `tasks/archive/` whose card is gone, which cleans up stores used by older versions.

### Changed
- `tk eval` with several IDs runs every eval and exits `1` if any of them fail.

## [0.2.2] - 2026-10-31

### Added
- `-y` / `--yes` on `tk d` and `tk auto` skips the `[y/N]` confirmation prompt at a terminal.
- `[policy].allow_non_tty_yes` (default `false`): lets non-terminal human runners (Raycast, Obsidian shell plugins) close or approve tasks with `-y` when no agent session environment variable is set.
- `Dockerfile` and `glama.json` for Glama MCP (#5, #6): runs `tkmd mcp --local` with `HOME=/tmp` so cards stay in `/workspace/tasks`.

### Fixed
- **Eval pins work without `git` (#4)**: `eval_inputs` hashes files in-process instead of calling `git hash-object`.
- **Eval pins cover sourced scripts (#3)**: `eval_inputs` scans pinned scripts for sourced or referenced workspace files (up to 32 files) and pins them too.

### Changed
- Split `src/store.rs` into `src/store/{mod,lock,config,eval,receipt,doctor,tests}.rs`.

## [0.2.1] - 2026-10-21

### Security
- **The check is pinned at claim** (suggested by prpatel05 on dev.to). The first claim records the eval command and a git blob hash of each repo file it names; re-claiming keeps the pin. If an agent changes the eval or its script before submitting, the receipt records what changed and `tk d` refuses until the human passes `--accept-changed-eval`. Previously this only warned.
- `tk auto` pins the eval's files too: a script changed after approval no longer auto-closes; the task waits for manual sign-off.
- A file the eval names that changes after submit now blocks approval even outside git, where there is no worktree snapshot.
- The pin includes each file's executable bit: making `./check.sh` executable after claim is a change (the blob hash alone covers contents only).
- Closing your own task directly after accepting a changed check records `interactive (accepted changed check)`, and the sign-off summary shows the change, as it already did for reviewed tasks.

### Changed
- `tk d` gains `--accept-changed-eval`; the sign-off summary shows exactly what changed (`check.sh changed`, ``eval `a` -> `b` ``).

## [0.2.0] - 2026-10-21

### Security
- **Card locks now hold**: `CardLock` kept only the raw fd and dropped the `File`, which closed the descriptor and released the `flock` immediately. The lock now lives until dropped. `eval`, submit, done, the unblock cascade and `tk dep` hold the card lock for the whole read, eval and write.
- **Sign-off no longer trusts the `--actor` name**: `tk done` defaulted `--actor` to `ken` and the engine compared that string with `default_owner`, so any caller could close a task by naming the owner. Approval now depends on how `tk done` runs: MCP and non-interactive callers can only submit for review, and interactive `tk done` shows the receipt and asks for confirmation.
- **Claim guard**: `tk c` refuses `pending-close`, `done` and `archived` tasks and tasks another owner has in progress, unless `--force` (logged as `claimed-forced`).

### Added
- **Review receipt**: `pending-close` records a git tree snapshot of the work (task cards excluded), the eval command and result, submitter and time. Approval fails if the output or eval changed since.
- **`[policy]` config**: `require_eval`.
- **Bulk sign-off**: `tk done 1 2 3` or `tk done --pending` shows one summary and asks once. Tasks that fail their checks are skipped and reported; the rest close.
- **Auto-accept (`tk auto <ids>`)**: approve a task's eval in advance; when the owner submits and that exact eval passes, the task closes as `approval: auto:eval` and unblocks dependents. Changing the eval revokes it, `tk auto <ids> --off` turns it off, and agents cannot grant it. You approve the check once instead of every outcome.
- **Eval timeout**: `[policy].eval_timeout_secs` (default 600, `0` = no limit). A timed-out eval fails, and every process it started is killed, so it cannot hold the card lock.
- **`tk doctor`**: checks every card against the event log and flags cards hand-edited to `done` or given an approval `tk auto` never granted (exit 1 on issues).
- **Trust model** in `docs/design.md`: what tkmd prevents, what it only detects, and how to isolate the store from untrusted agents.
- **MCP `task_get`**: fetch one full card (body, log, sessions, receipt).
- **Test suites**: `tests/concurrency.rs` races real `tk` processes (adds, claims, updates, submits, mixed workloads); `tests/scale.rs` (opt-in) times commands on 3,000 cards.
- Changing `eval` on a `pending-close` task moves it back to `in-progress`; the card records the eval at claim time so the sign-off prompt can show a changed check.

### Fixed
- From the Sourcery review of PR #1 (each covered by a test that failed first):
  - Archiving a done blocker made its dependents blocked again (a regression from the missing-blocker fix): blocker lookups now include the archive.
  - `tk archive 1` and `tk prune 1` matched nothing: the id filter now accepts `1`, `tk-1` and `tk-001`.
  - `tk d` approved whatever receipt the card held when it wrote, even one an agent re-submitted while the prompt was open. Approval is now bound to the receipt shown, and every decision is made on the card read under its lock.
  - A blocker added to a `pending-close` task did not stop its approval.
  - Files changed by the eval itself, or while it ran, were receipted: submit now snapshots before and after the eval.
  - A Definition of Done change after submit left the review valid; `eval: ""` passed `require_eval`.
  - `claim` could pass the blocker check while `tk dep` added a blocker: claims now take the graph lock.
  - A failing daily-note write returned before the unblock cascade, and cascade write errors were ignored. Both are now warnings that do not skip later work.
  - A global task closed through the local store did not unblock its global dependents: transitions now run in the store that owns the card.
  - Duplicate ids in `tk d 1 tk-001`, MCP `limit: 0` paging forever, and an unrecorded forced take-back from review.
  - MCP requests that are not objects, or have no `method`, get `-32600`.
  - When local and global stores configure different owners, only the first counted as human.
  - `tk doctor` also checks archived cards and flags `blocked` tasks whose blockers are all closed.
- From an independent Codex review (each reproduced first, then covered by a failing test):
  - Concurrent `tk dep` commands each validated against the same old graph and together committed a cycle; dependency edits now run under a store-wide lock.
  - A background child (`sleep 4 &`) kept the eval's output open past `eval_timeout_secs` and the eval then passed; the deadline now covers the whole process group and output collection, and captured output is capped at 1 MiB per stream.
  - A blocker whose card was deleted counted as done, so `tk c` failed open; missing blockers now block, with a message saying how to repair.
  - `tk r` printed "pending-close" when the task had auto-accepted into `done`.
  - A receipt made without git looked like any other; it now records why there is no snapshot, and warns when git is unavailable.
  - MCP ignored malformed JSON and answered unknown methods with an empty success; they now get `-32700` and `-32601` errors.
  - The CPM summary said "Ken Sign-Off"; it now says "Human sign-off".
- Single-task commands parsed every card in the store (about 0.9 s each at 20,000 cards, 2.9 s for `tk dep`). Id lookups now use the `tk-NNN-slug.md` file name and parse one card; `next_id`, blocker checks and the cycle check follow. Measured at 20,000 cards, release build, median of 5: `show` 876 to 15 ms, `claim` 930 to 14 ms, `dep` 2,880 to 25 ms. `ls` and `doctor` still read every card (about 0.9 s).
- Deleting or archiving the newest card let `tk add` reuse its id, so old references pointed at a new task; ids now also count archived cards and the event log.
- Racing `tk add` processes reused task ids; id allocation now runs under a store lock.
- An unparsable config was silently replaced by defaults (dropping `[policy]`); it is now an error naming the file.
- Task lookup matched parent directory names, took the first of several matches, and resolved `100` to `tk-1000`. Ids now match exactly; a name fragment must match one card, otherwise the error lists the candidates.
- Dependency cycles were accepted; `tk dep` now rejects them and shows the cycle.
- Blocked tasks could be submitted for review, and any agent could submit another agent's claimed work.
- The unblock cascade re-read every card for each dependent; it now takes one status snapshot.
- Unreadable cards vanished silently from listings; they are now named on stderr.

### Changed
- MCP `task_list` returns `{tasks, total, next_offset}`: compact summaries, 100 per page by default (82% smaller per card on 50 realistic cards: 8.4 KB vs 45.7 KB). Pass `detail: "full"` for complete cards, and `limit`/`offset` to page.
- Colour is off when stdout is not a terminal (agents get plain text); `NO_COLOR` still wins.
- Card lock files are hidden (`.tk-001-x.lock`). Do not mix this version with older `tk` binaries on one store: they lock different files.
- `tk r` records you as the submitter when run at a terminal, `agent` otherwise.
- `tk c`, `tk eval` and `tk d` default their owner/actor to `default_owner` instead of the literal `ken`; `$HOME`/`$USER` fallbacks no longer assume `/Users/ken`.
- The configured `default_owner` is treated as human everywhere: no invented `<owner> -c` resume command, human colour in listings.
- `tk r` reports "no eval ran" instead of "eval passed" for tasks without an eval; `tk add` no longer pads the owner name.
- An agent can no longer close a task as the human's proxy.
- Tasks in `pending-close` from before this release have no receipt: re-submit them with `tk r <id>` before approving.

## [0.1.2] - 2026-10-20

### Added
- **ANSI Colorized Help Output**: Vibrant CLI styling for `-h` and `--help` with bold green headers, bold cyan subcommands/flags, and cyan placeholders. Respects `NO_COLOR` spec.

### Fixed
- **Accurate Review Diversion Message**: `tk done` reports "Submitted for review" instead of "Completed" when an AI agent is intercepted by review guardrails to `pending-close`.

## [0.1.1] - 2026-10-19

### Fixed
- Updated visible `taskmd` strings to `TKMD` across telemetry outputs and Gantt chart headers.

## [0.1.0] - 2026-10-18

### Added
- **Markdown-Native Card Store**: Atomic task cards (`tasks/tk-XXX-*.md`) with YAML frontmatter and Markdown body.
- **Obsidian 1.14 Kanban Base**: Auto-generated `bases/tasks.base` with 5 views (Kanban, Pending Close, Personal Queue, Agent Queue, Completed Tasks) and safe `.obsidian/types.json` merging.
- **Append-Only Event Stream**: `tasks/.events.jsonl` logging every state transition, eval check, and agent session handoff.
- **Flow Telemetry (`tk st`)**:
  - Little's Law engine ($L = \lambda W$) calculating active WIP, cycle times, and implied system throughput.
  - Mean Time to Complete (MTTC / Lead Time) with Mean, P50, P90, and TPM90 (Trimmed Percentile Mean 90).
  - Queue wait time, execution duration, and sign-off wait duration.
  - Review yield and agent execution splits.
- **Dependency Management (`tk dep`)**:
  - Declaring dependencies via `tk dep <id> --needs <ids>` or inline `needs:`, `after:`, `dep:`.
  - Claim guardrail preventing work on blocked tasks until prerequisites finish.
  - Cascade unblocking automatically promoting downstream tasks to `ready` with macOS notifications.
  - ASCII DAG dependency tree rendering (`tk dep tree`).
- **Lifecycle Cleanup (`tk archive` & `tk prune`)**:
  - `tk archive` moves closed task cards to `tasks/archive/`.
  - `tk prune [-f]` purges finished cards from disk while preserving 100% of telemetry in `.events.jsonl`.
- **Property Editing (`tk set`)**:
  - CLI command `tk set` (alias `tk update`) to update title, priority, owner, due date, DoD, and eval shell command without opening an editor.
- **Automated Verification Gates (`tk eval`)**:
  - Configurable shell commands executed in the project workspace, logging exit status and output.
- **Agent Governance & Guardrails**:
  - AI agents calling `tk done` or MCP `complete_task` are automatically routed to `pending-close` for human sign-off.
- **Multi-Agent Session Resumption (`tk u`)**:
  - Session tracking across `agy`, `claude`, `codex`, `hermes`, `opencode`, `pi`, and `gemini`.
  - Auto-generated `## Agent Sessions` markdown table with copy-pasteable resume and continue commands.
- **Dual-Framing stdio MCP Server (`tk mcp`)**:
  - Auto-detects newline-delimited JSON and `Content-Length` header framing for universal AI assistant compatibility.
- **Cross-Platform Releases & Zero-Rust Installer**:
  - Automated GitHub Actions build matrix for macOS (arm64, x86_64), Linux (x86_64), and Windows (x86_64).
  - Single-command shell installer: `curl -fsSL .../install.sh | sh`.
