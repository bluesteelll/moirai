# The MCode layer: agents, hooks and the unit loop in MiniMax Code

- **Status:** set up on 2026-12-06 at the owner's request. This file is the MCode layer of the agent workflow; the
  Claude Code layer ([workflow.md](workflow.md), `.claude/agents/`, `.claude/settings.json`, `.claude/workflows/unit.js`)
  is unchanged and stays normative.
- **Sources:** AGENTS.md ("Git", "Data", "Agent work"); [workflow.md](workflow.md) §5, §6, §7, §8, §9, §10, §11, §13,
  §15; [PLAN.md](PLAN.md) §3.1; [authors.md](authors.md) §2-§3; `xtask/roles.toml`; the owner's rulings of 2026-12-06,
  R-200 to R-204 (`<ORCH>/RULINGS.md`).
- **Precedence.** Where this file and workflow.md or a role file disagree, workflow.md and the role file win, except
  where a ruling of 2026-12-06 says otherwise (R-201 on LSP and `rg`, R-202 on the places, R-204 on one unit per
  session).

## 1. What this layer is

Two harnesses run the same procedure:

| | Claude Code layer | MCode layer |
|---|---|---|
| Role contracts | `.claude/agents/<role>.md` (canonical) | user-level agents `moirai-<role>`, condensed ports that point back at the canonical file |
| Unit driver | the named workflow `unit` (`.claude/workflows/unit.js`, `embed.ps1`, a journal) | the orchestrator session, one `task` call per stage, reports on disk |
| Settings | `.claude/settings.json`, `settings.local.json` | `.minimax/hooks.json` (project hooks), the session's permission mode |
| Procedure | [workflow.md](workflow.md) | this file, the skill `.minimax/skills/moirai-unit/SKILL.md` |

The MCode layer adds:

- the eleven agents `moirai-architect`, `moirai-architecture-critic`, `moirai-developer`, `moirai-tester`,
  `moirai-verifier`, `moirai-code-reviewer`, `moirai-researcher`, `moirai-project-analyst`,
  `moirai-results-analyst`, `moirai-doc-writer`, `moirai-mechanic` (R-200);
- the project skill `moirai-unit`, which the orchestrator loads before a unit;
- the project hooks of §5;
- this file and the "MCode harness" section of AGENTS.md.

## 2. Places on this machine

| Place | Path |
|---|---|
| Main checkout (the orchestrator session) | `C:/projects/moirai` |
| `<ORCH>` | `C:/orch/moirai` (`RESUME.md`, `RULINGS.md`, `inventory.md`, `baseline.tsv`, `kit/`, `<unit>/`) |
| Role worktree | `C:/moirai-wt/<role>`, branch `m0/<role>` |
| Gate worktrees | `C:/moirai-wt/gate-a` (lane A), `C:/moirai-wt/gate-b` (lane B), `C:/moirai-wt/gate-c` (lane C), `C:/moirai-wt/gate-d` (lane D) |
| Lane target directories | `C:/moirai-target/laneA`, `C:/moirai-target/laneB`, `C:/moirai-target/laneC`, `C:/moirai-target/laneD` |

R-246 item 6 opened lane C (`C:/moirai-wt/gate-c`, `C:/moirai-target/laneC`) and R-248 item 2 opened lane D
(`C:/moirai-wt/gate-d`, `C:/moirai-target/laneD`).

`git config` of this clone: `moirai.worktree-root` = `C:/moirai-wt`, `moirai.target-root` = `C:/moirai-target`,
`moirai.build-jobs` = 8, `core.hooksPath` = `C:/projects/moirai/.githooks`, `moirai.private-guard` = `true`,
author identity `Celtokisa <bluesteelll@hotmail.com>` (R-202). The kit was extracted from workflow.md Appendix A by
`C:/orch/moirai/tools/extract-kit.py` and self-tested: 68 of 68 cases, kit hash
`c77173e4122f565b3a3070bc1642c79ed5f9bd35adfdd2c895857da95da3a493`.

## 3. Agents and model routing

| Stage | Agent | Model | Effort |
|---|---|---|---|
| cut (HEAVY) | `moirai-architect` | `minimax/MiniMax-M4` | xhigh |
| critique (HEAVY) | `moirai-architecture-critic` | `minimax/MiniMax-M4` | xhigh |
| implement, fix | `moirai-developer` | `minimax/MiniMax-M4` | high |
| gate | `moirai-mechanic` | `minimax/MiniMax-M3.1-Flash` | high |
| test (HEAVY) | `moirai-tester` | `minimax/MiniMax-M4` | xhigh |
| verify (STANDARD) | `moirai-verifier` | `minimax/MiniMax-M4` | xhigh |
| review, triage | `moirai-code-reviewer` | `minimax/MiniMax-M4` | xhigh |
| research | `moirai-researcher` | `minimax/MiniMax-M4` | high |
| analysis | `moirai-project-analyst` | `minimax/MiniMax-M4` | xhigh |
| results | `moirai-results-analyst` | `minimax/MiniMax-M4` | high |
| docs | `moirai-doc-writer` | `minimax/MiniMax-M3` | high |

This is workflow.md §9 (R-3, R-67) read in MCode's models: the mechanic and the doc writer on the cheaper tier, every
other role on the strongest, `xhigh` for the roles that judge or design and `high` for the others. The model and the
effort are passed on each `task` call, as `unit.js` passes them on each `agent()` call. The mechanic's escapes are
counted in `<ORCH>/mechanic-escapes.tsv` as §9 says.

## 4. How a unit runs here

Workflow.md §5 and §6 apply as written, with these differences:

- **No workflow script.** There is no Workflow tool, no `unit.js`, no `embed.ps1` and no `<ORCH>/embed/`. The
  orchestrator launches every stage itself with `task` (`agent_name` = the `moirai-*` agent, `model` and `effort`
  from §3), one brief per stage. The stage table of §6.1, the round limits, `finalGate`, the triage skip and the slim
  delta round are the orchestrator's to apply; the dry run by name has no counterpart.
- **The brief.** The arguments of §6.2 become the brief. Every prompt starts with the short header of §6.1, at most
  5,000 characters: unit, role, class and tier; the spec, `<SP>rulings.md` cited by id and this procedure; S1-S6 and
  the write map; one `Reading limit:` line naming the role file's section, the role's row and the `extras`; the
  directory and write rule with `unit.toml`, `expected-red.tsv`, `gates.md` and `extras.tsv` read-only; the
  scratch-worktree rule; branch, base, trunk, `lock` and `others`; the tier line; `Per-commit gates: <SP>gates.md`
  and every cargo call through `cargo.ps1`; `gateCmd`; the long-run, git and report lines.
- **Parallel arms.** The two arms of a verify round (the reviewer, and the gate followed by the tester) are two
  `task` calls started in one step, the reviewer first, as §6.1 says: parallel because the roles differ.
- **Resume.** A unit that stopped is resumed from the files: `RESUME.md`, the unit directory's reports and the kit's
  run directories. The journal of `run_<k>.txt` and `result_<k>.json`, and the relaunch rules of §6.4 that depend on
  it, have no counterpart; the resume note of §6.4 becomes the brief's first lines.
- **Parallel lanes** (R-204). The orchestrator runs as many units at once as the capacity allows: one unit per
  lane, lanes A to D (R-204 opened A and B, R-246 item 6 opened C, R-248 item 2 opened D), each with its own
  gate worktree and target directory. A unit's stages are subagents of this session; four lanes mean four units
  in flight, and their parallel arms (the reviewer, the gate and the tester) make up to eight at once. R-246
  item 6 also amends the one-open-unit-per-role rule: two R-SPEC-F units may be open at once, on different
  lanes and different branches. Two units of one lane take turns on that lane's kit lock, and two code units
  that may change a manifest do not run at once (workflow.md §4).
- **The gate command line.** The documented line is `cargo run --package xtask -- gate --branch m0/<role>`: it
  reaches the gate's own `lock` step on a branch whose root manifest changed, which `cargo xtask gate` cannot
  do, because the alias carries `--locked` (R-248 item 5 (b), R-252 item 2). `cargo xtask` keeps `--locked` for
  every other subcommand, and `Cargo.lock` still changes only in the gate worktree and only inside a gate run
  (`docs/m0/authors.md:115`). The Claude Code layer's `gateCmd` (`docs/m0/workflow.md:636`) is unchanged; the
  orchestrator passes this line to the kit after the merge (`answers.md` Q4). The kit refuses a `-CmdLine`
  holding `& | < > ^ % "` (`kit/start-gate.ps1:77`), so the orchestrator substitutes the branch for the
  `m0/<role>` placeholder before the line reaches the kit.
- **The per-unit branch form.** `--branch` also takes `m0/<role>-<unit>`: the gate settles the role from the
  role name followed by `-` and a non-empty unit name, exactly one candidate resolves, and none or several are
  refused with a text that names the branch and the roles it tried (`xtask/src/gate.rs`). The orchestrator
  substitutes the per-unit branch for the `m0/<role>` placeholder both in `-Detach` and in the command line, so
  two units of one role can be gated at once without giving up the gate's own `lock` step or the `branch_role`
  binding. A per-unit worktree is made with `cargo xtask worktree <role>-<unit> --as <role>`; that command bases
  the new branch on the `HEAD` of the invoking checkout unless `--base <rev>` is given, and it refuses a name
  outside lower-case letters, digits and `-`, which is narrower than the gate's any non-empty remainder. Form S3
  (`--role <role> --range <range>`, no `--branch`) stays available and unchanged.
- **Settings.** `.claude/settings.json` and `kit/local-settings.ps1` are Claude Code's and are not used here. The
  session's permission mode, the hooks of §5 and the never-list in AGENTS.md take their place. There is no one-hour
  prompt-cache setting.
- **Unchanged.** Tiers and classes (§5.1), the pre-launch (§5.2), the between-runs rules (§5.3), the merge (§5.4), the
  stop-list (§5.5), the audit (§5.6), the gate kit and its commands (§7), the resources (§10), the token economy
  (§11), crash and resume (§13).

## 5. Tools and hooks

- **rust-analyzer** through the `lsp` MCP bridge: `lsp__lsp_goto_definition`, `lsp__lsp_find_references`,
  `lsp__lsp_find_implementations`, `lsp__lsp_hover`, `lsp__lsp_call_hierarchy`, `lsp__lsp_document_symbols`,
  `lsp__lsp_workspace_symbols`, `lsp__lsp_diagnostics`, `lsp__lsp_rename`, `lsp__lsp_code_actions`,
  `lsp__lsp_signature_help`, `lsp__lsp_inlay_hints`. The component is installed in the pinned toolchain (1.98.1).
  An LSP query is a read: it is bound by the unit's reading limit, it is scoped to files the role may read, and a
  workspace-wide symbol or reference search is forbidden to a role with barred paths (R-201). R-102's ban on LSP
  binds the Claude Code layer.
- **Search.** `rg` is not installed on this machine; agents use the `grep` tool, scoped to allowed roots, and the
  git pathspec forms of the role files' "Reading limit".
- **Server hygiene.** The bridge starts one rust-analyzer per tree it is asked about, and each holds about 1.5 GB of
  commit charge: a unit agent's queries in its worktree start a server for that worktree, and a query on a crate
  directory starts another. The orchestrator stops every server a tree no longer needs
  (`lsp__lsp_stop_server`) before a kit start, because the pre-flight refuses below 4 GB of free commit charge
  (R-10).
- **The kit.** Unchanged: `C:/orch/moirai/kit`, Windows PowerShell 5.1, `start-gate.ps1`, `wait-gate.ps1`,
  `stop-gate.ps1`, `preflight.ps1`, `cargo.ps1`, `kit-hash.ps1`, `selftest.ps1`.
- **Other tools.** `web_search` and `web_fetch` for research; the `context7` MCP server for crate documentation
  by version.
- **Hooks** (`.minimax/hooks.json`, a project hook file; it runs from the next turn after it is switched on in
  Settings -> Hooks -> Project):
  - `SessionStart` runs `.minimax/session_context.py`, which prints the layer's pointer: this file, the skill, the
    places, the git rules and the LSP rule;
  - `PreToolUse` on `bash` runs `.minimax/guard_tool.py`: it refuses the never-list forms of AGENTS.md
    (`--force`, `-f`, `reset --hard`, `checkout --`, `restore`, `stash`, `clean`, `commit --amend`,
    `--no-verify`, `-c core.hooksPath=`, `merge --abort`, `branch -D`, `switch --discard-changes`, a forced
    `worktree remove`), any push other than `git push origin master`, and a kill by image name
    (`taskkill /IM`, `Stop-Process -Name`);
  - `PreToolUse` on `write` and `edit` runs the same script: it refuses a hand edit of `Cargo.lock` or
    `fuzz/Cargo.lock` and a write under `.claude/`.
  The hooks are a backstop: AGENTS.md is the rule, and a form the hook does not match (a full path to git, a
  different shell) is still forbidden.

## 6. Rulings of this layer

R-200 (two harnesses), R-201 (tools and models), R-202 (`<ORCH>` on this machine), R-203 (git autonomy) and R-204
(parallel lanes) are the owner's rulings of 2026-12-06; their texts are in `<ORCH>/RULINGS.md`.

## 7. What is not ported

- The Workflow tool's journal and relaunch (`run_<k>.txt`, `result_<k>.json`, `embed.ps1`, the dry run by name).
- Claude Code's permission rules and modes (`.claude/settings.json`, `settings.local.json`,
  `kit/local-settings.ps1`), the one-hour subagent prompt cache and the workflow permission prompt.
- Nothing else: the tiers, the stages, the kit, the reading limits, the separation of duties, the audit and the merge
  rules are those of workflow.md.
