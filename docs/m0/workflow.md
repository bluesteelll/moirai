# The agent workflow: units, the orchestrator and the gate kit

- **Status:** set up on 2026-10-07 from the owner's brief and the plan the owner approved that day, and updated on
  2026-10-11 for R-5 to R-11, on 2026-10-12 for R-23 (the tiers, the stop-list, two units after a trial pair) and on
  2026-10-25 for LEAN-1 (R-149, R-150, R-178, R-179: the short header, the unit config, the lean stage rules); R-HARN
  (`docs/m0/**`, [authors.md](authors.md) §3), reviewed like any other `docs/m0/` file. The orchestrator reads this
  file. Every other agent reads only AGENTS.md "Agent work", its role file in `.claude/agents/` and its brief; an agent
  of a LIGHT or STANDARD unit may also read §5.1 (the tiers and their triggers), and the verifier also reads `tester.md`
  and `code-reviewer.md` for the checks it shares with them.
- **Sources:** AGENTS.md ("Git", "Data", "Agent work"); [PLAN.md](PLAN.md) §2.1 (target directories, test tiers),
  §2.5, §3.1 (author roles, S1–S6, "Mechanics"), §5 (commits and pushes); [authors.md](authors.md) §1–§3, §5;
  `xtask/roles.toml`; the module docs of `xtask/src/worktree.rs`, `gate.rs` and `authors.rs`;
  [nightly.md](nightly.md); [measurement-protocol.md](../spec/measurement-protocol.md) (`[MP]`) §2–§4, §7, §8;
  [60 §3.15] (profile L); [tools.md](tools.md) §9, §12, §13. The Claude Code facts are from its documentation as read
  on 2026-10-07 (code.claude.com/docs/en/: `settings`, `settings-reference`, `permissions`, `sub-agents`,
  `workflows`, `prompt-caching`, `agent-view`); a fact that moves with a release is checked again in §15.
- **Rulings:** R-1 to R-4 (§2) are the owner's answers of 2026-10-07. Later rulings are numbered on from R-5 in
  `<ORCH>/RULINGS.md`, and units cite them by number. §2 summarises R-5 to R-11, R-23, R-149, R-150, R-178 and
  R-179.

## 1. Terms and places

- **Unit**: one reviewable portion of one WP by one author role: at most about 10 commits and 15 files, in one
  subsystem. Its branch is the role's `m0/<role>` and its worktree `<WT_ROOT>/<role>`, both made by
  `cargo xtask worktree <role> --base master` (PLAN §3.1 "Mechanics"). One open unit per role; units run
  concurrently only for different roles. The word "lane" keeps its PLAN §2.1 meaning (the two shared target
  directories, A and B) and its product meaning (`lane/<name>` branches); the brief's "lane" is a unit here. One unit
  may also batch one role's LIGHT or STANDARD text fixes across that role's WPs when they carry no decision (§5.1
  "Batching"); each commit names its own WP.
- **Trunk**: local `master`. Only the orchestrator merges into it, and it pushes it after the merge (R-2).
- **Author role** (PLAN §3.1: R-HARN-I, R-MODEL, …) and **stage role** (`.claude/agents/`: architect,
  architecture-critic, developer, tester, verifier, code-reviewer, researcher, project-analyst, results-analyst,
  doc-writer, mechanic). Every agent of a unit is a stage role acting for the unit's author role, bound by that role's
  S1–S6 and write map (AGENTS.md "Agent work") and by its reading limit: the role files' section "Reading limit", the
  author role's row there and the header's extras (R-8, R-178, R-179).
- **Gate worktree**: a neutral, non-authoring worktree, detached, where only the full gate runs
  (`cargo xtask gate --branch m0/<role>`, PLAN §3.1 "The gate worktree"). There is one per PLAN lane, `gate-a` for
  the lane-A roles and `gate-b` for the lane-B roles of `xtask/roles.toml`, because the gate runs with the target
  directory of the branch's lane: units of different lanes then gate at once, and units of one lane take turns on the
  kit's lock of that worktree (they would wait on cargo's build lock of the shared target directory anyway). Since
  R-26 each slot has its own: slot A builds into `laneA` and gates in `gate-a`, slot B into `laneB` and `gate-b`, and
  a unit's `<ORCH>/<unit>/unit.toml` names its gate worktree and lane (§7 "The unit config").
- **Lock set**: the paths a unit may write. **Red-first**, **pin**: AGENTS.md "Agent work". **Mutation**: a deliberate
  bug that a named gate must catch. **Delta-scoped**: only what the last fix or sync changed.
- **Tier**: LIGHT, STANDARD or HEAVY, the depth of a unit's checks (§5.1), which sets its stages (§6.1).
- **Kit**: the PowerShell scripts in `<ORCH>/kit/` that run long gates detached under a budget (§7, Appendix A).
- **Orchestrator session**: an interactive Claude Code session in the main checkout, on `master`. It plans, launches
  each unit's workflow itself (§6.3), reads verdicts, rules, merges and pushes; it never does a stage's work. Its
  environment (the main checkout's `.claude/settings.local.json`, §8) serves its own builds; a unit agent's cargo
  calls take the target directory, the jobs and the test threads of the unit's `unit.toml` through the kit (§7;
  R-178 OQ-1).
- **Unit session** (superseded by R-8 and R-9): a session started in the role worktree up to the trial unit; a unit's
  agents now run inside the orchestrator session and `cd` into the role worktree (the unit header, §6.1).

| Place | Path | Made by |
|---|---|---|
| Main checkout (the orchestrator session, which launches every unit) | `D:/claude/moirai` | the owner's clone (R-1) |
| `<WT_ROOT>`, the worktree root | `D:/moirai-wt` | `git config moirai.worktree-root` (R-1) |
| Role worktree, one per open unit | `<WT_ROOT>/<role>`, branch `m0/<role>` | `cargo xtask worktree <role> --base master` |
| Gate worktrees | `<WT_ROOT>/gate-a`, `<WT_ROOT>/gate-b` | `git worktree add --detach`, once (§15 step 6) |
| Lane target directories | `D:/moirai-target/laneA`, `D:/moirai-target/laneB` | `git config moirai.target-root` (PLAN §2.1); a unit's `unit.toml` names its slot's lane (§5.2 step 6, §7; R-26) |
| `<ORCH>`, the orchestration state | `D:/orch/moirai` | §15 step 3 (R-1) |

## 2. The owner's rulings

The owner's answers of 2026-10-07, copied into `<ORCH>/RULINGS.md` word for word in §15 step 7, with the author
identity written out there:

- **R-1 Where units run.** The owner's Windows PC. `<ORCH>` = `D:/orch/moirai` (its own local git repository, never
  pushed to the public repository; a private backup repository is the owner's later call). The main checkout is
  expected at `D:/claude/moirai` (the default `xtask worktree` tests assume), worktrees at `D:/moirai-wt/<role>`
  (`git config moirai.worktree-root`), lane target directories at `D:/moirai-target/laneA|laneB`
  (`git config moirai.target-root`). The kit is PowerShell (Windows PowerShell 5.1 compatible).
- **R-2 Git.** Agents commit on their unit's role branch; only the orchestrator merges into local `master`, after a
  green `cargo xtask gate --branch m0/<role>` in the gate worktree, and then pushes `master` (`git push origin master`)
  automatically. This is a standing permission that replaces AGENTS.md's "Commit or push only when the owner asks"
  for this workflow. Never `--force`, `--no-verify`, hook bypass, `checkout --`, `restore`, `reset --hard`, `stash`,
  `clean`, `amend`. Author identity: the owner's (`Celtokisa`, the identity of the existing commits); never an AI
  co-author trailer or marker (the commit-msg hook and the gate enforce it).
- **R-3 Models.** Sonnet (`model: sonnet`) for mechanical stages only — a `mechanic` role that runs gates through the
  kit and summarises them, applies given patches, formats and rewraps, and does bookkeeping (RESUME rows); it never
  gives a verdict. Opus (`model: opus`) for every other role. The owner chose this against the brief's
  recommendation; the workflow doc records the brief's reason and that the mechanic's escapes are counted separately,
  so the choice can be revisited with data. R-67 (2026-10-14) adds the doc writer to Sonnet and sets each role's
  reasoning effort (§9).
- **R-4 Machine share.** Agents may use half of the cores and RAM while the owner works, never more than the existing
  daytime limits of profile L ([60 §3.15], restated in docs/m0/nightly.md's sources) and the disk guard ([MP §8],
  docs/spec/measurement-protocol.md); unit capacity is set by measuring one gate's peak on the PC.

Later rulings, in short (the full text is in `<ORCH>/RULINGS.md`; units cite them by number):

- **R-5 What the 1 GB covers** (2026-10-08, by the orchestrator on the owner's delegation; in force). The 1 GB of
  [60 §3.15] binds the nightly-tier jobs run beside the agents. `cargo xtask gate` and the per-commit gates are
  build-lane work within R-4's share, bounded by the lane's build lock, `CARGO_BUILD_JOBS` and the pre-flight's
  floors (§10).
- **R-6 The trial unit** (2026-10-08; for the trial only). The trial unit was `u00-f21-doclinks` (role `r-fl1b`,
  WP-63), with a doc gate in place of a unit test (§15 step 10).
- **R-7 Unit sessions through the app** (2026-10-08; superseded by R-8). A unit session started from the command
  line had no login of its own on the PC, so the orchestrator started unit sessions through the Claude app.
- **R-8 Units from the orchestrator session** (2026-10-08; amended by R-9). The orchestrator session launches each
  unit itself with the Workflow tool, from the embedded copy. There is no unit session and no CLI login. The tool
  rules of `xtask/roles.toml` are not applied; a unit agent's reading limit is its role file's section "Reading
  limit", the author role's row there and the header's extras (R-178, R-179). S1–S6 and the write map of authors.md
  §3 still bind what a unit writes. R-8 first ran units in the main checkout itself, with one shared target
  directory; R-9 moved them into the role worktree, R-26 gave each slot its lane, and the unit config now carries it
  (§7).
- **R-9 A unit works in its own folder** (2026-10-08; in force). `wt` is the role worktree made by
  `cargo xtask worktree <role> --base master`, so the main checkout stays on `master`. `kit/local-settings.ps1` is
  not run for the role worktree, and the settings `xtask worktree` writes there go unused (§5.2).
- **R-10 The commit charge and an environmental FAIL** (2026-10-08; in force). No full gate or other kit run starts
  while the free commit charge is below 4 GB, and the kit refuses such a start (§7, §10). A gate FAIL caused by the
  machine is re-run once on the same head; a second one is a STOP for the owner.
- **R-11 The kit counted lane A only** (2026-10-11; superseded by R-26, which counts lane B again for the second
  slot). `kit/caps.txt` holds the counted directories and the caps the orchestrator sets (§10).
- **R-23 The lean workflow** (2026-10-12; in force). The owner chose risk tiers and a stop-list. Every unit runs at
  a tier, LIGHT, STANDARD or HEAVY (§5.1, §6.1), as the lean design states it with the amendments of its adversarial
  check: the merge-verdict machinery and every kit script are HEAVY; normative text brought in line with code is not
  exempt; a PLAUSIBLE Critical or Important blocks `ok`; tests are counted by name in every tier; and lower-tier units
  are audited, every one for the first 8, then 1 in 2 (§5.6). The stop-list says what is not built yet (§5.5). Two
  units run at once after a trial pair (§4, §10). The matching change of AGENTS.md is the owner's commit.
- **R-149 A host fault, widened; the tester re-runs on a gate re-run** (2026-10-24; in force). A test binary that
  ends abnormally with no FAILED line while the commit charge is below the kit's floor is a host fault, like a rustc
  or cargo crash (R-142 ruling 4): it is re-run alone once, and a second fault of the same run is a STOP. A relaunch
  that changes only `gateRun` must re-run the tester too (ruling 2), so the token reaches the checkers' prompts (§6.4).
- **R-150 The lean process** (2026-10-24; the owner's answers and the orchestrator's Phase 0; in force). LEAN-1, one
  R-HARN-I unit with no other unit in flight, brings the short header with the environment in a kit config, one full
  gate at the final head for a markdown-only unit, the triage skipped when every red is expected by name, the
  product-only critique for map renames, `gateRun` in the tester's prompt, and the tier trial closed with the 1-in-2
  audit kept. Every reading limit in force stays, written once per role. Phase 0: rulings cited by id, one
  product-only check of a new spec with a scoped recheck only after an applied Important, owner questions at once,
  and short briefs from templates (§5.2).
- **R-178 The LEAN-1 brief** (2026-10-24; in force). One kit cargo wrapper carries the lane, the jobs and the test
  threads of every cargo call (OQ-1 (A)); `gateRun` reaches the tester's, verifier's, triage's and fix's prompts, not
  the review's (OQ-2 (b)); a unit's limit beyond its row goes into `extras` (OQ-3 (a)); class M stays HEAVY and only
  selects the product-only critique (OQ-4); the clean rule is a role-file rule (OQ-6 (a)); the mechanic returns a
  checked `rows`, and no unit agent uses LSP (OQ-7 (a)).
- **R-179 No reading limit retired** (2026-10-24; in force). Every limit in force stays (retiring one is the owner's
  call); unit-scoped limits stay unit-scoped, as `extras` seeds; R-74 ruling 5's pointer strip and the unit
  directory's lists are pre-launch duties (§5.2); one keyed limits file gives each limit its home.

R-12 (2026-10-11) settles the questions of one unit, and §7 "The kit hash" carries its rule for re-installing the
kit. Such unit rulings are not summarised here.

§9 applies R-3. §10 applies R-4, R-5, R-10 and R-26, and §7 and Appendix A apply R-10 to the kit. §1, §3 to §6,
§8, §12, §13 and §15 apply R-8 and R-9. §4, §5, §6, §10 and §11 apply R-23. §5, §6, §7 and the role files apply
R-149, R-150, R-178 and R-179. Chat with the owner may be in Russian;
every file in the repository and in `<ORCH>` is in English (AGENTS.md).

## 3. The orchestration state: `<ORCH>`

`<ORCH>` (`D:/orch/moirai`) lives outside the repository and outside every temporary directory: a temporary
scratchpad can be wiped while a campaign still needs its state. It is its own git repository, committed at every
rewrite of `RESUME.md`, and never pushed to the public repository (R-1). It holds:

| Path | What |
|---|---|
| `RESUME.md` | the state the orchestrator restarts from (skeleton below) |
| `RULINGS.md` | R-1 to R-4 (§2) and the orchestrator's numbered rulings from R-5 |
| `inventory.md` | the machine, the tools, the existing worktrees and branches, the kit hash and its self-test, the measured capacity and budgets (§15) |
| `baseline.tsv` | the test IDs (`<package>\|<source>\|<test>`, §7) and statuses of the whole workspace at tier `pr` on `master` (§15 step 8), refreshed per package at each merge (§5.4 step 6); no unit agent reads it (§5.2 step 6) |
| `mechanic-escapes.tsv` | the mechanic's escapes (§9) |
| `embed/<unit>.src.js`, `embed/<unit>.js`, `embed/args_<unit>.json` | the copy of `unit.js` taken at the unit's first launch, the embedded copy made from it, and the arguments of every launch (§6.3, §6.4) |
| `<unit>/` | `spec.md` (or `brief.md`), `baseline_unit.tsv`, `unit.toml`, `gates.md`, `extras.tsv`, `lock.md`, `expected-red.tsv` and `rulings.md` (written by the orchestrator at the pre-launch and read-only to unit agents, §5.2), `run_<k>.txt` and `result_<k>.json` (written by the orchestrator, §6.3), `cut.md`, `critique.md`, `impl.md`, `gate_r<n>/` (a kit run directory) and `gate_r<n>.md`, `expected_r<n>.tsv`, `tests_r<n>-<m>/` (the tester's or the verifier's kit runs), `test_r<n>.md`, `verify_r<n>.md`, `final_r<n>.md` (a finalGate round's final check, §6.1), `failed_r<n>.tsv` (the tester's FAILED gate ids), `review_r<n>.md`, `triage_r<n>.md`, `fix_r<n>.md`, `pack.md`, `audit_test.md` and `audit_review.md` (the audit of a LIGHT or STANDARD unit, §5.6), `run<k>/` (the round files of an earlier launch), `wt-<stage>/` (scratch worktrees), `kit-<commit>/` (the scratch kits of a unit that changes Appendix A, §7) |
| `arms.tsv` | one row per finding of a tiered unit's checkers and of its audit (§5.6) |
| `kit/` | the scripts of Appendix A (`cargo.ps1`, the unit agents' cargo wrapper, among them), `budgets.txt`, `caps.txt`, `unit-allow.txt`, `guard.exe`, `locks/`, `selftest-runs/` |

Its `.gitignore` holds `/*/wt-*/`, `/*/kit-*/`, `log.txt`, `/kit/locks/`, `/kit/selftest-runs/` and `/kit/guard.exe`.

`RESUME.md` skeleton:

```markdown
# RESUME

Trunk: master @ <sha> (pushed: yes|no). Updated <UTC time>.
Capacity: <n> units; build jobs <n> per lane; budgets gate <min>, tests <min>; kit <hash>.

## Units

| unit | role | WP | tier | branch | worktree | base | stage | session | run id | script | lock set |
|---|---|---|---|---|---|---|---|---|---|---|---|

## Running gates

| PID | unit | run dir | budget (min) | started |
|---|---|---|---|---|

## Next, in order

1. …

## Waiting on the owner

- …
```

## 4. Units, worktrees and the trunk

- **One worktree per unit**, the role worktree. `xtask worktree` still writes the role's `deny_read` rules, the lane's
  target directory and `CARGO_BUILD_JOBS` into its settings (`xtask/src/worktree.rs`), but no session starts there,
  so they are unused: unit agents take the orchestrator session's rules, and their cargo environment from the unit
  config through the kit (§7, §8, R-8, R-9). Two agents
  never build or edit in one checkout at once:
  inside a unit the stages run one after another in the role worktree, and the tester and the reviewer, which run in
  parallel, only read it.
- **Scratch worktrees** for red-firsts on the parent and for mutations: `git worktree add --detach
  <ORCH>/<unit>/wt-<stage> <sha>`, removed with `git worktree remove` when done. They build only through the kit
  (`cargo.ps1`, §7) into the unit's lane, never into a private target directory (the disk headroom is the binding
  resource, [MP §8]); cargo's build lock serialises them with the lane's other builds. A package a scratch tree built
  is cleaned before the lane's next counted run or gate (R-122 ruling 4, R-168 ruling 2: the role files' clean rule).
- **Lock sets.** A file outside the unit's lock set, or in another open unit's set, is a STOP. The lock set lies
  inside what the author role may write (authors.md §3); two open units never share a path.
- **Concurrency**: at most the capacity (§10), one open unit per role. Under R-23, two units run at once after a
  trial pair: the trial is a docs or spec unit beside another unit, and two code units follow only if RAM and D: hold
  (the pre-flight's floors, `peak.txt`). Since R-26 each slot has its own lane and gate worktree, named in its
  units' `unit.toml`; two units of one slot would take turns on the kit's lock (a busy start is exit 6: the mechanic
  waits on the named run and starts again). A `LOCKFILE` outcome of one unit leaves its gate worktree's lockfiles
  changed, and the next start there exits 2 ("lockfiles differ") until that unit's lockfile commit lands: the orchestrator takes the lockfile steps below first, and two
  code units that may change a manifest do not run at once.
- **Disk.** Every gate start checks the disk headroom first (the kit's pre-flight, §10): the volume's available space
  less the growth the counted directories of `kit/caps.txt` may still take up to their caps, as the guard counts it for
  the nightly runner ([MP §8.1]); below the floor, nothing starts. The lane target directories are shared and never
  deleted by a unit. Deleting an old probe or scratch target directory (tools.md §12 item 9) is the orchestrator's or
  the owner's call: never a directory a live process uses or one written in the last two hours unless the owner names
  it, and every deletion is logged in `inventory.md`.
- **Lockfile changes.** `Cargo.lock` and `fuzz/Cargo.lock` change only in the gate worktree (PLAN §3.1; authors.md
  §3), and every per-commit gate runs `--locked`. A unit that changes a manifest so that the lockfile must change:
  1. the developer commits the manifest change and STOPs with the reason `lockfile` (its `--locked` gates cannot run);
  2. the orchestrator runs the full gate once itself, through the kit with the unit's config, which names its gate
     worktree and lane (`start-gate.ps1 -UnitConfig <ORCH>/<unit>/unit.toml -UnitConfigSha256 <unitTomlSha> -RunDir
     <ORCH>/<unit>/lock_<k> -Unit <unit> -RunId <unit>-lock<k> -Kind gate -Detach m0/<role> -CmdLine "cargo xtask
     gate --branch m0/<role>"`):
     its DONE says `lockfile=updated` (the `lock` step resolved the branch's manifests and the build steps ran on the
     result). A unit whose mechanic reported `LOCKFILE` on its own joins here with that run;
  3. the orchestrator relaunches with the resume note `Copy Cargo.lock (and fuzz/Cargo.lock when DONE's changes
     list it) from <the unit's gate_wt> into <wt> byte for byte, commit it as WP-xx: Record the lockfile the gate resolved for
     <change>, then continue cut.md`;
  4. at the next gate start the kit finds the gate worktree's lockfiles equal to the branch's, stages them and
     switches on (`start-gate.ps1 -Detach`).
  A gate-worktree lockfile that no open unit takes blocks every later start there (exit 2, "lockfiles differ"): STOP
  and ask the owner, since the never-list rules out discarding it.

## 5. The orchestrator's loop

### 5.1 Classify each owner request

- **Unit**: one reviewable portion of one WP (§1), run at the tier its spec states (below). A small change is still a
  unit, because every merge into `master` passes the gate (PLAN §3.1); LIGHT replaces the earlier "direct" class (a
  developer, a gate run and a tester through the Agent tool), which was never used.
- **Campaign** (larger): a design workflow first (researcher, architect, architecture-critic; at most two rounds,
  the second delta-only), then a STOP for the owner's value calls, then the plan cut into rungs, one unit each. An
  agent that must read a crate's sources acts for an author role that S1–S6 let read them; its brief states any
  reading limit the separation rules need (R-8).
- Before any launch: no agreed measurement or nightly window falls inside the expected run (§10, §14).

**Tiers** (R-23). A unit is HEAVY when any trigger H1–H6 holds, LIGHT when L1–L3 all hold, and STANDARD otherwise.
The tier sets the unit's stages (§6.1).

| # | HEAVY trigger | It holds when |
|---|---|---|
| H1 | Product behaviour | The lock set holds non-test source of a product crate and the goal asks for more than comments or doc comments: the "product" kind of PLAN §2.2, today `crates/moirai-{vfs,os,diff,files}/src/**` and from M1 every product crate. Also such a crate's `Cargo.toml` or `build.rs`, the workspace `[profile]`, `.cargo/config.toml` and `rust-toolchain.toml`. A rustfmt-only change under an unchanged fmt configuration, with no token changed, is not H1. |
| H2 | Crash-safety evidence | The lock set holds `crates/moirai-vfs-sim/**` (fault model, crash enumerator) or `crates/moirai-toylog/**` (toy protocol, seeded bugs, E4), and the change is beyond comments; from M1 also the GT1, GT3 and GT4 drivers. |
| H3 | Bytes and ids | Any edit to codec, canonical-form, id or hash code in any crate, refactors included: the format oracle's codecs, the model's `canon`, commit ids and DAG, the fold and uid tables. Any byte example, hex dump or layout table under `docs/spec/format/**` or `fixtures/**`. |
| H4 | Rule change | The goal adds, removes or changes what a rule requires: normative text in `docs/spec/**`, a row under `docs/spec/rules/**`, or the model's or the oracle's code for such a change. Text brought in line with code is not exempt, and marking a row or a reason "signed" is H4. Not H4: tests or fixtures for an unchanged rule, and text that adds no case and narrows or widens no requirement, such as a missing cross-reference. |
| H5 | Open decision | The spec leaves a choice to the unit ("the cut decides", options); the unit is the first to apply a ruling on how the format, the merge or the model behaves; the spec says that text and code disagree (which one is right is a decision); or the spec states a decision that it does not quote from an owner ruling or from merged text. |
| H6 | The merge gate | The unit changes how a merge verdict is reached: `cargo xtask gate`'s steps and lints; `xtask/roles.toml`; `unit.js`'s control flow and schemas (`green`, `broken`, the loop, the round limit, `S`, `GATE`, the stage table); every Appendix A script; `.githooks/**`; `.cargo/mutants.toml` and the GT16 or nightly gate configuration; `rustfmt.toml` and the clippy configuration; an exit criterion's acceptance harness; and the by-name, VACUOUS and zero-test rules wherever they are stated, in the kit, in `unit.js`'s prompts or in the role files of the tester, the verifier and the mechanic. Other changes to the workflow's prompts and role files are not H6. |

- **LIGHT**, when all three hold:
  - **L1.** No trigger holds.
  - **L2. No behaviour changes.** Allowed: comments and rustdoc; `docs/m0/` prose outside Appendix A and outside the
    procedure of §5 and §6; spec text that changes no requirement (typos, links, cross-references, by H4); a
    rustfmt-only reformat (H1); bookkeeping. Not LIGHT: rules or spec text "equal to the code" (H4, H5), and evidence
    reports, such as an arbiter's report or measurement aggregates, which are STANDARD at least.
  - **L3.** No test is added, removed or renamed, and no gate is new or changed: a per-commit gate, a kit script, an
    `xtask` step, the fmt or clippy configuration, `.githooks` or a GT configuration.
- **STANDARD** is the rest: code with no trigger. For example the test-only crates where no trigger holds (the model
  outside H3–H5, the oracle outside H3, `moirai-lqbench`, `moirai-replay`, `moirai-tsoracle`, the probes, the harness
  stub and `moirai-tokcount`), `xtask` outside H6, fuzz targets and fixture generators, and the workflow's prompts and
  role files where H6 does not hold.
- **Rules.**
  - The spec states the tier on a `Tier:` line with the six answers, "H1: no" … "H6: yes: <why>", and below HEAVY
    either "L1–L3 hold" or "code, no trigger"; and beside it the class on a `Class:` line with one line of why (below).
  - When in doubt, the higher tier, and the higher class.
  - A unit whose arguments name no tier was launched before the tiers and is HEAVY; its relaunches keep its embedded
    script (§6.3), and the role files say so.
  - **Escalation.** An agent below HEAVY that meets a trigger, or a LIGHT developer whose change needs new behaviour
    or a test, STOPs with the reason `escalate: <trigger>`; the LIGHT reviewer reports it as a Critical CONFIRMED. The
    orchestrator records the trigger in `spec.md` and relaunches the unit at the higher tier (§6.4). The HEAVY cut
    takes over the existing commits and the developer's own `cut.md`.
  - **The pre-launch check**, in every tier (§5.2 step 1): the spec marks each per-commit gate "expected red on
    master" (a red-first gate) or "must pass on master"; the orchestrator runs each once on `master`, checks it against
    its mark, and cites a file:line for every claim the spec makes about the tree. Below HEAVY this takes over the
    cut's catch of a gate that cannot pass.
  - **Batching.** LIGHT or STANDARD items of one role that carry no decision may share one unit across that role's
    WPs; each commit names its own WP (§1).

**Classes** (R-150 ruling 0; R-178 OQ-4; R-190 ruling 3). The spec or brief names the class with one line of why;
when in doubt, the higher class. The Tier column is the class's tier, the higher one when in doubt.

| Class | What it is | Tier |
|---|---|---|
| M | Mechanical by map. Every changed token is a row of a checked map. No behaviour changes. Every derived value that changes is listed, or none changes; the bytes are already fixed by merged text and a ruling | HEAVY, with the product-only critique (R-178 OQ-4) |
| MD | Mechanical, with derived values the map does not fix: a rename that changes a hash, an id, an order or a golden computed from the renamed strings | HEAVY |
| R | An evidence or review report: Markdown that judges other text, with no normative change | STANDARD |
| N | Normative spec text with no open decision: a rule text whose content rulings settle | HEAVY (H4) |
| D | A format or design decision: the text fixes bytes, layout or a merge rule | HEAVY |
| B | Code with behaviour: the model, the oracle, `xtask`, the toy log or product code whose behaviour changes | HEAVY |
| V | Byte or fixture values: hex fixtures and digests recomputed under new values | HEAVY |
| L | A LIGHT text fix: no behaviour changes and no test is added, removed or renamed (L-1's "Unchanged" line; L-10) | LIGHT |

- **Class M's admission:** a map rename of the u44/u45/u47 profile, with no expected-red set and no census hit;
  anything else is MD. A class M unit stays HEAVY: `class` `M` selects only the product-only critique (§6.1), and the
  script refuses class M below HEAVY.
- `finalGate` (one full gate, at the final head) needs class R, N, D or L and the condition of §5.2; the script
  refuses it with any other class (§6.2).

### 5.2 Launch a unit

1. **Spec.** Write `<ORCH>/<unit>/spec.md`: the WP and its author role (authors.md §2), the tier with its six answers
   and the class (§5.1), the goal, the acceptance gates, each per-commit gate marked "expected red on master" or "must
   pass on master", what is out of scope, the RULINGS it rests on, the lock set. Units are named `u<nn>-<slug>`. Then
   the **pre-launch check** (§5.1): run each per-commit gate once on `master` and check it against its mark, and cite a
   file:line for every claim the spec makes about the tree; a gate that cannot pass on any tree is fixed in the spec
   before the launch. As R-150 ruling 1 practises it (L-10 to L-17):
   - specs and briefs come from the template, within its caps (L-12); a class B unit gets a short brief only when its
     cut decides nothing (I-8), else a spec;
   - rulings are cited by id, not by line (L-18), and every citation an agent needs lies inside its reading list
     (R-179 ruling 3; the pre-launch duties below);
   - one product-only check of a new spec, folded by the orchestrator, with a scoped recheck only after an applied
     Important (L-13; L-14 with I-5); an apply is made only by an agent bound by the unit's author role (I-21);
   - owner questions go out at once (L-16), no unit launches with an open decision (m-7), and the budgets of L-17
     apply;
   - the spec's dry-run table (I-6) has, for each must-pass gate, a failing row and a kill for its predicted reason, a
     seeded trunk sync, and the counts by tool; a coupled unit's census comes from the owning role's analyst, as the
     bare fact of a coupling (R-74 ruling 5).
2. **Lock set.** Estimate it from the spec, inside the role's write map and disjoint from every open unit's set
   (`RESUME.md`). The cut STOPs if its touch set leaves it; the orchestrator rules and relaunches. The args' `lock` and
   `others` hold repository paths only, one line each; their named sections (a WP's lines, a parked unit's note) go to
   `<ORCH>/<unit>/lock.md` (I-5), so that the header stays within its 5,000 characters.
3. **Room.** The open units are fewer than the capacity, the role has no open unit, and the last `RESUME.md` row of
   the role is closed.
4. **Worktree.** In the main checkout (on `master`, clean): `cargo xtask worktree <role> --base master`. The command
   refuses an existing worktree directory and reuses an existing `m0/<role>` branch, ignoring `--base`; so an existing
   worktree, or a branch that is not merged into `master` (`git merge-base --is-ancestor m0/<role> master` fails), is
   open work of an earlier session: STOP and ask. A merged leftover branch is deleted first (`git branch --delete
   m0/<role>`). The `settings.local.json` the command writes into the worktree goes unused (R-9, §4).
5. **No local settings** (R-8, R-9): `kit/local-settings.ps1` is not run for the role worktree; unit agents run under
   the main checkout's settings (§8). Until R-8 this step ran it for the role worktree, to add the additional
   directories, the allow rules and the role's `deny_read` rules there.
6. **The unit's files, its arguments and its baseline** (R-184). The orchestrator writes, read-only to unit agents:
   - `<ORCH>/<unit>/unit.toml`, the kit config (§7 "The unit config"): `target_dir` and `gate_wt` of the slot, `jobs`,
     `test_threads` and `floor_gb`;
   - `<ORCH>/<unit>/gates.md`, the per-commit gates, lane-free (no target directory, jobs or floor: `unit.toml` holds
     them), under its legend line "CLEAN is the role files' clean rule (U8); HOST FAULTS are the role files'
     host-fault rule (R3); a cargo call runs through K2, which holds the lane." (R-186 ruling 7);
   - `<ORCH>/<unit>/extras.tsv`, the unit's limits beyond its row: the rows of the limits' seeds file that the role's
     last unit and the unit's scope give it, verbatim under the header row, narrowed only with a reason in their
     `narrowing` cell (R-178 OQ-3 (a); R-179; R-186 rulings 4 and 5), or no file and `extras` `none`;
   - `<ORCH>/<unit>/expected-red.tsv` for a named expected-red set: one id per line in the gate ids' form
     `<binary>|<source>|<test>`, sorted bytewise, no header (R-184 ruling 6);
   - `<ORCH>/<unit>/lock.md` (step 2) and `<ORCH>/<unit>/rulings.md`: a copy of `RULINGS.md` frozen at the launch, for
     an S2-limited unit with the strip of the pre-launch duties below; a relaunch that cites a newer ruling appends it
     there first, with the same strip (§5.3).

   Then `<ORCH>/embed/args_<unit>.json` (§6.2): `base` = `git rev-parse master`, `tier` and `class` = the spec's,
   `gates` = the path of `gates.md`, `extras` = `none` or `<ORCH>/<unit>/extras.tsv: <ids>`, `gateCmd`, `unitTomlSha`
   = the sha256 of `unit.toml`, `expectedRed` and `expectedRedSha` (or `""`), `finalGate` (below), `dryRun` = `false`,
   `resumeNote` = `""`, `gateRun` = `""`, `deltaLogic` = `true`, `deltaRound` = `1`. Old-form args (with `gateWt` or
   `diskFloorGb`) are converted by the orchestrator's conversion tool, which `--check` verifies field by field.
   Write `<ORCH>/<unit>/baseline_unit.tsv`: the first line of `baseline.tsv`, then its rows whose package is one of the
   unit's (the `-p` values of `<SP>gates.md`), for example `grep -E '^(xtask|moirai-vfs)[|]' <ORCH>/baseline.tsv`. A
   role writes and reads its own packages; should a `deny_read` module pattern of the role (`xtask/roles.toml`) name
   one of them, its rows whose test path lies in that module are dropped too, as the gate's filter drops them
   (`xtask/src/cargo.rs`). The tester or the verifier builds its expected set from this file; `baseline.tsv` itself
   holds every crate's test names, which S2 withholds from most roles, and the role files' "Reading limit" limits every
   unit agent's reads under `<ORCH>` to its unit's directory and `kit/`, with the rulings in its own `<SP>rulings.md`.
7. **Embedded copy.** Copy the main checkout's `.claude/workflows/unit.js` (on `master`) to
   `<ORCH>/embed/<unit>.src.js`, then `powershell.exe -NoProfile -ExecutionPolicy Bypass -File <ORCH>/kit/embed.ps1
   -Script <ORCH>/embed/<unit>.src.js -ArgsFile <ORCH>/embed/args_<unit>.json -Out <ORCH>/embed/<unit>.js`.
8. **Dry run** in the orchestrator session: `Workflow({ name: "unit", args: <the args with dryRun true> })` must
   return `{ ok: true, args, stages, maxRounds, gatePlan, hdrChars }` with no agent started; `stages` must equal
   §6.1's list for the tier, `gatePlan` must be `every round`, or `final head` for a `finalGate` unit, and `hdrChars`
   is at most 5,000 (the script refuses a longer header); it checks the script, the arguments and the tier. After a merge that changed `.claude/workflows/`, run
   `/reload-skills` first, so that the session runs the merged script (Claude Code workflows documentation).
9. **Launch** (§6.3): `Workflow({ scriptPath: "<ORCH>/embed/<unit>.js" })` from this session. `<ORCH>/<unit>/run_1.txt`
   records the run id it returns and the sha256 of `<SP>gates.md` and `<SP>extras.tsv` (R-186 ruling 2); before the
   result is ruled the orchestrator re-checks both with R-162's fsck, and a mismatch is a STOP: the file is restored
   and the unit relaunched.
10. **Record.** A `RESUME.md` row: unit, role, WP, tier, branch, worktree, base, stage `launched`, the session (this
    orchestrator session, §6.4), the run id (`run_1.txt`), the script `<ORCH>/embed/<unit>.js`, the lock set. Commit
    `<ORCH>`.

**The pre-launch duties** (R-74 ruling 5; R-135 ruling 2 (c); R-179 ruling 3; R-180 ruling 1). An S2-limited unit is
one whose row or `extras` bars the model, the oracle or the toy log's bug module (R-74 ruling 5's S2 units). The
orchestrator, at each pre-launch:

- for S2-limited units, strips every file:line pointer into a path that the unit's row or `extras` bars from
  agent-facing text; it is replaced by the test id and "(R-74's census)";
- for S2-limited units, keeps in a unit directory only the may-hold list (its spec, tools, logs and `pre/`; copies and
  excerpts of plans, rulings and reviews with every model, oracle and bug-module description removed; `rulings.md`;
  `gate-ids.tsv` where the role's gate shows those names; a map extract without row A6);
- for S2-limited units, keeps in it nothing of the never-holds list (scope reports or checks that describe model or
  oracle code; `klotho-2026-10-13/k0-stdmd.md`; another role's R-MODEL, R-ORA or R-TOY cut, analyst report or census
  report; another unit's tester counts by file);
- leaves an R-MODEL, R-ORA or R-TOY unit its own pointers, cut and census; gives an R-ORA unit's directory oracle
  material and never model material, and an R-MODEL unit's in a landing with an oracle unit the model census and never
  oracle material (R-70 m-5);
- puts every citation an agent needs inside its reading list: in an `X/` excerpt, restated with its repository or
  ruling source, or marked "(orchestrator's record)".

**`finalGate` may be true only when** no test reads the changed text, which the owning roles' analyst establishes at
the base (R-150 ruling 0; R-178 I-7):
- every lock-set path ends `.md` and lies outside `crates/`, `xtask/` and `fixtures/`;
- a names-only grep for each file name and for each new file's directory, with counts over the barred paths, is 0;
- a poison run in a scratch tree, each lock-set file in turn deleted, emptied and filled with garbage, with each
  package cleaned in the run's lane and its `Compiling <pkg> (<tree>)` line checked, or the run in its own target
  directory, changes no id by name, and the gate's doc rows, counted by status, are unchanged;
- two positive controls each change their id, counted by name: `docs/spec/lq/std.md`
  (`lq::tests::bind::the_catalog_texts_are_the_chapters_blocks`) and `docs/m0/authors.md`
  (`authors::tests::reads_the_repository_ledger`).

### 5.3 Between runs

- The workflow runs in the background of the orchestrator session, which does other work meanwhile. When it returns,
  the orchestrator writes its return value to `<ORCH>/<unit>/result_<k>.json`. If the session ended first, the value
  is in the run record `~/.claude/projects/<project>/<session>/workflows/<run id>.json` (§6.4).
- Read the result's fields only (§6.5). Open a report, by section (`rg -n`, ranged reads), only on `RED`,
  `CHANGES_REQUESTED`, `STOPPED`, a gate outcome other than `PASS`, or `ok: false`.
- Answer a question as a numbered ruling in `RULINGS.md`, append it to the unit's `<SP>rulings.md` (with the strip
  of §5.2 for an S2-limited unit), and relaunch with a resume note that cites it (§6.4).
- A return with stage `expected` (HEAVY; §6.1): every red is in the named expected-red set, so no triage ran. Count
  the tester's `failedIds` file by name against `<SP>expected-red.tsv`; equal, the unit is parked in that form.
- A `LOCKFILE` outcome: §4 "Lockfile changes". A `HANG`, `VOID` or `VACUOUS` gate: read the kit run's DONE and the
  failure excerpt, rule, and relaunch (§6.4 "A gate re-run").
- A return with stage `review` whose note says that the review examined another head than the gate verified: a
  relaunch that changed only `gateRun` re-ran the gate of a later round n and replayed round 1's review. Relaunch as
  §6.4 gives for that gate: `DELTA SINCE <the head gate_r<n-1>.md verified>`, with `deltaRound` n, where n is the
  `round` of the launch whose gate was re-run. On a first launch nothing replays: the head is misreported, so read the
  review report and rule.
- A unit still red after its last round (2 below HEAVY, 3 in HEAVY) is not merged: rule, then relaunch fix-only
  (`DELTA SINCE <head>: fix …`) or split it into two units.
- A return below HEAVY with no CONFIRMED Critical or Important (stage `gate`, `verifier` or `review`; the note says
  so) is the orchestrator's to rule: a PLAUSIBLE item, read in the report, or a gate FAIL, which is environmental only
  on R-10's terms (§10) and is then re-run once on the same head (§6.4: `gateRun` for round 1's gate, a `DELTA
  SINCE` relaunch with `deltaRound` for a later round's).
- A STOP with the reason `escalate: <trigger>`: record the trigger in `spec.md` and relaunch the unit at the higher
  tier (§5.1, §6.4).
- Minor findings never start a unit of their own: at the merge they are folded into one fix-only relaunch or dropped
  with a reason in `RESUME.md` (§5.5, S7).
- A unit agent's permission prompt or a classifier pause (§8) waits in the orchestrator session: STOP and ask the
  owner to answer it there.
- Copy the mechanic escapes the tester or the verifier reported into `<ORCH>/mechanic-escapes.tsv` (§9).
- Rewrite `RESUME.md` and commit `<ORCH>` after every change of a unit's stage.

### 5.4 Merge (the orchestrator only)

1. **The result.** `ok` is true; `gate` is `PASS`; `kit` equals the current kit hash (`kit/kit-hash.ps1`); `head`
   equals `git rev-parse m0/<role>` (nothing was committed after the verified head); the final `gate_r<n>/DONE` says
   `verdict=PASS`, `lockfile=current` and an empty `changes`, and its `tree` equals the result's `tree`.
2. **The trunk.** In the main checkout, on `master`, `git status --porcelain` prints nothing. If
   `git merge-base --is-ancestor master m0/<role>` fails, the trunk moved: relaunch the unit with the resume note
   `DELTA SINCE <head>: trunk sync only: git merge --no-ff master; resolve a conflict only in a lock-set path, by
   editing and keeping both sides (a conflict in any other path is a STOP); then the per-commit gates of
   `<SP>gates.md` (the role's own crates) only; no other change.` The re-run is delta-scoped to the unit's own changes and the merge's
   conflict resolutions, never a diff across the merge (§6.1); the mechanic's full gate, filtered for the role, covers
   the rest on the new head. Then start again at step 1.
3. **Merge**: `git merge --no-ff m0/<role> -m "Merge m0/<role>: <unit>"`. The subject names no WP, so `xtask
   authors` treats the merge as an owner commit outside `--branch` mode (authors.md §5 item 6); the commit-msg hook
   checks it for AI markers.
4. **The tree.** `git rev-parse HEAD^{tree}` must equal the verified `tree`. If it does not, do not push: STOP and ask
   the owner (the never-list rules out undoing the merge).
5. **Push** (R-2): `git push origin master`. A refusal (not a fast-forward, a branch ruleset that requires a pull
   request, PLAN §5 V10, the network) is not retried in another form: record it under "Waiting on the owner" and STOP.
6. **Clean up.** The unit's workflow has returned and no kit run of the unit is alive. `git worktree remove
   <WT_ROOT>/<role>` (it refuses a dirty worktree: STOP); `git branch --delete m0/<role>` (it refuses an unmerged
   branch: STOP), so that the role's next unit is made from `master` and not from the reused old branch; `git worktree
   remove <ORCH>/<unit>/wt-<stage>` for every scratch worktree left, then `git worktree prune`. The lane target
   directory stays. In `baseline.tsv`, replace the rows of each package the final round's tests runs covered on the
   verified head with those runs' `id` and `status` columns, so that the next unit's expected set matches `master`; a
   unit whose last round ran no tests run (a LIGHT unit) refreshes no row. Close the row in `RESUME.md`, update the
   trunk line (`pushed: yes`) and commit `<ORCH>`.

### 5.5 The stop-list (R-23)

Orchestrator rules for what is not built yet. Each holds until the owner, or a consumer's need, lifts it.

- **S1. No probe bodies beyond the measurement night's** until a consumer needs them. This is a deferral, not a
  saving: the work stays owed before that consumer's deadline, and the M0 exit criteria that need it stand unless the
  owner amends them.
- **S2a. The model grows only by need**: its code and tests grow only through a spec finding, an exit criterion, or a
  GT2 or GT18 row of the next milestone, and no new evaluation harness starts without an owner decision ([60 §4.6]).
- **S3. `moirai-toylog` is frozen after WP-40b.** E4 stays its job, and M1's seeded protocol bugs belong to the
  engine ([60 §3.2]).
- **S4. One mutation on test-only crates.** A STANDARD unit on a test-only crate makes its one hand mutation (§6.1)
  and no more; a HEAVY unit keeps its own counts (§6.1), and GT16 at each milestone exit stays the mutation gate of
  record. Every harness that judges an exit criterion or a GT gate is shown red on a seeded fault, in any tier.
- **S6. Each harness is built at its milestone**, sized to its gate: no GT4 variants for M3, M5 or M6 at M1, GT15
  stays deferred, and the `ProjectFs` simulator waits for M6.
- **S7. Minors never get a unit of their own.** At the merge, a review's Minor findings are folded into one fix-only
  relaunch (`DELTA SINCE <head>: fix …`) or dropped with a reason in `RESUME.md`.

### 5.6 The audit (R-23, R-150)

The tier trial of R-23 is closed (R-150 ruling 0): the tiers stand as §5.1 gives them, and the audit stays.

- **`<ORCH>/arms.tsv`**: one row per finding of a tiered unit's checkers and of its audit, with the columns `unit`,
  `tier`, `round`, `arm`, `id`, `severity`, `rating` (CONFIRMED or PLAUSIBLE), `class` (normative text, test,
  procedure or code), `unique` (no other arm, the audit included, found it), `merged` and `escaped_from` (filled when
  a later stage or unit finds a defect in this unit's change). A wrong `logic` flag is a row of the fix agent's arm.
- **The audit.** One LIGHT or STANDARD unit in 2 is audited (R-150 ruling 0; L-9 with I-22).
  - After the merge (§5.4) and off the critical path, the orchestrator launches through the Agent tool a tester
    (at least two mutations of its own, the touched crates' tests counted by name) and a code-reviewer (the merged
    range, as a HEAVY round 1), each with the unit's header.
  - The role worktree and the branch are gone by then (§5.4 step 6), so the header's `wt` is
    `<ORCH>/<unit>/wt-audit`, a scratch worktree detached at the verified head (`git worktree add --detach
    <ORCH>/<unit>/wt-audit <head>`), and the scope is `git diff <base>...<head>` in lock-set paths. Both run
    read-only, write `audit_test.md` and `audit_review.md`, and the worktree is removed afterwards.
  - The audit's tests build in a slot's lane through the kit, beside the open units: it counts as one unit for the
    capacity (§4, §10) and starts only when there is room.
  - A real defect becomes a fix unit; Minors follow S7. The audit's unique Critical and Important findings are the
    tier's escapes.
- **After the milestone's tag** a results-analyst repeats the stage analysis by tier and by class (§5.1; L-9, I-22).
  An escape that a skipped arm would have caught adds or widens a trigger (§5.1).

## 6. The unit workflow

### 6.1 Stages

`.claude/workflows/unit.js` (the named workflow `unit`) runs the stages of the unit's tier (§5.1). One stage table in
the script drives both the control flow and the dry run, which returns it as `stages` and `maxRounds`, with
`gatePlan` (`every round`, or `final head` for a `finalGate` unit) and `hdrChars` (the header's length):

| tier | `stages` | pipeline | verify rounds |
|---|---|---|---|
| HEAVY | `cut`, `critique`, `implement`, `gate`, `test`, `review`, `triage`, `fix` | **cut → critique → implement → (mechanic's gate → tester) ∥ review → triage → fix → delta re-verify** | at most 3 |
| STANDARD | `implement`, `gate`, `verifier`, `fix` | **implement (with its own short cut) → mechanic's gate → verifier → fix → delta re-verify** | at most 2 |
| LIGHT | `implement`, `gate`, `review`, `fix` | **implement → mechanic's gate ∥ review → fix → delta re-verify** | at most 2 |

- **The header** every prompt starts with (R-150 ruling 0; R-178; R-184 ruling 1): the unit, the role, the class
  and the tier; the spec, `<SP>rulings.md` cited by id and this procedure; S1–S6 and the write map; one line `Reading
  limit:` naming the role file's section, the role's row and the `extras`, with the sentence that binds every way of
  reading; the directory and write rule, with `unit.toml`, `expected-red.tsv`, `gates.md` and `extras.tsv` read-only;
  the scratch-worktree rule; the branch, base, trunk, `lock` and `others` (paths only; their named sections in
  `<SP>lock.md`); the tier line; `Per-commit gates: <SP>gates.md`, every cargo call through `cargo.ps1` with the unit
  config (§7); the full verdict `gateCmd`, the mechanic's; the long-run, git and report lines. It is at most 5,000
  characters: the script refuses a longer one at `args`, and the dry run returns its length as `hdrChars`.
- **Cut** (architect, HEAVY): `cut.md`, the spec re-located on the tree, the touch set, the commits with their gates
  and red-firsts, the expected test set by name. **Critique** (architecture-critic, HEAVY), one round: `critique.md`.
  For class M (§5.1) the critique prompt is product-only, with L-13's five questions (goals sourced, gates able to
  fail, coupling named, a tight admission, derived values derived), and leaves out citation form, line numbers,
  process, search forms, lanes and disk; every other prompt is class MD's (R-178 OQ-4).
- **Implement** (developer): commit by commit, red-first, per-commit gates only.
  - HEAVY: it resolves each Critical and Important of the critique or refutes it in an addendum at the end of
    `cut.md`; a Critical that changes the design returns the unit to the orchestrator; the round-1 reviewer checks
    the addendum.
  - STANDARD: before any edit it writes its own `cut.md` of at most about 60 lines: the line "Triggers H1-H6: none",
    the touch set, the commits with their gates and red-firsts, the expected test set by name, and the main
    red-first and the mutation it proposes to the verifier.
  - LIGHT: it makes the spec's change, with no behaviour or test change and no red-first.
- **Verify.** The mechanic runs the full gate through the kit in every round (`gate_r<n>.md`), so the last round's run
  is the verdict on the final head; it returns `rows` with DONE's `outcome`, `head`, `tree` and `kit`, and the tester
  or the verifier checks those fields against the kit's own files and returns `gate_fields` (a `MISMATCH` returns the
  unit to the orchestrator: "gate: mechanic fields disagree with DONE"; R-164 ruling 5). Round 1 covers the whole unit (`git diff master...HEAD`, read only in lock-set
  paths); later rounds, and a round 1 after a `DELTA SINCE` relaunch, are delta-scoped to the unit's own changes
  (`git log --first-parent <since>..HEAD`: each commit's `git show`, and for a trunk sync only its conflict
  resolutions, `git show --remerge-diff`). A diff across a trunk sync (`git diff <since>..HEAD`) is never read: it
  carries other roles' changes, which S2 may withhold. Every tests run in every tier is counted by name against the
  expected set; a LIGHT unit runs none beyond the gate.
  - HEAVY, in parallel because the roles differ (independent refutation), not to save tokens: the code-reviewer's arm
    starts first; the other arm is the gate followed by the tester, who checks the gate report against the kit's own
    files and re-runs the red-firsts, makes its mutations, checks the pins and runs the touched crates' tests. Round
    1 makes at least two mutations. A delta round re-runs the delta's red-firsts and the last round's surviving
    mutations and makes one new mutation at a line the delta changed.
  - **The slim delta round** (HEAVY): when the fix agent returns `logic` false (no fix commit changed non-test,
    non-comment code), or a `DELTA SINCE` relaunch passes `deltaLogic` false (§6.4), the round runs the gate and
    then the tester only, with no new mutation and no reviewer. The tester checks the flag against `git show` of each
    of the delta's commits. A wrong flag is the fix agent's escape, an Important CONFIRMED in `test_r<n>.md`: the
    tester makes one mutation at a line the delta changed and returns `logic` true, and the review then runs after it.
  - STANDARD: after the gate, the verifier checks the gate report, reviews the scope, re-runs the main red-first that
    `cut.md` marks, makes 1 mutation at a line the unit changed, checks the pins and the developer's expected set
    against the tests the diff removes, and runs the touched crates' tests. A delta round re-runs the delta's
    red-firsts and the survivors, and makes a new mutation only when the delta changed non-test code; otherwise it
    checks the flag as the HEAVY tester does.
  - LIGHT: the gate and the review in parallel, the review first. The reviewer is the only checker: it also re-answers
    H1–H6 on the diff, checks that the diff changes no behaviour and no test, and checks that every changed sentence
    that says what code does matches the code it cites.
- **finalGate** (a markdown-only unit that no test reads, §5.2; R-150 ruling 0). A round runs its checkers on the
  spec's doc checks with no gate first (in HEAVY the review ∥ the tester, or the slim order; in STANDARD the
  verifier; in LIGHT the review). A round green apart from the gate gets the mechanic's gate on its head, then in
  HEAVY and STANDARD `final-r<n>` (the tester or the verifier): the gate fields and the gate's ids by name and status
  against the spec's reference (`final_r<n>.md`). `ok` needs that `PASS` and that `GREEN`. Once a round that ran the
  gate is not green, every later round gates first, and a "gate re-run of round <n>" relaunch gates first. A round
  that ran no gate is never returned for want of one.
- **Triage** (HEAVY only; code-reviewer as the adversarial verifier) tries to refute every red, every gate FAIL and
  every Critical and Important of the review, when one ran; it narrows the fix to what it confirms. Nothing confirmed
  returns the unit to the orchestrator.
- **The triage skip** (HEAVY; R-150 ruling 0, R-178 I-9). With a named expected-red set (`expectedRed`), a round
  whose gate FAILs returns stage `expected`, with the tester's FAILED-id list `<SP>failed_r<n>.tsv` and no triage,
  exactly when the tester returns `expected_only` true (only the `test` row is red, its FAILED ids equal the set by
  name, no other red and no Critical or Important of its own), `sha_ok` true (the file matches `expectedRedSha`) and
  `by_count_reds` 0 (no red seen by count only), and the review, when due, has no Critical or Important. Otherwise the
  triage runs.
- **Below HEAVY there is no triage**: the verifier's or the reviewer's CONFIRMED rating, made by the run or the read
  that shows the fault, is the confirmation. A surviving mutation, a missing expected test, a by-name mismatch or a
  red-first that is not red is an Important CONFIRMED. The checker returns `critical` and `important` as counts of
  CONFIRMED items and `plausible_ci` as the count of PLAUSIBLE Critical and Important items; a PLAUSIBLE item blocks
  `ok`. With no CONFIRMED Critical or Important the unit returns to the orchestrator (§5.3).
- **Fix** (developer): follow-up commits, never an amend, for the CONFIRMED items of the triage (HEAVY) or of the
  checker's report (below HEAVY); it returns `logic`. An item marked "escalate" is a STOP, never a fix.
- A stage that returns nothing, a gate outcome other than `PASS` or `FAIL`, a `gate_fields` `MISMATCH`, or a review
  whose `head` is not the head the gate verified returns the unit to the orchestrator at once. The last is a review replayed from an earlier
  launch (§6.4). A short sha is the same head; an empty `head` is none.
- **Context pack** (optional, HEAVY): when two or more checkers need the same orientation, a scout first writes
  `<unit>/pack.md` (at most 15k tokens: files and line ranges, the delta, key facts) and the briefs point at it.

Every `agent()` call passes `agentType` = the role file's name and a `schema`, so every stage answers with a
structured verdict and the script parses nothing.

### 6.2 Arguments

| Field | Value |
|---|---|
| `role` | the author role's name in `xtask/roles.toml` (`r-harn-i`) |
| `unit` | `u<nn>-<slug>` |
| `orch` | `D:/orch/moirai` |
| `wt` | `D:/moirai-wt/<role>` |
| `branch` | `m0/<role>` (the script refuses anything else) |
| `base` | the `master` sha the unit started from |
| `trunk` | `master` |
| `spec` | `D:/orch/moirai/<unit>/spec.md` |
| `lock` | the lock set, repository paths only, one line; named sections go to `<ORCH>/<unit>/lock.md` (§5.2 step 2) |
| `others` | the other open units' lock sets, paths only, one line, or `none` |
| `gates` | the path `<ORCH>/<unit>/gates.md`, the per-commit gates, lane-free (§5.2 step 6); described, not validated |
| `tier` | `LIGHT`, `STANDARD` or `HEAVY`, as the spec states it (§5.1); the script refuses anything else |
| `class` | `M`, `MD`, `R`, `N`, `D`, `B`, `V` or `L`, as the spec states it (§5.1's table); the script refuses anything else, and class `M` below HEAVY |
| `extras` | `none`, or `<ORCH>/<unit>/extras.tsv: <ids>`, the seed ids in the seeds file's order (§5.2 step 6); described, not validated |
| `gateCmd` | the full gate's command, `cargo xtask gate --branch <branch>`, optionally with ` --range <base>..<branch>`; the script refuses any other form |
| `unitTomlSha` | the sha256 of `<ORCH>/<unit>/unit.toml` (§7 "The unit config") |
| `expectedRed` | `<ORCH>/<unit>/expected-red.tsv`, the named expected-red set, or `""`; with `expectedRedSha`, its sha256 (§6.1, the triage skip) |
| `finalGate` | optional, default `false`: one full gate at the final head (§5.2, §6.1); only with class `R`, `N`, `D` or `L`, else refused |
| `resumeNote` | `""` on a first launch (§6.4) |
| `gateRun` | optional, `""` on a first launch: a token in the gate's, tester's, verifier's, triage's and fix's prompts, never the review's; a relaunch that must re-run round 1's gate changes it (§6.4) |
| `deltaLogic` | optional, default `true`; read only with a `DELTA SINCE` resume note: `false` says that the delta changed no non-test code and makes the relaunch's first verify round slim (§6.1, §6.4) |
| `deltaRound` | optional, default `1`; read only with a `DELTA SINCE` resume note: the round the relaunch's first verify round is. A gate re-run of round n of 2 or more passes n, so that the relaunch repeats round n (§6.4). The script refuses a value that is not a round of the tier, one above 1 without a `DELTA SINCE` note, and one other than n with a note `DELTA SINCE <sha>: gate re-run of round <n>` |
| `dryRun` | `true` returns `{ ok: true, args, stages, maxRounds, gatePlan, hdrChars }` (the tier's stages and round limit, the gate plan and the header's length, §6.1) before any agent starts |

Old-form args are refused at `args`: a `gateWt` or `diskFloorGb` field ("unconverted args"; both now live in
`unit.toml`), and a header above 5,000 characters (shorten `lock` or `others`). Every refusal is `{ ok: false, stage:
'args', error }`, with `missing` when a required field is absent.

### 6.3 Launching

- **By name with args**: in a session whose project holds `.claude/workflows/unit.js`, `Workflow({ name: "unit",
  args: {…} })`, or the prompt "Run /unit with the arguments in `<ORCH>/embed/args_<unit>.json`" (Claude passes them
  as structured data). This is the dry run of §5.2 step 8.
- **By the embedded copy**, for every real launch: `Workflow({ scriptPath: "<ORCH>/embed/<unit>.js" })`, with
  `resumeFromRunId` on a relaunch. The copy pins the script: a relaunch must replay the same script, and `master`'s
  `unit.js` can change between a launch and its relaunch, so every relaunch embeds from `<ORCH>/embed/<unit>.src.js`,
  the copy taken at launch 1 (§5.2 step 7). `kit/embed.ps1` writes it with LF line endings (the runtime rejects CR as
  a hidden control character).
- **The orchestrator session launches it** (R-8, R-9), from the main checkout, with `wt` = the role worktree:
  - the launch is `Workflow({ scriptPath: "<ORCH>/embed/<unit>.js" })`, run in the background of the session;
  - every agent of the unit starts in the session's directory, with its rules and environment, and starts each shell
    command with a `cd` into `wt` or the directory its stage names (the unit header);
  - `<ORCH>/<unit>/run_<k>.txt` records the run id the tool returns and the sha256 of `<SP>gates.md` and
    `<SP>extras.tsv`, which the orchestrator re-checks with R-162's fsck before the result is ruled (§5.2 step 9);
  - `<ORCH>/<unit>/result_<k>.json` holds the workflow's return value, or
    `{"ok": false, "stage": "launch", "note": "<the error>"}` when it fails to start or ends with an error;
  - if the session ends before the workflow returns, the value is in the run record
    `~/.claude/projects/<project>/<session>/workflows/<run id>.json` (§6.4).

  Until R-8, a unit session in the role worktree launched the workflow, started with `claude --bg` and a
  `launch.md`; R-7 found that a session started from the command line has no login of its own on the PC, and R-8
  dropped the unit session.

### 6.4 Relaunch and resume

- A relaunch replays the earlier run in the order its agents started: a completed agent whose prompt is unchanged
  returns its saved result; the first agent whose prompt changed, and every agent after it, runs again; a failed
  agent runs again with every agent that started after it (Claude Code workflows documentation). The same script with
  the same arguments therefore returns every agent from the journal, which §15 step 11 uses as a check.
- New state goes only into the step that must re-run. `resumeNote` reaches only the implement prompt, so the cut and
  the critique replay from the journal. A changed header field (`lock`, `others`, `spec`, …) re-runs the cut and
  overwrites `cut.md`: change one only on purpose.
- A resume note that starts `DELTA SINCE <sha>:` makes the relaunch's first verify round delta-scoped since that
  verified head: round 1 after a trunk sync (§5.4 step 2), a fix-only relaunch or a lockfile commit (§4), and round n
  after a gate re-run of round n with `deltaRound` n (below). A fix-only relaunch whose fix changes no non-test,
  non-comment code may pass `deltaLogic` `false`, which makes round 1 slim (§6.1); the tester or the verifier checks
  that flag.
- **A gate re-run** (an environmental FAIL under R-10, a `HANG`, a `VOID`) depends on the round of the gate.
  - **Round 1's gate**: change `gateRun` only. It is in the gate's, the tester's, the verifier's, the triage's and
    the fix's prompts and never the review's (R-149 ruling 2, R-178 OQ-2 (b)), so the round-1 gate and every agent
    that started after it run again, the tester included. The cut, the critique, the implement stage and round 1's review start before that
    gate (HEAVY and LIGHT), so they return from the journal. Nothing was committed after that review started, so it
    is a review of the head the gate runs on again. A replayed agent does not rewrite its file: this relaunch copies
    `impl.md` and `review_r1.md` into `<unit>/run<k>/` instead of moving them, which also covers a review that runs
    again. The replay is relied on for the saving only after the first such relaunch has shown in its run record
    that round 1's review came back from the journal.
  - **A later round's gate** (round n of 2 or more) runs on fix commits that round 1's review never saw. A relaunch
    that changed only `gateRun` would replay that review against them. Relaunch instead with the resume note `DELTA
    SINCE <the head gate_r<n-1>.md verified>: gate re-run of round <n>; no change`, `deltaRound` n, and `deltaLogic`
    as `fix_r<n-1>.md` states. The relaunch's first verify round is then round n again, with what round n checks
    beyond its delta: whether the fix closes the CONFIRMED items of round n-1, which the review asks of
    `triage_r<n-1>.md` or `review_r<n-1>.md` and the verifier of `verify_r<n-1>.md`; the re-run of the surviving
    mutations of round n-1 by the tester or the verifier; and round n's place in the round limit. A round 1 in its
    place would check the delta alone, and the findings of launch k's round n would be lost.
  - The script refuses two wrong relaunches: a `gateRun`-only relaunch of a later round's gate, whose replayed review
    examined another head than the gate verified (it returns stage `review` with both heads, §6.1), and a
    `deltaRound` other than n with the resume note above (stage `args`). It does not check that the files round n
    cites are in place (the move list below).
- **An escalation** changes `tier`, which is in the header of every prompt, so every stage runs again; `spec.md`
  records the trigger. The relaunch also moves `cut.md` into `<unit>/run<k>/`, where the HEAVY cut takes over the
  developer's own cut and the existing commits (§5.1).
- Before a relaunch: move the round files of the earlier launch (`impl.md`, `gate_r*`, `expected_r*`, `tests_r*`,
  `test_r*`, `verify_r*`, `review_r*`, `triage_r*`, `fix_r*`) into `<unit>/run<k>/` (the re-run stages write the same
  names, and the kit refuses an existing run directory; a re-run of round 1's gate copies `impl.md` and
  `review_r1.md`, above; a re-run of round n's gate moves `impl.md` and round n's files only, and copies the earlier
  rounds' files, which stay in `<unit>/` because round n's prompts cite `fix_r<n-1>.md` and round n-1's reports
  there: copy back from `run<k>/` any of them that an earlier relaunch moved); update `args_<unit>.json` and re-run
  `kit/embed.ps1` with `-Script <ORCH>/embed/<unit>.src.js` (never the current `unit.js`, and never the embedded copy:
  it has no marker line); then relaunch from the orchestrator session that ran launch `k`:
  `Workflow({ scriptPath: "<ORCH>/embed/<unit>.js", resumeFromRunId: "<run id>" })`, writing `run_<k+1>.txt` and
  `result_<k+1>.json` as §6.3 does.
- A run is resumable from the session that ran it. Across sessions, resume that orchestrator session in the main
  checkout and relaunch from it with the run id. Copying a run's directory under another session's directory in
  `~/.claude/projects/` is an undocumented internal path: a fallback only. A relaunch that reports "nothing to
  resume" starts over as a new run (new `k`).
- **The migration to LEAN-1's script.** A unit launched before LEAN-1 keeps its `embed/<unit>.src.js` (§6.3); such a
  copy is never relaunched after LEAN-1's merge, since the role files it relies on are not embedded: a rerun is a new
  launch from the merged `unit.js` with converted args (§5.2 step 6), its cut and critique run again. The first unit
  after the merge waits until the kit is installed and its selftest passes (§7 "The kit hash"); then `/reload-skills`,
  the copy of `unit.js` to `embed/<unit>.src.js`, the converted args with `unit.toml`, `gates.md`, `extras.tsv` and
  their shas, `embed.ps1`, and a dry run whose `stages` equal §6.1's, whose `gatePlan` is as the spec states and whose
  `hdrChars` is at most 5,000.
- Scripts are plain JavaScript; `Date.now()`, `Math.random()` and a bare `new Date()` throw in the runtime, so
  anything time-dependent comes in through the arguments.

### 6.5 What the workflow returns

`ok`, `unit`, `tier`, `class`, `stage` (`verify` when the rounds ran out or finished; else the stage that returned it:
`args`, `cut`, `critique`, `implement`, `gate`, `test`, `verifier`, `final` (a finalGate round's final check), `review`,
`expected` (the triage skip, with `failedIds`, the path of the tester's FAILED-id list), `triage`, `fix`), `note`
(`gate: mechanic fields disagree with DONE` for a `gate_fields` `MISMATCH`), `round`, `crit` (the critique's
verdict, or `none` below HEAVY), `gate` (the mechanic's outcome), `head`, `tree`, `kit`, `rows` (the mechanic's row
count of `summary.tsv`), `test`, `ver` (the verifier's verdict), `review`, `critical` and `important` (the last round's checker: the review in HEAVY and LIGHT,
absent in a slim round that ran no review, and the verifier in STANDARD), `plausible` (below HEAVY, the PLAUSIBLE
Critical and Important items), `slim` (the last round was slim), `reports` (the unit's directory): verdicts and paths,
about a few hundred tokens; the orchestrator copies it into `result_<k>.json`. Nothing else is read until a verdict
calls for it.

## 7. The gate kit

A background shell of the agent harness can be reaped while a long gate still runs, and its children die with it.
The kit therefore runs each long gate in its own minimized console (`Process.Start` through the Windows shell), under a
time budget, and leaves its state on disk so that any agent, or a new session after a crash, can wait on it, judge it
or stop it.

- **Scripts** (Appendix A; Windows PowerShell 5.1, ASCII): `start-gate.ps1` (start one run), `run-gate.ps1` (the
  detached runner it starts), `wait-gate.ps1` (one bounded wait), `stop-gate.ps1` (stop by PID tree and archive),
  `preflight.ps1` (the floors: disk and RAM through the guard of [MP §8], and the commit charge), `cargo.ps1` (every
  cargo call of a unit agent, with the unit config's lane, jobs and test threads; K2), `embed.ps1` (§6.3),
  `local-settings.ps1` (§8: the main checkout only, §15 step 6), `kit-hash.ps1`, `kit-common.ps1` (shared helpers),
  `selftest.ps1` and `selftest-fake.ps1` (the red-proof). Beside them: `budgets.txt` (`gate=<minutes>`,
  `tests=<minutes>`, §15 step 9), `caps.txt` (the counted directories of the pre-flight and their caps, `<dir>=<cap>`
  per line, from `xtask/nightly.toml` `[guard.caps]`, §10), `unit-allow.txt` (§8), `guard.exe` (a copy of
  `moirai-probes-bin guard`, §15 step 5) and `locks/`. Each workdir lock has a stable `.txn` sibling.
  The kit holds its exclusive handle for compare-and-create, runner handoff and compare-and-remove.
  The handle is released on process exit. The sibling remains for the next transaction.
- **The unit config** (K1; RULINGS R-150, R-178 OQ-1, R-184): `<ORCH>/<unit>/unit.toml`, written at the unit's
  pre-launch (§5.2) and read-only to unit agents, holds flat TOML lines, each key once and no other key:
  `target_dir` and `gate_wt` (strings) and `jobs`, `test_threads` and `floor_gb` (integers). The unit's args carry
  its sha256 (`unitTomlSha`, §6.2). `start-gate.ps1` and `preflight.ps1` take `-UnitConfig <path>
  -UnitConfigSha256 <hex>`: the file must exist, match the sha and parse, else exit 2; it supplies `-TargetDir`,
  `-Jobs`, the disk floor and, for `-Kind gate`, `-WorkDir` (`gate_wt`), and an explicit value that differs exits 2.
  `params.txt` records `unit_config=` and `test_threads=`, and `run-gate.ps1` sets `RUST_TEST_THREADS` from it.
  Without the option the kit behaves as before, for the orchestrator's own runs. `cargo.ps1` (K2) takes the same two
  options for every other cargo call of a unit agent: `powershell.exe -NoProfile -ExecutionPolicy Bypass -File
  <ORCH>/kit/cargo.ps1 -UnitConfig <ORCH>/<unit>/unit.toml -UnitConfigSha256 <unitTomlSha> -WorkDir <tree> [-TestTier
  pr] "<cargo arguments>"`. The cargo arguments are one quoted string: a bare `--` is PowerShell's end-of-parameters
  token, and one string never meets the binder, so `-- --check` reaches cargo intact. It refuses a missing config.
- **A run directory** holds `params.txt` and `cmd.txt` (written before the start), `PID` and `owner.txt` (unit, run
  id, kind, the runner's PID and start time, the budget, the work directory, the kit hash, `head`), then `child.pid`,
  `tree.txt` (every process of the run's tree, `pid=start time`), `peak.txt` (the tree's peak working set in bytes),
  `log.txt` (stdout and stderr in order), `exitcode.txt`, `summary.tsv` (one row per gate step or per test, the first
  line stamped with the kit hash) and, last, `DONE` (`verdict`, `exit`, `command_exit`, `kit`, `head`, `tree`,
  `lockfile`, `changes`, `finished`, `note`). A stopped run is renamed `<run dir>.stopped-<UTC time>` with a `STOPPED`
  file: its outputs are void. A survivor or ownership release error leaves the run at its original path
  for retry with the same `-RunDir`. The current receipt records the attempt token and original absolute run
  path. A starter publishes it after recording the original runner identity in the workdir lock. A runner
  requires both records before work. Completion removes its own tuple before publishing `DONE`.
- **Verdicts.** `PASS` (exit 0); `FAIL` (1: the command exited non-zero, a row failed — even when the command itself
  exited 0 —, an expected test is missing, or the run changed a file other than a lockfile); `VACUOUS` (7: no gate rows,
  or zero tests: a vacuous green is red); `VOID` (8: the runner failed); `HANG` (124: past the budget, stopped by its
  PID tree). A tests run also fails when a test binary has no package (§7 "Test IDs"). `start-gate.ps1` exits 0
  (started), 1 (pre-flight refused: its line names the reasons, `ram-low`, `disk-low`, `commit-low`, or `guard`), 2
  (usage or precondition: an existing run directory, no `CARGO_TARGET_DIR`, a gate worktree that is not clean, a tests
  run of cargo without `--message-format=json-render-diagnostics`, no `caps.txt`, a unit config that is missing, does
  not match its sha256 or does not parse, or an explicit option that differs from it) or 6 (the work directory is
  busy).
  `wait-gate.ps1` exits 0 (DONE), 3 (still running within the budget), 4 (past the budget: a hang) or 5 (the runner
  is gone without DONE).
- **Commands agents run** (from the Bash tool, each after `cd` into its directory):
  - every per-commit cargo call (the developer, and the tester's or the verifier's direct runs): `cargo.ps1`, above,
    with `-TestTier pr` in place of `MOIRAI_TEST_TIER=pr`, for example `… cargo.ps1 -UnitConfig <ORCH>/<unit>/unit.toml
    -UnitConfigSha256 <unitTomlSha> -WorkDir <wt> -TestTier pr "test --locked -p <crate> --no-fail-fast"`;
  - the full gate (the mechanic): `powershell.exe -NoProfile -ExecutionPolicy Bypass -File <ORCH>/kit/start-gate.ps1
    -UnitConfig <ORCH>/<unit>/unit.toml -UnitConfigSha256 <unitTomlSha> -RunDir <ORCH>/<unit>/gate_r<n> -Unit <unit>
    -RunId <unit>-r<n> -Kind gate -Detach m0/<role> -CmdLine "<gateCmd>"`, with no `-WorkDir`, `-TargetDir` or
    `-DiskFloorGb`: the unit config gives the gate worktree, the lane and the floor;
  - tests counted by name (the tester or the verifier): the same script with `-UnitConfig <ORCH>/<unit>/unit.toml
    -UnitConfigSha256 <unitTomlSha> -RunDir <ORCH>/<unit>/tests_r<n>-<m> -WorkDir <the tree under test> -RunId
    <unit>-t<n>-<m> -Kind tests -Expected <ORCH>/<unit>/expected_r<n>.tsv -CmdLine "cargo test --locked
    --message-format=json-render-diagnostics -p <crate> … --no-fail-fast"` (the kit sets `MOIRAI_TEST_TIER=pr` and
    `RUST_TEST_THREADS`; `.claude/agents/tester.md` carries the whole sequence);
  - a bounded wait: `… wait-gate.ps1 -RunDir <run dir>` (540 s by default; the shell tool's timeout above it), one
    call per slice, never a sleep loop in the shell;
  - a stop: `… stop-gate.ps1 -RunDir <run dir> -Reason "<why>"`. Never `taskkill /IM` or any kill by image name: it
    stops every unit's builds;
  - a start refused for the commit charge alone (exit 1, and the pre-flight line says `verdict=refuse commit-low`,
    R-10): a pause of `… wait-gate.ps1 -File <ORCH>/<unit>/commit-wait -SliceSec 300` (nothing writes that file, so it
    returns exit 3 after 300 s; the shell tool's timeout above it, 600000 ms), then the same start again; after six
    pauses (30 minutes) the mechanic reports `STOPPED` and the tester or the verifier `RED`, with the last pre-flight
    line. A refused start made no run, so starting it again is not re-running a gate for a different result. Any other
    refusal is reported at once. The orchestrator's own kit starts (§4, §10, §15) follow the same rule.
- **Test IDs** are `<package>|<source>|<test>` (`moirai-vfs|unittests src/lib.rs|a::b`, `moirai-vfs|tests/basic.rs|x`,
  `moirai-vfs|doc-tests|<name>`). The source is what cargo's `Running` line prints; the package comes from the
  `compiler-artifact` message that announced the executable, which is why a tests run of cargo must pass
  `--message-format=json-render-diagnostics`, as the gate's own filter attributes binaries (`xtask/src/cargo.rs`). Two
  crates with a `tests/props.rs` are told apart, and an ID does not depend on the `-p` set of the run, so a unit's
  expected set compares with the whole-workspace baseline. A test binary that no message announced gets the package
  `?<executable stem>` and fails the run; a repeated ID gets `#<n>` in output order. An expected-set file holds one ID
  per line, optionally a tab and the status, `#` for comments; `baseline.tsv` has the same form. The tests kind runs
  `cargo test` directly, without the gate's poisoned C toolchain variables ([90 §11.1]): a crate excluded from the gate
  as host-only is excluded here too.
- **The kit hash** (SHA-256 over every kit script) is stamped into every `summary.tsv` and `DONE`. A gate verdict
  counts for a merge only with the current hash (§5.4 step 1). Any change to a kit script changes the hash: run
  `selftest.ps1` again and record the new hash and its result in `inventory.md`. A change of Appendix A goes through a
  unit, and it reaches the kit as follows (RULINGS R-12):
  - the unit never edits the live kit `<ORCH>/kit/`;
  - for each commit that changes Appendix A, it extracts the commit's scripts into `<ORCH>/<unit>/kit-<commit>/`
    exactly as printed (ASCII, CRLF), copies `guard.exe`, `caps.txt`, `budgets.txt` and `unit-allow.txt` from
    `<ORCH>/kit/`, adds an empty `locks/`, and runs `selftest.ps1` there;
  - after the merge, finish or stop old work with the old kit. Wait for starters, runners, stops and their recorded
    work to exit before installing Appendix A over `<ORCH>/kit/`. The current starter can reclaim stale legacy
    locks using their earlier age and PID/start rules. Historical output remains readable. It
    keeps `budgets.txt`, `caps.txt`, `unit-allow.txt`, `guard.exe` and `locks/`, which hold this machine's values;
  - it then runs `selftest.ps1` and records the new hash and the summary line in `inventory.md` and in `RESUME.md`'s
    header;
  - every such selftest starts only while the free commit charge is at least 4 GB (§10), and one selftest runs at a
    time: the timed cases can fail under contention.
- **Red-proof.** A gate script is trusted only after it was seen exiting non-zero on a failing row (AGENTS.md).
  `selftest.ps1` runs every kit script the way an agent does on synthetic inputs and checks: a failing row with exit 0,
  a non-zero exit with passing rows, zero rows, zero tests, a missing expected test, test IDs that carry the package
  (two packages with one test file name, a binary no message announced), a tests run without JSON messages, a hang
  stopped by its PID tree, a bounded wait on a live run, a busy work directory, a stop and its archive, a runner that
  dies (the orphaned command is stopped by its recorded PID), the pre-flight below each floor and with a capped
  directory's reserve, through the fallback and the guard, the pre-flight below the commit floor on both paths, with
  the floor's default pinned, and start-gate passing the floor on, the embedded copy, the local settings, the
  `-Detach` checkout with its lockfile rules, the unit config (`K1-*`: its keys, an unknown, repeated, missing or
  wrongly typed one refused, its sha256, the floor it gives the pre-flight, each differing option refused, the gate
  worktree and the test threads, with a no-config control), and the cargo wrapper (`K2-*`: the environment it sets,
  the test tier, a missing config or work directory, a wrong sha256, a metacharacter refused and `-- --check` intact). Each script's own red-proof is the selftest case named after it in
  Appendix A.

## 8. Settings

**Committed, `.claude/settings.json`** (R-HARN; a change needs the owner's approval, authors.md §3):

- `attribution` (empty commit and PR attribution, no session URL) and `includeCoAuthoredBy: false` stay (A2).
- `subagentPromptCacheTtl: "1h"`: subagents and workflow agents fall outside the main conversation's cache bucket
  and default to a five-minute cache TTL even on a subscription; a unit agent that waits on a build longer than that
  re-writes its whole context into the cache on its next turn. One-hour writes are billed at a higher rate; they pay
  off because unit agents idle past five minutes on builds. Needs Claude Code 2.1.242 or later (prompt-caching
  documentation, "Choose the TTL yourself").
- `permissions.allow`: the gate commands (`cargo xtask gate`, `--branch *`, `--ci`, `--list`), `cargo xtask worktree
  *`, the per-commit gates (`cargo fmt -p *`, `cargo clippy --locked -p *`, `MOIRAI_TEST_TIER=pr cargo test --locked
  -p *`), `git status|diff|log|show|add|commit|merge|merge-base|worktree|switch|branch|rev-parse *`, `git push origin
  master` and `Workflow`. Workflow agents use the session's rules, and an unattended unit otherwise stalls on its
  first prompt. `Workflow` approves a launch only where Claude Code evaluates it as a tool call (`claude -p`, the
  SDK); in an interactive or background session the launch prompt follows the permission mode (workflows
  documentation; "Permission mode" below).
- `permissions.deny`: forced pushes (`--force*`, `-f*`, a `+` refspec), `reset --hard`, `checkout --`, `restore`,
  `stash`, `clean`, `commit --amend`, `--no-verify` and `-c core.hooksPath=`, and the forced forms the broad allow rules
  would otherwise approve: `checkout -f|--force|.`, `switch -f|--force|--discard-changes`, `worktree remove -f|--force`,
  `branch -D|-f|--force` and `merge --abort` (§13: a merge is never aborted). A merged branch is deleted with
  `git branch --delete` (§5.4), which no deny rule matches. A deny rule matches the command as written: `git -C . push`,
  a full path to git or `sh -c` is not matched (permissions documentation), so the list is a backstop and AGENTS.md's
  never-list is the rule.
- No hooks. No PreToolUse "nudge" hook that injects text on every call (each injection is re-read for the rest of the
  agent's life), no hook or index tool that agents must use. Hooks are optional accelerators (AGENTS.md).

**Local, `.claude/settings.local.json`** (this machine, untracked): `kit/local-settings.ps1` adds to the main checkout
(§15 step 6) `permissions.additionalDirectories` `<ORCH>` and `<WT_ROOT>` and the allow rules of `kit/unit-allow.txt`.
It is not run for role worktrees (R-8, R-9). The main checkout's file also sets `env.CARGO_TARGET_DIR` and
`env.CARGO_BUILD_JOBS`, which the orchestrator's own builds take; a unit agent's cargo calls take the unit config's
values through the kit instead (§7; R-178 OQ-1). `unit-allow.txt` starts with the kit's one rule, which also covers
every unit agent's `cargo.ps1` call in the header's form:

```text
# Local allow rules for the main checkout (kit/local-settings.ps1).
Bash(powershell.exe -NoProfile -ExecutionPolicy Bypass -File D:/orch/moirai/kit/*)
```

A prompt that stops a unit agent gets the narrowest rule that covers it, here, and the rule then reaches every later
unit.

- Allow rules and additional directories wait for workspace trust, and the main checkout's trust covers every
  worktree of the repository (permissions documentation).
- The rules are Bash rules: agents use the Bash tool (Git Bash on Windows). If the PowerShell tool is turned on, the
  same rules would be needed as `PowerShell(…)` rules.
- **Permission mode.** Unit agents run in the orchestrator session's permission mode, as its subagents and workflow
  agents do (sub-agents documentation), and auto mode keeps a unit going unattended. In Manual mode every edit and
  every workflow launch would prompt (additional directories make reads, not edits, prompt-free; "don't ask again" is
  offered only for a workflow launched by name), and in `acceptEdits` every launch and every command outside the
  allow rules would, such as a `cd` into a scratch worktree followed by `git` (permissions and workflows
  documentation). In auto mode a classifier reviews the actions instead; deny rules still apply, and the classifier
  does not count a workflow's computed prompts as the owner's requests. A unit can still stop for the owner: the
  first workflow launch in auto mode asks once (the answer is kept in the user settings); writes to protected paths
  such as `.claude/` and `.cargo/` go to the classifier and may be refused, so a unit whose lock set holds them is
  launched only with the owner present; and the classifier pauses auto mode after three refusals in a row or twenty
  in all (permission-modes documentation). The orchestrator session then waits for the owner (§5.3). Without auto
  mode (unavailable to the account or the model), units run only with the owner present: §15 step 1 records which.
- On a subscription within the plan's usage, the main conversation already gets the one-hour TTL. On usage credits, an
  API key or a cloud provider, also set `"promptCacheTtl": "1h"` in the user settings: the orchestrator waits on
  workflows.

## 9. Model routing (R-3)

- `mechanic` and `doc-writer` run on Sonnet; every other role on Opus (`model` in each role file), the STANDARD
  verifier included. A per-call `model` on an `agent()` call is used only for a measured exception. The doc writer
  writes only from verified sources, and the unit's review reads every line it writes (owner, 2026-10-14, R-67).
- **Reasoning effort** (owner, 2026-10-14, R-67): `xhigh` for the roles that judge or design (architect,
  architecture-critic, code-reviewer, verifier, tester, project-analyst) and `high` for the others (developer, mechanic,
  doc-writer, researcher, results-analyst). Each role file sets `effort`, and `unit.js` passes the same value on every
  `agent()` call (`EFFORT`), because a workflow agent with no `effort` inherits the session's.
- **The brief's reason against it.** On ground-truthed retrieval questions the cheaper tier was confidently wrong
  several times where the strongest tier never was, and a confident wrong answer is the defect nobody downstream
  catches. Lower reasoning effort also measured worse. Its rule: the strongest model for every role; downgrade a role
  only after an A/B on at least about 25 ground-truthed items that scores confident-wrong separately from missed (a
  small pilot that "ties" proves nothing).
- **How the risk is held.** The mechanic gives no verdict: it copies the kit's outcome, and the tester (HEAVY) or the
  verifier (STANDARD) checks every gate report against the kit's own files (`DONE`, `summary.tsv`) before relying on it;
  in a LIGHT unit, the orchestrator's merge check of `DONE` (§5.4 step 1) is that audit. Every disagreement is a row of
  `<ORCH>/mechanic-escapes.tsv`: `unit`, `round`, `report`, `kind` (`confident-wrong`: a wrong outcome, head, tree or
  row stated as fact; `missed`: a failing row or a note left out), `detail`.
- **What would change it.** After at least 25 audited gate reports, any `confident-wrong` row is a reason to propose
  returning the mechanic to Opus; the owner rules. Moving any other role off Opus needs the brief's A/B first.

## 10. Resources (R-4)

- **The share.** Half of the logical cores and half of the RAM while the owner works, and never more than profile
  L's daytime limits ([60 §3.15]): the build lanes with their build semaphore (cargo's lock on the lane's target
  directory) and `CARGO_BUILD_JOBS` cap, no rust-analyzer in role worktrees and no LSP (R-102): no unit agent uses
  an LSP query, fuzzers sanitizer-off at no more than two
  targets with `-rss_limit_mb=256`, gate jobs beside the agents within 1 GB in total, and everything refused below
  1.5 GB of free RAM.
- **What the 1 GB covers** (R-5, ruled by the orchestrator on 2026-10-08 on the owner's delegation). [60 §3.15] lists
  "the two build lanes" apart from "gate jobs beside the agents ≤ 1 GB in total", and `xtask/nightly.toml`
  `[window.beside-agents]` applies the 1 GB to the nightly runner's jobs (PLAN WP-05); PLAN §4 lists it among the
  general parallelism limits. The ruling: `cargo xtask gate` and the per-commit gates are build-lane work, bounded by
  the lane's build lock, `CARGO_BUILD_JOBS` (`git config moirai.build-jobs`) and R-4's half of the RAM, with the
  pre-flight's floors before every kit start. The 1 GB binds the nightly-tier jobs run beside the agents. It is
  operational policy (AGENTS.md "Binding rules"). Until the capacity is measured (§15 step 9), at most one unit builds
  at a time; R-23 then allows two units after a trial pair (§4, "Capacity" below). Revisit it if a gate run's peak
  (`peak.txt`) leaves less than 1.5 GB free while the owner works.
- **Build jobs.** `git config moirai.build-jobs` = half the logical cores divided by the number of lanes that may build
  at once (two), until measurement 21 sets the lane cap (`xtask/src/worktree.rs`, `.cargo/config.toml`). Role
  worktrees made after a change get the new value. A unit builds with the `jobs` and `test_threads` of its
  `<ORCH>/<unit>/unit.toml`, through the kit (§7 "The unit config"); the value that `xtask worktree` writes into a role
  worktree is unused.
- **Disk.** Before every gate start, the pre-flight's floor (the unit config's `floor_gb`; the kit's default 25 GB,
  [MP §8.1]) on the headroom: the available space less the growth the directories of `kit/caps.txt` may still take up to their caps.
  They are the four counted directories under the target root (`laneA`, `laneB`, `fuzz`, `mutants`) with the caps
  of `xtask/nightly.toml` `[guard.caps]` (nightly.md §3), as the nightly runner passes them to the guard; a change of
  `[guard.caps]` on `master` is copied into `caps.txt`. With today's caps the headroom on the PC can be 0 (nightly.md
  §7 item 3): §15 step 5 checks it before the first gate. `caps.txt` counts the lanes the slots in use build in, with
  the caps the orchestrator records there (R-26).
- **Commit charge** (R-10). Every kit start refuses while the free commit charge
  (`Win32_OperatingSystem.FreeVirtualMemory`) is below `-CommitFloorGb`: 4 GB by default, operational policy like the
  other floors. The refusal makes no run directory, and the pre-flight line says `verdict=refuse commit-low` when the
  commit charge is the only reason. The mechanic and the tester or the verifier then pause and start again for at most
  30 minutes (§7 "Commands agents run"); after that the unit returns to the orchestrator, which waits for the commit
  charge to recover and relaunches. A gate FAIL caused by the machine, such as an allocation failure in a target the
  unit did not touch while another process held the commit charge, is environmental: the orchestrator re-runs the full
  gate through the kit on the same head, once. A second environmental FAIL is a STOP for the owner.
- **Capacity**: the number of units open at once, measured on the PC (§15 step 9): the largest number whose units'
  peak (one full gate's process tree, from `peak.txt`, plus the orchestrator session's working set while it runs a
  unit) fits in half the RAM while at least 1.5 GB stays free. Builds of units in one lane serialise on cargo's lock;
  the other stages (cut, critique, review) do not build. R-23 sets it at two units after a trial pair: first a docs or
  spec unit beside another unit, both gating in `gate-a` under the kit's lock (§4); then two code units only if RAM
  and D: hold, that is, the pre-flight's floors pass and the trial's `peak.txt` leaves at least 1.5 GB free. An
  audit's tests run (§5.6) counts as one unit.
- **Windows.** No unit runs during an agreed measurement or nightly window (`/private/windows.toml`, nightly.md §2,
  §14).

## 11. Token economy

- Cost is turns times context. Almost all of the token volume is cache re-reads, and most of what is re-read is
  context growing inside one agent; the number of agents is a minor term (spawn, brief and re-orientation).
- **Do not merge stages to save agents.** A merged agent re-reads the first stage's work on every turn of the second,
  which costs more, and merging kills independent refutation. Parallel arms buy wall time, not tokens: run them when
  the inputs or the roles differ. The exceptions are STANDARD's own cut and its verifier (§5.1), where the merged work
  is small and the dropped cross-check found no unique catch in the stage data (each such finding was found twice).
- **Parallel checkers start from one context pack** (§6.1) when they need the same orientation; otherwise each
  re-explores the same files before its first action. The shared prompt prefix (system prompt, AGENTS.md, the
  workflow's header) is already one cache.
- **Keep caches warm**: the one-hour subagent TTL (§8), detached gates with budgets, bounded waits.
- **Logs stay on disk.** A large tool output kept in an agent's context is re-read on every later turn.
- **Hand off through files.** A resume is a commit plus a handoff of at most a page. Split a long agent only at a
  commit, past about a third of its context window.
- **One owner per heavy gate per round**: the mechanic runs the full gate; the developer runs only the per-commit
  gates; the tester or the verifier runs the touched crates' tests, not the full gate.
- **Rounds after the first are delta-scoped**, with mutations by tier (§6.1): a delta round whose delta changed
  non-test code makes one new mutation, which can find the round's only defect while the review says APPROVED; a slim
  round makes none, and its tester checks the flag that made it slim.
- **Checking arms by tier.** HEAVY keeps every arm (critique, triage, the tester's mutations, the review in every round
  that changed non-test code): they catch the defects. LIGHT and STANDARD drop arms as R-23 rules; the trial is
  closed (R-150 ruling 0), and the 1-in-2 audit and the analysis by tier and class (§5.6) watch for an escape, which
  adds or widens a trigger rather than cutting an arm.
- **A small always-loaded floor**: a lean AGENTS.md and memory index; typed agents with small tool sets start much
  lighter than a general-purpose agent.
- **The orchestrator**: workflows return verdicts and paths (at most about 2k tokens); reports are read by section;
  the orchestrator session restarts from `RESUME.md` past about 40 % of its context window.

## 12. Memory

- Claude Code's auto memory lives in `%USERPROFILE%\.claude\projects\<project>\memory\`: a `MEMORY.md` index loaded in
  every session and one file per fact. The project is the session's directory, so the orchestrator's memory is the
  main checkout's. Unit agents run inside the orchestrator session (R-8) and rely on their briefs, never on memory.
- One fact per file (`user`, `feedback`, `project` or `reference`, each with Why and How to apply); the index at one
  short line per file and at most about 15 KB; a "read first" block that holds only the current state line (older
  checkpoints live in the project file).
- An owner ruling is recorded in `RULINGS.md`; a feedback memory points at its number. A measured gotcha is a
  reference memory. Nothing that the repository, its history or `<ORCH>` records is stored again.

## 13. Crash and resume

1. **Orphans.** For every kit run with an `owner.txt` and no `DONE`: if its unit's workflow is not running now (the
   orchestrator session's `/workflows`, the result file), it is an orphan: `stop-gate.ps1 -RunDir <run dir> -Reason
   orphan`. Judge by the unit's workflow, not by process ancestry: kit runs are detached on purpose. An orphan keeps
   spawning builds for hours.
2. **Void outputs.** Gate outputs written before the crash are void; `stop-gate.ps1` archives them as
   `<run dir>.stopped-<time>`. After a machine crash, a corrupt build artifact (a linker or compiler access violation,
   a nonsense link error) is cleaned for that package (`cargo clean -p <package>` with the lane's
   `CARGO_TARGET_DIR`) and rebuilt; the lane directory itself is never deleted.
3. **A worktree left in the middle of `git merge`**: never abort. A developer agent of the unit's role reviews the
   resolved files against both parents (`git show :1:<file>`, `:2:`, `:3:`), in lock-set paths only (a conflict in
   any other path is a STOP), adds them, re-runs the per-commit gates and commits the merge.
4. **Relaunch** each workflow from the session that ran it, with its run id (§6.4), the new state only in the step
   that must re-run.
5. **Rewrite `RESUME.md`** and commit `<ORCH>`.

## 14. Performance measurement

The project measures performance under its protocol ([MP]; [60 §5.2]); the brief's measurement rules map onto it:

- **Quiet windows** are the protocol's idle condition ([MP §2.3]): agreed agent-free windows (`/private/windows.toml`,
  PLAN §5 V4) with no agent session, build, test, load generator or other measurement running. The orchestrator
  launches nothing whose expected run overlaps one, and stops launching before it starts.
- **Count-based runs**: the protocol's tiers, plans and interleaved blocks ([MP §3], [MP §4.3]) fix the processes and
  iterations, not the wall time.
- **Same machine, paired**: the arms are interleaved in one run ([MP §4.1], [MP §4.3]); numbers from different hosts,
  toolchains or conditions are never mixed ([MP §2.1], [MP §7.1]).
- **A "machine was quiet" receipt per process** is worth having, but its pause must stay short beside the samples, or
  it dominates the window's time.
- **The timer** ([MP §4.4], [MP §4.5]): samples far above the timer's resolution need no more repetitions on a faster
  machine.
- Results are judged by a results-analyst against their budgets and gates ([MP §5], [MP §7.3]).

## 15. Local setup

A Claude Code session on the owner's PC follows these steps in order, in the main checkout `D:/claude/moirai`; it then
stays the orchestrator session. Every **STOP** is a question to the owner (in Russian if the owner writes Russian),
asked once, with this session's recommendation; steps that do not depend on the answer go on meanwhile. Every
finding goes into `<ORCH>/inventory.md` (step 1's once step 3 has made `<ORCH>`). The setup was carried out on
2026-10-07 and 2026-10-08 (`inventory.md`). The steps describe a setup under R-8 to R-11; where the first setup
differed, the step says so.

1. **Check the clone and the tools** (read-only, except the fetch).
   - `git rev-parse --show-toplevel` is `D:/claude/moirai`; `git branch --show-current` is `claude/prodolzhai-g331bu`
     (the branch that holds this file); `git status --porcelain` prints nothing.
   - `git fetch origin`; `git rev-parse HEAD` equals `git rev-parse origin/claude/prodolzhai-g331bu` (the message
     that starts this setup has the session fast-forward to it first; any other difference: **STOP**); `git rev-parse
     master` equals `git rev-parse origin/master`. If `master` is behind and `git merge-base --is-ancestor master
     origin/master` holds, **STOP** and propose `git merge --ff-only origin/master` on `master`; any other difference
     is a **STOP** too. A stale `master` would make step 2's merge and every later push (R-2) a non-fast-forward.
   - This session runs in `D:/claude/moirai` with its workspace trust accepted (the dialog appears when Claude Code
     first opens a folder); that trust covers every worktree of the repository (§8).
   - `git config core.hooksPath` is the absolute `D:/claude/moirai/.githooks` and `git config moirai.private-guard` is
     `true` (PLAN §2.5). If not: **STOP** — the owner runs these two commands once per clone, or allows this session
     to.
   - `git config user.name` and `user.email` equal the identity on `master`'s commits
     (`git log -5 --format="%an <%ae>" master`). If not: **STOP**.
   - `git worktree list` and `git branch --list "m0/*"`: every existing worktree and role branch is recorded. An
     existing role worktree or an unmerged `m0/*` branch is open work of an earlier session: it is never touched, and
     no unit is launched for that role until the owner rules.
   - `git config moirai.worktree-root`, `moirai.target-root` and `moirai.build-jobs` (unset means `D:/moirai-wt`,
     `D:/moirai-target` and 6).
   - Claude Code: its executable path and version (tools.md §9; at least 2.1.242), and whether auto mode is available
     (`auto` in the `Shift+Tab` cycle or the status bar of this session; §8 "Permission mode"); the Bash tool is Git
     Bash (`echo $BASH_VERSION`);
     `powershell.exe -NoProfile -Command '$PSVersionTable.PSVersion'` prints 5.1; `git --version` is at least 2.36
     (`git show --remerge-diff`, §6.1).
2. **STOP: merge the branch.** Ask the owner whether `claude/prodolzhai-g331bu` is merged into `master` now, before
   the first unit (this merge is the owner's call, not R-2's), and whether it is then pushed. Units are made from
   `master` and need `.claude/agents/` and `.claude/workflows/` there. With the owner's word: `git switch master`,
   `git merge --no-ff claude/prodolzhai-g331bu`, and `git push origin master` if the owner said so. Steps 3–7 do not
   need the answer; steps 8–12 wait for it.
3. **`<ORCH>`.** Create `D:/orch/moirai` with `embed/`, `kit/` and `kit/locks/`; `git init` there; set the same
   `user.name` and `user.email` as the main checkout; write the `.gitignore` of §3; commit. **STOP: a private backup
   for `<ORCH>`.** Ask whether to add a private remote. The default is none (R-1), and never the public repository;
   continue without one until the owner answers.
4. **`inventory.md`**: the OS edition and build (`cmd /c ver`), logical cores and total RAM (`Get-CimInstance
   Win32_ComputerSystem`), free space on C: and D:, the versions of git, rustup and cargo, Claude Code and PowerShell
   from step 1, the CI (`.github/workflows/pr.yml` runs `cargo xtask gate --ci` on hosted Windows runners), the gate's
   steps (`cargo xtask gate --list`), the existing `.claude/` files, and step 1's worktrees and branches. Facts about
   the machine and the tree only; no owner data.
5. **The kit.** Write every file of Appendix A into `D:/orch/moirai/kit/` exactly as printed (ASCII, CRLF line
   endings), then `budgets.txt` with `gate=30` and `tests=30` (until step 9), `unit-allow.txt` as in §8, and
   `caps.txt`: a comment line naming `master`'s sha, then one line per entry of `xtask/nightly.toml` `[guard.caps]` on
   `master`, `<target root>/<name>=<cap>` (`D:/moirai-target/laneA=40GB`, `laneB`, `fuzz`, `mutants`); the
   orchestrator then keeps the lanes the slots in use build in counted (R-26, §10). Build the guard
   (`cargo build -p moirai-probes-bin --bin guard --locked` with `CARGO_TARGET_DIR=D:/moirai-target/laneA`) and copy
   the executable to `D:/orch/moirai/kit/guard.exe` (the nightly runner keeps its own copy, nightly.md §1). Run
   `powershell.exe -NoProfile -ExecutionPolicy Bypass -File D:/orch/moirai/kit/selftest.ps1`: it must end with
   `selftest: PASS` and every case `ok`. A case that fails is fixed in the kit script and the self-test re-run until
   it passes; the change is recorded in `inventory.md` and reported to the owner, so that Appendix A is corrected by
   an R-HARN change. Record the kit hash (`kit-hash.ps1`) and the self-test's summary line. This step is the first
   install: a re-install after a merged change of Appendix A writes only the scripts and keeps `budgets.txt`,
   `caps.txt`, `unit-allow.txt`, `guard.exe` and `locks/` (§7 "The kit hash"; R-12). Then the pre-flight on
   the real volume: `powershell.exe -NoProfile -ExecutionPolicy Bypass -File D:/orch/moirai/kit/preflight.ps1 -Volume
   D:/moirai-target`, its output line in `inventory.md`. If it refuses `disk-low`: **STOP**, citing nightly.md §7
   item 3, with the headroom from the guard's output and a proposal: the directories under `D:/moirai-target` beside
   the four counted ones (old probe and scratch target directories), each with its size and last write time, that no
   live process uses and that were not written in the last two hours. Only those the owner names are deleted, and
   each deletion is logged (§4); steps 8–12 wait until the pre-flight passes. Commit `<ORCH>`.
6. **Settings and gate worktrees.** `kit/local-settings.ps1 -Worktree D:/claude/moirai -Orch D:/orch/moirai -WtRoot
   D:/moirai-wt` for the main checkout. Also set the main checkout's `.claude/settings.local.json` `env`:
   `CARGO_TARGET_DIR` and `CARGO_BUILD_JOBS` for the orchestrator's own builds (`D:/moirai-target/laneA` and 4 at the
   first setup); unit agents take theirs from the unit config (§7). Restart the session if `<ORCH>` is
   still not readable without a prompt. Then the gate worktrees: `git worktree add --detach D:/moirai-wt/gate-a HEAD`
   and `git worktree add --detach D:/moirai-wt/gate-b HEAD`. The first setup made them before any role worktree,
   because `xtask worktree` writes its deny rules for the worktrees that exist; under R-8 those rules go unused. If
   step 1 found a neutral worktree that earlier sessions used as their gate worktree, record it and ask the owner
   before adding new ones.
7. **`RULINGS.md` and `RESUME.md`.** `RULINGS.md` holds R-1 to R-4 of §2 word for word, with the author identity of
   step 1 written out in R-2, and the later rulings from R-5 (§2); R-5 was ruled on 2026-10-08. `RESUME.md` follows
   the skeleton of §3: the trunk line, no units, "Next" = steps 8–12, "Waiting on the owner" = the open STOPs. Commit
   `<ORCH>`.
8. **The baseline** (on `master`, after steps 2, 5 and 7). Through the kit, in `gate-a` with lane A's target
   directory:
   - `start-gate.ps1 -RunDir D:/orch/moirai/baseline/gate -WorkDir D:/moirai-wt/gate-a -Unit baseline -RunId
     baseline-gate -Kind gate -Detach master -TargetDir D:/moirai-target/laneA -BudgetMin 120 -CmdLine "cargo xtask
     gate"`, then `wait-gate.ps1` until DONE;
   - the whole workspace's tests by test ID at tier `pr`: the same with `-RunDir D:/orch/moirai/baseline/tests
     -RunId baseline-tests -Kind tests -CmdLine "cargo test --workspace --locked
     --message-format=json-render-diagnostics --no-fail-fast --exclude <crate> …"`, with one `--exclude` for each
     crate `cargo xtask host-only --list` prints and each root `xtask/roots.toml` marks present (the gate's
     exclusions, PLAN §2.1);
   - `baseline.tsv`: a first line `# baseline master=<sha> kit=<hash> <UTC time>`, then the `id` and `status`
     columns of the tests run's `summary.tsv`.
   Every `FAILED` row is re-run alone (`cargo test -p <crate> --locked -- <test> --exact`) before it is blamed; a
   gate step that fails is read in its excerpt. Each baseline red is fixed, or quarantined with
   `#[ignore = "<reason class>: <why>"]` at the site, by a unit of the author role that owns the path (authors.md §3):
   the orchestrator never edits a crate. If the baseline has reds: **STOP**, report them with the proposed units; no
   other unit starts before they are closed, and the owner may take the first of them as the trial of step 10.
9. **Capacity** (R-4, §10), from the baseline gate run: its duration (`owner.txt` `started` to DONE's `finished`),
   its peak working set (`peak.txt`), the free RAM at rest, and lane A's target directory size before and after. Set
   `git config moirai.build-jobs` to half the logical cores divided by two; write `budgets.txt` as
   `gate=` and `tests=` three times the measured durations (at least 10 minutes each); compute the capacity of §10,
   taking 1 GB for the orchestrator session's working set while a unit runs, until step 10 measures it. Record all of
   it in `inventory.md` and in `RESUME.md`'s header; the kit hash is unchanged by `budgets.txt`. Commit `<ORCH>`.
10. **The trial unit**: a real typo fix plus a tiny test, through the whole workflow to the merge and the push. Done:
    the trial was `u00-f21-doclinks` (R-6), run under R-7 in a unit session. For a new setup:
    - Find a typo in a path R-HARN-I writes and may read, preferably a message or comment in `xtask/src/` so that a
      unit test can pin the corrected text (`rg` for common misspellings); if none is found, **STOP** and ask for one.
    - Role `r-harn-i`, the WP whose authors.md §2 row covers the file (`WP-02` for `xtask/`). If `m0/r-harn-i` or
      `D:/moirai-wt/r-harn-i` exists (step 1), **STOP** and ask which role the trial uses.
    - Run §5.2 steps 1–10 from this orchestrator session: the spec (the fix and one unit test pinning it; the lock set
      is that one file; acceptance: the new test red-first on the parent, the full gate `PASS`), the worktree, the
      arguments, the embedded copy, the dry run by name, the launch.
    - **STOP: the first launch.** The first workflow launch in auto mode asks once in this session (§8); the owner
      approves it here and checks that the status bar shows auto mode. A session that is not in auto mode: §8
      "Permission mode". Every later prompt or pause of the trial (§5.3), such as a question before a commit, is
      recorded with its cause.
    - Wait (§5.3), then merge (§5.4 steps 1–5), push included, and keep the worktree for one more check:
    - **Relaunch from the journal**: from this orchestrator session, relaunch the same embedded copy with the run id
      of `run_1.txt` and `k` = 2, nothing changed: every agent must return its saved result (`/workflows` shows no
      agent running) and `result_2.json` must equal `result_1.json`.
    - Then §5.4 step 6. Every permission prompt that stopped an agent gets its narrowest rule in `unit-allow.txt`
      (§8). Measure the orchestrator session's working set during the run and correct the capacity of step 9 if
      needed.
11. **The checks** (record each with its evidence):
    - the files exist: AGENTS.md "Agent work", this file, the eleven `.claude/agents/*.md`, `.claude/settings.json`, the
      main checkout's `settings.local.json` with both additional directories; in `<ORCH>`: `inventory.md`,
      `baseline.tsv`, `RESUME.md`, `RULINGS.md`, `kit/` with the self-test passed at the current hash and `caps.txt`,
      `embed/`;
    - the trial: every stage returned a structured answer (the result's fields are set, `/workflows` shows none failed);
      every promised report exists under `<ORCH>/<unit>/` (`baseline_unit.tsv`, `cut.md`, `critique.md`, `impl.md`,
      `gate_r1.md`, `gate_r1/DONE`, `expected_r1.tsv`, `test_r1.md`, `review_r1.md`, and the triage and fix files of any
      later round); no log was pasted into a brief (the prompts in the run's journal carry paths only); the merge's tree
      equals the verified tree; `master` is pushed (`git status -sb` shows it even with `origin/master`); the relaunch
      came back from the journal;
    - the one-hour subagent TTL: after the next session start, at least one subagent transcript of a unit agent
      (under `%USERPROFILE%\.claude\projects\`, the main checkout's project, since unit agents run in the
      orchestrator session) has
      `usage.cache_creation.ephemeral_1h_input_tokens` above 0 (`rg -l "\"ephemeral_1h_input_tokens\":[1-9]"`);
      `/usage` shows the cache statistics from Claude Code 2.1.251.
12. **Report to the owner**: what was created, the STOPs still open, the measured capacity, budgets and kit hash, and
    the first real unit proposed (`RESUME.md` "Next").

## Appendix A. The gate kit

The scripts below are the kit of §7, written into `<ORCH>/kit/` by §15 step 5 exactly as printed, in ASCII with CRLF
line endings, the last line too: the kit hash is over those bytes. They are Windows PowerShell 5.1 scripts;
`.gitattributes`' CRLF rule for `*.ps1` concerns files in the repository, and these live only in `<ORCH>`. A merged
change of this appendix is re-installed as §7 "The kit hash" says. Each script's header states its call, its outputs
and its exit codes. The red-proof of each is the `selftest.ps1` case that names it:

| Script | Red-proof cases in `selftest.ps1` |
|---|---|
| `start-gate.ps1` | `run-dir-reuse-refused`, `start-refused-below-disk-floor`, `lock-released-after-refusal`, `start-refused-without-target-dir`, `start-refused-cmd-metacharacter`, `tests-kind-needs-json-messages`, `start-refused-below-commit-floor`, `start-passes-default-commit-floor`, `busy-work-dir-refused`, `detach-dirty-refused`, `foreign-lockfile-refused`, `lockfile-equal-to-branch-staged-and-switched`, `K1-defaults`, `K1-mismatch`, `K1-unknown`, `K1-sha`, `K1-gatewd`; the control `K1-control` |
| `run-gate.ps1` | `gate-fail-row-exit-0`, `gate-pass-rows-exit-3`, `gate-nothing-exit-0`, `tests-zero`, `tests-missing-expected`, `tests-failed-exit-101`, `tests-unannounced-binary`, `tests-ids-carry-package`, `hang-stopped-by-pid-tree`, `detach-records-head-and-tree`, `lockfile-update-reported`, `summary-stamped-with-kit-hash`, `K1-threads`; the passing controls `gate-pass`, `tests-pass`, `tests-ids-by-name`, `tests-two-packages` |
| `wait-gate.ps1` | `wait-slice-running`, `dead-runner-reported` |
| `stop-gate.ps1` | `stop-gate-archives-and-kills`, `orphan-killed-by-pid`, `lock-released-after-stop` |
| `preflight.ps1` | `preflight-fallback-disk-low`, `preflight-fallback-ram-low`, `preflight-fallback-cap-reserved`, `preflight-no-caps-refused`, `preflight-fallback-commit-low`, `preflight-commit-default-floor`, `preflight-guard-disk-low`, `preflight-guard-ram-low`, `preflight-guard-cap-reserved`, `preflight-guard-commit-low`, `K1-floor`, `K1-defaults`, `K1-mismatch`, `K1-unknown`, `K1-sha`; the controls `preflight-fallback-pass`, `preflight-fallback-cap-control`, `preflight-fallback-commit-control`, `preflight-guard-pass`, `preflight-guard-cap-control`, `preflight-guard-commit-control` |
| `embed.ps1` | `embed-no-marker-refused`, `embed-two-markers-refused`, `embed-writes-lf-copy` |
| `local-settings.ps1` | `local-settings-malformed-refused`, `local-settings-adds-and-keeps`, `local-settings-idempotent` |
| `cargo.ps1` | `K2-env`, `K2-tier`, `K2-missing`, `K2-args`, `K2-sha` |
| `kit-common.ps1`, `kit-hash.ps1` | every case above; `summary-stamped-with-kit-hash`; `K1-unknown` and `K1-sha` (`Read-UnitConfig`) |

`selftest.ps1` is red-proved once by a deliberate defect: change the last line of `selftest-fake.ps1` to `exit 0`;
the case `gate-pass-rows-exit-3` (and others) must then report `FAIL` and the run must end `selftest: FAIL` with exit
1. Restore the line (the kit hash returns to its recorded value) and run it again to `selftest: PASS`.


The focused workdir ownership cases are also run by default. `-WorkdirOwnershipOnly` runs the same rows and verdict
aggregator without the other kit cases. Each row uses a synthetic workdir and, where timing matters, an explicit
barrier in a private script copy.

| Workdir lifecycle | Red-proof cases in `selftest.ps1` |
|---|---|
| Reservation | `workdir-ownership-stale-claim-serialized`, `workdir-ownership-live-and-fresh-busy`, `workdir-ownership-legacy-stale-reclaimed`, `workdir-ownership-refusal-retry` |
| Runner handoff | `workdir-ownership-handoff-runner-first`, `workdir-ownership-handoff-publication-first`, `workdir-ownership-incomplete-runner-receipt-refused`, `workdir-ownership-dispatched-runner-exited` |
| Cleanup and stop | `workdir-ownership-cleanup-old-first`, `workdir-ownership-cleanup-successor-first`, `workdir-ownership-unestablished-stop-refused`, `workdir-ownership-stop-failure-retry` |

### A.1 `kit/kit-common.ps1`

```powershell
# kit-common.ps1 - shared helpers of the moirai gate kit (docs/m0/workflow.md section 7 and Appendix A).
# Dot-sourced by the other kit scripts; never run on its own. Windows PowerShell 5.1; ASCII only.
Set-StrictMode -Version 2.0
$ErrorActionPreference = 'Stop'
$script:Inv = [System.Globalization.CultureInfo]::InvariantCulture

function Get-UtcNow { (Get-Date).ToUniversalTime() }
function Get-UtcText { (Get-UtcNow).ToString('o', $script:Inv) }

function Fail([int]$Code, [string]$Message) {
    [Console]::Error.WriteLine($Message)
    exit $Code
}

function Test-NoSpace([string[]]$Values) {
    foreach ($v in $Values) { if ($null -ne $v -and $v -match '\s') { return $false } }
    return $true
}

function Write-Text([string]$Path, [string]$Text) {
    # UTF-8 without a BOM, LF line endings.
    $enc = New-Object System.Text.UTF8Encoding($false)
    [System.IO.File]::WriteAllText($Path, $Text.Replace("`r`n", "`n"), $enc)
}

function Publish-Once([string]$Path, [string]$Text) {
    # Written in full under a temporary name, then moved into place: a reader never sees a partial file.
    $tmp = $Path + '.tmp'
    Write-Text $tmp $Text
    [System.IO.File]::Move($tmp, $Path)
}

function Read-Lines([string]$Path) {
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) { return @() }
    return @([System.IO.File]::ReadAllLines($Path, [System.Text.Encoding]::UTF8))
}

function Read-KeyValues([string]$Path) {
    $h = @{}
    foreach ($line in (Read-Lines $Path)) {
        $i = $line.IndexOf('=')
        if ($i -gt 0) { $h[$line.Substring(0, $i).Trim()] = $line.Substring($i + 1).Trim() }
    }
    return $h
}

function Read-UnitConfig([string]$Path, [string]$Sha256, [string]$Who) {
    # The unit config <ORCH>/<unit>/unit.toml (docs/m0/workflow.md section 7 "The unit config"): flat TOML lines,
    # each key once and no other key: target_dir and gate_wt (basic strings with no quote, backslash or white space),
    # jobs, test_threads and floor_gb (integers). Its SHA-256 must equal the one the unit's args carry. Anything else
    # exits 2, naming the path, the shas, the key or the line.
    if ([string]::IsNullOrEmpty($Path) -or [string]::IsNullOrEmpty($Sha256)) { Fail 2 "${Who}: -UnitConfig and -UnitConfigSha256 go together" }
    if (-not (Test-Path -LiteralPath $Path -PathType Leaf)) { Fail 2 "${Who}: no unit config $Path" }
    $got = (Get-FileHash -LiteralPath $Path -Algorithm SHA256).Hash.ToLowerInvariant()
    if ($got -ne $Sha256.ToLowerInvariant()) { Fail 2 "${Who}: the unit config $Path has sha256 $got, not $Sha256" }
    $kinds = @{ target_dir = 'string'; gate_wt = 'string'; jobs = 'integer'; test_threads = 'integer'; floor_gb = 'integer' }
    $h = @{}
    foreach ($line in (Read-Lines $Path)) {
        $t = $line.Trim()
        if ($t -eq '' -or $t.StartsWith('#')) { continue }
        $m = [regex]::Match($t, '^([A-Za-z0-9_-]+)\s*=\s*(?:"([^"\\\s]*)"|([0-9]+))$')
        if (-not $m.Success) { Fail 2 "${Who}: not '<key> = <value>' in ${Path}: $t" }
        $k = $m.Groups[1].Value
        if (-not $kinds.ContainsKey($k)) { Fail 2 "${Who}: unknown key $k in $Path" }
        if ($h.ContainsKey($k)) { Fail 2 "${Who}: the key $k twice in $Path" }
        $isText = $m.Groups[2].Success
        if (($kinds[$k] -eq 'string') -ne $isText) { Fail 2 ("${Who}: the key $k in $Path must be a {0}" -f $kinds[$k]) }
        if ($isText) { $h[$k] = $m.Groups[2].Value } else { $h[$k] = $m.Groups[3].Value }
    }
    foreach ($k in $kinds.Keys) { if (-not $h.ContainsKey($k)) { Fail 2 "${Who}: no key $k in $Path" } }
    return $h
}

function Test-SamePath([string]$A, [string]$B) {
    # Paths compared with / for \, no trailing /, case-insensitive (Windows).
    $x = $A.Replace('\', '/').TrimEnd('/')
    $y = $B.Replace('\', '/').TrimEnd('/')
    return [string]::Equals($x, $y, [System.StringComparison]::OrdinalIgnoreCase)
}

function Get-AbsoluteRunPath([string]$Path) {
    $provider = $null
    $drive = $null
    $resolved = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Path, [ref]$provider, [ref]$drive)
    if ($provider.Name -ne 'FileSystem') { throw "run path is outside the FileSystem provider: $Path" }
    return [IO.Path]::GetFullPath($resolved)
}

function Get-WorkdirLock([string]$WorkDir) {
    $key = ($WorkDir.Replace('\', '/').TrimEnd('/').ToLowerInvariant()) -replace '[^a-z0-9]+', '_'
    return Join-Path (Join-Path $PSScriptRoot 'locks') ($key + '.lock')
}

function Enter-WorkdirTransaction([string]$Lock) {
    [void][IO.Directory]::CreateDirectory([IO.Path]::GetDirectoryName($Lock))
    $path = $Lock + '.txn'
    $deadline = [Diagnostics.Stopwatch]::StartNew()
    do {
        try {
            return [IO.File]::Open($path, [IO.FileMode]::OpenOrCreate, [IO.FileAccess]::ReadWrite, [IO.FileShare]::None)
        } catch {
            $cause = $_.Exception.GetBaseException()
            if ($cause -isnot [IO.IOException] -or ($cause.HResult -band 0xffff) -notin @(32, 33)) { throw }
            if ($deadline.ElapsedMilliseconds -ge 5000) { return $null }
            Start-Sleep -Milliseconds 50
        }
    } while ($deadline.ElapsedMilliseconds -lt 5000)
    return $null
}

function Read-OwnershipFields([string]$Path, [bool]$AllowMissing = $false) {
    try { $lines = [IO.File]::ReadAllLines($Path, [Text.Encoding]::UTF8) }
    catch {
        if ($AllowMissing -and $_.Exception.GetBaseException() -is [IO.FileNotFoundException]) { return $null }
        throw
    }
    $fields = @{}
    foreach ($line in $lines) {
        if ($line.Trim() -eq '') { continue }
        $i = $line.IndexOf('=')
        if ($i -le 0) { throw "invalid ownership field in $Path" }
        $key = $line.Substring(0, $i).Trim()
        if ($key -eq '' -or $fields.ContainsKey($key)) { throw "invalid or repeated ownership key in $Path" }
        $fields[$key] = $line.Substring($i + 1).Trim()
    }
    return $fields
}

function Test-OwnershipToken([string]$Value) {
    return $Value -cmatch '^[0-9a-f]{8}(-[0-9a-f]{4}){3}-[0-9a-f]{12}$'
}

function Test-AbsoluteRunPath([string]$Value) {
    return $Value -match '^([a-z]:[\\/]|\\\\[^\\/]+[\\/])'
}

function Test-OwnershipProcess([string]$Id, [string]$Start) {
    $processId = 0
    $time = [DateTime]::MinValue
    return ($Id -match '^[1-9][0-9]*$' -and [int]::TryParse($Id, [ref]$processId) -and
        [DateTime]::TryParseExact($Start, 'o', $script:Inv, [Globalization.DateTimeStyles]::RoundtripKind, [ref]$time) -and
        $time.Kind -eq [DateTimeKind]::Utc)
}

function Read-WorkdirOwner([string]$Lock) {
    $held = Read-OwnershipFields $Lock $true
    if ($null -ne $held -and ($held.ContainsKey('owner_token') -or $held['state'] -eq 'running' -or
            ($held['state'] -eq 'starting' -and $held.ContainsKey('pid')))) {
        if ($held['state'] -cnotin @('starting', 'running') -or -not (Test-OwnershipToken $held['owner_token']) -or
            [string]::IsNullOrEmpty($held['run']) -or -not (Test-AbsoluteRunPath $held['run_dir']) -or
            -not (Test-OwnershipProcess $held['pid'] $held['start'])) {
            throw "malformed current owner in $Lock"
        }
    } elseif ($null -ne $held -and $held.ContainsKey('state') -and $held['state'] -cne 'starting') {
        throw "unexpected owner state in $Lock"
    }
    return $held
}

function Test-WorkdirOwner($Held, [hashtable]$Expected) {
    return ($null -ne $Held -and $Held['state'] -ceq $Expected['state'] -and
        $Held['owner_token'] -ceq $Expected['owner_token'] -and $Held['run'] -ceq $Expected['run'] -and
        (Test-SamePath $Held['run_dir'] $Expected['run_dir']) -and
        $Held['pid'] -ceq $Expected['pid'] -and $Held['start'] -ceq $Expected['start'])
}

function Write-WorkdirOwner([string]$Lock, [hashtable]$Owner, [bool]$Replace) {
    $stage = $Lock + '.' + [Guid]::NewGuid().ToString('N') + '.tmp'
    try {
        $fields = @('state', 'owner_token', 'run', 'run_dir', 'pid', 'start')
        $lines = @($fields | ForEach-Object { '{0}={1}' -f $_, $Owner[$_] })
        Write-Text $stage (($lines -join "`n") + "`n")
        if ($Replace) { [IO.File]::Replace($stage, $Lock, [System.Management.Automation.Language.NullString]::Value) }
        else { [IO.File]::Move($stage, $Lock) }
    } finally { [IO.File]::Delete($stage) }
}

function Remove-WorkdirOwner([string]$Lock, [hashtable]$Expected) {
    if (Test-WorkdirOwner (Read-WorkdirOwner $Lock) $Expected) {
        [IO.File]::Delete($Lock)
    }
}

function Confirm-RunParameters([string]$RunDir, [hashtable]$Parameters) {
    if ([string]::IsNullOrEmpty($Parameters['unit']) -or [string]::IsNullOrEmpty($Parameters['run_id']) -or
        $Parameters['kind'] -notin @('gate', 'tests') -or [string]::IsNullOrEmpty($Parameters['workdir']) -or
        $Parameters['kit'] -cnotmatch '^[0-9a-f]{64}$' -or -not (Test-OwnershipToken $Parameters['owner_token']) -or
        -not (Test-AbsoluteRunPath $Parameters['run_dir']) -or -not (Test-SamePath $RunDir $Parameters['run_dir'])) {
        throw "invalid run parameters in $RunDir"
    }
    $lock = Get-WorkdirLock $Parameters['workdir']
    if ([string]::IsNullOrEmpty($Parameters['lock']) -or -not (Test-SamePath $lock $Parameters['lock'])) {
        throw "invalid workdir lock in $RunDir"
    }
    return $lock
}

function Confirm-RunReceipt([string]$RunDir, [hashtable]$Parameters) {
    $owner = Read-OwnershipFields (Join-Path $RunDir 'owner.txt')
    foreach ($key in @('unit', 'run_id', 'kind', 'kit', 'owner_token')) {
        if ($owner[$key] -cne $Parameters[$key]) { throw "receipt $key differs in $RunDir" }
    }
    if ([string]::IsNullOrEmpty($owner['workdir']) -or -not (Test-SamePath $owner['workdir'] $Parameters['workdir']) -or
        -not (Test-AbsoluteRunPath $owner['run_dir']) -or -not (Test-SamePath $owner['run_dir'] $Parameters['run_dir']) -or
        -not (Test-OwnershipProcess $owner['pid'] $owner['pid_start'])) {
        throw "invalid process or paths in the runner receipt in $RunDir"
    }
    return @{ state = 'running'; owner_token = $owner['owner_token']; run = $owner['run_id'];
        run_dir = $owner['run_dir']; pid = $owner['pid']; start = $owner['pid_start'] }
}

function Get-KitHash {
    # SHA-256 over "name:sha256" of every kit script, sorted by name; stamped into every summary.tsv and DONE.
    $lines = @(Get-ChildItem -LiteralPath $PSScriptRoot -Filter '*.ps1' | Where-Object { -not $_.PSIsContainer } |
        Sort-Object Name | ForEach-Object {
            '{0}:{1}' -f $_.Name, (Get-FileHash -LiteralPath $_.FullName -Algorithm SHA256).Hash.ToLowerInvariant()
        })
    $sha = [System.Security.Cryptography.SHA256]::Create()
    $bytes = [System.Text.Encoding]::UTF8.GetBytes(($lines -join "`n"))
    return (($sha.ComputeHash($bytes) | ForEach-Object { $_.ToString('x2') }) -join '')
}

function Get-ProcStart([int]$Id) {
    # The start time identifies a process together with its PID, so a reused PID is never taken for it.
    $p = Get-Process -Id $Id -ErrorAction SilentlyContinue
    if ($null -eq $p) { return '' }
    try { return $p.StartTime.ToUniversalTime().ToString('o', $script:Inv) } catch { return '' }
}

function Test-SameProcess([string]$Id, [string]$Start) {
    if ([string]::IsNullOrEmpty($Id) -or [string]::IsNullOrEmpty($Start)) { return $false }
    $s = Get-ProcStart ([int]$Id)
    return ($s -ne '' -and $s -eq $Start)
}

function Get-Tree([int]$Root) {
    # The process and its descendants by parent links. A child must not be older than its parent, so a reused
    # parent PID never adopts an unrelated process.
    $all = @(Get-CimInstance -ClassName Win32_Process -Property ProcessId, ParentProcessId, WorkingSetSize, CreationDate)
    $byId = @{}
    $kids = @{}
    foreach ($p in $all) {
        $byId[[int]$p.ProcessId] = $p
        $pp = [int]$p.ParentProcessId
        if (-not $kids.ContainsKey($pp)) { $kids[$pp] = New-Object System.Collections.ArrayList }
        [void]$kids[$pp].Add($p)
    }
    $out = New-Object System.Collections.ArrayList
    if (-not $byId.ContainsKey($Root)) { return ,$out }
    $seen = @{}
    $queue = New-Object System.Collections.Queue
    $queue.Enqueue($byId[$Root])
    while ($queue.Count -gt 0) {
        $p = $queue.Dequeue()
        $id = [int]$p.ProcessId
        if ($seen.ContainsKey($id)) { continue }
        $seen[$id] = $true
        [void]$out.Add($p)
        if ($kids.ContainsKey($id)) {
            foreach ($k in $kids[$id]) {
                if ($null -eq $p.CreationDate -or $null -eq $k.CreationDate -or $k.CreationDate -ge $p.CreationDate) {
                    $queue.Enqueue($k)
                }
            }
        }
    }
    return ,$out
}

function Stop-Tree([int]$Id) {
    # By PID and its descendants (taskkill /T), never by image name: an image-name kill stops every unit's builds.
    $tk = Join-Path $env:SystemRoot 'System32\taskkill.exe'
    $old = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try { $o = (& $tk /PID $Id /T /F 2>&1 | Out-String) } finally { $ErrorActionPreference = $old }
    return $o.Trim()
}

function Invoke-Git([string]$Dir, [string[]]$GitArgs) {
    $old = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try { $out = (& git -C $Dir @GitArgs 2>&1 | Out-String) } finally { $ErrorActionPreference = $old }
    return @{ Code = $LASTEXITCODE; Out = $out.TrimEnd() }
}

function Get-StatusPaths([string]$Dir) {
    # "<XY> <path>" lines of git status --porcelain; Code is git's exit code.
    $st = Invoke-Git $Dir @('status', '--porcelain')
    $lines = @($st.Out -split "`n" | ForEach-Object { $_.TrimEnd() } | Where-Object { $_ -ne '' })
    return @{ Code = $st.Code; Lines = $lines; Paths = @($lines | ForEach-Object { $_.Substring(3).Trim() }) }
}

function Test-OnlyLockfiles($Status) {
    if ($Status.Lines.Count -eq 0) { return $false }
    foreach ($l in $Status.Lines) {
        $p = $l.Substring(3).Trim()
        if ($l.StartsWith('??') -or ($p -ne 'Cargo.lock' -and $p -ne 'fuzz/Cargo.lock')) { return $false }
    }
    return $true
}

function ConvertTo-Field([string]$Text) { return $Text.Replace("`t", ' ').Replace("`r", ' ').Replace("`n", ' ') }

function Get-GateRows([string[]]$Lines) {
    # cargo xtask gate prints "-- <step>: PASS|FAIL (<n> findings, <s> s)" per step and "xtask gate: PASS|FAIL" last.
    $rows = New-Object System.Collections.ArrayList
    $final = ''
    foreach ($l in $Lines) {
        $m = [regex]::Match($l, '^-- (\S+): (PASS|FAIL) \((\d+) findings, ([0-9.]+) s\)\s*$')
        if ($m.Success) {
            [void]$rows.Add([pscustomobject]@{
                Id = $m.Groups[1].Value; Status = $m.Groups[2].Value
                Detail = ('{0} findings, {1} s' -f $m.Groups[3].Value, $m.Groups[4].Value)
            })
            continue
        }
        $f = [regex]::Match($l, '^xtask gate: (PASS|FAIL)\s*$')
        if ($f.Success) { $final = $f.Groups[1].Value }
    }
    return @{ Rows = $rows; Final = $final }
}

function Get-JsonField($Object, [string]$Name) {
    # A property of a parsed JSON object, or $null when it is absent (StrictMode forbids reading a missing one).
    if ($null -eq $Object -or $Object -isnot [System.Management.Automation.PSCustomObject]) { return $null }
    $prop = $Object.PSObject.Properties[$Name]
    if ($null -eq $prop) { return $null }
    return $prop.Value
}

function Get-FileLeaf([string]$Path) { return $Path.Substring([Math]::Max($Path.LastIndexOf('/'), $Path.LastIndexOf('\')) + 1) }

function Get-PackageName([string]$Id) {
    # cargo's package id: "<source url>#[<name>@]<version>" (cargo 1.77 and later) or "<name> <version> (<source>)".
    $h = $Id.LastIndexOf('#')
    if ($h -lt 0) { return @($Id.Trim() -split '\s+')[0] }
    $frag = $Id.Substring($h + 1)
    $at = $frag.IndexOf('@')
    if ($at -gt 0) { return $frag.Substring(0, $at) }
    $url = $Id.Substring(0, $h)
    $q = $url.IndexOf('?')
    if ($q -ge 0) { $url = $url.Substring(0, $q) }
    return (Get-FileLeaf $url.TrimEnd('/'))
}

function Get-ArtifactMaps([string[]]$Lines) {
    # cargo's compiler-artifact messages (cargo test --message-format=json-render-diagnostics): each executable's file
    # name (lower case) -> its package, and each library target's name -> its package, for "Doc-tests <lib>".
    $exe = @{}
    $lib = @{}
    foreach ($l in $Lines) {
        if (-not $l.StartsWith('{"reason":"compiler-artifact"')) { continue }
        try { $j = $l | ConvertFrom-Json } catch { continue }
        $id = [string](Get-JsonField $j 'package_id')
        if ($id -eq '') { continue }
        $pkg = Get-PackageName $id
        $x = Get-JsonField $j 'executable'
        if ($null -ne $x -and [string]$x -ne '') { $exe[(Get-FileLeaf ([string]$x)).ToLowerInvariant()] = $pkg }
        $t = Get-JsonField $j 'target'
        $kinds = @(Get-JsonField $t 'kind' | Where-Object { $null -ne $_ } | ForEach-Object { [string]$_ })
        $isLib = @($kinds | Where-Object { @('lib', 'rlib', 'dylib', 'cdylib', 'staticlib', 'proc-macro') -contains $_ }).Count -gt 0
        $name = [string](Get-JsonField $t 'name')
        if ($isLib -and $name -ne '') {
            $k = $name.Replace('-', '_')
            if (-not $lib.ContainsKey($k) -or $id.Contains('path+file')) { $lib[$k] = $pkg }
        }
    }
    return @{ Exe = $exe; Lib = $lib }
}

function Get-TestRows([string[]]$Lines) {
    # One row per "test <name> ... ok|FAILED|ignored" line, named "<package>|<source>|<test>". The source and the
    # executable come from cargo's "Running <source> (<executable>)" line before it (stdout and stderr in one log, in
    # order), the package from the compiler-artifact message that announced that executable, so two packages with a
    # tests/props.rs are told apart and an id does not depend on the -p set. "Doc-tests <lib>" gives
    # "<package>|doc-tests|<test>". A test binary that no compiler-artifact message announced gets the package
    # "?<executable stem>" (run-gate fails such a run). A repeated id gets "#<n>" in output order.
    $maps = Get-ArtifactMaps $Lines
    $rows = New-Object System.Collections.ArrayList
    $count = @{}
    $target = '?|?'
    foreach ($l in $Lines) {
        if ($l.StartsWith('{')) { continue }
        $r = [regex]::Match($l, '^\s*Running (.+?) \((.+)\)\s*$')
        if ($r.Success) {
            $leaf = Get-FileLeaf $r.Groups[2].Value
            $stem = [regex]::Replace([regex]::Replace($leaf, '\.exe$', ''), '-[0-9a-f]{16}$', '')
            $pkg = '?' + $stem
            if ($maps.Exe.ContainsKey($leaf.ToLowerInvariant())) { $pkg = $maps.Exe[$leaf.ToLowerInvariant()] }
            $target = '{0}|{1}' -f $pkg, $r.Groups[1].Value.Replace('\', '/')
            continue
        }
        $d = [regex]::Match($l, '^\s*Doc-tests (\S+)\s*$')
        if ($d.Success) {
            $c = $d.Groups[1].Value
            $pkg = $c.Replace('_', '-')
            if ($maps.Lib.ContainsKey($c)) { $pkg = $maps.Lib[$c] }
            $target = '{0}|doc-tests' -f $pkg
            continue
        }
        $t = [regex]::Match($l, '^test (.+?) \.\.\. (ok|FAILED|ignored)\b(.*)$')
        if ($t.Success) {
            $id = '{0}|{1}' -f $target, $t.Groups[1].Value
            if ($count.ContainsKey($id)) { $count[$id] = $count[$id] + 1; $id = '{0}#{1}' -f $id, $count[$id] }
            else { $count[$id] = 1 }
            [void]$rows.Add([pscustomobject]@{
                Id = $id; Status = $t.Groups[2].Value; Detail = $t.Groups[3].Value.Trim().TrimStart(',').Trim()
            })
        }
    }
    return ,$rows
}

function Get-Missing($Rows, [string]$ExpectedFile) {
    # Expected ids (one "<id><TAB><status>" or "<id>" per line; "#" starts a comment) absent from the run.
    $have = @{}
    foreach ($r in $Rows) { $have[$r.Id] = $true }
    $missing = New-Object System.Collections.ArrayList
    foreach ($line in (Read-Lines $ExpectedFile)) {
        if ($line.Trim() -eq '' -or $line.StartsWith('#') -or $line.StartsWith("id`t")) { continue }
        $id = $line.Split("`t")[0]
        if (-not $have.ContainsKey($id)) {
            [void]$missing.Add([pscustomobject]@{ Id = $id; Status = 'MISSING'; Detail = 'expected, not run' })
        }
    }
    return ,$missing
}

function ConvertTo-ClaudeAbs([string]$Path) {
    # D:/x/y -> //d/x/y, the absolute-path form of Claude Code permission rules (as xtask worktree writes them).
    $p = $Path.Replace('\', '/').TrimEnd('/')
    if ($p.Length -ge 2 -and $p[1] -eq ':' -and [char]::IsLetter($p[0])) {
        return '//' + [char]::ToLowerInvariant($p[0]) + $p.Substring(2)
    }
    return '/' + $p
}
```

### A.2 `kit/start-gate.ps1`

```powershell
# start-gate.ps1 - start one long gate detached, in its own minimized console, under a time budget
# (docs/m0/workflow.md section 7 and Appendix A).
#
#   powershell.exe -NoProfile -ExecutionPolicy Bypass -File <kit>/start-gate.ps1 -RunDir <new dir> [-WorkDir <dir>]
#     -Unit <unit> -RunId <id> -Kind gate|tests -CmdLine "<command>" [-UnitConfig <unit.toml> -UnitConfigSha256 <hex>]
#     [-Detach <branch>] [-BudgetMin <min>] [-TargetDir <dir>] [-Jobs <n>] [-Expected <tsv>] [-DiskFloorGb <gb>]
#     [-RamFloorGb <gb>] [-CommitFloorGb <gb>] [-Guard <exe>] [-CapsFile <file>]
#
# -UnitConfig <ORCH>/<unit>/unit.toml with its -UnitConfigSha256 (the unit's args carry it; docs/m0/workflow.md
# section 7 "The unit config"): the file must exist, match the sha and parse (kit-common's Read-UnitConfig), else exit
# 2. It supplies -TargetDir and -Jobs, the pre-flight's disk floor (floor_gb, which preflight.ps1 reads from it) and,
# for -Kind gate, -WorkDir (gate_wt); an explicit -TargetDir, -Jobs, -DiskFloorGb or (gate kind) -WorkDir that
# differs from it exits 2. params.txt records unit_config= and test_threads= (both empty without a config); run-gate
# sets RUST_TEST_THREADS from test_threads. Without -UnitConfig, -WorkDir is required and the defaults below hold.
# -Detach <branch> (the gate worktree): under the lock, the work directory must be clean - except Cargo.lock and
# fuzz/Cargo.lock when they equal the branch's, which are then staged - and is switched to the branch tip, detached
# (git switch --detach), as cargo xtask gate --branch requires; the tip is recorded as head.
# The command's words are split on white space (no word may contain a space), and the runner hands them to cmd.exe,
# so none of & | < > ^ % " may appear in them. The run directory must not exist. A tests run of cargo needs
# --message-format=json-render-diagnostics: its test ids take the package from cargo's compiler-artifact messages.
# Defaults: -BudgetMin from <kit>/budgets.txt (<kind>=<minutes>), -TargetDir and -Jobs from the unit config, else from
# CARGO_TARGET_DIR and CARGO_BUILD_JOBS (the orchestrator session's environment, docs/m0/workflow.md section 8),
# -CommitFloorGb 4 (RULINGS R-10), -Guard <kit>/guard.exe, -CapsFile <kit>/caps.txt (the counted directories of the
# pre-flight, preflight.ps1).
# One run per existing workdir key. The .lock record is changed only while its .txn handle is held.
# Writes in the run directory: params.txt and cmd.txt (before the start), PID and owner.txt (after it); the runner
# (run-gate.ps1) writes the rest. Exit codes: 0 started; 1 pre-flight refused (the pre-flight line names its
# reasons); 2 usage or precondition; 6 the work directory is busy (another live run holds its lock).
param(
    [Parameter(Mandatory = $true)][string]$RunDir,
    [string]$WorkDir = '',
    [Parameter(Mandatory = $true)][string]$Unit,
    [Parameter(Mandatory = $true)][string]$RunId,
    [Parameter(Mandatory = $true)][ValidateSet('gate', 'tests')][string]$Kind,
    [Parameter(Mandatory = $true)][string]$CmdLine,
    [string]$Detach = '',
    [double]$BudgetMin = 0,
    [string]$TargetDir = $env:CARGO_TARGET_DIR,
    [string]$Jobs = $env:CARGO_BUILD_JOBS,
    [string]$Expected = '',
    [double]$DiskFloorGb = 25,
    [double]$RamFloorGb = 1.5,
    [double]$CommitFloorGb = 4,
    [string]$Guard = '',
    [string]$CapsFile = '',
    [string]$UnitConfig = '',
    [string]$UnitConfigSha256 = ''
)
. (Join-Path $PSScriptRoot 'kit-common.ps1')

# The unit config (K1): it supplies the target directory, the jobs and, for a gate, the work directory.
$unitCfg = $null
$threads = ''
if ($UnitConfig -ne '' -or $UnitConfigSha256 -ne '') {
    $unitCfg = Read-UnitConfig $UnitConfig $UnitConfigSha256 'start-gate'
    if ($PSBoundParameters.ContainsKey('TargetDir') -and -not (Test-SamePath $TargetDir $unitCfg['target_dir'])) { Fail 2 ("start-gate: -TargetDir {0} differs from the unit config's target_dir {1}" -f $TargetDir, $unitCfg['target_dir']) }
    if ($PSBoundParameters.ContainsKey('Jobs') -and $Jobs -ne $unitCfg['jobs']) { Fail 2 ("start-gate: -Jobs {0} differs from the unit config's jobs {1}" -f $Jobs, $unitCfg['jobs']) }
    if ($PSBoundParameters.ContainsKey('DiskFloorGb') -and $DiskFloorGb -ne [double]$unitCfg['floor_gb']) { Fail 2 ("start-gate: -DiskFloorGb {0} differs from the unit config's floor_gb {1}" -f $DiskFloorGb, $unitCfg['floor_gb']) }
    if ($Kind -eq 'gate' -and $WorkDir -ne '' -and -not (Test-SamePath $WorkDir $unitCfg['gate_wt'])) { Fail 2 ("start-gate: -WorkDir {0} differs from the unit config's gate_wt {1}" -f $WorkDir, $unitCfg['gate_wt']) }
    $TargetDir = $unitCfg['target_dir']
    $Jobs = $unitCfg['jobs']
    $threads = $unitCfg['test_threads']
    if ($Kind -eq 'gate' -and $WorkDir -eq '') { $WorkDir = $unitCfg['gate_wt'] }
}
if ($WorkDir -eq '') { Fail 2 'start-gate: no -WorkDir (a gate takes gate_wt from -UnitConfig; a tests run names its tree)' }
if (-not (Test-NoSpace @($RunDir, $WorkDir, $TargetDir, $Expected, $Unit, $RunId, $PSScriptRoot, $UnitConfig))) {
    Fail 2 'start-gate: paths, the unit and the run id must not contain white space'
}
if (-not (Test-Path -LiteralPath $WorkDir -PathType Container)) { Fail 2 "start-gate: no work directory $WorkDir" }
if ([string]::IsNullOrEmpty($TargetDir)) {
    Fail 2 'start-gate: CARGO_TARGET_DIR is unset: start the gate from the orchestrator session, whose settings set it (docs/m0/workflow.md section 8), or pass -TargetDir'
}
if ($Expected -ne '' -and -not (Test-Path -LiteralPath $Expected -PathType Leaf)) { Fail 2 "start-gate: no expected set $Expected" }
if (Test-Path -LiteralPath $RunDir) { Fail 2 "start-gate: $RunDir exists: every run gets a new directory" }
$argv = @($CmdLine.Trim() -split '\s+' | Where-Object { $_ -ne '' })
if ($argv.Count -lt 1) { Fail 2 'start-gate: empty -CmdLine' }
if ($CmdLine -match '[&|<>^%"]') { Fail 2 'start-gate: -CmdLine must not contain & | < > ^ % or a double quote' }
if ($Kind -eq 'tests' -and (Get-FileLeaf $argv[0]) -match '^cargo(\.exe)?$' -and -not ($argv -contains '--message-format=json-render-diagnostics')) {
    Fail 2 'start-gate: a tests run of cargo needs --message-format=json-render-diagnostics (test ids carry the package)'
}
if ($BudgetMin -le 0) {
    $b = Read-KeyValues (Join-Path $PSScriptRoot 'budgets.txt')
    if (-not $b.ContainsKey($Kind)) { Fail 2 "start-gate: no -BudgetMin and no '$Kind=' line in $PSScriptRoot/budgets.txt" }
    $BudgetMin = [double]::Parse($b[$Kind], $script:Inv)
}
if ($BudgetMin -le 0) { Fail 2 'start-gate: the budget must be positive' }

$lock = Get-WorkdirLock $WorkDir
$guardStream = $null
$reserved = $null
$p = $null
$script:stopCode = 2
function Stop-Start([int]$Code, [string]$Message) {
    $script:stopCode = $Code
    throw $Message
}

try {
    $RunDir = Get-AbsoluteRunPath $RunDir
    $guardStream = Enter-WorkdirTransaction $lock
    if ($null -eq $guardStream) { Fail 6 "start-gate: busy: could not enter the workdir transaction for $WorkDir" }
    $held = Read-WorkdirOwner $lock
    $staleText = ''
    if ($null -ne $held) {
        if ($held.ContainsKey('pid') -and (Test-SameProcess $held['pid'] $held['start'])) {
            Fail 6 ("start-gate: busy: {0} is held by run {1} (PID {2}); wait on it: wait-gate.ps1 -RunDir {3}" -f
                $WorkDir, $held['run'], $held['pid'], $held['run_dir'])
        }
        $pending = -not $held.ContainsKey('pid') -or $held['state'] -eq 'starting'
        if ($pending -and ((Get-UtcNow) - [IO.File]::GetLastWriteTimeUtc($lock)).TotalSeconds -lt 120) {
            Fail 6 "start-gate: busy: a run is starting in $WorkDir"
        }
        $staleText = (Read-Lines $lock) -join '; '
    }
    $starting = @{ state = 'starting'; owner_token = [Guid]::NewGuid().ToString('D'); run = $RunId; run_dir = $RunDir;
        pid = [string]$PID; start = (Get-ProcStart $PID) }
    if (-not (Test-OwnershipProcess $starting['pid'] $starting['start'])) { throw 'could not identify the starter' }
    Write-WorkdirOwner $lock $starting ($null -ne $held)
    $reserved = $starting
    if ($null -ne $held) {
        Add-Content -LiteralPath ($lock + '.log') -Value ('{0} stale lock replaced: {1}' -f (Get-UtcText), $staleText)
    }
    if ($null -ne $guardStream) { $guardStream.Dispose(); $guardStream = $null }

    # The checkout of the gate worktree, under the lock.
    $head = ''
    if ($Detach -ne '') {
        $st = Get-StatusPaths $WorkDir
        if ($st.Code -ne 0) { Stop-Start 2 "start-gate: $WorkDir is not a git work directory" }
        if ($st.Lines.Count -gt 0) {
            if (-not (Test-OnlyLockfiles $st)) { Stop-Start 2 ('start-gate: {0} is not clean: {1}' -f $WorkDir, ($st.Lines -join '; ')) }
            $same = Invoke-Git $WorkDir (@('diff', '--quiet', $Detach, '--') + $st.Paths)
            if ($same.Code -ne 0) { Stop-Start 2 ("start-gate: the lockfiles in {0} differ from {1}'s: the orchestrator rules (docs/m0/workflow.md section 4)" -f $WorkDir, $Detach) }
            $add = Invoke-Git $WorkDir (@('add', '--') + $st.Paths)
            if ($add.Code -ne 0) { Stop-Start 2 ('start-gate: git add failed: {0}' -f $add.Out) }
        }
        $sw = Invoke-Git $WorkDir @('switch', '--detach', $Detach)
        if ($sw.Code -ne 0) { Stop-Start 2 ('start-gate: git switch --detach {0} failed: {1}' -f $Detach, $sw.Out) }
        $h = Invoke-Git $WorkDir @('rev-parse', 'HEAD')
        $t = Invoke-Git $WorkDir @('rev-parse', ($Detach + '^{commit}'))
        if ($h.Code -ne 0 -or $h.Out.Trim() -ne $t.Out.Trim()) { Stop-Start 2 "start-gate: HEAD of $WorkDir is not the tip of $Detach" }
        $head = $h.Out.Trim()
    }

    # The pre-flight: the guard of [MP 8], or the fallback check of the floors.
    $volume = $TargetDir
    if (-not (Test-Path -LiteralPath $volume -PathType Container)) { $volume = Split-Path -Parent $TargetDir }
    $pf = Join-Path $PSScriptRoot 'preflight.ps1'
    if ($null -ne $unitCfg) {
        # The disk floor is the config's floor_gb, which the pre-flight reads from the config itself.
        & $pf -Volume $volume -UnitConfig $UnitConfig -UnitConfigSha256 $UnitConfigSha256 -RamFloorGb $RamFloorGb -CommitFloorGb $CommitFloorGb -Guard $Guard -CapsFile $CapsFile
    } else {
        & $pf -Volume $volume -DiskFloorGb $DiskFloorGb -RamFloorGb $RamFloorGb -CommitFloorGb $CommitFloorGb -Guard $Guard -CapsFile $CapsFile
    }
    $pfCode = $LASTEXITCODE
    if ($pfCode -eq 2) { Stop-Start 2 'start-gate: the pre-flight could not run (exit 2)' }
    if ($pfCode -ne 0) { Stop-Start 1 "start-gate: pre-flight refused (exit $pfCode): nothing started" }

    $hash = Get-KitHash
    New-Item -ItemType Directory -Path $RunDir | Out-Null
    $params = @(
        "unit=$Unit", "run_id=$RunId", "kind=$Kind", "workdir=$WorkDir", "target_dir=$TargetDir", "jobs=$Jobs",
        ('budget_min={0}' -f $BudgetMin.ToString($script:Inv)), "expected=$Expected", "lock=$lock", "kit=$hash", "head=$head",
        "unit_config=$UnitConfig", "test_threads=$threads", "owner_token=$($starting['owner_token'])", "run_dir=$RunDir"
    )
    Write-Text (Join-Path $RunDir 'params.txt') (($params -join "`n") + "`n")
    Write-Text (Join-Path $RunDir 'cmd.txt') (($argv -join "`n") + "`n")

    $guardStream = Enter-WorkdirTransaction $lock
    if ($null -eq $guardStream) { throw "dispatch transaction timed out for $lock" }
    if (-not (Test-WorkdirOwner (Read-WorkdirOwner $lock) $starting)) { throw "starting owner changed in $lock" }
    try {
        $info = New-Object Diagnostics.ProcessStartInfo
        $info.FileName = Join-Path $PSHOME 'powershell.exe'
        $info.Arguments = '-NoProfile -ExecutionPolicy Bypass -File "{0}" -RunDir "{1}"' -f (Join-Path $PSScriptRoot 'run-gate.ps1'), $RunDir
        $info.WorkingDirectory = $ExecutionContext.SessionState.Path.CurrentFileSystemLocation.Path
        $info.UseShellExecute = $true
        $info.WindowStyle = [Diagnostics.ProcessWindowStyle]::Minimized
        $p = [Diagnostics.Process]::Start($info)
        if ($null -eq $p -or $p.HasExited) { throw 'the original runner is unavailable' }
        $runnerId = [string]$p.Id
        $start = $p.StartTime.ToUniversalTime().ToString('o', $script:Inv)
        if (-not (Test-OwnershipProcess $runnerId $start) -or $p.HasExited) { throw 'could not identify the original runner' }
    } catch { throw ("the runner did not start: {0}" -f $_.Exception.Message) }

    $running = @{ state = 'running'; owner_token = $starting['owner_token']; run = $RunId; run_dir = $RunDir;
        pid = $runnerId; start = $start }
    Write-Text (Join-Path $RunDir 'PID') "$runnerId`n"
    $owner = @(
        "unit=$Unit", "run_id=$RunId", "kind=$Kind", "pid=$runnerId", "pid_start=$start", "started=$(Get-UtcText)",
        ('budget_min={0}' -f $BudgetMin.ToString($script:Inv)), "workdir=$WorkDir", "kit=$hash", "head=$head",
        "owner_token=$($running['owner_token'])", "run_dir=$RunDir"
    )
    Write-WorkdirOwner $lock $running $true
    $reserved = $running
    Publish-Once (Join-Path $RunDir 'owner.txt') (($owner -join "`n") + "`n")
    $reserved = $null
} catch {
    $message = $_.Exception.Message
    if ($null -ne $reserved) {
        try {
            if ($null -eq $guardStream) { $guardStream = Enter-WorkdirTransaction $lock }
            if ($null -eq $guardStream) { throw "cleanup transaction timed out for $lock" }
            Remove-WorkdirOwner $lock $reserved
        } catch {
            $message += '; ' + $_.Exception.Message
            $script:stopCode = 2
        }
    }
    Fail $script:stopCode ("start-gate: $message")
} finally {
    if ($null -ne $guardStream) { $guardStream.Dispose() }
    if ($null -ne $p) { $p.Dispose() }
}
Write-Output ('start-gate: started {0} ({1}): runner PID {2}, budget {3} min, run dir {4}, head {5}, kit {6}' -f $RunId, $Kind, $runnerId, $BudgetMin.ToString($script:Inv), $RunDir, $head, $hash)
exit 0
```

### A.3 `kit/run-gate.ps1`

```powershell
# run-gate.ps1 - the detached runner that start-gate.ps1 starts in its own minimized console (docs/m0/workflow.md
# section 7 and Appendix A). Never started by hand.
#
# After the matching receipt and lock authorize this runner, runs cmd.txt through cmd.exe into log.txt,
# under the budget; every 5 s it records the process tree (tree.txt: pid=start) and its peak working set (peak.txt).
# Past the budget it stops the tree by PID (a hang). Then it writes exitcode.txt, summary.tsv (stamped with the kit
# hash) and, last, DONE, which for a -Detach run also carries head, tree (git rev-parse HEAD^{tree}) and lockfile
# (updated when the run left Cargo.lock or fuzz/Cargo.lock changed). Verdicts and exit codes: PASS 0; FAIL 1 (the
# command exited non-zero, a row failed, an expected test is missing, a test binary has no package, or the run
# changed a file other than a lockfile); VACUOUS 7 (nothing to count: no gate rows or zero tests); VOID 8 (the runner
# failed); HANG 124 (past the budget). A test_threads value in params.txt (a unit config's) sets RUST_TEST_THREADS.
param([Parameter(Mandatory = $true)][string]$RunDir)
. (Join-Path $PSScriptRoot 'kit-common.ps1')

$RunDir = Get-AbsoluteRunPath $RunDir
if (-not [IO.Directory]::Exists($RunDir)) { Fail 8 "run-gate: no output directory $RunDir" }
$Par = @{}
$expectedOwner = $null
$log = Join-Path $RunDir 'log.txt'
$verdict = 'VOID'
$final = 8
$cmdExit = ''
$note = ''
$peak = [int64]0
$rows = New-Object System.Collections.ArrayList
$treeSeen = [ordered]@{}
$tree = ''
$lockfile = ''
$changes = ''
function Write-RunSummary {
    $head = '# kit={0} run={1} unit={2} kind={3} verdict={4} exit={5} command_exit={6} peak_ws_bytes={7} finished={8}' -f `
        $hash, $Par['run_id'], $Par['unit'], $Par['kind'], $verdict, $final, $cmdExit, $peak, $finished
    $body = @($rows | ForEach-Object { '{0}{1}{2}{1}{3}' -f (ConvertTo-Field $_.Id), "`t", $_.Status, (ConvertTo-Field $_.Detail) })
    Write-Text (Join-Path $RunDir 'summary.tsv') (((@($head, "id`tstatus`tdetail") + $body) -join "`n") + "`n")
}
function Write-RunDone {
    $done = @("verdict=$verdict", "exit=$final", "command_exit=$cmdExit", "kit=$hash", ('head={0}' -f $Par['head']), "tree=$tree",
        "lockfile=$lockfile", ('changes={0}' -f (ConvertTo-Field $changes)), "finished=$finished", ('note={0}' -f (ConvertTo-Field $note)))
    Publish-Once (Join-Path $RunDir 'DONE') (($done -join "`n") + "`n")
}
try {
    $Par = Read-OwnershipFields (Join-Path $RunDir 'params.txt')
    $lock = Confirm-RunParameters $RunDir $Par
    $admission = Enter-WorkdirTransaction $lock
    if ($null -eq $admission) { throw "runner admission transaction timed out for $lock" }
    try {
        $receipt = Confirm-RunReceipt $RunDir $Par
        $self = [Diagnostics.Process]::GetCurrentProcess()
        try { $selfStart = $self.StartTime.ToUniversalTime().ToString('o', $script:Inv) }
        finally { $self.Dispose() }
        if ($receipt['pid'] -cne [string]$PID -or $receipt['start'] -cne $selfStart -or
            $Par['kit'] -cne (Get-KitHash) -or -not (Test-WorkdirOwner (Read-WorkdirOwner $lock) $receipt)) {
            throw "runner ownership did not match in $RunDir"
        }
        $expectedOwner = $receipt
    } finally { $admission.Dispose() }
    $argv = @(Read-Lines (Join-Path $RunDir 'cmd.txt') | Where-Object { $_ -ne '' })
    $env:CARGO_TARGET_DIR = $Par['target_dir']
    if ($Par['jobs'] -ne '') { $env:CARGO_BUILD_JOBS = $Par['jobs'] }
    if ($Par.ContainsKey('test_threads') -and $Par['test_threads'] -ne '') { $env:RUST_TEST_THREADS = $Par['test_threads'] }
    if ($Par['kind'] -eq 'tests') { $env:MOIRAI_TEST_TIER = 'pr' }
    $app = Get-Command -Name $argv[0] -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($null -eq $app) { throw ('not found: {0}' -f $argv[0]) }
    $words = @('"' + $app.Path + '"') + @($argv | Select-Object -Skip 1)
    $line = '"{0} > "{1}" 2>&1"' -f ($words -join ' '), $log.Replace('/', '\')
    $cmdExe = Join-Path $env:SystemRoot 'System32\cmd.exe'
    $c = Start-Process -FilePath $cmdExe -ArgumentList ('/d /s /c ' + $line) -WorkingDirectory $Par['workdir'] -NoNewWindow -PassThru
    $null = $c.Handle
    Write-Text (Join-Path $RunDir 'child.pid') ("pid={0}`nstart={1}`n" -f $c.Id, (Get-ProcStart $c.Id))
    $budgetMs = [int64]([double]::Parse($Par['budget_min'], $script:Inv) * 60000)
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    $hang = $false
    while (-not $c.WaitForExit(5000)) {
        $ws = [int64]0
        foreach ($p in (Get-Tree $c.Id)) {
            $ws += [int64]$p.WorkingSetSize
            $id = [string]$p.ProcessId
            if (-not $treeSeen.Contains($id)) { $treeSeen[$id] = Get-ProcStart ([int]$p.ProcessId) }
        }
        Write-Text (Join-Path $RunDir 'tree.txt') ((@($treeSeen.Keys | ForEach-Object { '{0}={1}' -f $_, $treeSeen[$_] }) -join "`n") + "`n")
        if ($ws -gt $peak) { $peak = $ws; Write-Text (Join-Path $RunDir 'peak.txt') ("{0}`n" -f $peak) }
        if ($sw.ElapsedMilliseconds -gt $budgetMs) {
            $hang = $true
            $note = 'past the budget; stopped by PID tree: ' + (Stop-Tree $c.Id)
            foreach ($k in @($treeSeen.Keys)) { if (Test-SameProcess $k $treeSeen[$k]) { $null = Stop-Tree ([int]$k) } }
            $null = $c.WaitForExit(60000)
            break
        }
    }
    if ($hang) {
        $verdict = 'HANG'
        $final = 124
    } else {
        $c.WaitForExit()
        $cmdExit = [string]$c.ExitCode
        Write-Text (Join-Path $RunDir 'exitcode.txt') ($cmdExit + "`n")
        $lines = Read-Lines $log
        $failed = 0
        $unknown = 0
        if ($Par['kind'] -eq 'gate') {
            $g = Get-GateRows $lines
            foreach ($r in $g.Rows) { [void]$rows.Add($r) }
            $failed = @($rows | Where-Object { $_.Status -ne 'PASS' }).Count
            $empty = ($rows.Count -eq 0 -or $g.Final -eq '')
            if ($g.Final -eq 'FAIL') { $failed = $failed + 1 }
        } else {
            foreach ($r in (Get-TestRows $lines)) { [void]$rows.Add($r) }
            $empty = ($rows.Count -eq 0)
            if ($Par['expected'] -ne '') { foreach ($r in (Get-Missing $rows $Par['expected'])) { [void]$rows.Add($r) } }
            $failed = @($rows | Where-Object { $_.Status -eq 'FAILED' -or $_.Status -eq 'MISSING' }).Count
            $unknown = @($rows | Where-Object { $_.Id.StartsWith('?') }).Count
        }
        $other = 0
        if ($Par['head'] -ne '') {
            $tr = Invoke-Git $Par['workdir'] @('rev-parse', 'HEAD^{tree}')
            if ($tr.Code -eq 0) { $tree = $tr.Out.Trim() }
            $st = Get-StatusPaths $Par['workdir']
            $changes = ($st.Paths -join ' ')
            $lockfile = 'current'
            foreach ($p in $st.Paths) {
                if ($p -eq 'Cargo.lock' -or $p -eq 'fuzz/Cargo.lock') { $lockfile = 'updated' } else { $other++ }
            }
        }
        if ($cmdExit -ne '0') { $verdict = 'FAIL'; $final = 1; $note = "the command exited $cmdExit" }
        elseif ($other -gt 0) { $verdict = 'FAIL'; $final = 1; $note = "the run changed files other than the lockfiles: $changes" }
        elseif ($empty) { $verdict = 'VACUOUS'; $final = 7; $note = 'nothing to count: a vacuous green is red' }
        elseif ($unknown -gt 0) { $verdict = 'FAIL'; $final = 1; $note = "$unknown test results of binaries no compiler-artifact message announced: run cargo test with --message-format=json-render-diagnostics" }
        elseif ($failed -gt 0) { $verdict = 'FAIL'; $final = 1; $note = "$failed failing or missing rows" }
        else { $verdict = 'PASS'; $final = 0 }
    }
} catch {
    $verdict = 'VOID'
    $final = 8
    $note = 'runner error: ' + $_.Exception.Message
} finally {
    $hash = Get-KitHash
    $finished = Get-UtcText
    Write-RunSummary
    if ($null -eq $expectedOwner) {
        Write-RunDone
    } else {
        try {
            $release = Enter-WorkdirTransaction $lock
            if ($null -eq $release) { throw "runner release transaction timed out for $lock" }
            try {
                Remove-WorkdirOwner $lock $expectedOwner
                Write-RunDone
            } finally { $release.Dispose() }
        } catch {
            $note = "runner release error after $verdict $final ($note): " + $_.Exception.Message
            [Console]::Error.WriteLine($note)
            $verdict = 'VOID'
            $final = 8
            Write-RunSummary
            Write-RunDone
        }
    }
}
exit $final
```

### A.4 `kit/wait-gate.ps1`

```powershell
# wait-gate.ps1 - one bounded wait on a kit run, or on a file (docs/m0/workflow.md section 7 and Appendix A).
#
#   powershell.exe -NoProfile -ExecutionPolicy Bypass -File <kit>/wait-gate.ps1 -RunDir <run dir> [-SliceSec 540]
#   powershell.exe -NoProfile -ExecutionPolicy Bypass -File <kit>/wait-gate.ps1 -File <path> [-SliceSec 540]
#
# Waits at most -SliceSec seconds (keep it below the shell tool's timeout), polling every 5 s, and prints one line.
# Exit codes: 0 DONE (the DONE lines follow; the run's own verdict is in them) or the file exists; 3 still running
# within the budget (call again); 4 past the budget and the grace without DONE: a hang, stop it with stop-gate.ps1;
# 5 the runner is gone without DONE: the run is void, archive it with stop-gate.ps1; 2 usage.
param([string]$RunDir = '', [string]$File = '', [int]$SliceSec = 540, [double]$GraceMin = 5)
. (Join-Path $PSScriptRoot 'kit-common.ps1')

if (($RunDir -eq '') -eq ($File -eq '')) { Fail 2 'wait-gate: give exactly one of -RunDir and -File' }
if ($SliceSec -lt 1) { Fail 2 'wait-gate: -SliceSec must be at least 1' }
$sw = [System.Diagnostics.Stopwatch]::StartNew()
if ($File -ne '') {
    while ($true) {
        if (Test-Path -LiteralPath $File) { Write-Output "wait-gate: present: $File"; exit 0 }
        if ($sw.Elapsed.TotalSeconds -ge $SliceSec) { Write-Output "wait-gate: not yet: $File"; exit 3 }
        Start-Sleep -Seconds 5
    }
}
$done = Join-Path $RunDir 'DONE'
$own = Read-KeyValues (Join-Path $RunDir 'owner.txt')
if (-not $own.ContainsKey('pid')) { Fail 2 "wait-gate: $RunDir has no owner.txt: not a kit run" }
$started = [datetime]::Parse($own['started'], $script:Inv, [System.Globalization.DateTimeStyles]::RoundtripKind)
$budget = [double]::Parse($own['budget_min'], $script:Inv)
while ($true) {
    if (Test-Path -LiteralPath $done) {
        Write-Output ('wait-gate: DONE {0}' -f $own['run_id'])
        Read-Lines $done | ForEach-Object { Write-Output $_ }
        exit 0
    }
    $elapsed = ((Get-UtcNow) - $started.ToUniversalTime()).TotalMinutes
    if (-not (Test-SameProcess $own['pid'] $own['pid_start'])) {
        Start-Sleep -Seconds 2
        if (Test-Path -LiteralPath $done) { continue }
        Write-Output ('wait-gate: DEAD {0}: the runner (PID {1}) is gone without DONE after {2:N1} min: the run is void' -f $own['run_id'], $own['pid'], $elapsed)
        exit 5
    }
    if ($elapsed -gt $budget + $GraceMin) {
        Write-Output ('wait-gate: HANG {0}: {1:N1} min, budget {2} min: stop it with stop-gate.ps1' -f $own['run_id'], $elapsed, $budget)
        exit 4
    }
    if ($sw.Elapsed.TotalSeconds -ge $SliceSec) {
        $peak = (Read-Lines (Join-Path $RunDir 'peak.txt')) -join ''
        Write-Output ('wait-gate: RUNNING {0}: {1:N1} of {2} min, peak working set {3} bytes' -f $own['run_id'], $elapsed, $budget, $peak)
        exit 3
    }
    Start-Sleep -Seconds 5
}
```

### A.5 `kit/stop-gate.ps1`

```powershell
# stop-gate.ps1 - stop a kit run by its own PID tree and archive its outputs as void (docs/m0/workflow.md sections
# 7 and 13, Appendix A).
#
#   powershell.exe -NoProfile -ExecutionPolicy Bypass -File <kit>/stop-gate.ps1 -RunDir <run dir> -Reason "<why>"
#
# Stops the runner, its child and every process the runner recorded in tree.txt, each only while its PID still has
# the recorded start time (a reused PID is never touched), each with its descendants (taskkill /PID /T), never by
# image name. Releases the run's lock, writes STOPPED and renames the run directory to <run dir>.stopped-<UTC time>.
# Exit codes: 0 stopped; 1 retry at the original run path (survivor or ownership error); 2 usage or receipt.
param([Parameter(Mandatory = $true)][string]$RunDir, [Parameter(Mandatory = $true)][string]$Reason)
. (Join-Path $PSScriptRoot 'kit-common.ps1')

try {
    $RunDir = Get-AbsoluteRunPath $RunDir
    $params = Read-OwnershipFields (Join-Path $RunDir 'params.txt')
    $lock = Confirm-RunParameters $RunDir $params
    $expectedOwner = Confirm-RunReceipt $RunDir $params
} catch { Fail 2 ("stop-gate: " + $_.Exception.Message) }
$targets = New-Object System.Collections.ArrayList
[void]$targets.Add(@($expectedOwner['pid'], $expectedOwner['start']))
$child = Read-KeyValues (Join-Path $RunDir 'child.pid')
if (Test-OwnershipProcess $child['pid'] $child['start']) { [void]$targets.Add(@($child['pid'], $child['start'])) }
foreach ($line in (Read-Lines (Join-Path $RunDir 'tree.txt'))) {
    $i = $line.IndexOf('=')
    if ($i -le 0) { continue }
    $processId = $line.Substring(0, $i)
    $start = $line.Substring($i + 1)
    if (Test-OwnershipProcess $processId $start) { [void]$targets.Add(@($processId, $start)) }
}
$killed = New-Object System.Collections.ArrayList
foreach ($t in $targets) {
    if (Test-SameProcess $t[0] $t[1]) { [void]$killed.Add(('{0}: {1}' -f $t[0], (Stop-Tree ([int]$t[0])))) }
}
Start-Sleep -Seconds 2
$alive = @($targets | Where-Object { Test-SameProcess $_[0] $_[1] } | ForEach-Object { $_[0] })
$releaseError = ''
if ($alive.Count -eq 0) {
    try {
        $release = Enter-WorkdirTransaction $lock
        if ($null -eq $release) { throw "stop release transaction timed out for $lock" }
        try { Remove-WorkdirOwner $lock $expectedOwner }
        finally { $release.Dispose() }
    } catch { $releaseError = $_.Exception.Message }
}
$stamp = (Get-UtcNow).ToString('yyyyMMddTHHmmssZ', $script:Inv)
$text = @("reason=$(ConvertTo-Field $Reason)", "stopped=$(Get-UtcText)", ('killed={0}' -f (ConvertTo-Field ($killed -join ' | '))), ('alive={0}' -f ($alive -join ' ')))
if ($releaseError -ne '') { $text += "ownership_error=$(ConvertTo-Field $releaseError)" }
Write-Text (Join-Path $RunDir 'STOPPED') (($text -join "`n") + "`n")
if ($alive.Count -gt 0 -or $releaseError -ne '') {
    Fail 1 ("stop-gate: retry -RunDir {0}; alive: {1}; ownership error: {2}" -f $RunDir, ($alive -join ' '), $releaseError)
}
$leaf = Split-Path -Leaf $RunDir
$newName = '{0}.stopped-{1}' -f $leaf, $stamp
$renamed = $false
for ($i = 0; $i -lt 15 -and -not $renamed; $i++) {
    try { Rename-Item -LiteralPath $RunDir -NewName $newName; $renamed = $true } catch { Start-Sleep -Seconds 2 }
}
if (-not $renamed) { [Console]::Error.WriteLine("stop-gate: could not rename $RunDir (a file is still open); STOPPED is written") }
Write-Output ('stop-gate: {0}: killed {1} tree(s); alive: {2}; archived as {3}' -f $leaf, $killed.Count, $(if ($alive.Count) { $alive -join ' ' } else { 'none' }), $(if ($renamed) { $newName } else { '(not renamed)' }))
exit 0
```

### A.6 `kit/preflight.ps1`

```powershell
# preflight.ps1 - refuse a big build below the RAM, commit-charge or disk floor (docs/m0/workflow.md sections 7 and
# 10, Appendix A).
#
#   powershell.exe -NoProfile -ExecutionPolicy Bypass -File <kit>/preflight.ps1 [-Volume <dir on the work volume>]
#     [-UnitConfig <unit.toml> -UnitConfigSha256 <hex>] [-DiskFloorGb 25] [-RamFloorGb 1.5] [-CommitFloorGb 4]
#     [-Guard <exe>] [-CapsFile <file>] [-InjectFreeGb <gb>] [-InjectRamGb <gb>] [-InjectCommitGb <gb>]
#
# -UnitConfig with its -UnitConfigSha256 (docs/m0/workflow.md section 7 "The unit config", kit-common's
# Read-UnitConfig): the disk floor is its floor_gb, and an explicit -DiskFloorGb that differs exits 2; -Volume defaults
# to its target_dir, or that directory's parent while it does not exist. Without a config, -Volume is required.
#
# The disk floor is on the headroom of [MP 8.1]: the volume's available space less each counted directory's remaining
# growth up to its cap, as the nightly runner counts it. The counted directories and their caps are the lines
# "<absolute dir>=<cap>" of -CapsFile (default <kit>/caps.txt, copied from xtask/nightly.toml [guard.caps]; "#"
# comments; caps in the guard's units, such as 40GB); a missing file or one with no directory is refused (exit 2).
# caps.txt counts the lanes the slots in use build in, with the caps the orchestrator records there (RULINGS R-26).
# With the guard binary (default <kit>/guard.exe, a copy of moirai-probes-bin guard, [MP 8]) it asks the guard:
# guard --volume <dir> --dir <dir> <cap>... --ram-floor <gb>GB --disk-floor <gb>GB, the injections as
# --inject-volume-available and --inject-available-physical. Without it, it reads the volume's available space, the
# directories' sizes (regular files, reparse points not followed) and the available physical memory itself and applies
# the same rule. The commit floor is on the free commit charge (Win32_OperatingSystem.FreeVirtualMemory, RULINGS
# R-10); the guard does not read it, so this script checks it on both paths. The output line carries the verdict, pass
# or refuse <reasons> (ram-low, disk-low, commit-low, or guard when the guard refused), or unreadable, and the field
# commit=<x>GB floor=<y>GB; it says "verdict=refuse commit-low " exactly when the commit charge is the only reason.
# GB is 10^9 bytes ([MP 1.3]). The -Inject options exist to red-prove this script and are never passed by a real run.
# Exit codes: 0 pass; 1 refused; 2 usage or unreadable.
param(
    [string]$Volume = '',
    [double]$DiskFloorGb = 25,
    [double]$RamFloorGb = 1.5,
    [double]$CommitFloorGb = 4,
    [string]$Guard = '',
    [string]$CapsFile = '',
    [double]$InjectFreeGb = -1,
    [double]$InjectRamGb = -1,
    [double]$InjectCommitGb = -1,
    [string]$UnitConfig = '',
    [string]$UnitConfigSha256 = ''
)
. (Join-Path $PSScriptRoot 'kit-common.ps1')

if ($UnitConfig -ne '' -or $UnitConfigSha256 -ne '') {
    $unitCfg = Read-UnitConfig $UnitConfig $UnitConfigSha256 'preflight'
    if ($PSBoundParameters.ContainsKey('DiskFloorGb') -and $DiskFloorGb -ne [double]$unitCfg['floor_gb']) { Fail 2 ("preflight: -DiskFloorGb {0} differs from the unit config's floor_gb {1}" -f $DiskFloorGb, $unitCfg['floor_gb']) }
    $DiskFloorGb = [double]$unitCfg['floor_gb']
    if ($Volume -eq '') {
        $Volume = $unitCfg['target_dir']
        if (-not (Test-Path -LiteralPath $Volume -PathType Container)) { $Volume = Split-Path -Parent $Volume }
    }
}
if ($Volume -eq '') { Fail 2 'preflight: no -Volume (and no -UnitConfig to take it from)' }
if (-not (Test-Path -LiteralPath $Volume -PathType Container)) { Fail 2 "preflight: no directory $Volume" }
if ($Guard -eq '') { $Guard = Join-Path $PSScriptRoot 'guard.exe' }
if ($CapsFile -eq '') { $CapsFile = Join-Path $PSScriptRoot 'caps.txt' }
function Format-Gb([double]$Gb) { return [string]::Format($script:Inv, '{0}GB', $Gb) }
function ConvertFrom-Quantity([string]$Text) {
    # A byte quantity of [MP 8.2]: a decimal number and an optional unit.
    $m = [regex]::Match($Text.Trim(), '^([0-9]+(?:\.[0-9]+)?)(B|KB|MB|GB|TB|KiB|MiB|GiB|TiB)?$')
    if (-not $m.Success) { return -1 }
    $u = @{ '' = 1; 'B' = 1; 'KB' = 1e3; 'MB' = 1e6; 'GB' = 1e9; 'TB' = 1e12; 'KiB' = 1024; 'MiB' = 1048576; 'GiB' = 1073741824; 'TiB' = 1099511627776 }
    return [double]::Parse($m.Groups[1].Value, $script:Inv) * [double]$u[$m.Groups[2].Value]
}
function Get-DirBytes([string]$Path) {
    # The logical lengths of the regular files below Path; a missing directory is 0, a vanished entry counts 0.
    if (-not (Test-Path -LiteralPath $Path -PathType Container)) { return [double]0 }
    $sum = [double]0
    $stack = New-Object System.Collections.Stack
    $stack.Push((New-Object System.IO.DirectoryInfo($Path)))
    while ($stack.Count -gt 0) {
        $d = $stack.Pop()
        try { $entries = @($d.EnumerateFileSystemInfos()) } catch [System.IO.DirectoryNotFoundException] { continue }
        foreach ($e in $entries) {
            if (($e.Attributes -band [System.IO.FileAttributes]::ReparsePoint) -ne 0) { continue }
            if ($e -is [System.IO.DirectoryInfo]) { $stack.Push($e); continue }
            try { $sum += [double]$e.Length } catch [System.IO.FileNotFoundException] { }
        }
    }
    return $sum
}

if (-not (Test-Path -LiteralPath $CapsFile -PathType Leaf)) { Fail 2 "preflight: no caps file $CapsFile (docs/m0/workflow.md section 15 step 5)" }
$caps = New-Object System.Collections.ArrayList
foreach ($line in (Read-Lines $CapsFile)) {
    $t = $line.Trim()
    if ($t -eq '' -or $t.StartsWith('#')) { continue }
    $i = $t.LastIndexOf('=')
    if ($i -le 0) { Fail 2 "preflight: not '<dir>=<cap>' in ${CapsFile}: $t" }
    $bytes = ConvertFrom-Quantity $t.Substring($i + 1)
    if ($bytes -lt 0) { Fail 2 "preflight: not a byte quantity in ${CapsFile}: $t" }
    [void]$caps.Add([pscustomobject]@{ Dir = $t.Substring(0, $i).Trim(); Cap = $t.Substring($i + 1).Trim(); Bytes = $bytes })
}
if ($caps.Count -eq 0) { Fail 2 "preflight: $CapsFile names no counted directory" }

# The free commit charge (RULINGS R-10), in kilobytes; read here because the guard does not read it.
try {
    if ($InjectCommitGb -ge 0) { $commit = [double]$InjectCommitGb * 1e9 }
    else { $commit = [double](Get-CimInstance -ClassName Win32_OperatingSystem).FreeVirtualMemory * 1024 }
} catch { Fail 2 ('preflight: a reading failed: {0}' -f $_.Exception.Message) }
$commitLow = ($commit -lt $CommitFloorGb * 1e9)

if (Test-Path -LiteralPath $Guard -PathType Leaf) {
    $a = @('--volume', $Volume)
    foreach ($c in $caps) { $a += @('--dir', $c.Dir, $c.Cap) }
    $a += @('--ram-floor', (Format-Gb $RamFloorGb), '--disk-floor', (Format-Gb $DiskFloorGb))
    if ($InjectFreeGb -ge 0) { $a += @('--inject-volume-available', (Format-Gb $InjectFreeGb)) }
    if ($InjectRamGb -ge 0) { $a += @('--inject-available-physical', (Format-Gb $InjectRamGb)) }
    $old = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try { $out = (& $Guard @a 2>&1 | Out-String) } finally { $ErrorActionPreference = $old }
    $code = $LASTEXITCODE
    $why = New-Object System.Collections.ArrayList
    if ($code -ne 0) { [void]$why.Add('guard') }
    if ($commitLow) { [void]$why.Add('commit-low') }
    $verdict = 'pass'
    if ($code -eq 2) { $verdict = 'unreadable' }
    elseif ($why.Count -gt 0) { $verdict = 'refuse ' + ($why -join ',') }
    Write-Output ([string]::Format($script:Inv, 'preflight: source=guard verdict={0} exit={1} dirs={2} commit={3:F2}GB floor={4}GB {5}', $verdict, $code, $caps.Count, ($commit / 1e9), $CommitFloorGb, (ConvertTo-Field $out.Trim())))
    if ($code -eq 2) { exit 2 }
    if ($why.Count -gt 0) { exit 1 }
    exit 0
}

try {
    if ($InjectFreeGb -ge 0) { $free = [double]$InjectFreeGb * 1e9 }
    else {
        $root = [System.IO.Path]::GetPathRoot((Resolve-Path -LiteralPath $Volume).ProviderPath)
        $free = [double](New-Object System.IO.DriveInfo($root)).AvailableFreeSpace
    }
    if ($InjectRamGb -ge 0) { $ram = [double]$InjectRamGb * 1e9 }
    else { $ram = [double](Get-CimInstance -ClassName Win32_OperatingSystem).FreePhysicalMemory * 1024 }
    $reserved = [double]0
    foreach ($c in $caps) { $reserved += [Math]::Max([double]0, $c.Bytes - (Get-DirBytes $c.Dir)) }
} catch { Fail 2 ('preflight: a reading failed: {0}' -f $_.Exception.Message) }
$headroom = [Math]::Max([double]0, $free - $reserved)
$refuse = New-Object System.Collections.ArrayList
if ($ram -lt $RamFloorGb * 1e9) { [void]$refuse.Add('ram-low') }
if ($headroom -lt $DiskFloorGb * 1e9) { [void]$refuse.Add('disk-low') }
if ($commitLow) { [void]$refuse.Add('commit-low') }
$verdict = 'pass'
if ($refuse.Count -gt 0) { $verdict = 'refuse ' + ($refuse -join ',') }
Write-Output ([string]::Format($script:Inv, 'preflight: source=fallback verdict={0} ram={1:F2}GB floor={2}GB commit={3:F2}GB floor={4}GB available={5:F2}GB reserved={6:F2}GB headroom={7:F2}GB floor={8}GB dirs={9} volume={10}', $verdict, ($ram / 1e9), $RamFloorGb, ($commit / 1e9), $CommitFloorGb, ($free / 1e9), ($reserved / 1e9), ($headroom / 1e9), $DiskFloorGb, $caps.Count, $Volume))
if ($refuse.Count -gt 0) { exit 1 }
exit 0
```

### A.7 `kit/embed.ps1`

```powershell
# embed.ps1 - make the per-launch copy of a workflow script with its arguments embedded (docs/m0/workflow.md
# section 6, Appendix A).
#
#   powershell.exe -NoProfile -ExecutionPolicy Bypass -File <kit>/embed.ps1 -Script <repo>/.claude/workflows/unit.js
#     -ArgsFile <ORCH>/embed/args_<unit>.json -Out <ORCH>/embed/<unit>.js
#
# Replaces the one line that starts "const A = args || {}" with "const A = <the JSON object>", keeps every other
# line, and writes the copy as UTF-8 without a BOM with LF line endings (the workflow runtime rejects CR as a hidden
# control character). Exit codes: 0 written; 2 usage, the args file is not one JSON object, or the marker line is
# missing or repeated.
param(
    [Parameter(Mandatory = $true)][string]$Script,
    [Parameter(Mandatory = $true)][string]$ArgsFile,
    [Parameter(Mandatory = $true)][string]$Out
)
. (Join-Path $PSScriptRoot 'kit-common.ps1')

if (-not (Test-Path -LiteralPath $Script -PathType Leaf)) { Fail 2 "embed: no script $Script" }
if (-not (Test-Path -LiteralPath $ArgsFile -PathType Leaf)) { Fail 2 "embed: no args file $ArgsFile" }
$src = [System.IO.File]::ReadAllText($Script, [System.Text.Encoding]::UTF8).Replace("`r`n", "`n")
$json = [System.IO.File]::ReadAllText($ArgsFile, [System.Text.Encoding]::UTF8).Replace("`r`n", "`n").Trim()
if (-not $json.StartsWith('{') -or -not $json.EndsWith('}')) { Fail 2 "embed: $ArgsFile must hold one JSON object" }
try { $null = $json | ConvertFrom-Json } catch { Fail 2 "embed: $ArgsFile is not JSON: $($_.Exception.Message)" }
$rx = New-Object System.Text.RegularExpressions.Regex('^const A = args \|\| \{\}.*$', [System.Text.RegularExpressions.RegexOptions]::Multiline)
$found = $rx.Matches($src)
if ($found.Count -ne 1) { Fail 2 ("embed: expected exactly one line starting 'const A = args || {{}}' in {0}, found {1}" -f $Script, $found.Count) }
$m = $found[0]
$line = 'const A = ' + $json + ' // EMBEDDED by kit/embed.ps1 from ' + $ArgsFile.Replace('\', '/')
$text = $src.Substring(0, $m.Index) + $line + $src.Substring($m.Index + $m.Length)
if ($text.Contains("`r")) { Fail 2 'embed: the copy would contain CR' }
if (([regex]::Matches($text, '(?m)^const A = \{')).Count -ne 1) { Fail 2 'embed: the copy does not hold exactly one embedded argument object' }
Write-Text $Out $text
Write-Output ('embed: wrote {0} ({1} bytes) from {2} and {3}' -f $Out, ([System.Text.Encoding]::UTF8.GetByteCount($text)), $Script, $ArgsFile)
exit 0
```

### A.8 `kit/local-settings.ps1`

```powershell
# local-settings.ps1 - add the workflow's local keys to a checkout's .claude/settings.local.json, keeping every key
# and rule already there (docs/m0/workflow.md sections 8 and 15, Appendix A). Under RULINGS R-8 and R-9 it is run for
# the main checkout only (section 15 step 6).
#
#   powershell.exe -NoProfile -ExecutionPolicy Bypass -File <kit>/local-settings.ps1 -Worktree <checkout>
#     -Orch <ORCH> -WtRoot <worktree root> [-AllowFile <kit>/unit-allow.txt]
#
# Adds: permissions.additionalDirectories <ORCH> and <worktree root>; the allow rules of -AllowFile (one per line,
# "#" comments); and, for every Read deny rule that `cargo xtask worktree` wrote for this checkout's own path, the
# same pattern under <worktree root>/** and <ORCH>/**, so the role's deny_read also covers the gate worktrees and
# every scratch worktree made later (PLAN 3.1 "Mechanics"); for such a role also Read denies of <ORCH>/baseline.tsv
# and <ORCH>/baseline/**, whose test names span every crate (a unit reads its own baseline_unit.tsv). Creates the
# file when it is missing (the main checkout).
# Idempotent. Exit codes: 0 written and verified; 1 the verification failed; 2 usage or the file is not JSON.
param(
    [Parameter(Mandatory = $true)][string]$Worktree,
    [Parameter(Mandatory = $true)][string]$Orch,
    [Parameter(Mandatory = $true)][string]$WtRoot,
    [string]$AllowFile = ''
)
. (Join-Path $PSScriptRoot 'kit-common.ps1')

function Get-Prop($o, [string]$n) {
    if ($null -ne $o -and $null -ne $o.PSObject.Properties[$n]) { return $o.$n }
    return $null
}
function Set-Prop($o, [string]$n, $v) {
    if ($null -ne $o.PSObject.Properties[$n]) { $o.$n = $v } else { $o | Add-Member -NotePropertyName $n -NotePropertyValue $v }
}
function Get-List($o, [string]$n) { return @(@(Get-Prop $o $n) | Where-Object { $null -ne $_ } | ForEach-Object { [string]$_ }) }
function Add-Unique([System.Collections.ArrayList]$List, [string]$Item) { if (-not ($List -contains $Item)) { [void]$List.Add($Item) } }

if (-not (Test-Path -LiteralPath $Worktree -PathType Container)) { Fail 2 "local-settings: no checkout $Worktree" }
if ($AllowFile -eq '') { $AllowFile = Join-Path $PSScriptRoot 'unit-allow.txt' }
$dir = Join-Path $Worktree '.claude'
$file = Join-Path $dir 'settings.local.json'
if (Test-Path -LiteralPath $file) {
    $raw = [System.IO.File]::ReadAllText($file, [System.Text.Encoding]::UTF8)
    try { $j = $raw | ConvertFrom-Json } catch { Fail 2 "local-settings: $file is not JSON" }
    if ($null -eq $j -or $j -isnot [System.Management.Automation.PSCustomObject]) { Fail 2 "local-settings: $file is not a JSON object" }
} else {
    if (-not (Test-Path -LiteralPath $dir)) { New-Item -ItemType Directory -Path $dir | Out-Null }
    $j = New-Object psobject
}
$perm = Get-Prop $j 'permissions'
if ($null -eq $perm) { $perm = New-Object psobject; Set-Prop $j 'permissions' $perm }
$oldDeny = @(Get-List $perm 'deny')
$oldAllow = @(Get-List $perm 'allow')
$oldDirs = @(Get-List $perm 'additionalDirectories')
$oldEnv = Get-Prop $j 'env'
$envBefore = ''
if ($null -ne $oldEnv) { $envBefore = ($oldEnv | ConvertTo-Json -Compress -Depth 5) }

$deny = New-Object System.Collections.ArrayList
foreach ($r in $oldDeny) { Add-Unique $deny $r }
$prefix = 'Read(' + (ConvertTo-ClaudeAbs $Worktree) + '/'
$added = New-Object System.Collections.ArrayList
foreach ($r in $oldDeny) {
    if ($r.StartsWith($prefix, [System.StringComparison]::OrdinalIgnoreCase) -and $r.EndsWith(')')) {
        $glob = $r.Substring($prefix.Length, $r.Length - $prefix.Length - 1)
        foreach ($root in @($WtRoot, $Orch)) {
            $rule = 'Read(' + (ConvertTo-ClaudeAbs $root) + '/**/' + $glob + ')'
            Add-Unique $deny $rule
            Add-Unique $added $rule
        }
    }
}
if ($added.Count -gt 0) {
    foreach ($rule in @(('Read(' + (ConvertTo-ClaudeAbs $Orch) + '/baseline.tsv)'), ('Read(' + (ConvertTo-ClaudeAbs $Orch) + '/baseline/**)'))) {
        Add-Unique $deny $rule
        Add-Unique $added $rule
    }
}
$allow = New-Object System.Collections.ArrayList
foreach ($r in $oldAllow) { Add-Unique $allow $r }
$wantAllow = @(Read-Lines $AllowFile | ForEach-Object { $_.Trim() } | Where-Object { $_ -ne '' -and -not $_.StartsWith('#') })
foreach ($r in $wantAllow) { Add-Unique $allow $r }
$dirs = New-Object System.Collections.ArrayList
foreach ($d in $oldDirs) { Add-Unique $dirs $d }
$wantDirs = @($Orch.Replace('\', '/').TrimEnd('/'), $WtRoot.Replace('\', '/').TrimEnd('/'))
foreach ($d in $wantDirs) { Add-Unique $dirs $d }

Set-Prop $perm 'deny' ([object[]]$deny.ToArray())
Set-Prop $perm 'allow' ([object[]]$allow.ToArray())
Set-Prop $perm 'additionalDirectories' ([object[]]$dirs.ToArray())
Write-Text $file (($j | ConvertTo-Json -Depth 10) + "`n")

# Verify by reading the file back.
try { $v = [System.IO.File]::ReadAllText($file, [System.Text.Encoding]::UTF8) | ConvertFrom-Json } catch { Fail 1 "local-settings: $file does not read back as JSON" }
$vp = Get-Prop $v 'permissions'
$vDeny = @(Get-List $vp 'deny')
$vAllow = @(Get-List $vp 'allow')
$vDirs = @(Get-List $vp 'additionalDirectories')
$problems = New-Object System.Collections.ArrayList
foreach ($r in (@($oldDeny) + @($added))) { if (-not ($vDeny -contains $r)) { [void]$problems.Add("deny lost: $r") } }
foreach ($r in (@($oldAllow) + @($wantAllow))) { if (-not ($vAllow -contains $r)) { [void]$problems.Add("allow lost: $r") } }
foreach ($d in (@($oldDirs) + @($wantDirs))) { if (-not ($vDirs -contains $d)) { [void]$problems.Add("directory lost: $d") } }
$vEnv = Get-Prop $v 'env'
$envAfter = ''
if ($null -ne $vEnv) { $envAfter = ($vEnv | ConvertTo-Json -Compress -Depth 5) }
if ($envAfter -ne $envBefore) { [void]$problems.Add('env changed') }
if ($problems.Count -gt 0) { Fail 1 ('local-settings: verification failed: ' + ($problems -join '; ')) }
Write-Output ('local-settings: {0}: {1} deny rules ({2} added under the roots), {3} allow rules, directories {4}' -f $file, $vDeny.Count, $added.Count, $vAllow.Count, ($vDirs -join ', '))
exit 0
```

### A.9 `kit/kit-hash.ps1`

```powershell
# kit-hash.ps1 - print the kit's hash (docs/m0/workflow.md section 7, Appendix A): the value every summary.tsv and
# DONE carries. A gate verdict counts only when its kit hash equals this value.
. (Join-Path $PSScriptRoot 'kit-common.ps1')
Write-Output (Get-KitHash)
exit 0
```

### A.10 `kit/selftest-fake.ps1`

```powershell
# selftest-fake.ps1 - the stand-in command of selftest.ps1 (docs/m0/workflow.md Appendix A): prints the lines of a
# file, appends a line to -Touch (to change a tracked file), sleeps, and exits with the given code. Never used by a
# real run.
param([string]$Lines = '', [int]$Code = 0, [int]$SleepSec = 0, [string]$Touch = '')
if ($Lines -ne '') { foreach ($l in [System.IO.File]::ReadAllLines($Lines)) { [Console]::Out.WriteLine($l) } }
if ($Touch -ne '') { [System.IO.File]::AppendAllText($Touch, "# touched by selftest-fake`n") }
if ($SleepSec -gt 0) { Start-Sleep -Seconds $SleepSec }
exit $Code
```

### A.11 `kit/selftest.ps1`

```powershell
# selftest.ps1 - red-prove every kit script (docs/m0/workflow.md section 7 and Appendix A).
#
#   powershell.exe -NoProfile -ExecutionPolicy Bypass -File <kit>/selftest.ps1 [-WorkdirOwnershipOnly]
#
# Runs each script the way an agent does (powershell.exe -File) on synthetic inputs under
# <kit>/selftest-runs/<UTC time>/ and checks its exit code and outputs: a failing row must give a non-zero exit even
# when the command itself exits 0, zero rows or zero tests must not pass, a missing expected test must fail, test ids
# must carry the package, a hang must be stopped by its PID tree, a busy work directory must be refused, and the
# pre-flight must refuse below its floors (disk, RAM and the commit charge), counting the reserve of the capped
# directories, the unit config must be checked and applied (K1-*), and the cargo wrapper must set the config's
# environment and pass its arguments intact (K2-*). Prints one line per case and "selftest: PASS" or "selftest: FAIL". Exit codes: 0 every case behaved;
# 1 a case misbehaved. Takes about three minutes. Never run beside a unit's gate in the same work directory.
param([switch]$WorkdirOwnershipOnly)
. (Join-Path $PSScriptRoot 'kit-common.ps1')

$K = $PSScriptRoot
$PS = Join-Path $PSHOME 'powershell.exe'
$base = Join-Path $K ('selftest-runs\' + (Get-UtcNow).ToString('yyyyMMddTHHmmssZ', $script:Inv))
New-Item -ItemType Directory -Path $base | Out-Null
$results = New-Object System.Collections.ArrayList
$script:n = 0
$capDir = Join-Path $base 'capdir'
New-Item -ItemType Directory -Path $capDir | Out-Null
$caps = Join-Path $base 'caps.txt'
Write-Text $caps "# selftest: one empty counted directory with a negligible cap`n$capDir=1MB`n"
$caps10 = Join-Path $base 'caps-10.txt'
Write-Text $caps10 "$capDir=10GB`n"

function Invoke-Kit([string]$Name, [string[]]$KitArgs) {
    $old = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try { $out = (& $PS -NoProfile -ExecutionPolicy Bypass -File (Join-Path $K $Name) @KitArgs 2>&1 | Out-String) } finally { $ErrorActionPreference = $old }
    return @{ Code = $LASTEXITCODE; Out = $out.Trim() }
}
function Add-Result([string]$Case, [string]$Expected, [string]$Got, [bool]$Ok) {
    [void]$results.Add([pscustomobject]@{ Case = $Case; Expected = $Expected; Got = $Got; Ok = $Ok })
    $mark = 'ok  '
    if (-not $Ok) { $mark = 'FAIL' }
    [Console]::Out.WriteLine(('{0} {1}: expected {2}, got {3}' -f $mark, $Case, $Expected, $Got))
}
function New-Lines([string]$Name, [string[]]$Lines) {
    $p = Join-Path $base ($Name + '.lines')
    Write-Text $p (($Lines -join "`n") + "`n")
    return $p
}
function Get-FakeCmd([string]$LinesFile, [int]$Code, [int]$SleepSec, [string]$Touch = '') {
    $c = '{0} -NoProfile -ExecutionPolicy Bypass -File {1} -Code {2} -SleepSec {3}' -f $PS, (Join-Path $K 'selftest-fake.ps1'), $Code, $SleepSec
    if ($LinesFile -ne '') { $c = $c + ' -Lines ' + $LinesFile }
    if ($Touch -ne '') { $c = $c + ' -Touch ' + $Touch }
    return $c
}
function Start-Detached([string]$Case, [string]$Repo, [string]$Branch, [string]$Touch = '') {
    $run = Join-Path $base ('run-' + $Case)
    $a = @('-RunDir', $run, '-WorkDir', $Repo, '-Unit', 'selftest', '-RunId', ('selftest-' + $Case), '-Kind', 'gate',
        '-CmdLine', (Get-FakeCmd (New-Lines $Case $pass) 0 0 $Touch), '-Detach', $Branch, '-BudgetMin', '2',
        '-TargetDir', $base, '-DiskFloorGb', '0', '-RamFloorGb', '0', '-CommitFloorGb', '0', '-CapsFile', $caps)
    return @{ Run = $run; Start = (Invoke-Kit 'start-gate.ps1' $a) }
}
function Start-Fake([string]$Case, [string]$Kind, [string]$LinesFile, [int]$Code, [int]$SleepSec, [double]$Budget, [string]$Work = '', [string]$Expected = '') {
    $script:n++
    if ($Work -eq '') { $Work = Join-Path $base ('work' + $script:n); New-Item -ItemType Directory -Path $Work | Out-Null }
    $run = Join-Path $base ('run-' + $Case)
    $a = @('-RunDir', $run, '-WorkDir', $Work, '-Unit', 'selftest', '-RunId', ('selftest-' + $Case), '-Kind', $Kind,
        '-CmdLine', (Get-FakeCmd $LinesFile $Code $SleepSec), '-BudgetMin', $Budget.ToString($script:Inv),
        '-TargetDir', $base, '-DiskFloorGb', '0', '-RamFloorGb', '0', '-CommitFloorGb', '0', '-CapsFile', $caps)
    if ($Expected -ne '') { $a += @('-Expected', $Expected) }
    $r = Invoke-Kit 'start-gate.ps1' $a
    return @{ Run = $run; Work = $Work; Start = $r }
}
function Wait-Done([string]$Run, [int]$Slice = 150) {
    $r = Invoke-Kit 'wait-gate.ps1' @('-RunDir', $Run, '-SliceSec', [string]$Slice)
    $d = Read-KeyValues (Join-Path $Run 'DONE')
    return @{ Wait = $r; Done = $d }
}
function Test-TreeDead([string]$Run) {
    $alive = 0
    foreach ($f in @('child.pid')) {
        $c = Read-KeyValues (Join-Path $Run $f)
        if ($c.ContainsKey('pid') -and (Test-SameProcess $c['pid'] $c['start'])) { $alive++ }
    }
    foreach ($line in (Read-Lines (Join-Path $Run 'tree.txt'))) {
        $i = $line.IndexOf('=')
        if ($i -gt 0 -and (Test-SameProcess $line.Substring(0, $i) $line.Substring($i + 1))) { $alive++ }
    }
    return ($alive -eq 0)
}
function Test-Verdict([string]$Case, [string]$Kind, [string[]]$Lines, [int]$Code, [string]$WantVerdict, [int]$WantExit, [string]$Expected = '') {
    $lf = ''
    if ($Lines.Count -gt 0) { $lf = New-Lines $Case $Lines }
    $s = Start-Fake $Case $Kind $lf $Code 0 2 '' $Expected
    if ($s.Start.Code -ne 0) { Add-Result $Case 'start 0' ('start {0}: {1}' -f $s.Start.Code, $s.Start.Out); return $null }
    $w = Wait-Done $s.Run
    $got = '{0} {1} (wait {2})' -f $w.Done['verdict'], $w.Done['exit'], $w.Wait.Code
    Add-Result $Case ('{0} {1} (wait 0)' -f $WantVerdict, $WantExit) $got ($w.Wait.Code -eq 0 -and $w.Done['verdict'] -eq $WantVerdict -and $w.Done['exit'] -eq [string]$WantExit)
    return $s.Run
}

$pass = @('-- fmt: PASS (0 findings, 0.1 s)', '-- test: PASS (0 findings, 0.2 s)', 'xtask gate: PASS')
# Workdir protocol probes only modify scripts in each synthetic fixture's private kit.
function New-OwnershipFixture($Name) {
    $root = Join-Path $base $Name
    $kit = Join-Path $root 'kit'
    [void][IO.Directory]::CreateDirectory((Join-Path $kit 'locks'))
    foreach ($f in (Get-ChildItem -LiteralPath $K -Filter '*.ps1')) { [IO.File]::Copy($f.FullName, (Join-Path $kit $f.Name)) }
    $barrier = Join-Path $root 'barrier.ps1'
    Write-Text $barrier @'
param($Ready, $Release)
if (-not [IO.File]::Exists($Ready)) {
    [IO.File]::WriteAllText($Ready + '.tmp', [string]$PID)
    [IO.File]::Move($Ready + '.tmp', $Ready)
}
$sw = [Diagnostics.Stopwatch]::StartNew()
while (-not [IO.File]::Exists($Release)) {
    if ($sw.ElapsedMilliseconds -gt 30000) { throw "fixture deadline: $Release" }
    Start-Sleep -Milliseconds 20
}
'@
    $command = Join-Path $root 'command.ps1'
    Write-Text $command @'
param($Run)
& (Join-Path $PSScriptRoot 'barrier.ps1') (Join-Path $Run 'command-ready') (Join-Path $Run 'command-release')
'-- fmt: PASS (0 findings, 0.1 s)'
'-- test: PASS (0 findings, 0.2 s)'
'xtask gate: PASS'
'@
    @{ Root=$root; Kit=$kit; Barrier=$barrier; Command=$command; Release=@(); Process=@() }
}
function New-OwnershipRun($F, $Id, $Work = '') {
    if ($Work -eq '') { $Work = Join-Path $F.Root "w-$Id" }
    [void][IO.Directory]::CreateDirectory($Work)
    $run = Join-Path $F.Root $Id
    $key = ($Work.Replace('\', '/').TrimEnd('/').ToLowerInvariant()) -replace '[^a-z0-9]+', '_'
    @{ Id=$Id; Work=$Work; Run=$run; Lock=(Join-Path $F.Kit "locks\$key.lock");
       Ready=(Join-Path $run 'command-ready'); Release=(Join-Path $run 'command-release') }
}
function Start-OwnershipTool($F, $Path, [string[]]$Words, $Label) {
    $out = Join-Path $F.Root "$Label.out"
    $err = Join-Path $F.Root "$Label.err"
    $argsText = '-NoProfile -ExecutionPolicy Bypass -File "{0}" {1}' -f $Path, (($Words | ForEach-Object { '"' + $_ + '"' }) -join ' ')
    $proc = Start-Process -FilePath $PS -ArgumentList $argsText -WindowStyle Hidden -PassThru -RedirectStandardOutput $out -RedirectStandardError $err
    $null = $proc.Handle
    $F.Process += $proc
    @{ Process=$proc; Out=$out; Err=$err }
}
function Start-OwnershipJob($F, $R, $Label, $CommitFloor = '0', $Kind = 'gate') {
    $command = "$PS -NoProfile -ExecutionPolicy Bypass -File $($F.Command) $($R.Run)"
    $words = @('-RunDir',$R.Run,'-WorkDir',$R.Work,'-Unit','synthetic','-RunId',$R.Id,'-Kind',$Kind,
        '-CmdLine',$command,'-BudgetMin','1','-TargetDir',$F.Root,'-DiskFloorGb','0','-RamFloorGb','0',
        '-CommitFloorGb',$CommitFloor,'-CapsFile',$caps,'-Guard',(Join-Path $K 'guard.exe'))
    $F.Release += $R.Release
    Start-OwnershipTool $F (Join-Path $F.Kit 'start-gate.ps1') $words $Label
}
function Stop-OwnershipJob($F, $R, $Label) {
    Start-OwnershipTool $F (Join-Path $F.Kit 'stop-gate.ps1') @('-RunDir',$R.Run,'-Reason','synthetic') $Label
}
function Wait-OwnershipTool($Job) {
    if (-not $Job.Process.WaitForExit(25000)) { throw "fixture process timeout: $($Job.Out)" }
    $Job.Process.ExitCode
}
function Wait-OwnershipFile($Path, $Other = '') {
    $sw = [Diagnostics.Stopwatch]::StartNew()
    while (-not [IO.File]::Exists($Path) -and -not [IO.File]::Exists($Other)) {
        if ($sw.ElapsedMilliseconds -gt 15000) { throw "fixture file timeout: $Path" }
        Start-Sleep -Milliseconds 20
    }
}
function Signal-Ownership($Path) { [IO.File]::WriteAllText($Path, 'ready') }
function Get-OwnershipProcess([int]$Id) {
    $proc = [Diagnostics.Process]::GetProcessById($Id)
    $null = $proc.Handle
    $proc
}
function Get-OwnershipStart($Process) { $Process.StartTime.ToUniversalTime().ToString('o', $script:Inv) }
function Complete-OwnershipJob($R, $RestartFixture = $null) {
    Wait-OwnershipFile $R.Ready
    $own = Read-KeyValues (Join-Path $R.Run 'owner.txt')
    $proc = Get-OwnershipProcess ([int]$own['pid'])
    try {
        $held = Read-KeyValues $R.Lock
        $agrees = ($own['pid_start'] -eq (Get-OwnershipStart $proc) -and $held['pid'] -eq $own['pid'] -and
            $held['start'] -eq $own['pid_start'] -and $held['run'] -eq $R.Id -and
            @(Read-Lines (Join-Path $R.Run 'PID'))[0] -eq $own['pid'])
        Signal-Ownership $R.Release
        Wait-OwnershipFile (Join-Path $R.Run 'DONE')
        $done = Read-KeyValues (Join-Path $R.Run 'DONE')
        $restarted = $true
        if ($null -ne $RestartFixture) {
            # Candidate handoff control: attempt the next admission at DONE, before waiting for this runner.
            $clearedAtDone = -not [IO.File]::Exists($R.Lock)
            $next = New-OwnershipRun $RestartFixture 'after-done' $R.Work
            $restarted = $clearedAtDone -and (Wait-OwnershipTool (Start-OwnershipJob $RestartFixture $next 'after-done')) -eq 0 -and
                (Complete-OwnershipJob $next)
        }
        if (-not $proc.WaitForExit(15000)) { throw 'fixture runner did not exit' }
        $agrees -and $restarted -and $done['verdict'] -eq 'PASS' -and -not [IO.File]::Exists($R.Lock)
    } finally { $proc.Dispose() }
}
function Add-OwnershipBarrier($F, $Script, $Anchor, $When, $Tag) {
    $path = Join-Path $F.Kit $Script
    $source = [IO.File]::ReadAllText($path).Replace("`r`n", "`n")
    $i = $source.IndexOf($Anchor, [StringComparison]::Ordinal)
    if ($i -lt 0 -or $i -ne $source.LastIndexOf($Anchor, [StringComparison]::Ordinal)) { throw "fixture anchor changed: $Anchor" }
    $ready = Join-Path $F.Root "$Tag.ready"
    $release = Join-Path $F.Root "$Tag.release"
    $F.Release += $release
    $source = $source.Replace($Anchor, "if ($When) { & '$($F.Barrier)' '$ready' '$release' }`n$Anchor")
    [IO.File]::WriteAllText($path, $source.Replace("`n", "`r`n"), [Text.Encoding]::ASCII)
    @{ Ready=$ready; Release=$release }
}
function Get-OwnershipLockText($R, $State, $Token, $ProcId, $Start) {
    "state=$State`nowner_token=$Token`nrun=$($R.Id)`nrun_dir=$($R.Run)`npid=$ProcId`nstart=$Start`n"
}
function Get-OwnershipHash($F) {
    $lines = @(Get-ChildItem -LiteralPath $F.Kit -Filter '*.ps1' | Sort-Object Name | ForEach-Object {
        '{0}:{1}' -f $_.Name, (Get-FileHash -LiteralPath $_.FullName).Hash.ToLowerInvariant()
    })
    $sha = [Security.Cryptography.SHA256]::Create()
    try { ($sha.ComputeHash([Text.Encoding]::UTF8.GetBytes(($lines -join "`n"))) | ForEach-Object { $_.ToString('x2') }) -join '' }
    finally { $sha.Dispose() }
}
function New-OwnershipReceipt($F, $R, $ProcId, $Start, [bool]$Old, $Variant = '') {
    [void][IO.Directory]::CreateDirectory($R.Run)
    $token = [Guid]::NewGuid().ToString('D')
    $shared = "unit=synthetic`nrun_id=$($R.Id)`nkind=gate`nworkdir=$($R.Work)`nkit=$(Get-OwnershipHash $F)`nbudget_min=1`nhead=`n"
    if (-not $Old) { $shared += "owner_token=$token`nrun_dir=$($R.Run)`n" }
    Write-Text (Join-Path $R.Run 'params.txt') ($shared + "lock=$($R.Lock)`ntarget_dir=$($F.Root)`njobs=`n")
    Write-Text (Join-Path $R.Run 'cmd.txt') "$PS`n-NoProfile`n-ExecutionPolicy`nBypass`n-File`n$($F.Command)`n$($R.Run)`n"
    Write-Text (Join-Path $R.Run 'PID') "$ProcId`n"
    if ($Variant -ne 'absent') {
        $receipt = $shared + "pid=$ProcId`npid_start=$Start`n"
        if ($Variant -eq 'mismatch') {
            if ($Old) { $receipt = $receipt.Replace('unit=synthetic', 'unit=different') }
            else { $receipt = $receipt.Replace($token, [Guid]::NewGuid().ToString('D')) }
        }
        Write-Text (Join-Path $R.Run 'owner.txt') $receipt
    }
    $token
}
function Get-OwnershipArchive($F, $R) { Get-ChildItem -LiteralPath $F.Root -Directory -Filter "$($R.Id).stopped-*" }
function Start-OwnershipSubject($F, $Tag) {
    $ready = Join-Path $F.Root "$Tag.ready"
    $release = Join-Path $F.Root "$Tag.release"
    $F.Release += $release
    $job = Start-OwnershipTool $F $F.Barrier @($ready, $release) $Tag
    Wait-OwnershipFile $ready
    @{ Job=$job; Id=[string]$job.Process.Id; Start=(Get-OwnershipStart $job.Process); Release=$release }
}
function Finish-OwnershipFixture($F) {
    foreach ($marker in $F.Release) {
        if ([IO.Directory]::Exists([IO.Path]::GetDirectoryName($marker))) { Signal-Ownership $marker }
    }
    foreach ($proc in $F.Process) {
        try {
            if (-not $proc.WaitForExit(8000)) { $proc.Kill(); $null = $proc.WaitForExit(2000) }
        } finally { $proc.Dispose() }
    }
}
function Test-OwnershipStale($F, [bool]$Old) {
    $a = New-OwnershipRun $F 'a'
    $b = New-OwnershipRun $F 'b' $a.Work
    Write-Text $a.Lock "state=starting`nrun=old`n"
    [IO.File]::SetLastWriteTimeUtc($a.Lock, (Get-UtcNow).AddMinutes(-3))
    $anchor = if ($Old) { '    $was = (Read-Lines $lock)' } else { '        $staleText = (Read-Lines $lock)' }
    $pause = Add-OwnershipBarrier $F 'start-gate.ps1' $anchor '$RunId -eq "a"' 'stale'
    $job = Start-OwnershipJob $F $a 'a'
    Wait-OwnershipFile $pause.Ready
    $code = Wait-OwnershipTool (Start-OwnershipJob $F $b 'b')
    if ($code -eq 0) { Wait-OwnershipFile $b.Ready }
    $absent = -not [IO.Directory]::Exists($b.Run)
    Signal-Ownership $pause.Release
    if ((Wait-OwnershipTool $job) -ne 0) { throw 'fixture A did not start' }
    Wait-OwnershipFile $a.Ready
    $owner = (Read-KeyValues $a.Lock)['run']
    if ($code -eq 0) {
        Signal-Ownership $a.Release
        Signal-Ownership $b.Release
        Wait-OwnershipFile (Join-Path $a.Run 'DONE')
        Wait-OwnershipFile (Join-Path $b.Run 'DONE')
    }
    elseif ($code -eq 6 -and $absent -and $owner -eq 'a' -and (Complete-OwnershipJob $a) -and
        (Wait-OwnershipTool (Start-OwnershipJob $F $b 'retry-b')) -eq 0 -and (Complete-OwnershipJob $b)) { return 'serialized' }
    "B=$code absent=$absent owner=$owner"
}
function Test-OwnershipMixedKind($F) {
    $failures = @()
    foreach ($kind in @('Gate', 'Tests')) {
        $r = New-OwnershipRun $F ('mixed-' + $kind.ToLowerInvariant())
        $startCode = Wait-OwnershipTool (Start-OwnershipJob $F $r $r.Id '0' $kind)
        if ($startCode -ne 0) { $failures += "$kind start=$startCode"; continue }
        $donePath = Join-Path $r.Run 'DONE'
        Wait-OwnershipFile $r.Ready $donePath
        $ready = [IO.File]::Exists($r.Ready)
        $owner = Read-KeyValues (Join-Path $r.Run 'owner.txt')
        $params = Read-KeyValues (Join-Path $r.Run 'params.txt')
        $originalCase = $owner['kind'] -ceq $kind -and $params['kind'] -ceq $kind
        $done = Read-KeyValues $donePath
        $stopCode = Wait-OwnershipTool (Stop-OwnershipJob $F $r ('stop-' + $r.Id))
        $archive = @(Get-OwnershipArchive $F $r)
        if (-not $ready -or -not $originalCase -or $stopCode -ne 0 -or $archive.Count -ne 1 -or
            -not [IO.File]::Exists((Join-Path $archive[0].FullName 'STOPPED')) -or [IO.File]::Exists($r.Lock)) {
            $failures += "$kind start=$startCode command=$ready verdict=$($done['verdict']) runner-exit=$($done['exit']) stop=$stopCode archived=$($archive.Count)"
        }
    }
    if ($failures.Count -gt 0) { return ($failures -join ', ') }
    return 'published before command; Gate and Tests started and stopped'
}

function Test-OwnershipHandoff($F, [bool]$Old, $Order) {
    $r = New-OwnershipRun $F 'a'
    $entry = if ($Old) { '$Par = Read-KeyValues' } else { '    $admission = Enter-WorkdirTransaction $lock' }
    $runner = Add-OwnershipBarrier $F 'run-gate.ps1' $entry '[IO.Path]::GetFileName($RunDir) -eq "a"' 'runner'
    $expired = $Order -eq 'expired'
    if (-not $Old -and $Order -eq 'runner') {
        $blocked = Add-OwnershipBarrier $F 'kit-common.ps1' '            if ($deadline.ElapsedMilliseconds -ge 5000)' '$true' 'blocked'
    }
    if ($Order -ne 'publication') {
        $anchor = if ($Old -and $expired) { '$start = Get-ProcStart $p.Id' } elseif ($Old) {
            'Write-Text $lock ("pid={0}' } else { '        if ($null -eq $p -or $p.HasExited)' }
        $pause = Add-OwnershipBarrier $F 'start-gate.ps1' $anchor '$RunId -eq "a"' 'starter'
    }
    $job = Start-OwnershipJob $F $r 'a'
    Wait-OwnershipFile $runner.Ready
    $proc = Get-OwnershipProcess ([int][IO.File]::ReadAllText($runner.Ready))
    try {
        if ($Order -eq 'publication') {
            if ((Wait-OwnershipTool $job) -ne 0) { throw 'publication control starter failed' }
            Signal-Ownership $runner.Release
            $restart = if (-not $Old) { $F } else { $null }
            if (Complete-OwnershipJob $r $restart) { return (Test-OwnershipMixedKind $F) }
            return 'publication control cleanup failed'
        }
        Wait-OwnershipFile $pause.Ready
        Signal-Ownership $runner.Release
        if ($Old) {
            Wait-OwnershipFile $r.Ready
            Signal-Ownership $r.Release
            Wait-OwnershipFile (Join-Path $r.Run 'DONE')
        } elseif (-not $expired) {
            Wait-OwnershipFile $blocked.Ready $r.Ready
            if ([IO.File]::Exists($blocked.Ready)) { Signal-Ownership $blocked.Release }
        }
        if ($expired -and -not $proc.WaitForExit(15000)) { throw 'exact runner did not exit' }
        $early = [IO.File]::Exists($r.Ready)
        Signal-Ownership $pause.Release
        $code = Wait-OwnershipTool $job
        if ($expired) {
            $void = (Read-KeyValues (Join-Path $r.Run 'DONE'))['verdict'] -eq 'VOID'
            if ($code -eq 2 -and $void -and -not $early -and -not [IO.File]::Exists($r.Lock) -and
                -not [IO.File]::Exists((Join-Path $r.Run 'owner.txt'))) { return 'exited original refused' }
            return "starter=$code void=$void early=$early"
        }
        if ($early) { return "early command, starter=$code" }
        if ($code -ne 0) { throw "starter failed: $code" }
        Wait-OwnershipFile $r.Ready
        Signal-Ownership $r.Release
        Wait-OwnershipFile (Join-Path $r.Run 'DONE')
        if ([IO.File]::Exists($r.Lock)) { return 'owner remained at DONE' }
        if (-not $proc.WaitForExit(15000) -or $proc.ExitCode -ne 0) { throw 'runner did not pass' }
        'published before command'
    } finally { $proc.Dispose() }
}
function Test-OwnershipReceiptBytes($RunDir, $Original) {
    foreach ($name in $Original.Keys) {
        $path = Join-Path $RunDir $name
        if (-not [IO.File]::Exists($path) -or [Convert]::ToBase64String([IO.File]::ReadAllBytes($path)) -cne $Original[$name]) {
            return $false
        }
    }
    return $true
}

function Test-OwnershipCleanup($F, [bool]$Old, $Order) {
    $a = New-OwnershipRun $F 'a'
    $b = New-OwnershipRun $F 'b' $a.Work
    if ($Order -eq 'successor') {
        if ((Wait-OwnershipTool (Start-OwnershipJob $F $b 'b')) -ne 0) { throw 'fixture B failed to start' }
        Wait-OwnershipFile $b.Ready
        $bOwner = Read-KeyValues (Join-Path $b.Run 'owner.txt')
        $otherStart = [DateTime]::Parse($bOwner['pid_start'], $script:Inv).ToUniversalTime().AddMinutes(-1).ToString('o', $script:Inv)
        $null = New-OwnershipReceipt $F $a $bOwner['pid'] $otherStart $Old
        $before = [IO.File]::ReadAllText($b.Lock)
        $code = Wait-OwnershipTool (Stop-OwnershipJob $F $a 'stop-a')
        $same = [IO.File]::Exists($b.Lock) -and [IO.File]::ReadAllText($b.Lock) -ceq $before
        if ($code -ne 0 -or -not $same -or @(Get-OwnershipArchive $F $a).Count -ne 1) {
            Signal-Ownership $b.Release
            Wait-OwnershipFile (Join-Path $b.Run 'DONE')
            return "stop=$code successor-preserved=$same"
        }
        $c = New-OwnershipRun $F 'c' $a.Work
        $busy = (Wait-OwnershipTool (Start-OwnershipJob $F $c 'c')) -eq 6 -and -not [IO.Directory]::Exists($c.Run)
        if ((Complete-OwnershipJob $b) -and $busy) { return 'successor preserved' }
        return 'successor control failed'
    }
    $dead = Start-OwnershipSubject $F 'dead'
    Signal-Ownership $dead.Release
    if ((Wait-OwnershipTool $dead.Job) -ne 0) { throw 'fixture subject did not exit' }
    if ($Order -eq 'old') {
        if ($Old) {
            $path = Join-Path $F.Kit 'stop-gate.ps1'
            $src = [IO.File]::ReadAllText($path)
            $remove = 'Remove-Item -LiteralPath $P[' + "'lock'" + '] -Force'
            $anchor = " { $remove }"
            if ($src.IndexOf($anchor) -lt 0 -or $src.IndexOf($anchor) -ne $src.LastIndexOf($anchor)) { throw 'stop anchor changed' }
            [IO.File]::WriteAllText($path, $src.Replace($anchor, " {`r`n    $remove`r`n}"), [Text.Encoding]::ASCII)
            $pause = Add-OwnershipBarrier $F 'stop-gate.ps1' "    $remove" '$true' 'cleanup'
        } else {
            $pause = Add-OwnershipBarrier $F 'kit-common.ps1' '        [IO.File]::Delete($Lock)' '$true' 'cleanup'
        }
    }
    $token = New-OwnershipReceipt $F $a $dead.Id $dead.Start $Old
    $before = Get-OwnershipLockText $a 'running' $token $dead.Id $dead.Start
    Write-Text $a.Lock $before
    if ($Order -eq 'retry') {
        $receipts = @{}
        foreach ($name in @('owner.txt', 'params.txt')) {
            $receipts[$name] = [Convert]::ToBase64String([IO.File]::ReadAllBytes((Join-Path $a.Run $name)))
        }
        $held = [IO.File]::Open($a.Lock + '.txn', 'OpenOrCreate', 'ReadWrite', 'None')
        try {
            $code = Wait-OwnershipTool (Stop-OwnershipJob $F $a 'stop-fail')
            $same = [IO.File]::Exists($a.Lock) -and [IO.File]::ReadAllText($a.Lock) -ceq $before
            $receiptsMatch = Test-OwnershipReceiptBytes $a.Run $receipts
            if ($code -ne 1 -or -not $same -or -not $receiptsMatch -or -not [IO.File]::Exists((Join-Path $a.Run 'STOPPED')) -or
                @(Get-OwnershipArchive $F $a).Count -ne 0) { return "first stop=$code owner-preserved=$same receipts-preserved=$receiptsMatch" }
        } finally { $held.Dispose() }
        $code = Wait-OwnershipTool (Stop-OwnershipJob $F $a 'stop-retry')
        $arch = @(Get-OwnershipArchive $F $a)
        if ($code -eq 0 -and $arch.Count -eq 1 -and -not [IO.File]::Exists($a.Lock) -and
            (Test-OwnershipReceiptBytes $arch[0].FullName $receipts)) { return 'retry archived' }
        return "second stop=$code archive=$($arch.Count)"
    }
    $stop = Stop-OwnershipJob $F $a 'stop-a'
    Wait-OwnershipFile $pause.Ready
    $code = Wait-OwnershipTool (Start-OwnershipJob $F $b 'b')
    if ($code -eq 0) { Wait-OwnershipFile $b.Ready }
    $absent = -not [IO.Directory]::Exists($b.Run)
    Signal-Ownership $pause.Release
    $stopCode = Wait-OwnershipTool $stop
    if ($stopCode -ne 0 -or @(Get-OwnershipArchive $F $a).Count -ne 1) { throw "fixture stop failed: $stopCode" }
    if ($code -eq 0) {
        $remained = [IO.File]::Exists($b.Lock)
        Signal-Ownership $b.Release
        Wait-OwnershipFile (Join-Path $b.Run 'DONE')
        return "B=$code absent=$absent owner-remained=$remained"
    }
    if ($code -eq 6 -and $absent -and (Wait-OwnershipTool (Start-OwnershipJob $F $b 'retry-b')) -eq 0 -and
        (Complete-OwnershipJob $b)) { return 'old cleanup serialized' }
    "B=$code absent=$absent"
}
function Test-OwnershipBusy($F, [bool]$Old) {
    $a = New-OwnershipRun $F 'a'
    $b = New-OwnershipRun $F 'b' $a.Work
    if ((Wait-OwnershipTool (Start-OwnershipJob $F $a 'a')) -ne 0) { throw 'busy control A did not start' }
    Wait-OwnershipFile $a.Ready
    $live = (Wait-OwnershipTool (Start-OwnershipJob $F $b 'live')) -eq 6 -and -not [IO.Directory]::Exists($b.Run)
    $finished = Complete-OwnershipJob $a
    Write-Text $b.Lock "state=starting`nrun=legacy`n"
    $fresh = (Wait-OwnershipTool (Start-OwnershipJob $F $b 'fresh')) -eq 6 -and -not [IO.Directory]::Exists($b.Run)
    $aged = $true
    if (-not $Old) {
        $c = New-OwnershipRun $F 'c'
        $subject = Start-OwnershipSubject $F 'starter'
        Write-Text $c.Lock (Get-OwnershipLockText $c 'starting' ([Guid]::NewGuid().ToString('D')) $subject.Id $subject.Start)
        [IO.File]::SetLastWriteTimeUtc($c.Lock, (Get-UtcNow).AddMinutes(-3))
        $aged = (Wait-OwnershipTool (Start-OwnershipJob $F $c 'aged')) -eq 6 -and -not [IO.Directory]::Exists($c.Run)
    }
    if ($live -and $finished -and $fresh -and $aged) { return 'busy in every leg' }
    "live=$live finished=$finished fresh=$fresh aged=$aged"
}
function Test-OwnershipRetry($F, $Variant) {
    if ($Variant -eq 'stale') {
        foreach ($kind in @('pending','reused')) {
            $r = New-OwnershipRun $F $kind
            $record = "state=starting`nrun=old`n"
            if ($kind -eq 'reused') {
                $subject = Start-OwnershipSubject $F 'reused-pid'
                $different = [DateTime]::Parse($subject.Start, $script:Inv).ToUniversalTime().AddMinutes(-1).ToString('o', $script:Inv)
                $record = "pid=$($subject.Id)`nstart=$different`nrun=old`n"
            }
            Write-Text $r.Lock $record
            [IO.File]::SetLastWriteTimeUtc($r.Lock, (Get-UtcNow).AddMinutes(-3))
            if ((Wait-OwnershipTool (Start-OwnershipJob $F $r $kind)) -ne 0 -or -not (Complete-OwnershipJob $r) -or
                @(Read-Lines ($r.Lock + '.log')).Count -ne 1) { return "$kind stale control failed" }
        }
        return 'both legacy owners reclaimed'
    }
    $r = New-OwnershipRun $F 'refused'
    $job = Start-OwnershipJob $F $r 'refused' '1000000'
    $code = Wait-OwnershipTool $job
    if ($code -ne 1 -or -not ((Read-Lines $job.Out) -match 'verdict=refuse commit-low') -or
        [IO.Directory]::Exists($r.Run) -or [IO.File]::Exists($r.Lock)) { return "refusal=$code or owner remained" }
    if ((Wait-OwnershipTool (Start-OwnershipJob $F $r 'retry')) -eq 0 -and (Complete-OwnershipJob $r)) {
        return 'refusal released and retried'
    }
    'retry failed'
}
function Test-OwnershipReceipt($F, [bool]$Old, [bool]$Stop) {
    $failures = @()
    foreach ($leg in @('absent','mismatch')) {
        $r = New-OwnershipRun $F $leg
        if ($Stop) {
            $subject = Start-OwnershipSubject $F "target-$leg"
            $null = New-OwnershipReceipt $F $r $subject.Id $subject.Start $Old $leg
            Write-Text (Join-Path $r.Run 'child.pid') "pid=$($subject.Id)`nstart=$($subject.Start)`n"
            $code = Wait-OwnershipTool (Stop-OwnershipJob $F $r "stop-$leg")
            if ($code -ne 2 -or $subject.Job.Process.HasExited -or -not [IO.Directory]::Exists($r.Run) -or
                [IO.File]::Exists((Join-Path $r.Run 'STOPPED'))) { $failures += "$leg stop=$code" }
        } else {
            $anchor = if ($Old) { '$Par = Read-KeyValues' } else { '    $Par = Read-OwnershipFields' }
            $pause = Add-OwnershipBarrier $F 'run-gate.ps1' $anchor ('[IO.Path]::GetFileName($RunDir) -eq "' + $leg + '"') "runner-$leg"
            [void][IO.Directory]::CreateDirectory($r.Run)
            Signal-Ownership $r.Release
            $runner = Start-OwnershipTool $F (Join-Path $F.Kit 'run-gate.ps1') @('-RunDir',$r.Run) "run-$leg"
            Wait-OwnershipFile $pause.Ready
            $start = Get-OwnershipStart $runner.Process
            $id = [string]$runner.Process.Id
            $token = New-OwnershipReceipt $F $r $id $start $Old $leg
            $record = Get-OwnershipLockText $r 'running' $token $id $start
            Write-Text $r.Lock $record
            Signal-Ownership $pause.Release
            $code = Wait-OwnershipTool $runner
            $same = [IO.File]::Exists($r.Lock) -and [IO.File]::ReadAllText($r.Lock) -ceq $record
            $void = (Read-KeyValues (Join-Path $r.Run 'DONE'))['verdict'] -eq 'VOID' -and
                ((Read-Lines (Join-Path $r.Run 'summary.tsv'))[0] -match 'verdict=VOID exit=8')
            if ($code -ne 8 -or -not $same -or -not $void -or [IO.File]::Exists($r.Ready) -or
                [IO.File]::Exists((Join-Path $r.Run 'child.pid'))) { $failures += "$leg runner=$code owner-preserved=$same" }
        }
    }
    if ($failures.Count -gt 0) { return ($failures -join ', ') }
    'invalid receipt refused'
}
function Invoke-OwnershipCases([bool]$Old = $false) {
    $cases = @(
        @('stale-claim-serialized','serialized',{ Test-OwnershipStale $f $Old }),
        @('handoff-runner-first','published before command',{ Test-OwnershipHandoff $f $Old 'runner' }),
        @('handoff-publication-first','published before command; Gate and Tests started and stopped',{ Test-OwnershipHandoff $f $Old 'publication' }),
        @('cleanup-old-first','old cleanup serialized',{ Test-OwnershipCleanup $f $Old 'old' }),
        @('cleanup-successor-first','successor preserved',{ Test-OwnershipCleanup $f $Old 'successor' }),
        @('live-and-fresh-busy','busy in every leg',{ Test-OwnershipBusy $f $Old }),
        @('legacy-stale-reclaimed','both legacy owners reclaimed',{ Test-OwnershipRetry $f 'stale' }),
        @('refusal-retry','refusal released and retried',{ Test-OwnershipRetry $f 'refusal' }),
        @('unestablished-stop-refused','invalid receipt refused',{ Test-OwnershipReceipt $f $Old $true }),
        @('incomplete-runner-receipt-refused','invalid receipt refused',{ Test-OwnershipReceipt $f $Old $false }),
        @('stop-failure-retry','retry archived',{ Test-OwnershipCleanup $f $Old 'retry' }),
        @('dispatched-runner-exited','exited original refused',{ Test-OwnershipHandoff $f $Old 'expired' })
    )
    $index = 0
    foreach ($case in $cases) {
        $index++
        $f = New-OwnershipFixture "wo$index"
        try { $got = & $case[2] } catch { $got = "INVALID: $($_.Exception.Message)" } finally { Finish-OwnershipFixture $f }
        Add-Result ("workdir-ownership-" + $case[0]) $case[1] $got ($case[1] -ceq $got)
    }
}

if (-not $WorkdirOwnershipOnly) {
$r1 = Test-Verdict 'gate-pass' 'gate' $pass 0 'PASS' 0
Test-Verdict 'gate-fail-row-exit-0' 'gate' @('-- fmt: FAIL (1 findings, 0.1 s)', '-- test: PASS (0 findings, 0.2 s)', 'xtask gate: FAIL') 0 'FAIL' 1 | Out-Null
Test-Verdict 'gate-pass-rows-exit-3' 'gate' $pass 3 'FAIL' 1 | Out-Null
Test-Verdict 'gate-nothing-exit-0' 'gate' @() 0 'VACUOUS' 7 | Out-Null
# cargo's compiler-artifact messages (--message-format=json-render-diagnostics) name each executable's package.
function Get-Artifact([string]$Pkg, [string]$Kind, [string]$Name, [string]$Exe) {
    $x = 'null'
    if ($Exe -ne '') { $x = '"D:\\t\\debug\\deps\\' + $Exe + '"' }
    return '{"reason":"compiler-artifact","package_id":"path+file:///D:/w/crates/' + $Pkg + '#0.1.0","manifest_path":"D:\\w\\crates\\' + $Pkg + '\\Cargo.toml","target":{"kind":["' + $Kind + '"],"crate_types":["' + $Kind + '"],"name":"' + $Name + '","src_path":"D:\\w\\crates\\' + $Pkg + '\\src\\lib.rs","edition":"2021","doc":true,"doctest":true,"test":true},"profile":{"test":true},"features":[],"filenames":[],"executable":' + $x + ',"fresh":true}'
}
$tl = @((Get-Artifact 'demo-pkg' 'lib' 'demo' ''), (Get-Artifact 'demo-pkg' 'lib' 'demo' 'demo-0123456789abcdef.exe'),
    '     Running unittests src\lib.rs (D:\t\debug\deps\demo-0123456789abcdef.exe)', '', 'running 2 tests',
    'test a::b ... ok', 'test a::c ... ignored, slow: the long seed', '', 'test result: ok. 1 passed; 0 failed; 1 ignored',
    '   Doc-tests demo', '', 'running 1 test', 'test src\lib.rs - f (line 3) ... ok')
$rt = Test-Verdict 'tests-pass' 'tests' $tl 0 'PASS' 0
if ($null -ne $rt) {
    $ids = @(Read-Lines (Join-Path $rt 'summary.tsv') | Select-Object -Skip 2 | ForEach-Object { $_.Split("`t")[0] })
    $want = @('demo-pkg|unittests src/lib.rs|a::b', 'demo-pkg|unittests src/lib.rs|a::c', 'demo-pkg|doc-tests|src\lib.rs - f (line 3)')
    Add-Result 'tests-ids-by-name' ($want -join ' ; ') ($ids -join ' ; ') (@($want | Where-Object { $ids -contains $_ }).Count -eq $want.Count)
}
$tp = @((Get-Artifact 'alpha' 'test' 'props' 'props-1111111111111111.exe'), (Get-Artifact 'beta' 'test' 'props' 'props-2222222222222222.exe'),
    '     Running tests\props.rs (D:\t\debug\deps\props-1111111111111111.exe)', 'test t ... ok',
    '     Running tests\props.rs (D:\t\debug\deps\props-2222222222222222.exe)', 'test t ... ok')
$rp = Test-Verdict 'tests-two-packages' 'tests' $tp 0 'PASS' 0
if ($null -ne $rp) {
    $ids = @(Read-Lines (Join-Path $rp 'summary.tsv') | Select-Object -Skip 2 | ForEach-Object { $_.Split("`t")[0] })
    Add-Result 'tests-ids-carry-package' 'alpha|tests/props.rs|t ; beta|tests/props.rs|t' ($ids -join ' ; ') (($ids -contains 'alpha|tests/props.rs|t') -and ($ids -contains 'beta|tests/props.rs|t') -and $ids.Count -eq 2)
}
Test-Verdict 'tests-unannounced-binary' 'tests' @('     Running tests\y.rs (D:\t\debug\deps\y-0123456789abcdef.exe)', 'test t ... ok') 0 'FAIL' 1 | Out-Null
Test-Verdict 'tests-zero' 'tests' @('running 0 tests', 'test result: ok. 0 passed; 0 failed') 0 'VACUOUS' 7 | Out-Null
$exp = Join-Path $base 'expected.tsv'
Write-Text $exp "demo-pkg|unittests src/lib.rs|a::b`tok`ndemo-pkg|unittests src/lib.rs|a::gone`tok`n"
Test-Verdict 'tests-missing-expected' 'tests' $tl 0 'FAIL' 1 $exp | Out-Null
Test-Verdict 'tests-failed-exit-101' 'tests' @('     Running tests\x.rs (D:\t\debug\deps\x-0123456789abcdef.exe)', 'test t ... FAILED') 101 'FAIL' 1 | Out-Null

if ($null -ne $r1) {
    $hash = Get-KitHash
    $first = (Read-Lines (Join-Path $r1 'summary.tsv'))[0]
    Add-Result 'summary-stamped-with-kit-hash' "kit=$hash" $first ($first.Contains("kit=$hash") -and ((Get-KitHash) -eq $hash))
}

# A hang: the budget (0.2 min) passes while the command sleeps; the runner stops the tree by PID.
$h = Start-Fake 'hang' 'gate' '' 0 300 0.2
if ($h.Start.Code -eq 0) {
    $w = Wait-Done $h.Run 150
    Add-Result 'hang-stopped-by-pid-tree' 'HANG 124, tree dead' ('{0} {1}, tree dead {2}' -f $w.Done['verdict'], $w.Done['exit'], (Test-TreeDead $h.Run)) ($w.Done['verdict'] -eq 'HANG' -and $w.Done['exit'] -eq '124' -and (Test-TreeDead $h.Run))
} else { Add-Result 'hang-stopped-by-pid-tree' 'start 0' $h.Start.Out $false }

# A bounded wait on a live run, a busy work directory, then stop-gate.
$s = Start-Fake 'running' 'gate' '' 0 300 10
if ($s.Start.Code -eq 0) {
    Start-Sleep -Seconds 6
    $w = Invoke-Kit 'wait-gate.ps1' @('-RunDir', $s.Run, '-SliceSec', '6')
    Add-Result 'wait-slice-running' '3' ([string]$w.Code) ($w.Code -eq 3)
    $b = Start-Fake 'busy' 'gate' '' 0 1 1 $s.Work
    Add-Result 'busy-work-dir-refused' '6' ([string]$b.Start.Code) ($b.Start.Code -eq 6)
    $st = Invoke-Kit 'stop-gate.ps1' @('-RunDir', $s.Run, '-Reason', 'selftest')
    $arch = @(Get-ChildItem -LiteralPath $base | Where-Object { $_.Name -like 'run-running.stopped-*' })
    $dead = $false
    if ($arch.Count -eq 1) { $dead = Test-TreeDead $arch[0].FullName }
    Add-Result 'stop-gate-archives-and-kills' '0, archived, tree dead' ('{0}, archived {1}, tree dead {2}' -f $st.Code, $arch.Count, $dead) ($st.Code -eq 0 -and $arch.Count -eq 1 -and $dead)
    $again = Start-Fake 'after-stop' 'gate' (New-Lines 'after-stop' $pass) 0 0 1 $s.Work
    Add-Result 'lock-released-after-stop' 'start 0' ([string]$again.Start.Code) ($again.Start.Code -eq 0)
    if ($again.Start.Code -eq 0) { Wait-Done $again.Run | Out-Null }
} else { Add-Result 'wait-slice-running' 'start 0' $s.Start.Out $false }

# A runner that dies without DONE: wait-gate reports it, stop-gate kills the orphaned command.
$d = Start-Fake 'dead-runner' 'gate' '' 0 300 10
if ($d.Start.Code -eq 0) {
    Start-Sleep -Seconds 7
    $own = Read-KeyValues (Join-Path $d.Run 'owner.txt')
    Stop-Process -Id ([int]$own['pid']) -Force
    $w = Invoke-Kit 'wait-gate.ps1' @('-RunDir', $d.Run, '-SliceSec', '30')
    Add-Result 'dead-runner-reported' '5' ([string]$w.Code) ($w.Code -eq 5)
    $st = Invoke-Kit 'stop-gate.ps1' @('-RunDir', $d.Run, '-Reason', 'selftest orphan')
    $arch = @(Get-ChildItem -LiteralPath $base | Where-Object { $_.Name -like 'run-dead-runner.stopped-*' })
    $dead = $false
    if ($arch.Count -eq 1) { $dead = Test-TreeDead $arch[0].FullName }
    Add-Result 'orphan-killed-by-pid' '0, tree dead' ('{0}, tree dead {1}' -f $st.Code, $dead) ($st.Code -eq 0 -and $dead)
} else { Add-Result 'dead-runner-reported' 'start 0' $d.Start.Out $false }

# The commit field of a pre-flight line and whether the commit charge is its only reason (preflight.ps1's header).
function Test-CommitLine([string]$Out, [string]$Floor, [bool]$Low) {
    $field = [regex]::IsMatch($Out, ('commit=[0-9.]+GB floor={0}GB' -f [regex]::Escape($Floor)))
    $named = [regex]::IsMatch($Out, 'verdict=refuse commit-low( |$)')
    return ($field -and ($named -eq $Low))
}
function Get-Brief([string]$Out) {
    # One line of at most 240 characters: the guard's own output after the commit field can be long.
    $t = ConvertTo-Field $Out
    if ($t.Length -gt 240) { $t = $t.Substring(0, 240) + ' ...' }
    return $t
}

# Preconditions of start-gate.
$x = Start-Fake 'gate-pass' 'gate' '' 0 0 1
Add-Result 'run-dir-reuse-refused' '2' ([string]$x.Start.Code) ($x.Start.Code -eq 2)
$wk = Join-Path $base 'work-pf'
New-Item -ItemType Directory -Path $wk | Out-Null
$pfa = @('-RunDir', (Join-Path $base 'run-pf'), '-WorkDir', $wk, '-Unit', 'selftest', '-RunId', 'selftest-pf', '-Kind', 'gate',
    '-CmdLine', (Get-FakeCmd '' 0 0), '-BudgetMin', '1', '-TargetDir', $base, '-DiskFloorGb', '1000000', '-RamFloorGb', '0', '-CommitFloorGb', '0', '-CapsFile', $caps)
$pf = Invoke-Kit 'start-gate.ps1' $pfa
Add-Result 'start-refused-below-disk-floor' '1' ([string]$pf.Code) ($pf.Code -eq 1)
$lockLeft = @(Get-ChildItem -LiteralPath (Join-Path $K 'locks') -Filter '*work_pf.lock').Count
Add-Result 'lock-released-after-refusal' '0 locks' ([string]$lockLeft) ($lockLeft -eq 0)
$savedTarget = $env:CARGO_TARGET_DIR
$env:CARGO_TARGET_DIR = $null
$nt = Invoke-Kit 'start-gate.ps1' @('-RunDir', (Join-Path $base 'run-nt'), '-WorkDir', $wk, '-Unit', 'selftest', '-RunId', 'selftest-nt',
    '-Kind', 'gate', '-CmdLine', (Get-FakeCmd '' 0 0), '-BudgetMin', '1', '-DiskFloorGb', '0', '-RamFloorGb', '0')
$env:CARGO_TARGET_DIR = $savedTarget
Add-Result 'start-refused-without-target-dir' '2' ([string]$nt.Code) ($nt.Code -eq 2)
$mc = Invoke-Kit 'start-gate.ps1' @('-RunDir', (Join-Path $base 'run-mc'), '-WorkDir', $wk, '-Unit', 'selftest', '-RunId', 'selftest-mc',
    '-Kind', 'gate', '-CmdLine', 'cargo xtask gate ^& echo', '-BudgetMin', '1', '-TargetDir', $base, '-DiskFloorGb', '0', '-RamFloorGb', '0')
Add-Result 'start-refused-cmd-metacharacter' '2' ([string]$mc.Code) ($mc.Code -eq 2)
$mf = Invoke-Kit 'start-gate.ps1' @('-RunDir', (Join-Path $base 'run-mf'), '-WorkDir', $wk, '-Unit', 'selftest', '-RunId', 'selftest-mf',
    '-Kind', 'tests', '-CmdLine', 'cargo test --locked -p demo --no-fail-fast', '-BudgetMin', '1', '-TargetDir', $base, '-DiskFloorGb', '0', '-RamFloorGb', '0', '-CapsFile', $caps)
Add-Result 'tests-kind-needs-json-messages' '2' ([string]$mf.Code) ($mf.Code -eq 2)
# The commit floor through start-gate: a floor of 10^6 GB refuses on any machine, before the run directory is made;
# without -CommitFloorGb, start-gate passes its default of 4 GB on (here refused for the disk, so nothing starts).
$wc = Join-Path $base 'work-cc'
New-Item -ItemType Directory -Path $wc | Out-Null
$q6 = Invoke-Kit 'start-gate.ps1' @('-RunDir', (Join-Path $base 'run-cc'), '-WorkDir', $wc, '-Unit', 'selftest', '-RunId', 'selftest-cc',
    '-Kind', 'gate', '-CmdLine', (Get-FakeCmd '' 0 0), '-BudgetMin', '1', '-TargetDir', $base, '-DiskFloorGb', '0', '-RamFloorGb', '0', '-CommitFloorGb', '1000000', '-CapsFile', $caps)
$ccRun = Test-Path -LiteralPath (Join-Path $base 'run-cc')
$ccLock = @(Get-ChildItem -LiteralPath (Join-Path $K 'locks') -Filter '*work_cc.lock').Count
Add-Result 'start-refused-below-commit-floor' '1, commit-low at floor 1000000GB, no run dir, 0 locks' ('{0}, run dir {1}, locks {2}: {3}' -f $q6.Code, $ccRun, $ccLock, (Get-Brief $q6.Out)) ($q6.Code -eq 1 -and (Test-CommitLine $q6.Out '1000000' $true) -and -not $ccRun -and $ccLock -eq 0)
$wd = Join-Path $base 'work-cd'
New-Item -ItemType Directory -Path $wd | Out-Null
$q7 = Invoke-Kit 'start-gate.ps1' @('-RunDir', (Join-Path $base 'run-cd'), '-WorkDir', $wd, '-Unit', 'selftest', '-RunId', 'selftest-cd',
    '-Kind', 'gate', '-CmdLine', (Get-FakeCmd '' 0 0), '-BudgetMin', '1', '-TargetDir', $base, '-DiskFloorGb', '1000000', '-RamFloorGb', '0', '-CapsFile', $caps)
Add-Result 'start-passes-default-commit-floor' '1, floor=4GB' ('{0}: {1}' -f $q7.Code, (Get-Brief $q7.Out)) ($q7.Code -eq 1 -and [regex]::IsMatch($q7.Out, 'commit=[0-9.]+GB floor=4GB'))

# The pre-flight, through the fallback (a missing guard path) and, when present, through the guard.
$none = Join-Path $base 'no-guard.exe'
$p1 = Invoke-Kit 'preflight.ps1' @('-Volume', $base, '-DiskFloorGb', '25', '-RamFloorGb', '0', '-CommitFloorGb', '0', '-InjectFreeGb', '1', '-Guard', $none, '-CapsFile', $caps)
Add-Result 'preflight-fallback-disk-low' '1' ([string]$p1.Code) ($p1.Code -eq 1)
$p2 = Invoke-Kit 'preflight.ps1' @('-Volume', $base, '-DiskFloorGb', '0', '-RamFloorGb', '1.5', '-CommitFloorGb', '0', '-InjectRamGb', '0.5', '-Guard', $none, '-CapsFile', $caps)
Add-Result 'preflight-fallback-ram-low' '1' ([string]$p2.Code) ($p2.Code -eq 1)
$p3 = Invoke-Kit 'preflight.ps1' @('-Volume', $base, '-DiskFloorGb', '0', '-RamFloorGb', '0', '-CommitFloorGb', '0', '-Guard', $none, '-CapsFile', $caps)
Add-Result 'preflight-fallback-pass' '0' ([string]$p3.Code) ($p3.Code -eq 0)
# 30 GB available less the 10 GB the empty capped directory may still grow is below the 25 GB floor; 40 GB is not.
$p7 = Invoke-Kit 'preflight.ps1' @('-Volume', $base, '-DiskFloorGb', '25', '-RamFloorGb', '0', '-CommitFloorGb', '0', '-InjectFreeGb', '30', '-Guard', $none, '-CapsFile', $caps10)
Add-Result 'preflight-fallback-cap-reserved' '1' ([string]$p7.Code) ($p7.Code -eq 1)
$p8 = Invoke-Kit 'preflight.ps1' @('-Volume', $base, '-DiskFloorGb', '25', '-RamFloorGb', '0', '-CommitFloorGb', '0', '-InjectFreeGb', '40', '-Guard', $none, '-CapsFile', $caps10)
Add-Result 'preflight-fallback-cap-control' '0' ([string]$p8.Code) ($p8.Code -eq 0)
$p9 = Invoke-Kit 'preflight.ps1' @('-Volume', $base, '-DiskFloorGb', '0', '-RamFloorGb', '0', '-Guard', $none, '-CapsFile', (Join-Path $base 'no-caps.txt'))
Add-Result 'preflight-no-caps-refused' '2' ([string]$p9.Code) ($p9.Code -eq 2)
# The commit floor (RULINGS R-10) on injected readings: 8 GB is below a floor of 10, 12 GB is not, and 3.5 GB is below
# the default floor of 4.
$q1 = Invoke-Kit 'preflight.ps1' @('-Volume', $base, '-DiskFloorGb', '0', '-RamFloorGb', '0', '-CommitFloorGb', '10', '-InjectCommitGb', '8', '-Guard', $none, '-CapsFile', $caps)
Add-Result 'preflight-fallback-commit-low' '1, commit-low at floor 10GB' ('{0}: {1}' -f $q1.Code, (Get-Brief $q1.Out)) ($q1.Code -eq 1 -and (Test-CommitLine $q1.Out '10' $true))
$q2 = Invoke-Kit 'preflight.ps1' @('-Volume', $base, '-DiskFloorGb', '0', '-RamFloorGb', '0', '-CommitFloorGb', '10', '-InjectCommitGb', '12', '-Guard', $none, '-CapsFile', $caps)
Add-Result 'preflight-fallback-commit-control' '0, floor 10GB, no commit-low' ('{0}: {1}' -f $q2.Code, (Get-Brief $q2.Out)) ($q2.Code -eq 0 -and (Test-CommitLine $q2.Out '10' $false))
$q3 = Invoke-Kit 'preflight.ps1' @('-Volume', $base, '-DiskFloorGb', '0', '-RamFloorGb', '0', '-InjectCommitGb', '3.5', '-Guard', $none, '-CapsFile', $caps)
Add-Result 'preflight-commit-default-floor' '1, commit-low at floor 4GB' ('{0}: {1}' -f $q3.Code, (Get-Brief $q3.Out)) ($q3.Code -eq 1 -and (Test-CommitLine $q3.Out '4' $true))
$g = Join-Path $K 'guard.exe'
if (Test-Path -LiteralPath $g) {
    $p4 = Invoke-Kit 'preflight.ps1' @('-Volume', $base, '-DiskFloorGb', '25', '-CommitFloorGb', '0', '-InjectFreeGb', '1', '-CapsFile', $caps)
    Add-Result 'preflight-guard-disk-low' '1' ([string]$p4.Code) ($p4.Code -eq 1)
    $p5 = Invoke-Kit 'preflight.ps1' @('-Volume', $base, '-CommitFloorGb', '0', '-InjectRamGb', '1', '-InjectFreeGb', '200', '-CapsFile', $caps)
    Add-Result 'preflight-guard-ram-low' '1' ([string]$p5.Code) ($p5.Code -eq 1)
    $p6 = Invoke-Kit 'preflight.ps1' @('-Volume', $base, '-CommitFloorGb', '0', '-InjectRamGb', '8', '-InjectFreeGb', '200', '-CapsFile', $caps)
    Add-Result 'preflight-guard-pass' '0' ([string]$p6.Code) ($p6.Code -eq 0)
    $p10 = Invoke-Kit 'preflight.ps1' @('-Volume', $base, '-CommitFloorGb', '0', '-InjectRamGb', '8', '-InjectFreeGb', '30', '-CapsFile', $caps10)
    Add-Result 'preflight-guard-cap-reserved' '1' ([string]$p10.Code) ($p10.Code -eq 1)
    $p11 = Invoke-Kit 'preflight.ps1' @('-Volume', $base, '-CommitFloorGb', '0', '-InjectRamGb', '8', '-InjectFreeGb', '40', '-CapsFile', $caps10)
    Add-Result 'preflight-guard-cap-control' '0' ([string]$p11.Code) ($p11.Code -eq 0)
    $q4 = Invoke-Kit 'preflight.ps1' @('-Volume', $base, '-InjectRamGb', '8', '-InjectFreeGb', '200', '-CommitFloorGb', '10', '-InjectCommitGb', '8', '-CapsFile', $caps)
    Add-Result 'preflight-guard-commit-low' '1, commit-low at floor 10GB' ('{0}: {1}' -f $q4.Code, (Get-Brief $q4.Out)) ($q4.Code -eq 1 -and (Test-CommitLine $q4.Out '10' $true))
    $q5 = Invoke-Kit 'preflight.ps1' @('-Volume', $base, '-InjectRamGb', '8', '-InjectFreeGb', '200', '-CommitFloorGb', '10', '-InjectCommitGb', '12', '-CapsFile', $caps)
    Add-Result 'preflight-guard-commit-control' '0, floor 10GB, no commit-low' ('{0}: {1}' -f $q5.Code, (Get-Brief $q5.Out)) ($q5.Code -eq 0 -and (Test-CommitLine $q5.Out '10' $false))
} else { [Console]::Out.WriteLine('note: no guard.exe in the kit: the guard cases are skipped (section 15 copies it)') }

# embed.ps1.
$js = Join-Path $base 'w.js'
$aj = Join-Path $base 'a.json'
Write-Text $aj "{ `"unit`": `"u1`", `"dryRun`": true }`n"
Write-Text $js "export const meta = { name: 'w', description: 'd' }`nconst B = 1`n"
$e1 = Invoke-Kit 'embed.ps1' @('-Script', $js, '-ArgsFile', $aj, '-Out', (Join-Path $base 'e1.js'))
Add-Result 'embed-no-marker-refused' '2' ([string]$e1.Code) ($e1.Code -eq 2)
Write-Text $js "export const meta = { name: 'w', description: 'd' }`r`nconst A = args || {} // EMBED`r`nconst A = args || {}`r`n"
$e2 = Invoke-Kit 'embed.ps1' @('-Script', $js, '-ArgsFile', $aj, '-Out', (Join-Path $base 'e2.js'))
Add-Result 'embed-two-markers-refused' '2' ([string]$e2.Code) ($e2.Code -eq 2)
Write-Text $js "export const meta = { name: 'w', description: 'd' }`nconst A = args || {} // EMBED`nreturn A`n"
[System.IO.File]::WriteAllText($js, ([System.IO.File]::ReadAllText($js)).Replace("`n", "`r`n"))
$e3 = Invoke-Kit 'embed.ps1' @('-Script', $js, '-ArgsFile', $aj, '-Out', (Join-Path $base 'e3.js'))
$t3 = ''
if (Test-Path -LiteralPath (Join-Path $base 'e3.js')) { $t3 = [System.IO.File]::ReadAllText((Join-Path $base 'e3.js')) }
Add-Result 'embed-writes-lf-copy' '0, no CR, embedded' ('{0}, CR {1}, embedded {2}' -f $e3.Code, $t3.Contains("`r"), $t3.Contains('const A = { "unit": "u1"')) ($e3.Code -eq 0 -and -not $t3.Contains("`r") -and $t3.Contains('const A = { "unit": "u1"'))

# local-settings.ps1 on a synthetic worktree.
$wt = Join-Path $base 'wt-demo'
New-Item -ItemType Directory -Path (Join-Path $wt '.claude') | Out-Null
$abs = ConvertTo-ClaudeAbs $wt
$seed = "{`n  `"permissions`": { `"deny`": [ `"Read($abs/crates/secret/**)`" ] },`n  `"env`": { `"CARGO_TARGET_DIR`": `"D:/t/laneA`", `"CARGO_BUILD_JOBS`": `"4`" }`n}`n"
Write-Text (Join-Path $wt '.claude\settings.local.json') $seed
$allowFile = Join-Path $base 'allow.txt'
Write-Text $allowFile "# test`nBash(echo selftest)`n"
$orch = Join-Path $base 'orch'
$root = Join-Path $base 'wtroot'
$l1 = Invoke-Kit 'local-settings.ps1' @('-Worktree', $wt, '-Orch', $orch, '-WtRoot', $root, '-AllowFile', $allowFile)
$t1 = [System.IO.File]::ReadAllText((Join-Path $wt '.claude\settings.local.json'))
$wantRule = 'Read(' + (ConvertTo-ClaudeAbs $root) + '/**/crates/secret/**)'
$wantBase = 'Read(' + (ConvertTo-ClaudeAbs $orch) + '/baseline.tsv)'
$ok1 = ($l1.Code -eq 0 -and $t1.Contains($wantRule.Replace('\', '/')) -and $t1.Contains($wantBase) -and $t1.Contains('Bash(echo selftest)') -and $t1.Contains('D:/t/laneA'))
Add-Result 'local-settings-adds-and-keeps' '0, rules added (baseline denied), env kept' ('{0}: {1}' -f $l1.Code, $l1.Out) $ok1
$l2 = Invoke-Kit 'local-settings.ps1' @('-Worktree', $wt, '-Orch', $orch, '-WtRoot', $root, '-AllowFile', $allowFile)
$t2 = [System.IO.File]::ReadAllText((Join-Path $wt '.claude\settings.local.json'))
Add-Result 'local-settings-idempotent' '0, unchanged' ('{0}, unchanged {1}' -f $l2.Code, ($t1 -eq $t2)) ($l2.Code -eq 0 -and $t1 -eq $t2)
Write-Text (Join-Path $wt '.claude\settings.local.json') "{ not json`n"
$l3 = Invoke-Kit 'local-settings.ps1' @('-Worktree', $wt, '-Orch', $orch, '-WtRoot', $root, '-AllowFile', $allowFile)
Add-Result 'local-settings-malformed-refused' '2' ([string]$l3.Code) ($l3.Code -eq 2)

# start-gate -Detach on a synthetic git repository: the checkout under the lock, the lockfile rules, DONE's head,
# tree and lockfile fields.
$repo = Join-Path $base 'repo'
New-Item -ItemType Directory -Path $repo | Out-Null
$gi = @('-c', 'user.name=selftest', '-c', 'user.email=selftest@invalid', '-c', 'commit.gpgsign=false')
Invoke-Git $repo @('init', '-q') | Out-Null
Invoke-Git $repo @('config', 'core.autocrlf', 'false') | Out-Null
Write-Text (Join-Path $repo 'a.txt') "a`n"
Write-Text (Join-Path $repo 'Cargo.lock') "lock 1`n"
Invoke-Git $repo @('add', '--', 'a.txt', 'Cargo.lock') | Out-Null
Invoke-Git $repo ($gi + @('commit', '-q', '-m', 'base')) | Out-Null
Invoke-Git $repo @('switch', '-q', '-c', 'm0/demo') | Out-Null
Write-Text (Join-Path $repo 'a.txt') "a`nb`n"
Invoke-Git $repo ($gi + @('commit', '-q', '-am', 'demo')) | Out-Null
Invoke-Git $repo @('switch', '-q', '-c', 'm0/demo-lock') | Out-Null
Write-Text (Join-Path $repo 'Cargo.lock') "lock 2`n"
Invoke-Git $repo ($gi + @('commit', '-q', '-am', 'lock')) | Out-Null
Invoke-Git $repo @('switch', '-q', '--detach', 'm0/demo') | Out-Null
$tip = (Invoke-Git $repo @('rev-parse', 'm0/demo')).Out.Trim()
$tipTree = (Invoke-Git $repo @('rev-parse', 'm0/demo^{tree}')).Out.Trim()
$c1 = Start-Detached 'detach-clean' $repo 'm0/demo'
if ($c1.Start.Code -eq 0) {
    $w = Wait-Done $c1.Run
    Add-Result 'detach-records-head-and-tree' "PASS, head $tip, tree $tipTree, lockfile current" ('{0}, head {1}, tree {2}, lockfile {3}' -f $w.Done['verdict'], $w.Done['head'], $w.Done['tree'], $w.Done['lockfile']) ($w.Done['verdict'] -eq 'PASS' -and $w.Done['head'] -eq $tip -and $w.Done['tree'] -eq $tipTree -and $w.Done['lockfile'] -eq 'current')
} else { Add-Result 'detach-records-head-and-tree' 'start 0' $c1.Start.Out $false }
Write-Text (Join-Path $repo 'stray.txt') "x`n"
$c2 = Start-Detached 'detach-dirty' $repo 'm0/demo'
Add-Result 'detach-dirty-refused' '2' ([string]$c2.Start.Code) ($c2.Start.Code -eq 2)
Remove-Item -LiteralPath (Join-Path $repo 'stray.txt') -Force
$c3 = Start-Detached 'gate-writes-lockfile' $repo 'm0/demo' (Join-Path $repo 'Cargo.lock')
if ($c3.Start.Code -eq 0) {
    $w = Wait-Done $c3.Run
    Add-Result 'lockfile-update-reported' 'lockfile updated' ('lockfile {0}, changes {1}' -f $w.Done['lockfile'], $w.Done['changes']) ($w.Done['lockfile'] -eq 'updated')
} else { Add-Result 'lockfile-update-reported' 'start 0' $c3.Start.Out $false }
$c4 = Start-Detached 'lockfile-differs' $repo 'm0/demo-lock'
Add-Result 'foreign-lockfile-refused' '2' ([string]$c4.Start.Code) ($c4.Start.Code -eq 2)
Write-Text (Join-Path $repo 'Cargo.lock') "lock 2`n"
$c5 = Start-Detached 'lockfile-equals-branch' $repo 'm0/demo-lock'
$h5 = (Invoke-Git $repo @('rev-parse', 'HEAD')).Out.Trim()
$t5 = (Invoke-Git $repo @('rev-parse', 'm0/demo-lock')).Out.Trim()
Add-Result 'lockfile-equal-to-branch-staged-and-switched' "start 0, HEAD $t5" ('start {0}, HEAD {1}' -f $c5.Start.Code, $h5) ($c5.Start.Code -eq 0 -and $h5 -eq $t5)
if ($c5.Start.Code -eq 0) { Wait-Done $c5.Run | Out-Null }

# The unit config (K1, docs/m0/workflow.md section 7 "The unit config"): its keys and sha256, the floor it gives the
# pre-flight, a differing option, the gate worktree and the test threads. Every reading is injected or every floor is
# 0, and every pre-flight runs the fallback (a missing guard path), whose line has headroom=.
function New-UnitConfig([string]$Name, [string]$Target, [string]$GateWt, [int]$Jobs, [int]$Threads, [int]$Floor, [string]$Extra = '') {
    $p = Join-Path $base ($Name + '.toml')
    $t = ('target_dir = "{0}"' -f $Target.Replace('\', '/')) + "`n" + ('gate_wt = "{0}"' -f $GateWt.Replace('\', '/')) + "`n" + ("jobs = {0}`ntest_threads = {1}`nfloor_gb = {2}`n" -f $Jobs, $Threads, $Floor) + $Extra
    Write-Text $p $t
    return @{ Path = $p; Sha = (Get-FileHash -LiteralPath $p -Algorithm SHA256).Hash.ToLowerInvariant() }
}
function Test-SameDir([string]$A, [string]$B) { return [string]::Equals($A.Replace('\', '/').TrimEnd('/'), $B.Replace('\', '/').TrimEnd('/'), [System.StringComparison]::OrdinalIgnoreCase) }
function New-Dir([string]$Name) { $d = Join-Path $base $Name; New-Item -ItemType Directory -Path $d | Out-Null; return $d }
$k1t = New-Dir 'k1-target'
$k1g = New-Dir 'k1-gatewt'
$cf13 = New-UnitConfig 'k1-floor13' $k1t $k1g 3 5 13
$d1 = Invoke-Kit 'preflight.ps1' @('-UnitConfig', $cf13.Path, '-UnitConfigSha256', $cf13.Sha, '-InjectFreeGb', '100', '-InjectRamGb', '8', '-InjectCommitGb', '12', '-Guard', $none, '-CapsFile', $caps)
$cf0 = New-UnitConfig 'k1-floor0' $k1t $k1g 3 5 0
$k1run = Join-Path $base 'run-k1-defaults'
$savedJobs = $env:CARGO_BUILD_JOBS
$env:CARGO_BUILD_JOBS = '9'
$d2 = Invoke-Kit 'start-gate.ps1' @('-UnitConfig', $cf0.Path, '-UnitConfigSha256', $cf0.Sha, '-RunDir', $k1run, '-Unit', 'selftest', '-RunId', 'selftest-k1-defaults',
    '-Kind', 'gate', '-CmdLine', (Get-FakeCmd (New-Lines 'k1-defaults' $pass) 0 0), '-BudgetMin', '2', '-RamFloorGb', '0', '-CommitFloorGb', '0', '-Guard', $none, '-CapsFile', $caps)
$env:CARGO_BUILD_JOBS = $savedJobs
$d2v = ''
$d2p = @{}
if ($d2.Code -eq 0) { $d2v = (Wait-Done $k1run).Done['verdict']; $d2p = Read-KeyValues (Join-Path $k1run 'params.txt') }
$okD1 = ($d1.Code -eq 0 -and [regex]::IsMatch($d1.Out, 'headroom=[0-9.]+GB floor=13GB'))
$okD2 = ($d2.Code -eq 0 -and $d2v -eq 'PASS' -and [regex]::IsMatch($d2.Out, 'headroom=[0-9.]+GB floor=0GB'))
$okD3 = ($d2p.ContainsKey('unit_config') -and $d2p['unit_config'] -eq $cf0.Path -and $d2p['test_threads'] -eq '5' -and (Test-SameDir $d2p['target_dir'] $k1t) -and $d2p['jobs'] -eq '3')
Add-Result 'K1-defaults' 'preflight 0 floor=13GB; start-gate 0, PASS, floor=0GB; params unit_config, test_threads 5, target and jobs 3 from the config' ('preflight {0} {1}; start-gate {2} {3}: {4}; params {5}' -f $d1.Code, $okD1, $d2.Code, $d2v, (Get-Brief $d2.Out), (($d2p.Keys | Sort-Object | ForEach-Object { '{0}={1}' -f $_, $d2p[$_] }) -join ' ')) ($okD1 -and $okD2 -and $okD3)
$f1 = Invoke-Kit 'preflight.ps1' @('-UnitConfig', $cf13.Path, '-UnitConfigSha256', $cf13.Sha, '-InjectFreeGb', '12', '-InjectRamGb', '8', '-InjectCommitGb', '12', '-Guard', $none, '-CapsFile', $caps)
$okF = ($f1.Code -eq 1 -and [regex]::IsMatch($f1.Out, 'verdict=refuse disk-low ') -and -not [regex]::IsMatch($f1.Out, 'ram-low|commit-low') -and [regex]::IsMatch($f1.Out, 'headroom=[0-9.]+GB floor=13GB'))
Add-Result 'K1-floor' '1, refuse disk-low only, headroom= floor=13GB' ('{0}: {1}' -f $f1.Code, (Get-Brief $f1.Out)) $okF
$mrun = Join-Path $base 'run-k1-mismatch'
$m1 = Invoke-Kit 'start-gate.ps1' @('-UnitConfig', $cf0.Path, '-UnitConfigSha256', $cf0.Sha, '-TargetDir', (Join-Path $base 'other'), '-RunDir', $mrun, '-Unit', 'selftest', '-RunId', 'selftest-k1-mismatch',
    '-Kind', 'gate', '-CmdLine', (Get-FakeCmd '' 0 0), '-BudgetMin', '1', '-RamFloorGb', '0', '-CommitFloorGb', '0', '-Guard', $none, '-CapsFile', $caps)
# Each other explicit value that differs exits 2 naming it: start-gate's -Jobs, -DiskFloorGb and a gate's -WorkDir,
# each with no run directory, and preflight's -DiskFloorGb. The controls pass the config's own values first: start-gate
# runs to PASS, and preflight passes with floor=13GB. A leg's message is compared with its white space removed.
function Test-Says([string]$Out, [string]$Want) { return ($Out -replace '\s', '').Contains(($Want -replace '\s', '')) }
function Get-Leg([string]$Leg, [int]$Code, [bool]$Ok, [string]$Out) {
    if ($Ok) { return ('{0} {1} ok' -f $Leg, $Code) }
    return ('{0} {1} BAD: {2}' -f $Leg, $Code, (Get-Brief $Out))
}
function Invoke-K1Gate([string]$Leg, [string[]]$Extra, [string[]]$Lines) {
    $run = Join-Path $base ('run-k1-' + $Leg)
    $lf = ''
    if ($Lines.Count -gt 0) { $lf = New-Lines ('k1-' + $Leg) $Lines }
    $a = @('-UnitConfig', $cf0.Path, '-UnitConfigSha256', $cf0.Sha, '-RunDir', $run, '-Unit', 'selftest', '-RunId', ('selftest-k1-' + $Leg),
        '-Kind', 'gate', '-CmdLine', (Get-FakeCmd $lf 0 0), '-BudgetMin', '2', '-RamFloorGb', '0', '-CommitFloorGb', '0', '-Guard', $none, '-CapsFile', $caps) + $Extra
    return @{ Run = $run; R = (Invoke-Kit 'start-gate.ps1' $a) }
}
$mOk = ($m1.Code -eq 2 -and $m1.Out.Contains('-TargetDir') -and -not (Test-Path -LiteralPath $mrun))
$mGot = New-Object System.Collections.ArrayList
[void]$mGot.Add((Get-Leg 'targetdir' $m1.Code $mOk $m1.Out))
$ce = Invoke-K1Gate 'equal' @('-TargetDir', $k1t, '-Jobs', '3', '-DiskFloorGb', '0', '-WorkDir', $k1g) $pass
$cev = ''
if ($ce.R.Code -eq 0) { $cev = (Wait-Done $ce.Run).Done['verdict'] }
$ok = ($ce.R.Code -eq 0 -and $cev -eq 'PASS')
if (-not $ok) { $mOk = $false }
[void]$mGot.Add((Get-Leg ('equal-control ' + $cev) $ce.R.Code $ok $ce.R.Out))
$pfe = Invoke-Kit 'preflight.ps1' @('-UnitConfig', $cf13.Path, '-UnitConfigSha256', $cf13.Sha, '-DiskFloorGb', '13', '-InjectFreeGb', '100', '-InjectRamGb', '8', '-InjectCommitGb', '12', '-Guard', $none, '-CapsFile', $caps)
$ok = ($pfe.Code -eq 0 -and [regex]::IsMatch($pfe.Out, 'headroom=[0-9.]+GB floor=13GB'))
if (-not $ok) { $mOk = $false }
[void]$mGot.Add((Get-Leg 'preflight-equal-control' $pfe.Code $ok $pfe.Out))
$k1o = New-Dir 'k1-other-wt'
$mLegs = @(
    @{ Leg = 'jobs'; Extra = @('-Jobs', '9'); Want = '-Jobs 9 differs' },
    @{ Leg = 'floor'; Extra = @('-DiskFloorGb', '12'); Want = '-DiskFloorGb 12 differs' },
    @{ Leg = 'workdir'; Extra = @('-WorkDir', $k1o); Want = "differs from the unit config's gate_wt" })
foreach ($l in $mLegs) {
    $x = Invoke-K1Gate $l.Leg $l.Extra @()
    $ok = ($x.R.Code -eq 2 -and (Test-Says $x.R.Out $l.Want) -and -not (Test-Path -LiteralPath $x.Run))
    if (-not $ok) { $mOk = $false }
    [void]$mGot.Add((Get-Leg $l.Leg $x.R.Code $ok $x.R.Out))
}
$pfm = Invoke-Kit 'preflight.ps1' @('-UnitConfig', $cf13.Path, '-UnitConfigSha256', $cf13.Sha, '-DiskFloorGb', '12', '-InjectFreeGb', '100', '-InjectRamGb', '8', '-InjectCommitGb', '12', '-Guard', $none, '-CapsFile', $caps)
$ok = ($pfm.Code -eq 2 -and (Test-Says $pfm.Out '-DiskFloorGb 12 differs'))
if (-not $ok) { $mOk = $false }
[void]$mGot.Add((Get-Leg 'preflight-floor' $pfm.Code $ok $pfm.Out))
Add-Result 'K1-mismatch' '2 naming the option and no run dir for -TargetDir, -Jobs, -DiskFloorGb and -WorkDir, preflight 2 for -DiskFloorGb; the equal controls 0' ($mGot -join '; ') $mOk
$cfu = New-UnitConfig 'k1-unknown' $k1t $k1g 3 5 0 "colour = `"red`"`n"
$u1 = Invoke-Kit 'start-gate.ps1' @('-UnitConfig', $cfu.Path, '-UnitConfigSha256', $cfu.Sha, '-RunDir', (Join-Path $base 'run-k1-unknown'), '-Unit', 'selftest', '-RunId', 'selftest-k1-unknown',
    '-Kind', 'gate', '-CmdLine', (Get-FakeCmd '' 0 0), '-BudgetMin', '1', '-RamFloorGb', '0', '-CommitFloorGb', '0', '-Guard', $none, '-CapsFile', $caps)
# The other parse refusals, each through preflight on injected readings: a key twice, a key missing and a value of the
# wrong kind exit 2 naming the key; the control, a config with a comment and a blank line, passes with floor=0GB.
function New-RawConfig([string]$Name, [string]$Text) {
    $p = Join-Path $base ($Name + '.toml')
    Write-Text $p $Text
    return @{ Path = $p; Sha = (Get-FileHash -LiteralPath $p -Algorithm SHA256).Hash.ToLowerInvariant() }
}
function Invoke-K1Pre($Cfg) {
    return (Invoke-Kit 'preflight.ps1' @('-UnitConfig', $Cfg.Path, '-UnitConfigSha256', $Cfg.Sha, '-InjectFreeGb', '100', '-InjectRamGb', '8', '-InjectCommitGb', '12', '-Guard', $none, '-CapsFile', $caps))
}
$uOk = ($u1.Code -eq 2 -and $u1.Out.Contains('colour'))
$uGot = New-Object System.Collections.ArrayList
[void]$uGot.Add((Get-Leg 'unknown' $u1.Code $uOk $u1.Out))
$kp = ('target_dir = "{0}"' -f $k1t.Replace('\', '/')) + "`n" + ('gate_wt = "{0}"' -f $k1g.Replace('\', '/')) + "`n"
$uc = Invoke-K1Pre (New-RawConfig 'k1-comment' ("# a comment`n`n" + $kp + "jobs = 3`ntest_threads = 5`nfloor_gb = 0`n"))
$ok = ($uc.Code -eq 0 -and [regex]::IsMatch($uc.Out, 'headroom=[0-9.]+GB floor=0GB'))
if (-not $ok) { $uOk = $false }
[void]$uGot.Add((Get-Leg 'comment-control' $uc.Code $ok $uc.Out))
$uLegs = @(
    @{ Leg = 'twice'; Text = ($kp + "jobs = 3`ntest_threads = 5`nfloor_gb = 0`njobs = 4`n"); Want = @('the key jobs twice') },
    @{ Leg = 'missing'; Text = ($kp + "jobs = 3`ntest_threads = 5`n"); Want = @('no key floor_gb') },
    @{ Leg = 'kind'; Text = ($kp + "jobs = `"3`"`ntest_threads = 5`nfloor_gb = 0`n"); Want = @('the key jobs in', 'must be a integer') })
foreach ($l in $uLegs) {
    $x = Invoke-K1Pre (New-RawConfig ('k1-' + $l.Leg) $l.Text)
    $ok = ($x.Code -eq 2)
    foreach ($w in $l.Want) { if (-not (Test-Says $x.Out $w)) { $ok = $false } }
    if (-not $ok) { $uOk = $false }
    [void]$uGot.Add((Get-Leg $l.Leg $x.Code $ok $x.Out))
}
Add-Result 'K1-unknown' '2 naming the key for an unknown key, a key twice, a key missing and a value of the wrong kind; the comment control 0' ($uGot -join '; ') $uOk
$zero = '0' * 64
$s1 = Invoke-Kit 'start-gate.ps1' @('-UnitConfig', $cf0.Path, '-UnitConfigSha256', $zero, '-RunDir', (Join-Path $base 'run-k1-sha'), '-Unit', 'selftest', '-RunId', 'selftest-k1-sha',
    '-Kind', 'gate', '-CmdLine', (Get-FakeCmd '' 0 0), '-BudgetMin', '1', '-RamFloorGb', '0', '-CommitFloorGb', '0', '-Guard', $none, '-CapsFile', $caps)
# The config and its sha go together: either one alone exits 2 saying so.
$sOk = ($s1.Code -eq 2 -and $s1.Out.Contains($zero))
$sGot = New-Object System.Collections.ArrayList
[void]$sGot.Add((Get-Leg 'zero-sha' $s1.Code $sOk $s1.Out))
$sLegs = @(
    @{ Leg = 'config-alone'; Args = @('-UnitConfig', $cf0.Path) },
    @{ Leg = 'sha-alone'; Args = @('-UnitConfigSha256', $cf0.Sha, '-Volume', $base) })
foreach ($l in $sLegs) {
    $x = Invoke-Kit 'preflight.ps1' ($l.Args + @('-InjectFreeGb', '100', '-InjectRamGb', '8', '-InjectCommitGb', '12', '-Guard', $none, '-CapsFile', $caps))
    $ok = ($x.Code -eq 2 -and (Test-Says $x.Out '-UnitConfig and -UnitConfigSha256 go together'))
    if (-not $ok) { $sOk = $false }
    [void]$sGot.Add((Get-Leg $l.Leg $x.Code $ok $x.Out))
}
Add-Result 'K1-sha' '2 naming the sha; 2, go together, for the config or the sha alone' ($sGot -join '; ') $sOk
$k1g2 = New-Dir 'k1-gatewt-2'
$cfg2 = New-UnitConfig 'k1-gatewd' $k1t $k1g2 3 5 0
$grun = Join-Path $base 'run-k1-gatewd'
$g1 = Invoke-Kit 'start-gate.ps1' @('-UnitConfig', $cfg2.Path, '-UnitConfigSha256', $cfg2.Sha, '-RunDir', $grun, '-Unit', 'selftest', '-RunId', 'selftest-k1-gatewd',
    '-Kind', 'gate', '-CmdLine', (Get-FakeCmd (New-Lines 'k1-gatewd' $pass) 0 0), '-BudgetMin', '2', '-RamFloorGb', '0', '-CommitFloorGb', '0', '-Guard', $none, '-CapsFile', $caps)
$gp = @{}
if ($g1.Code -eq 0) { Wait-Done $grun | Out-Null; $gp = Read-KeyValues (Join-Path $grun 'params.txt') }
Add-Result 'K1-gatewd' "start 0, workdir $k1g2" ('start {0}, workdir {1}' -f $g1.Code, $gp['workdir']) ($g1.Code -eq 0 -and $gp.ContainsKey('workdir') -and (Test-SameDir $gp['workdir'] $k1g2))
$pe = Join-Path $base 'printenv.ps1'
Write-Text $pe ("[Console]::Out.WriteLine('RUST_TEST_THREADS=' + `$env:RUST_TEST_THREADS)`n" + (($pass | ForEach-Object { "[Console]::Out.WriteLine('" + $_ + "')" }) -join "`n") + "`nexit 0`n")
$k1g3 = New-Dir 'k1-gatewt-3'
$cft = New-UnitConfig 'k1-threads' $k1t $k1g3 3 3 0
$trun = Join-Path $base 'run-k1-threads'
$savedThreads = $env:RUST_TEST_THREADS
$env:RUST_TEST_THREADS = '7'
$t1 = Invoke-Kit 'start-gate.ps1' @('-UnitConfig', $cft.Path, '-UnitConfigSha256', $cft.Sha, '-RunDir', $trun, '-Unit', 'selftest', '-RunId', 'selftest-k1-threads',
    '-Kind', 'gate', '-CmdLine', ('{0} -NoProfile -ExecutionPolicy Bypass -File {1}' -f $PS, $pe), '-BudgetMin', '2', '-RamFloorGb', '0', '-CommitFloorGb', '0', '-Guard', $none, '-CapsFile', $caps)
$env:RUST_TEST_THREADS = $savedThreads
$tp = @{}
$tl3 = ''
if ($t1.Code -eq 0) { Wait-Done $trun | Out-Null; $tp = Read-KeyValues (Join-Path $trun 'params.txt'); $tl3 = (Read-Lines (Join-Path $trun 'log.txt')) -join ' ' }
Add-Result 'K1-threads' 'params test_threads=3, the command printed RUST_TEST_THREADS=3' ('start {0}, test_threads={1}, log: {2}' -f $t1.Code, $tp['test_threads'], (Get-Brief $tl3)) ($t1.Code -eq 0 -and $tp['test_threads'] -eq '3' -and $tl3.Contains('RUST_TEST_THREADS=3'))
# The no-config control: the call of gate-pass-rows-exit-3, with no -UnitConfig, keeps today's behaviour.
Test-Verdict 'K1-control' 'gate' $pass 3 'FAIL' 1 | Out-Null

# The cargo wrapper (K2): a fake cargo first on PATH prints the environment, its arguments and its directory; the
# session's three variables hold other values and MOIRAI_TEST_TIER is unset for the calls.
$fakebin = New-Dir 'fakebin'
Write-Text (Join-Path $fakebin 'cargo.cmd') ("@echo off`r`necho CARGO_TARGET_DIR=%CARGO_TARGET_DIR%`r`necho CARGO_BUILD_JOBS=%CARGO_BUILD_JOBS%`r`necho RUST_TEST_THREADS=%RUST_TEST_THREADS%`r`necho MOIRAI_TEST_TIER=%MOIRAI_TEST_TIER%`r`necho ARGS=%*`r`necho CWD=%CD%`r`nexit /b 0`r`n")
$k2w = New-Dir 'k2-tree'
$cf2 = New-UnitConfig 'k2' $k1t $k1g 3 5 0
$saved = @{ Path = $env:Path; T = $env:CARGO_TARGET_DIR; J = $env:CARGO_BUILD_JOBS; R = $env:RUST_TEST_THREADS; M = $env:MOIRAI_TEST_TIER }
$env:Path = $fakebin + ';' + $env:Path
$env:CARGO_TARGET_DIR = 'D:/elsewhere'
$env:CARGO_BUILD_JOBS = '9'
$env:RUST_TEST_THREADS = '7'
$env:MOIRAI_TEST_TIER = $null
$e1 = Invoke-Kit 'cargo.ps1' @('-UnitConfig', $cf2.Path, '-UnitConfigSha256', $cf2.Sha, '-WorkDir', $k2w, 'build -p demo')
$e2 = Invoke-Kit 'cargo.ps1' @('-UnitConfig', $cf2.Path, '-UnitConfigSha256', $cf2.Sha, '-WorkDir', $k2w, '-TestTier', 'pr', 'test --locked -p demo')
$e3 = Invoke-Kit 'cargo.ps1' @('-UnitConfig', (Join-Path $base 'no-such.toml'), '-UnitConfigSha256', $cf2.Sha, '-WorkDir', $k2w, 'build -p demo')
$e4 = Invoke-Kit 'cargo.ps1' @('-UnitConfig', $cf2.Path, '-UnitConfigSha256', $cf2.Sha, '-WorkDir', $k2w, 'fmt -p demo -- --check')
$e5 = Invoke-Kit 'cargo.ps1' @('-UnitConfig', $cf2.Path, '-UnitConfigSha256', ('f' * 64), '-WorkDir', $k2w, 'build -p demo')
# The wrapper's own refusals: a tier other than pr, no -WorkDir, and a metacharacter in the cargo arguments.
$e6 = Invoke-Kit 'cargo.ps1' @('-UnitConfig', $cf2.Path, '-UnitConfigSha256', $cf2.Sha, '-WorkDir', $k2w, '-TestTier', 'nightly', 'test --locked -p demo')
$e7 = Invoke-Kit 'cargo.ps1' @('-UnitConfig', $cf2.Path, '-UnitConfigSha256', $cf2.Sha, 'build -p demo')
$e8 = Invoke-Kit 'cargo.ps1' @('-UnitConfig', $cf2.Path, '-UnitConfigSha256', $cf2.Sha, '-WorkDir', $k2w, 'build -p demo%x')
$env:Path = $saved.Path
$env:CARGO_TARGET_DIR = $saved.T
$env:CARGO_BUILD_JOBS = $saved.J
$env:RUST_TEST_THREADS = $saved.R
$env:MOIRAI_TEST_TIER = $saved.M
$t2 = $k1t.Replace('\', '/')
$okE1 = ($e1.Code -eq 0 -and $e1.Out.Contains("CARGO_TARGET_DIR=$t2") -and $e1.Out.Contains('CARGO_BUILD_JOBS=3') -and $e1.Out.Contains('RUST_TEST_THREADS=5') -and $e1.Out.Contains("CWD=$k2w"))
Add-Result 'K2-env' "0, CARGO_TARGET_DIR=$t2 CARGO_BUILD_JOBS=3 RUST_TEST_THREADS=5 in the tree" ('{0}: {1}' -f $e1.Code, (Get-Brief $e1.Out)) $okE1
$okT = ($e2.Code -eq 0 -and $e2.Out.Contains('MOIRAI_TEST_TIER=pr'))
$okT6 = ($e6.Code -eq 2 -and (Test-Says $e6.Out '-TestTier takes pr only, not nightly') -and -not $e6.Out.Contains('ARGS='))
Add-Result 'K2-tier' '0, MOIRAI_TEST_TIER=pr; 2 for -TestTier nightly, cargo not run' ('{0}: {1}; {2}' -f $e2.Code, (Get-Brief $e2.Out), (Get-Leg 'nightly' $e6.Code $okT6 $e6.Out)) ($okT -and $okT6)
$okM = ($e3.Code -eq 2 -and $e3.Out.Contains('no-such.toml'))
$okM7 = ($e7.Code -eq 2 -and (Test-Says $e7.Out "cargo: no work directory ''") -and -not $e7.Out.Contains('ARGS='))
Add-Result 'K2-missing' '2, names the path; 2 for no -WorkDir, cargo not run' ('{0}: {1}; {2}' -f $e3.Code, (Get-Brief $e3.Out), (Get-Leg 'no-workdir' $e7.Code $okM7 $e7.Out)) ($okM -and $okM7)
$args4 = @($e4.Out -split "`r?`n" | Where-Object { $_.StartsWith('ARGS=') })
$okA = ($e4.Code -eq 0 -and $args4.Count -eq 1 -and $args4[0].TrimEnd() -eq 'ARGS=fmt -p demo -- --check')
$okA8 = ($e8.Code -eq 2 -and (Test-Says $e8.Out 'the cargo arguments must not contain') -and -not $e8.Out.Contains('ARGS='))
Add-Result 'K2-args' '0, exactly ARGS=fmt -p demo -- --check; 2 for a metacharacter, cargo not run' ('{0}: {1}; {2}' -f $e4.Code, ($args4 -join ' | '), (Get-Leg 'metacharacter' $e8.Code $okA8 $e8.Out)) ($okA -and $okA8)
Add-Result 'K2-sha' '2, names the sha' ('{0}: {1}' -f $e5.Code, (Get-Brief $e5.Out)) ($e5.Code -eq 2 -and $e5.Out.Contains('f' * 64))

}

Invoke-OwnershipCases

$bad = @($results | Where-Object { -not $_.Ok })
Write-Output ('selftest: {0} of {1} cases behaved; kit {2}; runs in {3}' -f ($results.Count - $bad.Count), $results.Count, (Get-KitHash), $base)
if ($bad.Count -gt 0) { Write-Output 'selftest: FAIL'; exit 1 }
Write-Output 'selftest: PASS'
exit 0
```

### A.12 `kit/cargo.ps1`

```powershell
# cargo.ps1 - run one cargo command of a unit agent with its unit config's target directory, jobs and test threads
# (docs/m0/workflow.md section 7 "The unit config", Appendix A; RULINGS R-178 OQ-1).
#
#   powershell.exe -NoProfile -ExecutionPolicy Bypass -File <kit>/cargo.ps1 -UnitConfig <ORCH>/<unit>/unit.toml
#     -UnitConfigSha256 <hex> -WorkDir <tree> [-TestTier pr] "<cargo arguments>"
#
# The cargo arguments are one quoted string, split on white space (no word may contain a space, and none of
# & | < > ^ % or a double quote may appear): a bare -- is PowerShell's own end-of-parameters token and a bare -p an
# unknown parameter, while one string never meets the binder, so "fmt -p x -- --check" reaches cargo intact. The unit
# config is checked as start-gate.ps1 checks it (kit-common's Read-UnitConfig): a missing file, a wrong sha256 or a
# bad key exits 2. It sets CARGO_TARGET_DIR, CARGO_BUILD_JOBS and RUST_TEST_THREADS from target_dir, jobs and
# test_threads, and MOIRAI_TEST_TIER=pr under -TestTier pr (any other value is refused), then runs cargo from PATH in
# -WorkDir, its output unchanged. Its first output line names the four values, the tree and the words. No parameter
# is mandatory, so a missing one never prompts. Exit codes: cargo's own; 2 refused (usage, the config, the
# arguments).
[CmdletBinding(PositionalBinding = $false)]
param(
    [string]$UnitConfig = '',
    [string]$UnitConfigSha256 = '',
    [string]$WorkDir = '',
    [string]$TestTier = '',
    [Parameter(Position = 0)][string]$CargoArgs = ''
)
. (Join-Path $PSScriptRoot 'kit-common.ps1')

if ($UnitConfig -eq '') { Fail 2 'cargo: no -UnitConfig: a unit agent runs cargo with its unit config (docs/m0/workflow.md section 7)' }
$cfg = Read-UnitConfig $UnitConfig $UnitConfigSha256 'cargo'
if ($WorkDir -eq '' -or -not (Test-Path -LiteralPath $WorkDir -PathType Container)) { Fail 2 "cargo: no work directory '$WorkDir' (-WorkDir <tree>)" }
if ($TestTier -ne '' -and $TestTier -ne 'pr') { Fail 2 "cargo: -TestTier takes pr only, not $TestTier" }
if ($CargoArgs -match '[&|<>^%"]') { Fail 2 'cargo: the cargo arguments must not contain & | < > ^ % or a double quote' }
$words = @($CargoArgs.Trim() -split '\s+' | Where-Object { $_ -ne '' })
if ($words.Count -lt 1) { Fail 2 'cargo: no cargo arguments: pass them as one quoted string' }
$app = Get-Command -Name 'cargo' -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
if ($null -eq $app) { Fail 2 'cargo: no cargo on PATH' }
$env:CARGO_TARGET_DIR = $cfg['target_dir']
$env:CARGO_BUILD_JOBS = $cfg['jobs']
$env:RUST_TEST_THREADS = $cfg['test_threads']
if ($TestTier -eq 'pr') { $env:MOIRAI_TEST_TIER = 'pr' }
[Console]::Out.WriteLine(('cargo.ps1: CARGO_TARGET_DIR={0} CARGO_BUILD_JOBS={1} RUST_TEST_THREADS={2} MOIRAI_TEST_TIER={3} in {4}: cargo {5}' -f $env:CARGO_TARGET_DIR, $env:CARGO_BUILD_JOBS, $env:RUST_TEST_THREADS, $env:MOIRAI_TEST_TIER, $WorkDir, ($words -join ' ')))
Set-Location -LiteralPath $WorkDir
$old = $ErrorActionPreference
$ErrorActionPreference = 'Continue'
try { & $app.Path @words } finally { $ErrorActionPreference = $old }
exit $LASTEXITCODE
```
