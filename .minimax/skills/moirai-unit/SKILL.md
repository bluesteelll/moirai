---
name: moirai-unit
description: Runs one moirai unit end to end in MiniMax Code with the moirai-* agents - classify the tier, cut, critique, implement, gate, test or verify, review, triage, fix, delta re-verify, merge - under the gate kit and the rules of AGENTS.md and docs/m0/workflow.md. Use when the owner asks for a unit, a WP, a fix that spans more than a couple of files, or a campaign step in moirai.
---

# Moirai unit (MCode layer)

One unit = one reviewable portion of one WP by one author role, on the role branch `m0/<role>` in the role worktree
`C:/moirai-wt/<role>`, driven stage by stage by the orchestrator (this session) with the `moirai-*` agents. This
skill is the MCode port of `.claude/workflows/unit.js`; it binds to `AGENTS.md` and `docs/m0/workflow.md`, which
stay normative, and to `docs/m0/workflow-mcode.md`, which records what the MCode layer changes.

## Read first

- `AGENTS.md` - git, license, data, binding rules, "Agent work".
- `docs/m0/workflow.md` - §5.1 tiers and classes, §5.2 pre-launch, §5.3 between runs, §5.4 merge, §5.5 stop-list,
  §5.6 audit, §6.1 stages, §6.2 arguments, §7 the gate kit, §10 resources, §11 token economy.
- `docs/m0/PLAN.md` §3.1 (author roles, S1-S6), `docs/m0/authors.md` §2-§3 (WP by role, the write map),
  `xtask/roles.toml` (lane, deny_read).
- `C:/orch/moirai/RESUME.md` (the live checkpoint), `C:/orch/moirai/RULINGS.md` (owner rulings) and the unit's
  directory `C:/orch/moirai/<unit>/` (spec.md, unit.toml, gates.md, lock.md, extras.tsv, expected-red.tsv).

## Places on this machine

| Place | Path |
|---|---|
| Main checkout (the orchestrator session) | `C:/projects/moirai` |
| `<ORCH>` | `C:/orch/moirai` (kit in `C:/orch/moirai/kit`) |
| Role worktree | `C:/moirai-wt/<role>`, branch `m0/<role>` |
| Gate worktrees | `C:/moirai-wt/gate-a` (lane A), `C:/moirai-wt/gate-b` (lane B) |
| Lane target directories | `C:/moirai-target/laneA`, `C:/moirai-target/laneB` |

`git config moirai.worktree-root`, `moirai.target-root` and `moirai.build-jobs` are set for this clone.

## Agents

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

Each agent's contract points back at the canonical `.claude/agents/<role>.md`; when the two disagree, the canonical
file wins. Call them with `task` and pass `model` and `effort` from the table. `explore`, `worker` and
`verifier` are not used inside a unit.

## How a unit runs here

1. **Classify** the request (workflow.md §5.1): a unit at LIGHT, STANDARD or HEAVY, or a campaign. Name the author
   role, the WP, the lock set and the class.
2. **Pre-launch** (§5.2): write `C:/orch/moirai/<unit>/spec.md`, `unit.toml` (target_dir, gate_wt, jobs,
   test_threads, floor_gb) and its sha256, `gates.md`, `lock.md`, `extras.tsv`, `expected-red.tsv`,
   `baseline_unit.tsv`; make the role worktree with `cargo xtask worktree <role> --base master`.
3. **Launch the stages yourself** with `task`: this layer has no Workflow tool and no `unit.js`. The arguments of
   §6.2 become the brief. Every prompt starts with the short header of §6.1 (unit, role, class, tier, spec, rulings by
   id, S1-S6 and the write map, `Reading limit:`, the directory and write rule, the scratch-worktree rule, branch,
   base, trunk, lock, others, the tier line, per-commit gates, `gateCmd`, the long-run, git and report lines), at
   most 5,000 characters. `embed.ps1` and `<ORCH>/embed/` are not used.
4. **Stage order** (§6.1), per tier:
   - HEAVY: cut -> critique -> implement -> (mechanic's gate -> tester) || review -> triage -> fix -> delta
     re-verify, at most 3 verify rounds.
   - STANDARD: implement (its own short cut) -> mechanic's gate -> verifier -> fix -> delta re-verify, at most 2.
   - LIGHT: implement -> mechanic's gate || review -> fix -> delta re-verify, at most 2.
   - `finalGate` units, the triage skip and the slim delta round follow §6.1 as written.
   Parallel arms are two `task` calls in one step; the reviewer arm starts first.
5. **Between runs** (§5.3): read the verdicts, never the reports' bodies. A stage that returns nothing, a gate outcome
   other than PASS or FAIL, a `gate_fields` MISMATCH or a review whose head is not the gated head returns the unit
   to you.
6. **Merge** (§5.4), orchestrator only: a green `cargo xtask gate --branch m0/<role>` in the gate worktree with the
   current kit hash, `git merge --no-ff` into local `master`, the tree check, then `git push origin master`.

## The verdict contract

Every stage answers with its verdict on the first line, the report path, the HEAD sha it examined and a summary of at
most 8 lines. The full text lives in the report file under `C:/orch/moirai/<unit>/`; a verdict without its file
leaves the next stage reading nothing. Confirm each report path exists before you launch the next stage.

## Gates and the kit

- Per commit, the developer runs only its own crates through the kit wrapper:
  `powershell.exe -NoProfile -ExecutionPolicy Bypass -File C:/orch/moirai/kit/cargo.ps1 -UnitConfig <ORCH>/<unit>/unit.toml -UnitConfigSha256 <sha> -WorkDir <tree> [-TestTier pr] "<cargo arguments>"`.
- The full gate is the mechanic's, through `start-gate.ps1` with the unit config and `-Detach m0/<role>`, then
  `wait-gate.ps1` in bounded slices. A gate verdict counts only with the current kit hash (`kit-hash.ps1`); the
  tester or the verifier checks `DONE` and `summary.tsv` against the mechanic's fields.
- Tests are counted by name against the expected set; `running 0 tests` where tests are expected is red.
- Never a sleep loop in the shell, never a kill by image name (`taskkill /IM`, `Stop-Process -Name`); stop a run
  with `stop-gate.ps1`.

## Reading limits and LSP

- An LSP query is a read. This layer allows rust-analyzer (`lsp__lsp_*`) to unit agents, which R-102 forbids in the
  Claude Code layer; the reading limit still binds: scope every query to files the role may read, and never run a
  workspace-wide symbol or reference search when the role has barred paths.
- `rg` is not installed: search with the `grep` tool, scoped to allowed roots.
- One rust-analyzer per tree, about 1.5 GB of commit charge each: the orchestrator stops every server a tree no
  longer needs before a kit start, because the pre-flight refuses below 4 GB of free commit charge.
- A file an agent needs but may not read is a review finding in its report, never a read.

## Git

Commits only on the unit's role branch, with an explicit path list, subjects starting `WP-xx:`. Never `--force`,
`--no-verify`, `-c core.hooksPath=`, `checkout --`, `restore`, `reset --hard`, `stash`, `clean`,
`merge --abort` or `--amend`. Only the orchestrator merges into `master` and runs `git push origin master`.
Commit messages carry the owner's identity and no AI co-author trailer or marker. `.minimax/guard_tool.py` blocks
the forbidden forms as a backstop; `AGENTS.md` is the rule.

## Token economy

- Logs stay on disk: read verdict lines, `summary.tsv` and failure excerpts; never a whole log.
- Briefs and reports carry paths and section names, never pasted documents.
- Run as many lanes as the capacity allows: one unit per lane (A and B), each with its own gate worktree and
  target directory. Two units of one lane take turns on that lane's kit lock; never two code units that may change
  a manifest at once.
- Report to the owner with verdicts and paths (at most about 2k tokens).
