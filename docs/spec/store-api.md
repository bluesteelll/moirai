# The logical `Store` API

| | |
|---|---|
| Title | The logical `Store` API: typed commands forming the semantic core of every write, version-control and maintenance verb; typed results in the `--json v1` data shape; the caller context resolved as data; the injected deterministic environment (clock, boot identity, liveness slots, entropy, simulated project trees and git histories); `state(ref)` with its digests; and the rule by which the reference model and the engine are compared |
| Chapter | [API], `docs/spec/store-api.md`; examples in `docs/spec/store-api/examples/*.json` |
| Status | draft, pass 1 pending |
| Work package | WP-25 (R-SPEC-F), [PLAN §3.2] item 2 |
| Sources | [60 §3.1] item 2 and item 9; [60 §4.1]–[60 §4.4] (the model's role, scope, what is out of scope, how engine and model are compared); [60 §3.13] GT2, GT18; [60 §2.5] rows "Store parameters", "Derived-state semantics", "Harness-agnostic interface and pure Rust"; [AR §2.13] (T13: the `Store` API is an M0 deliverable); [AR §2.16] (T16: versioned versus runtime state); [AR §3.1]–[AR §3.6]; [AR §4.5] steps 2–11 (the three-phase write, idempotency order, markers from net ops, the printed result); [AR §4.6] "Not hashed" and "Net changeset = state diff"; [AR §5a.1]–[AR §5a.9]; [AR §5d.1]–[AR §5d.3]; [AR §6.2]–[AR §6.6]; [AR §7.1] (verbs, flags, conventions, exit codes), [AR §7.2] (MCP tools, branch resolution), [AR §7.3], [AR §7.6]; [AR §8.3] row "GT2 differential, runtime tables included"; [50 §3.1], [50 §3.8]–[50 §3.10], [50 §4.2], [50 §4.4]; [90 §4.1]–[90 §4.4], [90 §7.1]–[90 §7.2], [90 §10.1]; [40 §3.2]–[40 §3.7], [40 §8.3.2] (subset consistency); [80 §2.7.1], [80 §2.7.2], [80 §2.10] P9, [80 §3.1] X-F7; [PLAN §3.2] WP-25 and WP-90, [PLAN §6.2] R4; the delegations of the written chapters: [F05 §8.7] and §9.6 (`Idem.result`), [F06 §4.4.7] (the payload of a verb without a `TX` block), [F06 §5.5] (`pathmove.hlc` under the injected clock), [F08 §5.4.4] (order-key generation), [F11 §8] and its open point 4, [F17 §1.5] SP-1, SP-2 and OP-17-17, [F19 §1.2], §8.2 and its open point 30, [CFG §7.6] and its open point 11, [OS/clock §1], [RULES/status-machines] open point 16 (rows CO-002, CO-003), [RULES/role-write-policy] WS-004, [RULES/pack-classes] NR-001 (the names of the digest parameter); the rules this chapter follows from chapters written after its first draft: [F12 §2.4]–§2.6 (ref-name rules and completion), §3.2 and §3.8 (commit literals and forms), §6.6 (key texts), §9 (staging); [F07 §6.3] (canonical values, defaults absent); [LQ/std §4.15] (the `diff` order) and §7.3 (procedure yields); [LQ/errors §5.7] (code-specific keys); [RULES/role-write-policy] WR-005; [RULES/delete-policy-matrix] DP-003; [OS/clock §7]; the Klotho names: the owner's ruling R-49 of 2026-10-13 (the hash-domain strings, the trailer prefix of the message rule, the branch field of the `lane` kind); the merge and the cut of `HARVEST` ranges (§8.5, §8.8, open point 51) and one needs-triage note per released task lease (§18): the owner's rulings R-127 of 2026-10-22 (F2-Q8 (b), F2-Q7b) and R-139 of 2026-10-23 |
| Depends on | [F01], [F02], [F05], [F06], [F08]; cites [F03], [F04], [F07], [F11], [F12], [F13], [F14], [F16], [F17], [F18], [F19], [F20], [CFG], [OS/clock], [OS/proc], [OS/path], [LQ/envelope], [LQ/errors], [LQ/std], [LQ/canonical-ast], [LQ/json-ir], [RULES/state-definition], [RULES/status-machines], [RULES/role-write-policy], [RULES/delete-policy-matrix], [RULES/merge-table], [RULES/link-merge-rules], [RULES/pack-classes] |

## 1. Scope

### 1.1 What the API is

The logical `Store` API is the interface of [60 §3.1] item 2. It has four parts:

- **Commands.** Typed operations, each the semantic core of one or more verbs. Every write, version-control and
  maintenance verb of [AR §7.1], every MCP tool call of [AR §7.2] and every hook that writes compiles to exactly one command
  (the door table of §18). Every read verb is one command, `Query`, because read verbs are named queries ([AR §7.7.2]).
- **Results** in the `--json v1` data shape of [F19 §8] and [LQ/envelope §7] (§3).
- **`state(ref)`**, a snapshot of the versioned state at a view, and its two digests (§15).
- **The injected deterministic environment** (§6): the wall and boot clocks, the boot identity, the liveness-slot table,
  the entropy, and, for R4, simulated project trees and abstract git histories. [OS/clock §1] calls its clock part "the
  Store API's injected deterministic clock".

### 1.2 Who implements it

- **The reference model**, from M0: every command of this chapter, with its own Rust types (WP-90 to WP-94, [PLAN §3.2]
  item 9). The model has no JSON code; `moirai-testkit` (M1) converts its results into the JSON of §3–§5 ([PLAN §3.2] item 9),
  and `moirai-lqbench` converts JSON IR into its AST ([LQ/json-ir §1]).
- **The engine**, from M1: through the storage driver and `moirai-testkit` ([PLAN §2.3]), each command group from the
  milestone §2.2 names.
- **No shared Rust type** ([PLAN §6.2] R4). The two implementations meet only in the JSON of this chapter. GT2 runs one
  stream of commands on both and compares them by §16 ([60 §4.4]). The local typed reference-model replay of §6.6.1 is
  a separate model input.

### 1.3 What this chapter owns and what it cites

| This chapter owns | § |
|---|---|
| the command envelope, the result families and their keys | §3 |
| the caller context and its resolution, as data ([90 §4.1]) | §4 |
| the JSON encodings of identifiers, typed values, keys and diff rows | §5 |
| the injected environment and the environment commands | §6 |
| idempotency: which commands are keyed, the payload of a command that compiles to no `TX` block, replays | §7 |
| every command: arguments, effects, refusals and result `data` | §8–§14 |
| `state(ref)`, `content_digest` and `state_digest`; the runtime and history snapshots | §15, §14 |
| the comparison of model and engine, and the fields it excludes | §16 |
| the bytes of `Idem.result` ([F05 §9.6]); the order-key generation ([F08 §5.4.4]); the random-uid and store-id derivations under the injected entropy | §17 |
| the door table | §18 |

| This chapter cites | Owner |
|---|---|
| the bytes of log records, commit records, values, rows | [F05], [F06], [F08], [F11] |
| the canonical form, `commit_id`, `changeset_digest`, message normalisation | [F07] |
| ref names and their rule, revisions, the recursive virtual base, the conflict classes and the text form of conflict keys | [F12] |
| invariants, the validator order, the marker cache and its equivalence obligation | [F13], [RULES/state-definition] |
| which groups a command appends, their durability classes, when they are flushed and published | [F16] |
| store parameters and their visibility classes; configuration keys | [F17], [CFG] |
| exit codes, error codes, error and warning texts | [F19], [LQ/errors] |
| LQ semantics, the `TX` result keys, the standard named mutations and relations, the canonical AST and `H` | [LQ/envelope], [LQ/std], [LQ/canonical-ast] |
| status machines, role write policy, delete policies, merge rules, link merge rules | [RULES/*] |
| clocks, stamps, deadlines, boot identity, lock-anchored liveness | [OS/clock], [OS/proc] |
| R4 strings, bindings and the resolver constants | [F18], [F20] |

### 1.4 Terms

| Term | Meaning |
|---|---|
| **stream** | a sequence of command envelopes, numbered n = 1, 2, 3, … (§2.1) |
| **executor** | the one sequential runner of a stream: the model, or the engine behind the testkit |
| **write command** | a command of the groups S, G, C, V, F and I (§2.2) that can append a durable record |
| **observation** | a command of group O: it appends nothing ([40] I-F5) |
| **door** | the front-end path a command came through: `cli` (a CLI verb or `moirai tx`), `mcp` (an MCP tool call), `hook`, or `apply` (an entry of a batch); it decides `stmt_origin` ([F06 §3.4]) and, with the client profile, texts |
| **caller** | the identity, rights, branch, session and tree resolved from a command's context (§4) |
| **view**, **tip**, **live**, **tombstone** | as [F08 §1] |
| **class V**, **class I**, **Rs** | the visibility classes of [F17 §1.5] and [CFG §9.4] |

## 2. Execution model

### 2.1 Streams

- A stream is a sequence of command envelopes (§3.1). One executor runs them in order, and each command sees every effect
  of every earlier one. Environment commands (§6) may appear anywhere; the first store command is `Init` (§8.1).
- A local typed reference-model replay (§6.6.1) orders ordinary typed command invocations, attempted Git blob admissions
  and typed raw-read requests in one sequential transcript. The two typed environment operations take no command envelope
  or command number `n`.
- The API specifies the logical outcome of each command run alone. Concurrency, crashes and multi-process behaviour are the
  subject of GT1, GT3 and GT4, which check the engine against the model's acknowledged-commit semantics ([60 §4.1],
  [60 §4.4] items 3 and 4); `EnvCrash` (§6.7) is the one crash event a stream carries.
- A command never observes a partial effect of another command: every command is atomic in the sense of §2.3.

### 2.2 Command groups

| Group | Commands | § | Engine from |
|---|---|---|---|
| E environment | `EnvClock`, `EnvSlots`, `EnvTree`, `EnvGit`, `EnvCrash` | §6 | harness: M1 (clock, slots, crash), M6 (trees, git) |
| S store | `Init`, `ConfigSet`, `ConfigUnset`, `Quiet`, `Maintain`, `Gc`, `Backup`, `Restore`, `Repair`, `Verify`, `BodyDrop`, `HarvestMark`, `HarvestForget` | §8 | M1 (`BodyDrop`: M2, with bodies; `HarvestMark`, `HarvestForget`: M9–M10, reserved) |
| G graph | `Tx`, `Mutation`, `Apply`, `Schema`, `Migrate` | §9 | M2 (`Tx` in its `lq` and `ir` forms: M7) |
| C coordination | `Claim`, `Heartbeat`, `Release`, `Reclaim`, `Complete`, `RunOpen`, `RunClose` | §10 | M2; the minting policy M8, `session-ttl` renewal M10 ([90 §10.2]) |
| V version control | `BranchCreate`, `BranchDelete`, `Checkout`, `WorktreeBind`, `WorktreeUnbind`, `LaneOpen`, `LaneClose`, `Tag`, `Merge`, `MergeContinue`, `MergeAbort`, `Sync`, `Revert`, `CherryPick`, `Undo`, `OpRestore` | §11 | M1 (refs, pins, `RefUpdate`), M3 |
| F file links | `FileAdd`, `LinkFile`, `UnlinkFile`, `FileMv`, `FileRm`, `FileRelink`, `FileRevert`, `LinksFix`, `LinksSync`, `Check` | §12 | M2 (the data of `FileAdd`, `LinkFile`, `UnlinkFile`), M4 (`Check`), M6 |
| I image | `ImageExport`, `ImageImport` | §13 | M5 |
| O observation | `Query`, `State`, `Runtime`, `History` | §14 | M1 (`State`, `Runtime`, `History`), M7 (`Query`) |

The model implements groups E to F and O at M0, except what is reserved for M9–M10 (§8.8, the `result.v1` members of
§9.4, the bundles of §14.6), which no M0 stream carries. The model supplies `state(ref)`, canonical changesets and
commit ids for group I ([60 §4.2] row "Image"). Its M0 typed admission of already decoded native history is in §13.1.

### 2.3 Outcomes

Every write command ends in exactly one outcome:

| Outcome | What is appended | Exit | Result |
|---|---|---|---|
| `ok` | the groups the command's section names ([F16] fixes their composition and durability) | 0 | success envelope |
| `replayed` | nothing | 0 | the recorded result with `replayed` = true (§7.5) |
| `dry` | nothing | 0 | the would-be result with `dry` = true |
| `staged` | the commit on the staging ref `merge/<dst>/from/<src>` or `import/<ref>` ([AR §5a.7] step 8) | 6 | success keys, then `errors` with `staged` ([F19 §8.6]) |
| `refused` | nothing; for `FileMv`, `FileRm` and `FileRevert` possibly the intent and its abort record (§12.4); for a `Merge` into `main` refused `conflicted_src` after its step-0 sync landed conflict values, that sync's group on `src` (§11.7) | 1–9 | error envelope ([F19 §8.6]) |
| `partial` | the units that committed: the refs of an `ImageImport`, the items of a `FileMv` or `FileRm` of several items (§12.4) | 8 | per unit (`partial_batch`, [F19 §10.2]) |

A refusal writes nothing that changes versioned or runtime state, except the intent records named above, whose net effect is
none, and the one exception of §11.7: a sync-first merge whose sync lands conflict values keeps that sync on `src`
([AR §5d.3] case C7b, [RULES/delete-policy-matrix] XB-003) and is then refused. An observation ends in `ok`, `refused` or, for `Query`, `cut` (exit 10, [F19 §7.1]).

### 2.4 The logical store a command changes

| Part | Content | Changed by |
|---|---|---|
| versioned | the commit DAG; each commit's state (`state_at`, [60 §4.2]) | commits of groups G, C, V, F, I |
| refs | names, ids, kinds, tips, `ref_seq_next`, absorbed vectors, deleted flags, reflog ([F11 §3]) | commits and `RefUpdate` records |
| runtime | `LEASES`, `MARKERS`, `IDEM`, `HEADS` (checkouts and bindings), `ALLOC`/`UIDX`; the counters `commit_seq`, `next_id`, `next_anchor`, `fence`, `next_ref_id`; R4's runtime tables; the quiet flag; the dropped set of [F06 §8.1] (`DROPPED`); from M9–M10, the harvest table of §8.8 (`HARVEST`) ([F11]) | records of the kinds of [F05 §7] |
| configuration | the effective value of every key ([CFG]) | `Init`, `ConfigSet`, `ConfigUnset` |
| environment | §6 | environment commands and the local typed Git blob admission of §6.6.1 |

Engine-internal, and never part of a result, a snapshot or a comparison: lsns, epochs, file numbers, segments, overlays,
pins' file sets, promotion state, `hist` frames, `gitmap` pages, `seq_ring`, `config_gen`, `ProcId`s ([60 §4.3]).

### 2.5 Determinism

- **DT-1.** For a stream, every value of every result, every commit id and every digest of §15 is a function of the stream
  (its environment commands included) and of the effective values of the class-V configuration keys ([CFG §9.4]). The local
  typed replay of §6.6.1 starts with a fresh store and the specified initial environment with no supplied Git blob bodies.
  Its determinants are that initial environment, the effective class-V configuration and the complete ordered transcript
  of ordinary typed calls, attempted admissions and typed raw-read requests, including their arguments and positions.
  Admission arguments include the supplied bytes. Raw-read arguments include the repository and typed Git blob id. An
  unsuccessful attempt is an input. Its refusal is an outcome. Equal replay inputs yield equal typed outcomes, ordinary
  results, commit ids and digests, under the existing resource and crash rules (§6.7, §16.4). §13.1 separately governs
  typed native-history admission.
- **DT-2.** Class-I store parameters and keys change none of them ([F17 §1.5] SP-1).
- **DT-3.** Every source of variation is injected (§6). An implementation never reads the OS clock, the OS random source, the
  process environment or a real file system while executing a stream or the local typed replay of §6.6.1.
- **DT-4.** Allocation is in command order, and inside a command in the order §9.6 fixes: `seq` and `ref_seq`, `#N`, `aN`,
  lease ids and fencing tokens, ref ids, symbol ids, schema ids.
- **DT-5.** Resource-class refusals (Rs) are outside DT-1 (§16.4).

## 3. Envelopes

### 3.1 The command envelope

One JSON object per command:

| # | Key | Type | Present | Content |
|---|---|---|---|---|
| 1 | `api` | int | always | `1` |
| 2 | `n` | int | always | the command's position in the stream, from 1, increasing by 1 |
| 3 | `cmd` | string | always | a command name of §6–§14 |
| 4 | `ctx` | object | always | the caller context (§4.1); `{}` for environment commands and `Init` |
| 5 | `args` | object | always | the command's arguments; `{}` when it takes none |

- An argument whose value equals its default may be omitted; `null` is the same as omitted.
- An unknown key, a missing required argument or a value of the wrong type is refused with `usage` (exit 2), and nothing is
  written. A value of the right type that its field or statement refuses is the command's own refusal (for example
  `bad_value`, [F19 §10.2], or an LQ code).
- In streams and in example files the envelope may carry insignificant whitespace; its canonical form is §5.6.

### 3.2 Result families

| Family | Commands | Keys |
|---|---|---|
| **T** (an LQ write) | `Tx`, `Mutation`, `Claim`, `Heartbeat`, `Release`, `Reclaim`, `Complete`, and the file named mutations `LinkFile`, `UnlinkFile`, `FileRelink`, `LinksFix`, `LinksSync` | [LQ/envelope §7.1] with §7.7, as §3.3 reads them, then `yields` |
| **R** (an LQ read) | `Query` | [LQ/envelope §7.1] |
| **W** (every other write) | groups S and V; `Apply`, `Schema`, `Migrate`, `RunOpen`, `RunClose`, `FileAdd`, `FileMv`, `FileRm`, `FileRevert`, `Check`, `ImageExport`, `ImageImport` | §3.4 |
| **X** (a snapshot or an environment change) | `State`, `Runtime`, `History`; group E | §3.5 |

Every family's refusal is the error envelope of [F19 §8.6]. A `staged` outcome keeps the success keys and appends `errors`
and `exit` ([F19 §8.6]).

### 3.3 Family T

The keys and their order are [LQ/envelope §7.1] and §7.7:
`v`, `branch`, `rev`, `commit`, `rev_new`, `key`, `lease`, `replayed`, `dry`, `targets`, `statements`, `affected`, `markers`,
`view`, (`use`, `live`, `tree`, `parts`, `reads` when they apply), `cols`, `data`, `next`, `dropped`, `notices`, `warnings`,
`budget`. This chapter reads them as follows and appends one key (open point 3):

| Key | Content in an API result |
|---|---|
| `branch` | the branch the block was committed on: the `ON` ref, else the caller's resolved branch (§4.2) |
| `rev` | the seq of that branch's tip before the command; 0 when the branch had no commit |
| `commit` | the id of the commit the command created. When it created none (a `DRY`, a lease-only command such as `Claim` without `start`): the tip it read, or null when the branch has no commit. On a replay: the original commit, or null when the original result recorded none |
| `rev_new` | the seq of the created commit; null when none; on a replay, the original commit's seq |
| `key` | the explicit idempotency key (`ctx.key`), else null |
| `lease` | the presented lease (§4.2), else null |
| `statements` | [LQ/envelope §7.7]; for a named mutation, the statements of its expansion; for a data-level block, those of its LQ equivalent (§9.3); `targets` lists the nodes the statement matched, created or changed, ascending. A `REOPEN`'s targets include its changed ancestors. Empty on a replay and for a file named mutation, which is no `TX` block ([LQ/std §7.4]) |
| `affected` | `{"ready":[…],"other":[…]}`: `ready` lists the newly ready ids (§5.8); `other` the rest of the commit's `affected` set ([F13 §6.3]); both ascending by `#N` |
| `markers` | every marker the command emitted, in the order of §10.8 |
| `cols`, `data` | the columns and rows of the created commit's `diff` (§5.7); empty with no commit |
| `budget` | [LQ/envelope §7.5]; its values are excluded from the comparison (§16.3) |
| `yields` (appended after `budget`) | array, always present, empty when the block calls no procedure: one object per procedure call of the block, in statement order: `{"index":<statement index>,"proc":"tx.<name>","rows":[{…}…]}`; each row holds the procedure's yield columns of [LQ/std §7.3] first, in that table's order, then the further members the command's section lists (§10, §12), in the encodings of §5 (open point 36). A file named mutation (§12), which is no `TX` statement, has one entry with `index` 0 |

Then `hints`, `errors` and `exit` as [F19 §8.2] rows 9–11, after `yields`, as in family W (§3.4): `hints` is present when
non-empty, so a family-T result carries, for example, the `SuspectBudget` hint of a delete
([RULES/delete-policy-matrix] DS-010) (spec sync 2b).

### 3.4 Family W

| # | Key | Type | Present | Content |
|---|---|---|---|---|
| 1 | `v` | int | always | `1` |
| 2 | `branch` | string or null | always | the ref the command acted on, named in its section; null for a command that acts on no ref |
| 3 | `rev` | int or null | always | that ref's tip seq before the command; 0 when it had no commit; null with `branch` null |
| 4 | `commit` | string or null | always | the last commit the command created; null when none |
| 5 | `rev_new` | int or null | always | that commit's seq |
| 6 | `key` | string or null | always | the explicit idempotency key, else null |
| 7 | `replayed` | bool | always | §7.5 |
| 8 | `dry` | bool | always | the command ran with `ctx.dry` |
| 9 | `data` | object | success envelope | the command's result object, in the key order its section lists |
| 10 | `next` | null | success envelope | |
| 11 | `dropped` | null | success envelope | |
| 12 | `warnings` | array | success envelope | [F19 §9.2] objects, in the order raised |

Then `hints`, `errors` and `exit` as [F19 §8.2] rows 9–11. Keys 4 to 8 are this family's leading keys and key 12 its trailing
key in the sense of [F19 §8.2] row 4 and row 8.

### 3.5 Family X

`{"v":1,"branch":<string or null>,"rev":<int or null>,"data":{…},"next":null,"dropped":null}`: `branch` and `rev` name the
view a snapshot was taken at, and are null for an environment command.

## 4. The caller context

### 4.1 `ctx`

`ctx` carries the raw inputs of [90 §4.1]'s resolver, exactly as a front end received them; the executor resolves them by
§4.2. Every key is optional.

| Key | Type | Models |
|---|---|---|
| `door` | `"cli"`, `"mcp"`, `"hook"`, `"apply"` | the front end (§1.4); default `cli` |
| `branch` | ref name | explicit `--branch` / MCP `branch` |
| `lease` | `"L-<n>"` | explicit `--lease` / MCP `lease` |
| `agent` | string | declared `--agent` / MCP `agent` |
| `client` | string | `--client` |
| `tree` | absolute path | explicit `--tree` / MCP `tree` |
| `model` | string | `--model` |
| `cwd` | absolute path | the process working directory |
| `env` | object of strings | the process environment; only these names are read: `MOIRAI_LEASE`, `MOIRAI_BRANCH`, `MOIRAI_AGENT`, `MOIRAI_CLIENT`, `MOIRAI_RUN`, `MOIRAI_ROLE`, `MOIRAI_MODEL`, `CODEX_THREAD_ID`, `CLAUDE_CODE_SESSION_ID`, `CLAUDECODE`, `AI_AGENT`, `GEMINI_CLI`, `CURSOR_AGENT`, `AGENT` |
| `meta` | object: `threadId`, `sessionId`, `sandboxCwd` | Codex `_meta` of an MCP call |
| `stamp` | object: `session_id`, `agent_id`, `agent_type`, `cwd` | the Claude Code stamp ([AR §7.2]) |
| `marker` | string | the dispatch marker `moirai:task=#N lease=L-n branch=<ref> role=<r>` ([AR §2.9]) |
| `client_info` | string | the MCP `clientInfo` name |
| `hook_label` | string | a hook-attested role label (Claude `agent_type`, the `PostToolUse(Agent)` map, Codex `SubagentStart.agent_type`) |
| `hook_model` | string | a hook's `model` field |
| `key` | string | `--idempotency-key` / MCP `idempotency_key` / `TX … KEY` |
| `no_dedupe` | bool | `--no-dedupe`: no default key (§7.2) |
| `dry` | bool | `--dry-run` / MCP `dry_run` / `DRY` |
| `if_tip` | commit | `--if-tip` / MCP `if_tip` / `IF TIP` |

A path is the canonical absolute form of [80 §2.10] P12 with `/` separators ([OS/path §2.2]). In a stream, paths name the
simulated trees of §6.5, so both absolute forms are accepted whatever the host OS — a Windows form (`D:/work`, `D:\work`)
and a Unix form (`/work`) — and results write the canonical form with `/` (spec sync 2b).

### 4.2 Resolution

Each field group takes the first source that has it, in the order of record of [90 §4.1] ([AR §5a.4], [AR §7.2]). The
reference model encodes these rows as data ([60 §3.13] GT2 row, M8); the ids are this chapter's.

| Row | Field group | Order (first source that has it) |
|---|---|---|
| CX-1 | **Rights** (the presented lease) | `ctx.lease` → `ctx.env.MOIRAI_LEASE` under the binding rule CX-9 → none |
| CX-2 | **Branch** | `ctx.branch` → the presented lease's branch, for a task lease or a run-scoped role lease (the session role lease carries no branch, [RULES/role-write-policy] WR-005, open point 40) → the binding (longest bound prefix, [F11 §5]) of `ctx.meta.sandboxCwd`, else of `ctx.stamp.cwd` → `ctx.env.MOIRAI_BRANCH` → the `branch=` field of `ctx.marker` → the client head of `ctx.client`, else of `ctx.env.MOIRAI_CLIENT` → the binding of `ctx.cwd` → the binding of the git top-level that contains `ctx.cwd` (the git-worktree hint, §6.5) → for `door` = `mcp`, the session's client head `session:<harness>:<id>` → the `default-branch` key ([CFG]) |
| CX-3 | **Actor** and `actor_src` | the presented lease's holder (`lease`) → `codex:` + `ctx.meta.threadId` (`meta`) → `claude:` + `ctx.stamp.agent_id` (`stamp`) → `ctx.agent` as written (`declared`) → `ctx.env.MOIRAI_AGENT` as written, else `codex:` + `CODEX_THREAD_ID`, else `session:claude:` + `CLAUDE_CODE_SESSION_ID` (`env`) → `client:` + `ctx.client_info` (`client`) → the resolved session identity prefixed `session:`, else the empty string (`none`) ([F06 §3.5]) |
| CX-4 | **Session** (the liveness identity) | `codex:` + `ctx.meta.threadId` → `ctx.stamp.session_id` with the prefix of the detected harness (CX-7) → `codex:` + `CODEX_THREAD_ID` → `claude:` + `CLAUDE_CODE_SESSION_ID` → none; never a `MOIRAI_*` variable |
| CX-5 | **Tree** | `ctx.tree` → `ctx.meta.sandboxCwd` → `ctx.stamp.cwd` → the `worktree_path` of the lane whose `store_branch` is the presented lease's branch (a task lease or a run-scoped role lease) → `ctx.cwd` |
| CX-6 | **Model** | the `model` field ([F08 §9.3] `run`, decl 30; spec sync 2b) of the run the presented lease is scoped to, else of the run `ctx.env.MOIRAI_RUN` names → the `model=` field of `ctx.marker` → `ctx.model`, else `ctx.env.MOIRAI_MODEL` → `ctx.hook_model` → `lq.model-profile.default.<client>` ([90 §8.2], [CFG]) |
| CX-7 | **Client** (profile) | `ctx.client`, else `ctx.env.MOIRAI_CLIENT` → the `client.profile` key ([CFG §10.9]) when its effective value is not `auto` (spec sync 2b) → `ctx.client_info` (`codex-mcp-client` → `codex`; a Claude Code name → `claude`; anything else → `generic`) → detection from `ctx.env`: the variables of exactly one harness (`CLAUDECODE`, `CLAUDE_CODE_SESSION_ID` or `AI_AGENT` = `claude-code_*` → `claude`; `CODEX_THREAD_ID` → `codex`; `GEMINI_CLI`, `CURSOR_AGENT`, `AGENT` → their label with the `generic` profile); variables of more than one harness → `generic` and **no session identity** (CX-4 yields none) and the warning `two_harnesses` ([F19 §10.4]) → `generic` |
| CX-8 | **Effective role** | the presented lease's role; a `ctx.hook_label` that differs narrows it to the intersection of the two rows of [RULES/role-write-policy], with the warning `hook_label_narrowed`; no lease → `general-purpose` ([90 §4.3]) |
| CX-9 | **Binding rule** | an environment lease binds, at its first use, to the attested thread that uses it (`codex:` + `ctx.meta.threadId`, else `codex:` + `CODEX_THREAD_ID`): the `LEASES.bound` field is set by a `Lease` record of event 3 with mask bit 2 ([F05 §9.4]) in the command's group. A later use of the same lease through the environment from another attested thread is refused (E407, [F19 §11.2] text 2). An explicit `ctx.lease` is never refused on this ground ([90 §4.1]) |

Notes:
- The session's client head in CX-2 is [AR §5a.4]'s "unresolved reads use the session's checkout", placed before the
  `default-branch` key and used by `door` = `mcp` only (open point 6).
- CX-2's git-worktree hint needs a simulated tree with a git history (§6.5, §6.6); without one the step yields nothing.
- A `ctx.marker` that does not match the marker grammar ([AR §2.9]) contributes nothing.

### 4.3 Refusals of the resolution

**The idempotency pre-check comes first** ([AR §4.5] step 2; spec sync 2b). A keyed command whose key — the explicit
`ctx.key`, or the default key of §7.2 — has an entry within its window runs §7.4's lookup before these refusals: rows 2
and 3 replay it and rows 4 and 5 refuse it with E408, whatever the rows below would say, so a retry converges (§6.7,
I14′) even after its presented lease ended (a `Complete` whose applied candidate settled the lease). For this lookup the
branch (CX-2) takes an ended lease's recorded branch. Only a command whose key has no such entry goes on to the rows
below. Migrate also reaches these rows if it finds an eligible entry but cannot form a comparable payload (§9.9).

Checked before anything else of the command, in this order; each refuses with nothing written:

| # | Condition | Refusal |
|---|---|---|
| 1 | `ctx.lease` or the environment lease names no live lease ([RULES/state-definition] `lease-live`, `lease-ends`) | E407 `lease`, exit 5 ("lease lost") |
| 2 | CX-9: an environment lease bound to another thread | E407, [F19 §11.2] text 2 |
| 3 | the presented lease is a task lease or a run-scoped role lease, `ctx.branch` differs from its branch, and the command has no `move_lease` argument set to that branch ([AR §5a.4], WR-005; the session role lease writes on any branch) | E407, exit 5 |
| 4 | outside `Claim`, `ctx.agent` differs from the presented lease's holder ([90 §4.1] Actor row) | E407, [F19 §11.2] text 1 |
| 5 | a tree-derived write (group F, except `FileAdd` and `LinkFile` in an eligible tree) with `ctx.tree` outside the presented lease's lane tree | `tree_mismatch`, exit 5 |
| 6 | the resolved branch is a detached client head and the command writes, without `branch_new` ([AR §5a.4]) | E305 `read_only_view`, exit 6 |
| 7 | the resolved branch is a ref the command may not write: a tag, an `import/*` ref, a commit or reflog revision; a staging ref for anything but `RESOLVE` ([50 §3.9] item 6); a `plan/*` ref for a masked field (I33′, [RULES/status-machines] BM-002) | E305, exit 6 |
| 8 | quiet mode refuses the command ([AR §6.6]) | `quiet_mode`, exit 6 |

A move with `move_lease` succeeds with the warning `lease_moved` ([F19 §10.4]; the warning the verb prints, [AR §5a.4]) and a `Lease` record of event 3, mask bit 1 ([F05 §9.4]) (spec sync 2b).

### 4.4 What the resolved caller sets in a commit

| Commit header field ([F06 §4.3]) | Value |
|---|---|
| `actor`, `actor_src` | CX-3 |
| `role` | the presented lease's role; the empty string with no lease |
| `session` | CX-4, the namespaced identity; empty with none |
| `ref`, `ref_id` | the branch the commit lands on |
| `git` group | from the resolved tree's simulated git state (§6.6): `algo`, `head` (the tree's HEAD commit), `branch` (the short name of its symbolic HEAD; empty when detached), `worktree` (the resolved tree's `root` from §6.5, the canonical root text `c.text` of [OS/path §4.5] and [F07 §3.6]), `base` (the base of the tree's designated binding, [F18 §3.2]); absent when the tree has no git (open point 7) |
| `stmt_origin`, `stmt_sym`, `stmt_hash` | the command's section, from `ctx.door` |
| `idem` pair | §7 |

## 5. Values in JSON

### 5.1 Identifiers and scalars

| Value | JSON |
|---|---|
| node (`#N`) | string `"#N"`, N decimal without leading zeros |
| uid | string `"#u:"` followed by 32 lower-case hexadecimal digits ([50 §4.4]) |
| commit id | string `"c"` followed by 64 lower-case hexadecimal digits ([F12 §3.8]); in arguments also a commit literal of 7 to 64 digits, resolved by [F12 §3.2] and §3.4 (a prefix that names no commit, or several, is E301, exit 3, with the candidates in the error's `candidates` key, [LQ/errors §5.7]) (open point 1) |
| revision in an argument | a ref name or a revspec of [F12] |
| sequence number | integer |
| `hlc`, `append_hlc` | string of the decimal digits of the `u64` ([F19 §8.3]: values that can exceed 2^53 are strings) |
| ref | its name, as [F12] spells it |
| lease | `"L-<lease_id>"` ([F19 §2.4]) |
| anchor handle | `"a<n>"` |
| file intent | `"i-<n>"` |
| 16- or 32-byte digest | 32 or 64 lower-case hexadecimal digits |
| git object id | `"<algo>:<hex>"`, `algo` `sha1` or `sha256` ([F01 §7.5]) |
| timestamp | RFC 3339 UTC with milliseconds (`2026-09-25T12:03:00.000Z`) |
| duration | integer milliseconds; an argument that takes a duration also accepts the LQ duration text (`"15m"`, [LQ/lexical]) |
| deadline (`Stamp`, [OS/clock §3.1]) | `{"wall":<timestamp>,"boot":<the boot_hash or null>,"boot_ns":<string or null>}`, null when the stamp's `boot_hash` is 0; `Stamp::NEVER` is the string `"never"` |
| a `u64` hash value (`boot_hash`, `span_hash`) | 16 lower-case hexadecimal digits of the value, most significant first |
| integer | JSON integer when its magnitude is below 2^53, else a string of decimal digits with an optional `-` |

### 5.2 Typed values

The closed value set of [F08 §5.1], the one stored registry, which [F06 §5.1] cites (pass 1, P1-1). Type bytes never appear in
JSON: a value's type is its field's. An empty text, an empty set and an empty `oid` are absent (`null`) here as in the store
([F08 §5.3]).

| Type | In arguments and results | In `state(ref)` (§15) |
|---|---|---|
| bool | `true`, `false` | same |
| int | integer (§5.1) | same |
| counter | integer: the total; an increment carries a delta (§9.2 `incr`) | the total |
| f64 | JSON number in the shortest round-trip form with a `.` or an exponent ([LQ/envelope §5.2]); NaN and infinities are refused (`bad_value`), −0.0 is +0.0 ([F08 §5.3]) | same |
| enum | the value's name; for `priority` also `"P0"`–`"P4"` and 0–4 in arguments ([50 §3.2]); results give `priority` as an integer | name; `priority` integer |
| text (both stored forms, [F08 §5.1]) | string | same |
| set | array; in arguments any order, a duplicate element is `bad_value`; in results in the order of §5.5 | array in §5.5's order |
| ref | `"#N"` | the uid, `"#u:…"` |
| commit-ref | `"c…"`, 64 digits | same |
| path | `"<root name>:<path text>"`, split at the first `:` (root names have no `:`, [F08 §5.4.1]) | same |
| oid | `"<algo>:<hex>"` | same |
| pathmove | `{"hlc":<string>,"class":<name>,"from":<path>,"to":<path>,"git":<git id or null>}` | same |
| absent | `null` | the field is omitted |

A field whose schema row has `coerce` = `timestamp` ([F08 §8.4.4]) is an `int` of Unix seconds; an argument may give it as an
ISO 8601 string, which [50 §3.2]'s coercion converts; results give the integer. Record lists ([F08 §5.4.5]) are `text`.

### 5.3 Keys

The text form of a conflict or violation key is [F12 §6.6]'s `skey`, in arguments and in results; results write its output
form (the `#`, stored names, `-` for a violation without a key). For reference (open point 8):

| Key class ([F06 §6.1]) | Text ([F12 §6.6]) |
|---|---|
| existence | `#N.existence` |
| status (with its resolution) | `#N.status` |
| field, counter | `#N.<field>` |
| observation | `#N.observation` |
| body | `#N.body` |
| hierarchy | `#N.parent` |
| edge | `edge:#S:<stored edge kind>:#D`, and `:a<n>` (the anchor handle) for an `at` edge |
| schema item | `schema:kind:<kind>`, `schema:field:<kind or *>.<field>`, `schema:enum:<kind or *>.<field>.<value>`, `schema:edge:<edge kind>`, `schema:policy:<row>` |
| named query | `query:<name>` |

**Snapshot form.** `state(ref)` (§15) holds no store-local number, so its keys replace every `#N` by the node's uid
(`#u:<32 hex>`) and an anchor handle by the anchor's uid as 32 hexadecimal digits: `#u:….body`,
`edge:#u:…:at:#u:…:<32 hex>`. This form is this chapter's and is never input.

### 5.4 Edges and anchors

- An edge in a result: `{"src":"#N","kind":<stored kind>,"dst":"#N"}`, plus `"anchor":"a<n>"` and `"anchor_kind":<name>` for an
  `at` edge and `"flagged":true` for a flagged edge. Family T and R rows follow [LQ/envelope §7.3] instead, which names the kind
  by its LQ name under `type`.
- An anchor record, where a result or a snapshot carries it: the members of [F08 §10.3] by name — `uid`, `kind`, `mode`,
  `watch`, `resolver`, `captured`, `pred`, `hint` (`[first, last]`), `scope` (`{"lang":<name>,"segments":[{"kind":<name>,
  "name":<text>,"qual":<text>}…]}`), `quote_h`, `prefix_h`, `suffix_h`, `end_h`, `occurrence`, `window` (hex), `span_hash`
  (§5.1), `blob`, `git`, `marker` — with absent members omitted; enumeration members
  by name; and the texts `quote`, `prefix`, `suffix`, `end` where §15 or the command says so.
- A **link object** ([40 §6.1], [F19 §8.8]), one per link a result shows a state for: `{"node":"#N","anchor":<"a<n>" or null>,
  "file":"#N","path":<path>,"now":<path or null>,"kind":<anchor kind or "file">,"state":…,"detail":…,"parts":[…],"score":…,
  "resolver":<int>,"next":<text>}`. `state`, `detail`, `parts`, `score` and `resolver` are [F19 §8.8]'s with the strings of
  [F18 §4]; `node`, `anchor`, `file`, `path` and `next` are the `links` relation's columns ([LQ/std §2.8] item 2); `now` is the
  path the file resolved to when it differs from `path`, else null.

### 5.5 Order

Arrays whose order the command's section does not fix are ordered by these keys, ascending ([F01 §6.6] for bytes):

| Array of | Order |
|---|---|
| node ids | `#N` numerically |
| uids, digests, hex | bytewise |
| texts, names, ref names | bytewise UTF-8 |
| set elements (results) | `int` numerically; `enum` by the value's `sort_rank` then name; `text` bytewise; `ref` by `#N` (by uid in `state(ref)`); `commit-ref` bytewise; `path` by (root name, text); `oid` by (algo name, digest); `pathmove` by (`hlc`, `from`, `to`, `class`, `git`) ([F08 §5.5] with names for ids) |
| edges | (src, stored kind, dst, discriminator), nodes as above |
| markers | (`#N`, ref name, commit, kind) |
| leases | (`#N`, lease id) with role leases (`#N` = 0) first ([F11 §6]) |

### 5.6 Canonical JSON

The **canonical JSON** (CJ) of a value is its JSON text written by these rules, used by the digests of §15, the payload hash of
§7.3 and the example goldens:

1. UTF-8 without a byte-order mark; no whitespace outside strings.
2. Object members in the order the owning table lists them; a member marked "omitted when absent" is omitted when absent, every
   other member is written, `null` included. A map whose keys are data (a node's `fields`, `args` of §7.3) has its members in
   bytewise order of their keys.
3. Strings escape `"`, `\` and U+0000–U+001F exactly as [F19 §8.3] states; nothing else is escaped.
4. Integers as §5.1; f64 as §5.2; `true`, `false`, `null`.
5. Arrays in the order the owning table or §5.5 fixes.

### 5.7 Diff rows

The `data` of a family-T result holds the rows of the created commit's net changeset against its first parent ([AR §4.6]
"Net changeset = state diff"; for `sync`, the full state diff), in the shape of the `diff` relation of [LQ/std §2.9]: columns
`change`, `node`, `kind`, `aspect`, `name`, `before`, `after`, `side`, `last_commit`, `actor`. For a commit's own rows `side` is
null, `last_commit` is the commit and `actor` its actor; for the would-be rows of a `DRY` both are null. `before` and `after`
are the key's canonical values ([F07 §6.3]): an absent key is null, and so is a value equal to its field's default (`priority`
`P2`, the initial status with resolution `none`), so the first move away from a default is a `+` row. This chapter fixes the
aspects and values (open point 4):

| Key class | `aspect` | `name` | `before`, `after` |
|---|---|---|---|
| existence | `existence` | the kind | `"live"`, `"deleted"` or null |
| status | `status` | `status` | `{"status":<name>,"resolution":<name>}` or null |
| field | `field` | the field | §5.2, or null |
| counter | `counter` | the field | the totals |
| observation | `observation` | `observation` | `{"path":…,"oid":…,"bytes":…,"observed_git":…,"observed_blob":…,"relink":…}`, absent members null |
| body | `body` | `body` | the 32-hex body hash, or null |
| hierarchy | `parent` | `parent` | `{"parent":"#N" or null,"order":<text or null>}` |
| edge | `edge` | the LQ name of the stored kind | `{"dst":"#N","disc":<32 hex or null>,"props":{…}}` or null; `props` holds `flagged`, `pinned` and `anchor` as present; `anchor` is an object whose first member is `"handle":"a<n>"`, followed by the anchor record of §5.4 with its texts |
| schema item | `schema` | the key text (§5.3) | the item as an object of [F08 §8.5]'s members by name, or null |

- A standalone completed-task `REOPEN` yields each changed task's full prior `done` pair and its `reopened/none` pair,
  along with the counter change. In a block that closes an initially open task then reopens it, the before value is
  the base `open/none` (the default, rendered null), and the temporary close has no committed revision. When the net
  operation is a `Create` or `Undelete`, the status pair and counter fold into that node image under [F06 §7.8] NF-4.
- A key that holds a conflict value shows `{"conflict":<class>,"base":…,"ours":…,"theirs":…}` in `before` or `after`.
- `change` is `+` when `before` is null, `-` when `after` is null, `~` otherwise. `node` is null for schema rows.
- Rows are in the order of the `diff` query ([LQ/std §4.15]: `ORDER BY node, aspect, name`) — `node` by `#N`, schema rows
  (`node` null) last because absent sorts last ([50 §3.5]), `aspect` and `name` bytewise — and, among edge rows that agree on
  all three, by the edge's `dst` and then its discriminator (absent first). The aspect words are the key parts of
  [F12 §6.6] where one exists.

### 5.8 Newly ready

`newly_ready(c)` of a command that created commit c on branch B is the set of task ids that are `ready` for the caller on B
after the command and were not before it ([RULES/state-definition] PD-010 to PD-017; the runtime clauses at the injected clock
of §6.2). It is tip-only runtime data and never stored ([F13 §6.3]).

## 6. The injected environment

### 6.1 What is injected

For a stream, every source of variation an implementation would otherwise take from the machine is part of the stream
(DT-3). The table lists those inputs. The local typed reference-model replay of §6.6.1 also takes explicit Git blob
admissions and read requests in transcript order (DT-1).

| Source | State | Command | § |
|---|---|---|---|
| wall clock, boot clock, boot identity | `wall_ms`, `boot`, `boot_ns` | `EnvClock` | §6.2 |
| lock-anchored liveness of sessions | the slot table | `EnvSlots` | §6.3 |
| randomness | the seed of `Init` | — | §6.4, §17.3 |
| project files, file ids, creation times, volume capabilities | simulated trees | `EnvTree` | §6.5 |
| git history | abstract repositories | `EnvGit` | §6.6 |
| crashes | — | `EnvCrash` | §6.7 |

In a production process the OS supplies every one of them ([OS/clock], [OS/proc], [OS/project]); only the test harness and the
model use this section. Environment commands take no `ctx`, are never keyed and append nothing to the store.

### 6.2 The clock: `EnvClock`

**State.** `wall_ms` (i64, milliseconds since the Unix epoch), `boot` (`Known(k)` with a boot number k ≥ 1, or `Unknown`) and
`boot_ns` (u64). At the start of a stream: `wall_ms` = 1,790,000,000,000, `boot` = `Known(1)`, `boot_ns` = 1,000,000,000.

**Arguments**, applied in this order:

| Argument | Type | Effect |
|---|---|---|
| `set_wall_ms` | int | `wall_ms` := the value: a wall-clock step; `boot_ns` unchanged |
| `step_ms` | int, signed | `wall_ms` += the value: a wall-clock step of fault-model item (7) ([F15 §3.7]); `boot_ns` unchanged |
| `advance_ms` | int ≥ 0 | elapsed time, suspend included: `wall_ms` += the value; `boot_ns` += the value × 10^6 when `boot` is `Known` |
| `reboot` | bool | `k` := `k` + 1, `boot` := `Known(k)`, `boot_ns` := 1,000,000,000; every simulated process ends, so the slot table is emptied (§6.3) |
| `boot_mode` | `"known"` or `"unknown"` | every later command runs in Unknown-boot mode ([OS/proc §5]) until `"known"` restores `Known(k)` |

**Rules.**
- **CK-1 (constant within a command).** Every clock read an implementation makes while it executes one command returns the same
  values. Only an `EnvClock` command changes them. The monotonic clock of in-process intervals ([OS/clock §2]) is not
  observable in a result; an implementation may derive it from `boot_ns`.
- **CK-2 (boot identity).** The simulated `boot_id` of boot k is
  `BLAKE3-128( lp("klotho-boot-id-v1") ‖ lp("api-sim-boot") ‖ lp(u64le(k)) )`, the framing of [OS/proc §4.2] with the source
  name `api-sim-boot`; `boot_hash` is [OS/proc §4.3]'s. In Unknown-boot mode both are unknown and every stamp carries
  `boot_hash` = 0 ([OS/proc §5] U4).
- **CK-3 (now).** The stamp `now` is [OS/clock §3.2]'s over (`wall_ms`, `boot`, `boot_ns`). Deadlines, their evaluation and
  the half-TTL renewal are [OS/clock §4.2]–§4.4's over it.
- **CK-4 (one store HLC).** The HLC values a command's records carry are drawn from one sequence, in the order the command
  appends the records ([F16]; a group's records in [F05 §4.7]'s order): each record takes `hlc_next(wall_ms, h)` of
  [OS/clock §7], where h is the greatest value the sequence has produced before it (0 in a new store) and, for a local
  commit, also the greatest `hlc` of any commit the store holds (an imported commit's `hlc` can lie ahead). The records
  that take a value are the **semantic durable records** a command of this API writes: `Commit` (a local commit's `hlc`,
  which is also its `append_hlc`, [F06 §4.4.4]; an imported commit keeps its own `hlc` and takes only its `append_hlc`),
  `RefUpdate`, `ClientHead`, `Lease`, `Marker` (one value per record, carried by each entry), `Idem`, `Backup`,
  `FsIntent`, `FsIntentDone`, `FsIntentAborted` and `BodyDrop` (§8.7), and from M9–M10 the reserved `Harvest` (§8.8)
  ([F05 §9]; spec sync 3). A record of another kind that has an HLC field — `Checkpoint`, `Reserve`, `Lazy`,
  `SessionMark`, the lazy runtime rows — carries `hlc_next(wall_ms, h)` for the current h but does not advance the
  sequence, and no result, snapshot or digest of this chapter shows its value. So class-I maintenance changes no HLC and
  no commit id ([F17 §1.5] SP-1), and a lazy record lost in a crash changes none either. `append_hlc` stays strictly
  increasing in `seq` order (I43′). This is the rule of record, and [F16] P-36, [OS/clock §7] and [F04 §5.15] state the
  same, over the same list (pass 1, S1-13, P1-5, A1-17; spec sync 3): the engine keeps the sequence's maximum as
  `HEAD.hlc_seq` and the greatest commit `hlc` as `HEAD.hlc_commit` ([F04 §5.15]); a local commit draws from the larger
  of the two (open point 39).
- **CK-5 (`pathmove.hlc`).** A `path_moves` entry that a command adds carries the `hlc` of the first commit the command
  appends. This is the value "the writer's HLC when the candidate was computed" of [F06 §5.5] under a clock that is constant
  within the command; a re-parent never changes it.
- **CK-6 (windows).** A retention window measures `now_ms − (t >> 16)`, with t the HLC value of the record that opens it
  (a commit's `append_hlc`, a record's `hlc`) and `now_ms` = max(`wall_ms`, h >> 16), h the greatest value of CK-4's sequence
  and of any commit's `hlc` ([OS/clock §6], [F17 §1.6]). h never restarts: the engine keeps it as `HEAD.hlc_seq` and
  `hlc_commit` ([F04 §5.15]) and carries both across an epoch re-roll in the epoch-start extent head ([F05 §9.28],
  [F16] P-75; pass 1, P1-8, P1-44), so a window never opens early on a machine whose clock is behind. The model's stream
  has no epochs and keeps h throughout.
- **CK-7 (wall now).** `defer_until ≤ now()` and the other wall-clock tests of `ready` use `floor(wall_ms / 1000)` seconds
  ([RULES/state-definition] PD-016).

**Result** (family X): `data` = `{"wall":<timestamp>,"wall_ms":<int>,"boot":"known"|"unknown","boot_no":<k>,"boot_hash":<16 hex
or null>,"boot_ns":<string>}`.

### 6.3 Liveness slots: `EnvSlots`

**State.** A table of at most 256 held slots, each `{"identity":<namespaced session>,"alias":<namespaced session or null>}`,
and a flag `readable` (true at the start of a stream). A held slot models the MCP server of that session holding its
liveness-slot byte and a valid slot record ([F03], [90 §4.4]). Identities are `claude:<id>` or `codex:<id>`.

**Arguments**, applied in this order: `release` (array of identities), `hold` (array of identities), `alias` (array of
`[primary, alias]` pairs: Claude Code's `/clear`), `readable` (bool: false models a `LOCK` the process cannot read, for example
another principal or a sandbox).

**Rules.**
- **SL-1 (anchor kind at a claim).** A lease a caller takes gets the anchor kind `session` when the caller's session (CX-4)
  has the prefix `claude:` and holds a slot, `session-ttl` when it has the prefix `codex:` and holds a slot, and `none`
  otherwise ([90 §4.4]; "a lease of a thread whose own server holds no slot gets anchor `none`").
- **SL-2 (liveness).** An anchor is judged by [OS/proc §6.2] over this table: step B with the current boot (§6.2), step C with
  `readable`, step D matching the anchor's session hash against the primary identities of held slots (never the alias).
  Lease liveness is [RULES/state-definition] `lease-live` over the result.
- **SL-3 (intent slots).** A `FileMv`, `FileRm` or `FileRevert` command holds its own intent slot from before its intent to
  its end ([AR §5e.5]); the slot is released when the command ends, unless `EnvCrash` ends it first (§6.7).
- **SL-4 (capacity).** A `hold` beyond 256 slots takes no slot; the result lists it under `unheld`, and its session's leases
  get anchor `none` (SL-1).
- A reboot (§6.2) empties the table.

**Result** (family X): `data` = `{"held":[<identity>…],"unheld":[<identity>…],"readable":<bool>}`, identities in bytewise order.

### 6.4 Entropy

The `seed` argument of `Init` (§8.1) is the stream's entropy. The store id (§17.3) and every random uid (§17.4) derive from it;
nothing else visible is random. Engine-internal random values (the epoch, the `tmp/` nonces, [F02 §5.3], [F04]) are never
compared. In a production process every one of these values comes from the seam `Entropy::fill_random` ([OS/README §4.6]); the
engine under this API draws the store id and random uids from the seed by §17.3 and §17.4 instead, through the seam's
simulator (pass 1, P1-14).

### 6.5 Simulated project trees: `EnvTree`

Visibility: at M0 the reference model's exact-evidence resolution over a simulated tree ([60 §4.2] row "File links", WP-92);
from M6 the engine's `ProjectFs` simulator ([PLAN §2.3] `moirai-projfs-sim`). The input format is fixed here; the resolver's
use of it is [F20]'s and [40 §4]'s.

**State.** A set of trees, each with:

| Member | Content |
|---|---|
| `root` | the tree's canonical top level (an absolute path, §4.1); a path belongs to the tree whose `root` is its longest prefix |
| `volume` | a volume name; two trees on one volume share file-id space and may rename into each other |
| `caps` | the `VolumeCaps` of [F11 §12.3] by member name; default: the NTFS row of [OS/project] |
| `files` | root-relative path → `{"id":<u64>,"bytes":<base64>,"btime_ns":<string>,"mtime_ns":<string>,"attrs":[<name>…]}` |
| `dirs` | root-relative directory path → `{"id":<u64>}` |

**Arguments.** `tree` (the root; created on first use with `volume` and `caps` from the arguments), then `ops`, an array applied
in order:

| Op | Members | Effect |
|---|---|---|
| `write` | `path`, `bytes` (base64) or `text` (UTF-8), optional `btime_ns` | creates the file with the next file id of its volume and `btime_ns` = `mtime_ns` = `wall_ms` × 10^6 (§6.2); an existing file keeps its id and `btime_ns` and gets the new bytes and `mtime_ns` |
| `mv` | `from`, `to` | a rename: id, `btime_ns` and bytes move with the file; parents are created; `to` must not exist |
| `cp` | `from`, `to`, optional `keep_btime` | a new file with a new id and the same bytes; `btime_ns` is now, or the source's with `keep_btime` |
| `rm` | `path` | removes a file, or a directory with everything below it |
| `mkdir` | `path` | creates a directory with the next id |
| `attrs` | `path`, `set`, `clear` | sets or clears attribute names (`cloud-only`, `read-only`, …, [F11 §12.2]) |
| `deny` | `path`, `on` | reads of the path fail with access denied while `on` |

**Result** (family X): `data` = `{"tree":<root>,"files":<count>,"dirs":<count>}`.

### 6.6 Abstract git histories: `EnvGit`

Git history is model input as abstract data ([60 §4.2] row "File links", the A1 re-review A-M4, [PLAN §6.2] R16): commits
with parents, committer times and `path → blob id` maps, one HEAD per simulated tree. The M4 git object layer reads real
objects in the engine; the harness writes a repository that realises the same abstract history.

**Arguments.**

| Argument | Content |
|---|---|
| `repo` | a repository name; created on first use with `algo` (`sha1` or `sha256`) |
| `commits` | array of `{"id":<git id>,"parents":[<git id>…],"committer_time":<int seconds>,"author_time":<int seconds>,"tree":{<path>:<git blob id>…}}`; a commit is added once and never changes |
| `refs` | object `refs/heads/<name>` → git id (set) or null (deleted) |
| `heads` | object tree root → `{"ref":"refs/heads/<name>"}` or `{"detached":<git id>}`; binds the tree to `repo` |

A tree bound to a repository is a git worktree for §4.2 CX-2, §4.4's `git` group, [F18 §3.6]'s writer-tree predicate and the
tree gate of [40 §5.2].

**Result** (family X): `data` = `{"repo":<name>,"commits":<count>}`.

#### 6.6.1 Local typed Git blob supply in the reference model (R-1080)

The local typed reference-model driver may call `Store::admit_env_git_blobs(repo, rows)` and the read-only
`Store::env_git_blob(repo, id)` between ordinary commands (§2.1, DT-1). The operations take neither `ctx` nor an
idempotency key and produce typed results without a JSON envelope. The JSON `api=1` profile has no such operations or
body argument. `EnvGit` retains its existing arguments, typed command, identifier-only semantics and family X result.
All admitted bodies come from the supplied data. `EnvTree`, host files, object readers and prior observations supply no
bodies to this subset.

**Admission arguments.** `repo` names a repository already held by `EnvGit`. `rows` is a nonempty ordered sequence of
pairs of a typed Git blob id and the decoded raw payload bytes. The typed id is either `sha1` with 20 digest octets or
`sha256` with 32 digest octets. Its format must match the repository's `algo`, and its id must name a blob in a tree of
at least one held commit in that repository. This includes retained historical or unreachable held commits. A commit
id alone or a tree in another repository supplies no membership. Use the same repository-local id interpretation as
`EnvGit`. Admission does not revalidate the earlier identifier-only input.

For a new body, compute the raw Git blob id with the repository's algorithm over ASCII `blob `, the decimal count of
raw octets ([F01 §6.5]), one NUL octet and the supplied octets. The row contains the payload alone. Use the raw octets
both for verification and for storage. [F20 §2.3]'s normalised Moirai `oid` is a separate value. An explicit verified
zero-length body is present. A body with no admitted row is absent.

**Admission result and order.** A successful call returns `Ok(())`. A refusal returns the typed fields `reason` and
`row`, without payload bytes. The row is absent for a whole-call refusal. First check whether the repository is held
(`unknown_repo`), then whether the slice is empty (`empty_batch`). Next visit the rows in caller order and report the
first failing row with its zero-based index. For that row check in this order.

1. `wrong_algorithm` when the typed id's format differs from the repository's.
2. `blob_not_named` when no held commit tree in the repository names the blob id.
3. `different_body` when the repository already holds a body for the id or an earlier row staged one, and its octets
   differ. An identical body succeeds without changing the existing or staged value.
4. `raw_id_mismatch` when this is a new body and its raw Git blob id differs from the typed id.

Stage new bodies until every row passes, then publish the whole staged subset to that repository. A refusal publishes no
staged row and preserves every earlier admitted body. The result carries no ref, commit occurrence, author, path or
relink provenance. The only possible change from either typed operation is a successful admission's extension of the
selected repository's body subset. Neither operation appends to the store or changes records, allocation, configuration,
worktree bytes, Git commit/ref/HEAD metadata, runtime rows or R4 policy.

**Raw-read result.** For a held repository and matching id format, return the exact immutable octets from the same
repository-local body lookup used by consumers, or `None` when no body was supplied for that key. The absence result
is distinct from a present zero-length body. Check `unknown_repo` before `wrong_algorithm`, using the same typed refusal
shape with no row index. The read observes the stored value at its transcript position.

**Lifetime.** Both operations apply to a held repository before or after `Init`. A consumer may already
have observed that a body's bytes were absent. A successful admission makes those bytes available to subsequent calls.
Prior observations and output-neutral caches ([F20 §1.3]) do not freeze that absence. Existing resolver evidence and
write guards still govern each command. A new named repository and a fresh store have no supplied bodies. `Init`, later
identifier-only `EnvGit` updates including Git ref moves or deletions and HEAD changes, and simulated `EnvCrash between`
preserve supplied bodies in the same store. These in-memory inputs carry no persistence across a fresh executor. Neither
operation triggers recovery or consumes or disarms `EnvCrash in-next`, including on a refusal. The same next ordinary
write uses the armed crash.

### 6.7 Crashes: `EnvCrash`

**Arguments.** `at`: `"between"` or `"in-next"`.

- **`between`.** Every simulated process ends: the slot table is emptied (their sessions' `session` and `session-ttl`
  anchors become Dead by SL-2), and the next store command first runs recovery ([F16]). Nothing logical changes: the model's
  state is unchanged, and the engine must equal it after recovery.
- **`in-next`.** The next write command — every command of groups S (`Init`, `ConfigSet`, `ConfigUnset`, `Quiet`,
  `Maintain`, `Gc`, `Backup`, `Restore`, `Repair`; not `Verify`), G, C, V, F and I; never an observation or an
  environment command (spec sync 2b) — is interrupted at a point the engine's harness chooses. Its result is the error
  envelope with `outcome_unknown` (exit 7, [F19 §10.2]). After recovery the store equals either the state with that command
  applied or the state without it ([60 §4.4] item 4). For a command of the bulk class (§9.10) the state without it has a
  second form: the command's durable reservation ([F05 §9.27], [F16] P-84) survived without its commit, so `next_id` and
  `next_anchor` stand where the applied candidate leaves them and the reserved `#N`s and `aN`s are skipped for good
  ([F11 §9.1]); nothing else of the command is applied. Of §15.7's `counters` a `Reserve` fold moves only these two
  ([F05 §10.2]; the file numbers and schema ids it also reserves are not in the snapshot): `commit_seq`, `fence` and
  `next_ref_id` stand where the state without the command leaves them. The model keeps these candidates (two, or
  three for a bulk-class command) and adopts the one the engine's next `State` and `Runtime` snapshots show; an
  acknowledged commit is never missing, and a retry with the same key converges (I14′). A write that was not applied leaves
  no marker, lease or idempotency entry (I27′).
- **No OS crash.** Both forms are process crashes: every appended record, lazy ones included, survives. An OS crash,
  which may lose lazy records ([F15], [AR §6.5]), has no form here, so no stream observes `durability.lazy-kinds`; its
  check is GT3's crash harness, whose candidates after an OS crash drop the lazy records `crash::survives` allows
  ([CFG §10.3]; spec sync 2b).

**Result** (family X): `data` = `{"at":<value>}`.

§6.6.1 specifies body retention and the effects of the local typed operations on recovery and an armed `in-next`.

## 7. Idempotency

### 7.1 Which commands are keyed

- **Keyed**: every write command of groups G, C, V, F and I, with the exceptions below. A keyed command takes the explicit key
  `ctx.key`; without one it takes the default key of §7.2, unless `ctx.no_dedupe` is true ([AR §6.4]).
- **Explicit key only** (no default key): `LinksSync`, a settle, which must run again when the tree changed (open point 10);
  `Sync`, `Merge`, `MergeContinue` and `Undo`, whose effect depends on tips their arguments do not name, so that a default
  key over the arguments would replay a stale result after `main` or the destination moved (spec sync 2b). A retry of
  these without a key is safe by their own checks: a landed `Merge` or `Sync` is then `up-to-date`, a landed
  `MergeContinue` finds no staging ref, and `Undo` is safe only when it carries `expect` (§11.11); without it a retry
  undoes again.
- **Never keyed**: groups E, S and O; `Heartbeat` and `Check`, which append only lazy records, which cannot carry the durable
  `Idem` record, and whose repetition is harmless. A `ctx.key` on them is ignored and nothing is recorded.

### 7.2 The key hash

`idem_key` is [F06 §4.4.7]'s:
- an explicit key k: `BLAKE3-128( lp("klotho-idem-key-v1") ‖ lp(k) )`;
- the default key: `BLAKE3-128( lp("klotho-idem-default-v1") ‖ lp(s) ‖ lp(a) ‖ lp(b) ‖ lp(P) )`, where s is the resolved
  session (CX-4, namespaced; empty with none), a is the attested thread or agent (`codex:` + `ctx.meta.threadId`, else
  `claude:` + `ctx.stamp.agent_id`) and otherwise the resolved actor (CX-3), b is the name of the command's branch (§7.4),
  and P is the payload of §7.3 (16 bytes). With b in the key, one command on two branches within the default window has
  two keys and runs twice, never E408 (spec sync 2b). The price: a default key matches only an entry made on a branch
  of the same name, so §7.4's rows 3 and 5 reach it only when that name now names another ref (deleted and created
  again within the window). A default-key retry whose branch changed in the meantime (the session's binding moved, or
  its lane was merged and closed) executes as new where an explicit key would replay (N13e). A caller that must replay
  across a branch change carries an explicit key, as a Workflow resume does and as `Apply` does by default
  (`run:<run>`, §9.4; [AR §6.4]).

### 7.3 The payload

- **A command whose core is one `TX` block** — family T, `Apply` (§9.4) — has `idem_payload` = `H` of that block's root
  ([LQ/canonical-ast §7.2], the entry forms R3–R5 of [LQ/canonical-ast §5.9]): `Tx` by its block (a data-level block by its
  LQ equivalent, §9.3); `Mutation` with `ctx.door` = `cli` by R5 (the verb's expansion); with `ctx.door` = `mcp` by R4
  (`TX { CALL tx.<name>(…) }`); `Claim`, `Release`, `Reclaim`, `Complete` and the file named mutations by the
  same rule as `Mutation`. `ON`, `KEY`, `LEASE` and `DRY` are outside `H` ([LQ/canonical-ast §5.2]); `IF TIP`,
  `IF TARGETS` and `MESSAGE` are inside it ([LQ/canonical-ast] C-2), and the `message` argument of `Tx`, `Mutation` and
  `Apply` is the block's `MESSAGE` (§9.3), so it enters `H` in every form (spec sync 2b).
- **Every other keyed command** has the payload this chapter defines, which [F06 §4.4.7] cites for "a verb that compiles to no
  `TX` block":

  ```
  payload(c) = BLAKE3-128( lp("klotho-api-payload-v1") ‖ lp(name) ‖ lp(CJ(args′)) )
  ```

  where `name` is the command name in ASCII and `args′` is the command's `args` with: every node id replaced by its uid
  (`"#u:…"`); every commit prefix replaced by the full id; every argument that is omitted, `null`, or equal to its
  constant default (the value of its table's "Default" column) left out, so that writing a default and omitting it give
  one payload (§3.1; spec sync 2b); an argument whose default is not a constant (a configuration key, the resolved
  branch, a tip) kept whenever the caller gave it (no default is filled in, as [LQ/canonical-ast §5.8] N2 does); and
  the members in bytewise key order (CJ rule 2, §5.6).

### 7.4 Lookup

One lookup per keyed command, against the store after every earlier command ([AR §4.5] steps 2 and 6 collapse into one in a
sequential stream), before the refusals of §4.3 (§4.3). For Migrate, §9.9 governs when a key is available for lookup
and when a reached entry can be compared. Entries older than `idempotency.retention` (P28), or, for a default key,
`idempotency.default-window` (P29), are ignored ([F17 §11.1], CK-6). An orphaned commit never satisfies a lookup (I27′).
The first matching row decides:

| # | The entry for `idem_key` | Outcome |
|---|---|---|
| 1 | none | the command executes |
| 2 | equal payload, same branch (`ref_id`) | `replayed` (§7.5), exit 0 |
| 3 | equal payload, another branch, the entry records a commit, and the caller's branch has absorbed it (`absorbed_caller[ref_id] ≥ ref_seq`, [F11 §8]), the entry's ref being live or deleted | `replayed`, exit 0 (N13e) |
| 4 | a different payload | E408 `idempotency_mismatch`, exit 9, with [LQ/errors §5.7]'s keys: `key` (the explicit key, or null for a default key) and `original` = `{"rev":<the original commit's seq>,"commit":<its id>,"ref":<its ref>}`, or null when the entry records no commit |
| 5 | equal payload, another branch, otherwise | E408, exit 9, with the same keys |

- The branch of a command is the branch it writes: the resolved branch (CX-2) for most commands; the destination for `Merge`,
  `MergeContinue` and `Sync`; the batch branch for `Apply` (§9.4).
- **Rows 3 and 5 and default keys.** A default key hashes the branch's name (§7.2), so an entry it finds was made on a
  branch of that name: rows 3 and 5 apply to explicit keys, and to a default key only when that name now names another
  ref. A default-key command on a branch of another name has another key and executes as new (row 1), also where row 3
  would have replayed it under an explicit key ([F13] I14′).
- **What is recorded.** Only an outcome that appended records: `ok`, `staged`, and the `partial` units that committed. A
  refusal, a `DRY` and a replay record nothing, so a refused command can be retried with the same key ([50 §3.10] item 8).
- **Where.** When the command appends a commit, the idempotency pair goes into the header of the commit that carries the
  command's result ([F06 §4.4.7]): the only commit, or for a command of several commits the one its section names (the merge
  commit of a sync-first merge, the lane-node commit of `LaneOpen`, the completing commit of `Complete`). A command that appends
  no commit writes an `Idem` record in its group ([F05 §9.6]) whose `result` is §17.1's `IdemResult`.

### 7.5 A replay's result

- **Family T.** The keys of §3.3 with `replayed` = true, `branch` the command's branch, `rev` its current tip's seq, `commit`
  and `rev_new` the original commit's, `statements` empty, `data` the original commit's diff rows, `affected` = `{"ready":[],"other":<its affected set>}`,
  `markers` those of its group, `yields` rebuilt from its group's `Lease` records or its `IdemResult`.
- **Family W.** `replayed` = true, `commit` and `rev_new` the original's, and `data` rebuilt from the original commits, their
  group's records, or the `IdemResult` (§17.1). A replayed `staged` outcome keeps its `errors` and exit 6.
- The rebuilt result equals the original result's `data` except for members marked "not replayed" in the command's section.
- A same-branch retry of `REOPEN` with the original key and equivalent bound payload returns the original commit, diff and
  group markers as above, even after the tasks have changed again. It appends no records and increments no counters.
  A fresh request executes the current status checks. To require fresh execution, use a distinct explicit `ctx.key` or
  LQ `KEY`. Repeating a payload within its default-key window can replay an earlier success.

## 8. Store and maintenance commands (group S)

Family W; none is keyed (§7.1). `branch` is null unless the section says otherwise.

### 8.1 `Init`

| Argument | Type | Default | Meaning |
|---|---|---|---|
| `seed` | int (u64) | required | the stream's entropy (§6.4) |
| `params` | array of `"key=value"` | `[]` | [CFG §7.6]'s `--set`: an init-fixed key goes into `InitParams` ([F17 §2.2] IP-5), any other store key into the initial configuration |
| `default_branch` | string | none | `--default-branch B`, the same as `default-branch=B` in `params` |
| `tree` | absolute path | none | the directory `init` runs in; when it is a simulated tree bound to no git repository, `main` gets its designated binding ([F18 §3.5] row `init`, [40 §5.1]) |

**Effect.** A new store: its store id (§17.3); `InitParams`; the configuration; the ref `main` (`ref_id` 0, kind `work`, no
commit); no commit; `next_id` = 1, `next_anchor` = 1, `fence` = 0, `commit_seq` = 0; schema version 1 with the core schema of
[F08 §9] and no schema item; every runtime table empty. The first commit that lands on `main` is the store's root commit
([F06 §3.3]). [F16] fixes the groups `init` writes and their order ([F04 §10], [F02 §5.5]).

**Refusals.** An unknown key, a user-scope key or an invalid value: `config_key` or `config_value`, exit 2 ([CFG §7.6]). A set of
values that fails a constraint of [F17 §3] (C-1–C-4) with the defaults of the other keys, for example a 64 KiB extent with the
default 1 MiB inline bound: `config_value` naming the constraint, exit 2, nothing created ([CFG §7.6]; pass 1, P1-12). A test
stream therefore passes the whole test profile, or at least `store.commit.inline-max-bytes=4KiB` with a small extent (examples
01 and 02). A second `Init` in one stream: `usage`, exit 2.

**Result.** `branch` = `"main"`, `rev` = 0; `data` = `{"store_id":<32 hex>,"main_ref_id":0,"schema_version":1,"init":{<init-fixed
key>:<int>…},"config":{<key>:<value>…}}`: `init` holds the three init-fixed values ([F17 §2.1]) in bytes or counts, always
all three (from `params` or the production values); `config` the store keys the command set, each value a string in its
canonical form ([CFG §4.1]); both objects have their members in bytewise order of the keys (§5.6 rule 2).

### 8.2 `ConfigSet`, `ConfigUnset`

| Argument | Type | Default | Meaning |
|---|---|---|---|
| `key` | string | required | a key instance of [CFG]'s registry |
| `value` | string | required for `ConfigSet` | the value in [CFG]'s syntax |
| `scope` | `"store"` or `"user"` | `"store"` | the file written; the user-scope file of a stream is simulated |

**Effect.** From the next command on, the key's effective value is the new one ([CFG]; a hot store key takes effect at its next
decision point, [F17 §1.4]). This is the route by which GT2 streams change hot keys between commands ([CFG] open point 11). The
model takes the effective values of class-V keys as its configuration snapshot ([CFG §9.4]).

**Refusals.** [CFG §7.2]'s rules, exit 2: `config_key` for an unknown, retired or policy-data key or the wrong scope;
`config_value` for an invalid value, an init-fixed key ([F17 §2.2] IP-4) and a value that makes a constraint fail. A
`ConfigUnset` whose removal would make a constraint fail is refused as a set is. With `scope` `user`, a store-qualified
key (`stores.<id>.<key>`, [CFG §2.3]) is accepted for a qualifiable user key and for a user-lower store key (spec sync 2b).

**Result.** `data` = `{"key":…,"scope":…,"value":<new effective value>,"previous":<previous effective value>}`, both strings
in the key's canonical form ([CFG §4.1]); after `ConfigUnset` `value` is the value that applies without the entry (the
default, or the other scope's).

### 8.3 `Quiet`

Argument `on` (bool, required). Sets or clears `HEAD.flags.quiet` ([AR §6.6], [F04]). While it is set, the commands [AR §6.6]
names refuse without `force` (`quiet_mode`, exit 6): `Gc`, `ImageExport`, `ImageImport`, and `LinksSync` with `deep` or
`all`. Result `data` = `{"quiet":<bool>}`.

### 8.4 `Maintain`

Argument `op`: `"checkpoint"` (a delta checkpoint), `"runtime-fold"`, `"fold"` (a tiered fold), `"rollup"`, `"promote"`; with
`"promote"` also `ref` (a ref name). **Effect.** The named maintenance runs when its preconditions hold ([AR §4.9], [F17 §5]–§7);
otherwise nothing happens. It is class I: it changes no result, commit id, state digest or runtime snapshot ([F17 §1.5] SP-1).
The model executes nothing. Result `data` = `{"op":…,"ran":<bool>}`; `ran` is excluded from the comparison (§16.3).

### 8.5 `Gc`

| Argument | Type | Default | Meaning |
|---|---|---|---|
| `rollup` | bool | false | also run a rollup |
| `prune` | bool | false | `--prune` |
| `reflog_expire` | duration | `gc.reflog-expire` (P30) | overrides P30 for this run |
| `cruft_delay` | duration | `gc.cruft-delay` (P31) | overrides P31 for this run |
| `force` | bool | false | runs in quiet mode |

**Effect.** [AR §4.9], [F17 §11]. Visible through reachability ([F17] OP-17-17, confirmed here: `Gc` is a command of GT2
streams) and through the two runtime drops below: the commits outside `gc::reachable_after_gc(dag, refs, reflog, pins, now, reflog_expire, cruft_delay)` whose
`append_hlc` is older than the cruft delay (CK-6) stop resolving, so `Undo`, reflog revisions and as-of views cannot reach them
(E301). After its inertness move it drops the `MARKERS_OLD` rows whose `hlc` is older than the run's reflog window
([F11 §7] "Retention"), then the
`REFS` rows of expired deleted refs with their entries in the other refs' absorbed vectors ([F11 §3.8]); both drops are
visible in the runtime snapshot (§15.7 `markers`, `refs`, `absorbed`). After the run's move drop ([F12 §3.5]), its
checkpoint fold also merges the adjacent `HARVEST` ranges of a row whose commits are both fixed on `main` ([F11 §13.5],
§8.8): the merge moves no byte between harvested and not harvested, and it is visible through §15.7's `harvest` member
from M9–M10, when the runtime snapshot gains it (§8.8; the owner's ruling R-139 of 2026-10-23; review pass 2, P2-11). A
deleted ref's row expires only at a `gc` run and
only under [F11 §3.8]'s three conditions (its deleting move older than the reflog window, no marker naming it as origin
ref, [RULES/state-definition] VR-006, no idempotency entry bound to it in its window), read after the run's own inertness
move and retention, so neither drop depends on fold timing (spec sync 2b). It also drops expired `IDEM` entries, trash
and `FILEOBS` rows (class I: §15.7 lists only `IDEM` entries and intents within their windows, and no `FILEOBS` row). **Refusal.** Quiet mode without `force`. **Result** `data` =
`{"reachable":<commits>,"dropped":<commits>}`: the counts of commits in the reachable set and of commits that stopped
resolving.

### 8.6 `Backup`, `Restore`, `Repair`, `Verify`

| Command | Arguments | Effect | Result `data` |
|---|---|---|---|
| `Backup` | `dir` (absolute path), `force` (bool) | a transaction-consistent copy of the published store ([AR §4.10]); a `Backup` record ([F05 §9.13]). The model keeps the complete logical store (§2.4) under `dir`. Refused with `placement_refused` (exit 6) when `dir` exists and `force` is false | `{"dir":…,"commit_seq":<int>}` |
| `Restore` | `dir`, `into` (absolute path) | the store becomes the backup's logical store; the stream continues on it; the epoch is re-rolled (engine-internal). Refused with `placement_refused` when `into` is not empty, `not_found` when `dir` holds no backup | `{"dir":…,"commit_seq":<int>}` |
| `Repair` | none | `repair --rebuild-from-log` ([AR §4.10]); the logical store is unchanged | `{}` |
| `Verify` | none | `doctor --verify`: every derived structure recomputed and compared ([AR §4.10], [F13] EP-DV); the model evaluates its invariant predicates ([F13 §1.4]) | `{"findings":[{"check":<name>,"detail":<text>}…]}`; empty for a correct store |

A pending body purge ([F16] P-101) is not a `Verify` finding: the purge is class I and the model runs none, so the
finding would depend on engine timing. Plain `doctor` and `doctor --fsck` report it as the warning `purge_pending`
([F19 §10.4], [F13 §3.10]). `Backup` runs a pending purge first ([F16] P-87); a purge that bulk commits appended by
another process keep from publishing refuses the backup with `maintenance_busy` (exit 7, [F19 §10.2]), which a stream of
this chapter, one process, never meets (spec sync 3).

### 8.7 `BodyDrop` ([F06 §8.1]; [AR §11] #33, OQ-A-7; spec sync 3)

| Argument | Type | Default | Meaning |
|---|---|---|---|
| `hashes` | array of strings, 32 lower-case hexadecimal digits each | required, 1 to 2,048 elements | the BLAKE3-128 hashes of the bodies to drop ([F06 §6.2]; §15.3's `body` member shows them) |
| `reason` | `"secret"`, `"private"`, `"other"` | required | [F06 §8.1] DB-2 |
| `note` | string, 0 to 200 bytes | `""` | the owner's note, kept in the record |

The CLI verb is `moirai body drop <operand>… --reason <r> [--note T] --by owner`. An operand is a hash, or `<id>[@<rev>]`,
which names the body that node holds at that revision of the resolved branch (its tip when `@<rev>` is absent); the CLI
resolves operands to hashes before it builds the command.

**Caller.** Owner-attested only ([RULES/role-write-policy] WT-012; [F06 §8.1] DB-3). Any other call is refused with E406,
exit 6, after the refusals of the resolution (§4.3) and before every check of its own. No MCP tool, hook or `Apply` batch carries the command.

**Checks**, in this order, after the caller's: the arguments (`usage`); then each distinct hash (a hash named twice counts
once), in ascending order: a hash in the store's dropped set ([F06 §8.1] DB-1) goes to `already`, before and whether or
not the store holds it as a body (a dropped hash that only BD-6 would keep may have left `BLOBTAB`, [F09 §6.3]); any
other hash the store does not hold as a body ([F06 §8.1] DB-4) refuses the command (`not_found`, below) with nothing
written.

**Effect.** For the named hashes that the store holds as a body and has not dropped: one `BodyDrop` record ([F05 §9.29],
origin `command`) holding them in ascending order, the reason, the note and the caller's actor (CX-3), in a group of its
own ([F16] P-52); it draws one value from CK-4's sequence. The bound of 2,048 hashes keeps that group within [F17 §4.4]
W3 at the smallest extent size (P01 ≥ 64 KiB, [F17 §4.1]; [F05 §9.29]), so a call writes at most one record and a drop
is atomic; a larger set takes several calls. When every hash is already dropped, nothing is written. From the next
command on, each recorded hash is dropped:
- `Runtime`'s `dropped` member lists it (§15.7);
- a read renders the body as [F06 §8.1] DB-6 says, and `Query` reads its text as absent;
- a `Tx`, `Mutation` or `Apply` statement that sets a body to bytes whose hash is dropped, or `PATCH`es a dropped body, is
  refused with `body_dropped` (exit 6, [F19 §10.2]);
- a `Merge`, `Sync`, `Revert` or `CherryPick` whose text rule needs a dropped body's lines gives the key a `TextHunk`
  conflict value ([F12 §7.5]); an `ImageImport` stores no bytes for a dropped body ([F06 §8.1] DB-11).

No commit id and no member of §15's `content`, `local` and `derived` parts changes. The engine then runs a pending purge
of the bytes from its files ([F06 §8.1] DB-8, [F16] P-101), also when the command wrote no record; the purge is class I,
and the model executes nothing for it.

**Refusals.** An empty `hashes` or one of more than 2,048 elements, a hash that is not 32 lower-case hexadecimal digits,
an unknown `reason`, or a `note` longer than 200 bytes: `usage`, exit 2. A hash that is neither dropped nor held as a
body: `not_found` (`what` = `body`), exit 3, nothing written. Quiet mode does not refuse the command.

**Result** `data` = `{"dropped":[<32 hex>…],"already":[<32 hex>…],"backups":[<dir>…],"purged":<bool>}`: the hashes this
command dropped and those that were already dropped, each ascending; the directories of the backups taken before the
newest `BodyDrop` record that names one of `hashes` (this command's, when it wrote one), which may still hold the bytes
([F05 §9.13], §8.6; [F06 §8.1] DB-10), ascending bytewise; and `purged`, true when no purge is pending as the command
ends, false when the maintenance byte was busy or the purge's run stopped with it still pending ([F16] P-101; excluded
from the comparison, §16.3).

### 8.8 `HarvestMark`, `HarvestForget`: the harvest cursor (reserved: M9–M10; [AR §11] #46; spec sync 3)

Owner decision #46 leaves the harvesting of old transcripts to the harness's agent pipeline: a shipped skill reads the
harness's transcript files, cuts them into batches of byte ranges, has subagents extract proposed knowledge from each
range, and submits the results with `apply`. moirai never reads a transcript. The harvest cursor records, per transcript
file, which byte ranges are done, so a batch run that stops at any point resumes without harvesting a byte twice.

**Where it is stored.** In the store-local runtime table `HARVEST` ([F11]), one row per transcript, folded from durable
`Harvest` records ([F05]); both are reserved before the format freeze, their bytes being R-SPEC-R's and R-SPEC-P's. A row:

| Member | Content |
|---|---|
| `source` | the key: the transcript's identity, 1 to 200 bytes of printable ASCII without spaces, `<harness>:<session or thread id>` by convention (`claude:<session id>`, `codex:<thread id>`) |
| `path` | the file's absolute path when last reported; informative only, machine-local |
| `head` | BLAKE3-128 of the file's first min(4,096, `seen`) bytes, 32 lower-case hex digits, as the pipeline computed it; it tells a rewritten file from a grown one |
| `seen` | the file's size in bytes when last reported |
| `ranges` | the harvested ranges in the order they were added, a merged range at the place of its first member, each `{start, end, commit}`: the half-open byte range [start, end) and the commit of the `Apply` that harvested it; for a range a `gc` run merged, the commit of its member with the greatest `commit_lsn`, which after a forget cuts the range may have harvested none of the bytes left ([F11 §13.5]) |

The table is not versioned and is no part of `state(ref)`; the image never exports it ([F14]); `backup`, `restore` and
`repair --rebuild-from-log` keep it as they keep every runtime table. A range is **live** while its commit is reachable
from a live ref. A range whose commit no live ref reaches any more (its branch deleted, an `undo` past it) is **lost**:
the records it produced are gone with that commit, so its bytes count as not harvested, and `std.unharvested` lists the
transcript until a live range covers those bytes again or `HarvestForget` clears the range ([LQ/std §2.16], §4.25). A
merged range is live or lost with its members, which share one commit (a batch's merge) or are fixed on `main` (a `gc`
run's merge), and a cut range keeps its commit, so a range never reads live while a byte in it was harvested by a commit
that no live ref reaches, nor lost while a byte in it was harvested by a commit that a live ref reaches ([F11 §13.5]
"Liveness of a merged range"; review pass 2, P2-11).

**Which verb advances it.** Only `Apply` (§9.4) adds a range, for a result entry whose `harvest` member names one: the
range is added by a `Harvest` record in the batch's own group, after its commit, so the records harvested from the
range and the range become durable together or not at all ([F05 §4.7]). A refused batch adds nothing, and a replayed
one (§7.5) adds nothing again. The ranges one batch adds to a row merge when **adjacent**, the `end` of one being the
`start` of the other, at that batch's harvest, and a `gc` run's checkpoint fold merges the adjacent ranges of a row whose
commits are both fixed on `main` (§8.5); a merged range covers exactly its members' bytes and stands at its first
member's place, and which commit it keeps is [F11 §13.5]'s (the owner's rulings R-127 of 2026-10-22, F2-Q8 (b), and
R-139 of 2026-10-23; review pass 2, P2-11). A range that overlaps a live range of its row, or another range of the same
batch, refuses the whole batch with `harvest_overlap` (exit 6), so a batch planned from a stale cursor cannot land
twice even under a new idempotency key. The rule holds at the `Apply` that adds a range, not across later ref
operations: an `undo` that returns a ref to a commit it had left, or an `op restore` that brings back a deleted ref, can
make a lost range live again beside a later range over the same bytes ([F11 §13.5] "Rules").

**`HarvestMark`** registers a transcript, or reports its growth, before it is harvested, so that the work list holds it.
Arguments `source`, `path`, `head`, `seen` (each required). It creates the row with no ranges, or updates `path`, `head`
and `seen`; one `Harvest` record in a group of its own, and nothing when no member changes. Refusals: a member out of its
form, `usage` (exit 2); `head` different from the row's while the row has a live range, or `seen` below the end of a
live range (a merged range's `end` is its last member's, a cut range's the `from` that cut it, [F11 §13.5]),
`harvest_changed` (exit 6): the file was rewritten or truncated, and the pipeline forgets it before harvesting it again,
wholly when `head` differs and from `from` = `seen` when only `seen` is below that end (`HarvestForget` below; review
pass 2, P2-11). **Result.** Family W, `branch` null; `data` = `{"source":…,"seen":<int>,"next":<int>}`, `next`
being `harvest()`'s ([LQ/std §2.16]).

**`HarvestForget`** rewinds a transcript. Arguments `source` (required) and `from` (int, default 0). It removes every
range whose `start` is at least `from`, cuts a range with `start` < `from` < `end` to [`start`, `from`), which keeps its
`commit` and its place, and with `from` 0 removes the row itself ([F11 §13.5]; the owner's ruling R-139 of 2026-10-23
and the orchestrator's ruling R-142 of 2026-10-23; review pass 2, P2-11). A range cut at `from` counts in `removed`, as
does a range removed whole (the orchestrator's ruling R-157 of 2026-10-24). It writes one `Harvest` record, and nothing
when there is nothing to remove: `from` is above 0 and no range holds `from` or starts after it (the orchestrator's
ruling R-159 of 2026-10-24). Refusals: `not_found` (`what` = `transcript`, exit 3) for an unknown `source`.
**Result.** Family W, `branch` null; `data` = `{"source":…,"removed":<int>}`, `removed` being the count of ranges
removed or cut.

Both are CLI-only verbs of the orchestrator and the owner: `moirai harvest mark <source> --path P --bytes N --head H` and
`moirai harvest forget <source> [--from B]` (the role rows are [RULES/role-write-policy]'s); no MCP tool or hook carries
them. They are not keyed: a retry finds its work done and writes nothing. `moirai harvest list` is the verb alias of
`std.unharvested`. The runtime snapshot (§15.7) gains the member `harvest`, after `dropped`, when M9–M10 implement the
table, so no M0 runtime digest changes now. **Engine and model from M9–M10.**

## 9. Graph commands (group G)

### 9.1 `Tx`

A `TX` block: the semantic core of every graph write ([50 §3.10], [AR §4.5]).

| Argument | Type | Default | Meaning |
|---|---|---|---|
| `stmts` | array of statements (§9.2) | — | a **data-level** block. Exactly one of `stmts`, `lq`, `ir` is given |
| `lq` | string | — | a `TX { … }` block in LQ text ([LQ/grammar-v1.ebnf]); the engine accepts it from M7, the model from M0 (LQ-3) |
| `ir` | string | — | a `tx` JSON IR document ([LQ/json-ir]) |
| `params` | object | `{}` | parameter values for `lq` and `ir` ([50 §6.1], [50 §3.2]) |
| `message` | string | `""` | the commit message, normalised by [F07] ([AR §4.6] item 6); a last paragraph beginning `Klotho-` is `bad_value`, exit 2 |
| `if_targets` | 32 hex | none | `IF TARGETS` ([50 §3.10] item 4); only with `lq` or `ir` |

`ctx.branch`, `ctx.lease`, `ctx.key`, `ctx.dry` and `ctx.if_tip` are the block's `ON`, `LEASE`, `KEY`, `DRY` and `IF TIP`
([LQ/canonical-ast §5.9] R3). A block that also spells one of them in its `lq` text takes the text's value; the two differing is
`usage`, exit 2.

**Semantics.** [50 §3.10] items 1–11: one block is one commit on one branch, all or nothing; statements run in order on
a candidate and later statements see earlier effects; the immediate validators run per op and the deferred ones
at the end in I37′ order ([F13 §5]); markers come from the net ops (MC-1, [F13 §4.2]); idempotency is §7; `DRY` runs
every check and writes nothing. A `Create` of a `rule` or a `decision` reaches the status [RULES/status-machines] GR-019
gives: `proposed`, or `active`/`accepted` for an owner-authority one written owner-attested while
`knowledge.owner-authority` is `orchestrator-active` ([CFG §10.5]; spec sync 3). A block whose net changeset is empty
and that emits no runtime record appends nothing: the result has `rev_new` = null, and nothing is recorded for
idempotency.

**`REOPEN`.** Completed-task reopening uses the existing `reopen` door ([RULES/status-machines] DR-005, DG-005 and
[RULES/role-write-policy] WR-009, WX-006, WS-001–002) on one work ref (`main` or `lane/*`). It requires a live task with definite plain `done`
status and a non-empty reason. A conflicted status key is refused even when its provisional status is `done`. Follow
the current candidate's outgoing `parent` path through contiguous live tasks with definite plain `done` status. Stop at
an absent parent, a non-live or non-task parent, a parent with a different or conflicted status, or a task whose parent
step this mutation already examined. Each task in the effect union gets `SetStatus` to `reopened/none` and
`Incr(reopen_count, 1)` once. `due` and `defer_until` retain their candidate values. The walk uses the same branch and
candidate as the explicit target. The generated ops take the normal per-op role, field, branch-mask and other immediate
checks. Presenting the task lease by itself grants no right to reopen it. The legacy task `cancelled → open` still increments
that task's counter. Question `answered|dropped → open` still uses the question door. Only the completed-task door adds
ancestor effects.

For one syntactic `REOPEN` clause, first validate every explicit binding's target, role and evaluated reason against the
same candidate, with the effects of earlier admitted changes. Then walk from the completed-task roots on that image and
apply the union. An invalid reason on a duplicate or
overlapping target still refuses the block. A subsequent `REOPEN` clause sees the prior clause's effects, including within
the same `MATCH … EXPECT`. The usual `EXPECT`, `IF TARGETS` and `IF TIP` checks apply to their original inputs
([LQ/envelope §9.4]). Existing immediate and final validators apply at their usual points. The walk, its read set and the
staged effects are subject to `tx.max-ops`, `wmem` and `tx.max-work-in-lock` ([50 §3.10] item 10). Under [F16] P-34,
revalidate liveness, kind, the status pair and conflict discriminator, and the outgoing parent value used by the walk,
including the observations that stopped it. A budget or validation refusal leaves the block unapplied. The successful
block appends all effects in one commit group and uses the ordinary crash and replay contract (§6.7, §7).

`reopened` is an unfinished task status. A fresh `REOPEN` of an already reopened task, directly setting a task's status
to `reopened`, a direct `done → open` status write, `SET done=false` and creating a task in `reopened` take the existing
E404 transition refusal. Existing permitted `SET` exits from `open` to `in_progress`, `cancelled`, `deferred` or `frozen`
also admit `reopened`. For an authorized task completion, `reopened` follows the compound close from `open`. Both ordinary
completion guards apply to every transition to `done`, including a parent's guarded `set --done` (§10.5). The explicit
`REOPEN` clause is the source of the completed-task event across the named and raw write forms. History operations can
carry its recorded effects (§11).

**The commit.** Kind `ordinary` ([F06 §3.1]); `stmt_origin` ([F06 §3.4]): `named-mutation` when the block is one
`CALL tx.<name>(…)` (then `stmt_sym` = the name), else `tx` for `ctx.door` = `cli` and `mcp-write` for `ctx.door` = `mcp`;
`stmt_hash` = `H` of the block (§7.3). The `Lease`, `Marker` and `Idem` records the block implies are in its group ([F05 §4.7]).

**Refusals.** Each writes nothing; the first one found in statement order decides ([50 §3.10] item 5):

| Condition | Code | Exit |
|---|---|---|
| an unknown kind, field, edge kind or value; a name that does not bind | E105, E101, E104, E102, E108 | 2 |
| a type that does not match; a counter assigned | E103 | 2 |
| a derived, runtime or tree-derived property; an artifact observation field, identity field or status; `CREATE (:artifact …)`; a created `AT` edge; an edge property | E115, naming the verb that writes it | 2 |
| a value outside its field's shape (record list, range, NaN, one-line text) | `bad_value` | 2 |
| a node id never allocated, a uid this store does not know | E111 | 2 |
| a literal target that is not live on the view (a tombstone, a node of another branch) | `not_found` with `what` = `node` and `value` = the id, the tombstone line (N01's text) or N06's text as its `detail` ([AR §5d.3] L3, [RULES/delete-policy-matrix] DP-003, [50 §3.6]); [F19 §10.2]'s case `node <id> is not live on <ref>` (open point 5) | 3 |
| a guard: `EXPECT`, `if_rev`, `if_status`, `if_holder`; `IF TIP`; `IF TARGETS` | E401; E402 | 4 |
| a stale fencing token | E407 | 5 |
| the role write policy ([RULES/role-write-policy]) | E406 | 6 |
| a transition or a guard of [RULES/status-machines] (an invalid `REOPEN` source or empty reason, a gating verdict, an unfinished child, a missing `answers` edge, …) | E404 | 6 |
| a `Create` of a rule or a decision that names a status other than GR-019's ([RULES/status-machines] GR-019; spec sync 3) | E404, its GR-019 case ([LQ/errors §5.5]) | 6 |
| a `PATCH` whose removed text is empty or does not occur exactly once in the current body (§9.2; spec sync 3) | E404, its `PATCH` case ([LQ/errors §5.5]) | 6 |
| an invariant of [F13 §3] or a deferred validator (I2, I4, I5′, I6, I7, I11, `QueryInvalid`, `QueryCycle`) | E405 | 6 |
| a second live holder of an (root, exact path) key (I-F1) | `path_claimed` | 6 |
| a restricted delete; the delete of a root node ([F08 §11.3]; [RULES/delete-policy-matrix] DP-010; review pass 2, S2-9); a live lease without `release` (I32′); a `replaced_by` that is not live, lies in the deleted set or does not fit a re-pointed edge ([RULES/delete-policy-matrix] DP-005 to DP-007; each case's text is [LQ/errors §5.5]'s) | E409 | 6 |
| `UNLESS EXISTS` matching more than one node | E410 | 6 |
| for a free-form `TX` when the caller has a session identity (CX-4) or `ctx.door` = `mcp`, the caller's resolved model profile selects `query.safelist.model.<profile>`. In that scope, `named-only` refuses the block, `off` allows it through this check, and `dry-targets` refuses it except when previewing with `DRY` (including `ctx.dry`) or applying with `IF TARGETS <digest>` from a `DRY` of the same block ([90 §8.1] L2; [RULES/role-write-policy] WR-012). See [CFG §10.9] for the defaults. Example 02's CLI block has no session identity and is outside this check | E411 | 6 |
| a read-only view (§4.3 row 7) | E305 | 6 |
| an exhausted id space | `id_space_exhausted` | 7 |
| `tx.max-statements`, `tx.max-ops` | E501 (a deterministic cap, compared, [F17 §1.5] SP-2; its texts and `budget` object are [LQ/errors §5.4] and §5.7's, spec sync 2b) | 10 |
| `wmem`, the inline bound for an agent verb ([F17 §4.4] W1, W2, W4) | E501 (resource class, §16.4) | 10 |

**Result.** Family T (§3.3).

### 9.2 Data-level statements

A data-level statement is a JSON object with the member `op`. Its members, its LQ equivalent ([50 §3.10] item 6) and the ops
it produces ([F06 §7.2]):

| `op` | Members | LQ equivalent | Ops |
|---|---|---|---|
| `create` | `as` (a variable name, referable as `"$<name>"` by later statements), `kind`, `fields` (object: field → value, `title` and header fields included), `body` (text), `under` (a target), `position` (§9.5), `edges_out` (array of `{"kind":…, "dst":<target>}`), `edges_in` (array of `{"kind":…, "src":<target>}`) | `CREATE (<v>:<kind> {<f>: …})[ UNDER <p>]`, then, when `position` is given, `MOVE <v> UNDER <p> <position>` (grammar v1's `create_stmt` takes no position), then `CREATE` of each edge, then `SET <v>.body = …` | `Create` (+ `AddEdge`, `Move`) |
| `set` | `target`; `fields` (object: field → value; `null` removes the field; `status`, `resolution` and `done` allowed); `incr` (object: counter field → non-zero delta); `body` (text, or `null` to remove); `guard` (object with `if_rev`, `if_status`, `if_holder`) | without `guard`: `SET <t>.<f> = …[, …]`, `REMOVE <t>.<f>`, `SET <t>.<c> = <t>.<c> + …`; with `guard`: `MATCH (n {id: <t>}) WHERE <guards> EXPECT 1 SET n.<f> = …` exactly as [LQ/std §7.2] `tx.set` | `SetField`, `SetStatus`, `Incr`, `SetBody` |
| `patch` | `target`, `remove`, `add` (texts) | `PATCH <t>.body REMOVE … ADD …`; `remove` must occur exactly once in the current body, overlapping occurrences counted, and must not be empty, else E404 ([LQ/std §7.2]; spec sync 3) | `SetBody` |
| `link` | `src`, `kind`, `dst`, `pinned` (a commit, for kinds whose `props` is `pinned`) | `CREATE (<src>)-[:<T>[ {pinned: …}]]->(<dst>)` | `AddEdge`; for `supersedes` also the target's `SetStatus` (I6) |
| `unlink` | `src`, `kind`, `dst` | `MATCH (<src>)-[e:<T>]->(<dst>) EXPECT 1 DELETE e` | `RemoveEdge` |
| `move` | `target`, `under` (a target, or null to detach), `position` | `MOVE <t> UNDER <p> <position>`, or `SET <t>.parent = NULL` | `Move` |
| `reopen` | `target`, `reason` | `REOPEN <t> REASON …` | `SetStatus` plus `Incr` of `reopen_count` for each changed task (§9.1), or the question's `SetStatus` |
| `delete` | `target`, `policy` (`restrict`, `cascade`, `reparent`, `reassign`; default `restrict`), `replaced_by`, `release` (bool), `reason` | `DELETE <t>[ POLICY …][ REPLACED BY …][ RELEASE][ REASON …]` | `Delete` + the policy ops of [RULES/delete-policy-matrix] (`reassign`: EG-025, EG-026) |
| `resolve` | `key` (§5.3), `take` (`ours`, `theirs`, `base`), or `value`, or `repoint` (a target), or `drop: true` (a flagged edge on a work or plan branch, [F12 §6.5]) | `RESOLVE '<key>' TAKE …`; with `drop`, `RESOLVE '<key>' DROP` | `Resolve` (with `repoint`, also the `AddEdge`) |
| `call` | `proc` (`tx.claim`, `tx.complete`, `tx.heartbeat`, `tx.release`, `tx.reclaim`), `args` (object, the procedure's parameters by name) | `CALL tx.<proc>(<k>: …, …)` | as §10 |
| `define_query` | `text` (a `DEFINE QUERY …` statement in LQ text) | the text | `Schema` (mode weaken, class `query`) |
| `drop_query` | `name` | `DROP QUERY <name>` | `Schema` (mode weaken, class `query`) |

- **Targets** are `"#N"`, `"#u:<32 hex>"` or `"$<name>"` of an earlier `create` in the same block.
- **Kinds** are stored edge-kind names (`blocks`); the LQ equivalent writes their LQ names (`BLOCKS`). Field and kind names are
  [F08 §8.2]'s.
- **Values** are §5.2's JSON values, bound by the field's type ([50 §3.2]). The `if_status` guard compares the exact
  enum value, so `open` does not match `reopened`.
- **Reopen reason.** The invoking statement carries the reason ([F08] open point 16). The existing `statements` result
  and bound `stmt_hash` identify the intervention. A free-form block uses its supplied commit message. A named reopen
  uses its reason as the message only when the supplied message is empty (§9.7). The ordinary commit header records the
  actor, role and ref (§4.4). Each node with materialized changes gets its ordinary `rev` and `updated` values (§15.4).
- A statement the data level does not have (an `ASSERT`, a `MATCH … EXPECT` target set, `UNLESS EXISTS`) is written with `lq`
  or `ir`.

### 9.3 The LQ equivalent of a data-level block

The LQ equivalent of a data-level block is `TX { s1; s2; … }`, where each `si` is the equivalent of the i-th statement by §9.2,
written with these rules:
- every value is a parameter `$p<k>`, k = 1, 2, … in the order the values occur in the rendering, bound to the value; the
  parameter substitution of [LQ/canonical-ast §5.5] makes this the same C-AST as the same text with literals;
- a target is its node literal (`#12`, `#u:…`) or the variable of its `create`;
- `create`'s variable is its `as` name, or `v<i>` for the i-th unnamed `create`;
- a `create` with `under` and `position` renders two statements, `CREATE (…) UNDER <p>` and `MOVE <v> UNDER <p>
  <position>` (§9.2), which both count in `statements` and in `H` (spec sync 2b);
- a non-empty `message` is the block's `MESSAGE` option ([LQ/canonical-ast] C-2), bound like the statements' values,
  so it enters `H` (§7.3).

The equivalent defines `H` (§7.3, `stmt_hash`) and the texts of `statements` (§3.3). An implementation may build the
equivalent's C-AST directly; the text is needed only for `statements`.

### 9.4 `Apply`

A batch: the ingestion of one run's `result.v1` records ([90 §7.1]–[90 §7.2]) or a data-level op batch ([AR §7.1] `apply`),
committed as one `TX` block ([AR §6.4], [50 §4.2]).

| Argument | Type | Default | Meaning |
|---|---|---|---|
| `run` | text | none | the run name (`run:<id>` batches, [AR §6.4]); required with `results` |
| `results` | array of `result.v1` objects ([90 §7.2]) | `[]` | the workers' results |
| `stmts` | array of data-level statements | `[]` | an op batch; its record format on the CLI is M8's ([LQ/json-ir §9]) |
| `message` | string | `""` | the commit message |

**Branch.** `ctx.branch` when given, else the branch of the run's lane (`run` → `runs_in` → lane → `store_branch`), else the
resolved branch (CX-2) ([AR §6.4] D6; N13e: a run bound to a closed lane resolves to the branch the lane merged into).

**Expansion** (one block, in this order):
1. For each `results` entry in order: its `lease` must be a lease of the run (`LEASES.run` = the run's `#N`) on the batch branch;
   every other self-reported identity field is ignored ([90 §7.2]). `outcome` `done`, `failed` or `abandoned` becomes
   `CALL tx.complete(<task>, outcome: …, summary: …, evidence: …, lease: '<lease>')`, with the entry's lease presented for that
   call only (open point 16); `none` becomes `CALL tx.release('<lease>')` when the lease is live and not run-scoped (a live
   run-scoped lease is released by step 4; open point 42). `task`, `recorded` and `about` are the integers of [90 §7.2], read as `#N`.
2. Each carried finding and note becomes a `create` of a `finding` (`title`, `severity`, `failure_scenario`, `ABOUT` edges to
   `about`) or a `note` (`note_kind` = `kind`, `title`, `body` = `text`), deduplicated within the batch by the key
   `run:<run>/task:<n>/<kind>:<hex(BLAKE3-128(lp(title) ‖ lp(failure_scenario or text)))>` ([90 §7.2]); the first wins.
3. Then `stmts`.
4. Every run-scoped lease the batch names and that is still live is released (`Lease` event 2, reason 6 `apply`, [F05 §9.4]).

**Idempotency.** Without `ctx.key` the key is the explicit key `run:<run>` ([AR §6.4]: "keyed once per run"); `idem_payload` is
`H` of the expansion. **The commit.** One commit; `stmt_origin` `tx`, `stmt_sym` `apply` ([F06 §3.4]).

**Refusals.** A lease whose branch differs from the batch branch, or that belongs to another run: E407, exit 5, before any
write ([AR §6.4] D6). Any refusal of §9.1 for any statement refuses the whole batch.

**Result.** Family W; `branch` = the batch branch; `data` = `{"run":…,"entries":[{"task":<"#N" or null>,"lease":…,"outcome":…,
"completed":<bool>}…],"created":["#N"…],"released":["L-n"…],"recorded":["#N"…],"markers":[…],"affected":["#N"…]}`:
`completed` is true for an entry that step 1 turned into a `tx.complete`; `created` lists the nodes step 2 and `stmts`
created, ascending; `released` every lease the batch ended — by a completion (into `settled`), by step 1's release or by step 4
— ascending by lease id; `recorded` repeats the entries' `recorded` ids that exist on the batch branch; `markers` is §10.8's;
`affected` is the commit's.

**Reserved `result.v1` members** (M9–M10; [AR §11] #46; spec sync 3). The capture, harvest and curation pipeline of owner
decision #46 submits its subagents' output through this command, as `result.v1` entries ([90 §7.2]) read by an
`apply --from` adapter ([90 §7.3]). Three members are added to `result.v1`, additively ([90 §7.2]: in the strict
schema subset every member is required and an unused one is `[]` or `null`; `apply` reads an entry that lacks one as
if it held `[]` or `null`). Such an entry usually has `task` null, `outcome` `none` and the worker's run-scoped role
lease. The members expand after step 2 and before step 3, entry by entry: the entry's `proposals`, then its `curation`,
then its `harvest`.

| Member | Value | Expansion |
|---|---|---|
| `proposals` | array of `{"kind":"rule"\|"decision","title":<string>,"text":<string>,"applies_to":[<string>…],"about":[<integer>…],"criticality":<string or null>}` | per element, a `create` of the kind with `title`, the kind's text field (`text` of a rule, `what` of a decision), `applies_to` (a rule only; elements as [F08 §5.4.6]), `criticality` when not null and an `ABOUT` edge to each `about` id; deduplicated within the batch as step 2's notes are, by the key `run:<run>/task:<n or 0>/<kind>:<hex(BLAKE3-128(lp(title) ‖ lp(text)))>`. A batch is never owner-attested, so [RULES/status-machines] GR-019 creates each proposal `proposed`, and the commit's provenance group ([F06 §4.4.17]) carries the actor kind and model once M9–M10 fill it |
| `curation` | array of `{"action":<string>,"id":<integer>,"rev":<integer>,"by":<integer or null>,"applies_to":[<string>…] or null,"text":<string or null>,"reason":<string or null>}`, at most one action per `id` in an entry | per element, the named mutation of the table below on node `id`, guarded by `if_rev` = `rev` (the item's `rev` in the bundle, §14.6), so an item that changed after its bundle was built refuses the batch with E401 |
| `harvest` | `{"source":<string>,"path":<string>,"head":<32 hex>,"seen":<integer>,"start":<integer>,"end":<integer>}` or null | the row of §8.8 is updated as `HarvestMark` would update it, then the range [`start`, `end`) is added by a `Harvest` record in the batch's group; `start` ≥ `end` is `usage` (exit 2), an overlap with a live range or with another range of the batch `harvest_overlap`, a changed file `harvest_changed` (exit 6, §8.8) |

| `action` | Kinds | Named mutation ([LQ/std §7.2], §9.7) |
|---|---|---|
| `keep` | any | none: the item was reviewed and stays as it is |
| `accept` | rule, decision | `tx.set` with `status` = `active` (rule) or `accepted` (decision) and `if_status` = `proposed` |
| `reject` | rule, decision | a decision: `tx.set` with `status` = `rejected`; a rule: `tx.retract` with `reason` |
| `retract` | rule, note | `tx.retract` with `reason` |
| `archive` | rule, note | `tx.set` with `status` = `archived` |
| `supersede` | rule, decision, note | `tx.supersede` with `old` = `id`, `new` = `by` |
| `scope` | rule, note | `tx.set` with `applies_to` = `applies_to` |
| `abstract` | any | `tx.set` with `abstract` = `text` |
| `triaged` | note | `tx.set` with `labels` = the note's labels without `needs-triage` (§18) |

An action on a kind its row does not list, or with a member it needs left null, is `usage` (exit 2). Every statement is
checked by the role write policy under the entry's lease, and one refused action refuses the batch (E406); under
`knowledge.owner-authority = strict`, `accept` of an owner-authority record is the owner's alone
([RULES/role-write-policy] WR-015), so no batch confirms one. From M9–M10 the result's `data` gains, after `affected`,
`"proposed":["#N"…]` (the proposals created, ascending), `"curated":[{"id":"#N","action":<string>}…]` (in entry and
element order) and `"harvested":[{"source":<string>,"start":<int>,"end":<int>}…]`. **Engine and model from M9–M10**; no
M0 stream carries these members, and `moirai schema result-v1` prints them from then on.

### 9.5 Positions and the `order` field

`create … under` and `move` take `position`: `"first"`, `"last"`, `{"before":<target>}` or `{"after":<target>}`
([50 §3.10] `MOVE … [BEFORE y | AFTER y | FIRST | LAST]`).
- The node's `order` ([F08 §5.4.4]) is set when a position is given, and, without one, for a node of kind `doc` (as `last`).
  Otherwise `order` stays absent.
- The ordered siblings are the live children of the parent that have an `order`, sorted by (`order` bytewise, uid).
  `first`: `between(⊥, o₁)`; `last`: `between(oₙ, ⊤)`; `before y`: `between(order of y's predecessor or ⊥, order of y)`;
  `after y`: `between(order of y, order of y's successor or ⊤)`; with no ordered sibling, `between(⊥, ⊤)`. `between` is §17.2.
- `before` or `after` a node that is not a live child of the parent, or has no `order`: E404, exit 6.

### 9.6 Allocation order inside a command

DT-4 in detail. Within one command:
1. Commits take `seq`, `ref_seq` and `hlc` in the order the command appends them.
2. `#N`s: in the order the command's candidate creates nodes, which is statement order and, within a statement, the order of
   its LQ equivalent; the root node of R4 before the file nodes it is created with ([F08 §11.3]); a node that lands with a uid
   `UIDX` already knows reuses its `#N` (I1); nodes a merge, sync, cherry-pick, revert or import lands with uids new to the store
   take `#N`s in ascending uid order. An inline commit allocates these landing `#N`s under the writer byte ([AR §4.5] step 8;
   [F16] P-31), after the phase-1 validators ran over placeholder `#N`s; a bulk commit reserves them before it streams ([F16]
   P-84), and its file carries the final ids. Either way, every `#N` the reply reports — in a conflict or violation key, a
   validator's description, `conflicts` and `violations` (§11.7) — is rendered from that allocation, the `#N` the node lands
   with, never a placeholder such as `#4294967295` (W3D-SF-5). A preview or a dry merge
   (`ctx.dry`, `merge-check`) allocates nothing: for a uid new to the store it reports the `#N` that the same command would
   allocate at the same tip, so the k-th new uid in ascending uid order (k = 1, 2, …) reports `HEAD.next_id` + k − 1, and a
   later run reports the same `#N`s when no command allocated in between.
3. Random uids (§17.4): the ordinal i counts the command's random-derivation creates in the order of item 2.
4. Anchor handles `aN`: in the order the anchors are created (the order of the `--at` specs).
5. Leases: in the order of `Claim.ids` as given, one fencing token each.
6. Ref ids: in the order the refs are created.

### 9.7 `Mutation`

A named mutation of [LQ/std §7] by name: the semantic core of the CLI write verbs and of MCP `write` with `name` ([50 §4.2]).

| Argument | Type | Default | Meaning |
|---|---|---|---|
| `name` | string | required | `tx.add`, `tx.set`, `tx.link`, `tx.unlink`, `tx.move`, `tx.reopen`, `tx.supersede`, `tx.doc_patch`, `tx.rm`, `tx.resolve`, `tx.remember`, `tx.retract`, `tx.answer`; the procedures `tx.complete`, `tx.claim`, `tx.heartbeat`, `tx.release`, `tx.reclaim` (§10); the file mutations `tx.link_file`, `tx.unlink_file`, `tx.record_move`, `tx.links_fix`, `tx.links_sync` (§12) |
| `params` | object | `{}` | the parameters of [LQ/std §7.2]–§7.4 by name, values by §5 |
| `message` | string | `""` | the commit message |
| `move_lease` | ref | none | `--move-lease <ref>` for `tx.set` and `tx.complete` ([AR §5a.4]) |

- **Expansion.** [LQ/std §7.2]'s template, with the verb's flags as the block's options ([LQ/std §7.1]). Two expansions are
  this chapter's (open point 17): `tx.retract($id: node, $reason: text)` is `TX { SET <id>.status = 'retracted', <id>.reason =
  $reason }`; `tx.answer($q: node, $text: text, $by: text = 'owner')` is `TX { CREATE (a:note {title: $title, authority:
  $by}); SET a.body = $text; CREATE (a)-[:ANSWERS]->(<q>); SET <q>.answer = $text, <q>.status = 'answered' }`, `$title`
  being the first line of `$text` cut to 200 bytes at a scalar boundary, or `answer` when that line is empty
  ([RULES/status-machines] GD-003, GD-004).
- **The commit.** As §9.1; `stmt_origin` `verb` for `ctx.door` = `cli` and `named-mutation` for `mcp`, `stmt_sym` = the name
  ([F06 §3.4]). For `tx.reopen` with an empty `message`, use the supplied reason as the commit message (§9.2).
- **Bulk class.** `tx.rm` with `policy` = `cascade` through `ctx.door` = `cli` is a bulk-class verb (§9.10).
- **Result.** Family T. The CLI's `rm` without `--yes` sends `ctx.dry` = true ([LQ/std §7.2]: "without `--yes` the verb runs it
  with `DRY`").

### 9.8 `Schema`

Weakening schema changes ([AR §2.12], [F08 §8.1]): adding a project kind, a field (also on a core kind), an enumeration value
(also of a core enumeration) or an edge kind; and setting, changing or removing a policy-data row ([F08 §8.5.6],
[CFG §10.13]; spec sync 2b).

| Argument | Type | Default | Meaning |
|---|---|---|---|
| `items` | array of item objects | required | each `{"item":"kind"\|"field"\|"enum"\|"edge"\|"policy", …}` (the item classes 1–4 and 6 of [F08 §8.5]; a `policy` item is `{"item":"policy","name":<row>,"value":<string or null>}`, `null` or the row's default removing the row; `enum` is an enumeration value, the word of [F12 §6.6]'s `schema:enum:` key; the member is `item` because a field record has its own member `class`, the merge class; open point 43) followed by the members of [F08 §8.5] by name: symbols as their strings, enumeration bytes by name (`type` and `elem` by the type names of [F08 §5.1], `elem` null when 0), flag bytes as arrays of the names of their set bits, without a `has_*` bit (the presence of the member it announces says it), `KindSet`s and `covers` as §15.3 writes them; without the store-allocated members (`kind_id`, `edge_id`, an enumeration value's `value`, a field's `decl`, [F08 §8.3], §8.5.2). The members the text leaves open (spec sync 2b): `has_done` is a `kflags` bit like the others and is listed in `kflags` (it announces no member); `n_covers` and `n_reverse` are not written, their arrays giving them; `iflags` is not written (a weakening item is never retired; `Migrate` writes `"retire":true`); `root_variant` is `"none"` or `"root-key"`; an edge item carries no `uid_derivation`, a project edge kind's being `none` ([F08 §8.5.4]) |
| `message` | string | `""` | the commit message |

**Effect.** One commit with one `Schema` op of mode `weaken` per item ([F06 §7.6]); the store-local ids are allocated by
[F08 §8.3]. Named queries are defined through `Tx` (`define_query`, `drop_query`). **Refusals.** An item of classes 1–4 whose
key the view already holds (a change, which needs `Migrate`), or that changes or shadows a core item: E405 with the rule
`schema weakening`, exit 6; a name outside [F08 §8.2]'s grammar, a `policy` item that names no row of [CFG §10.13] or whose
value does not parse as the row's type: `bad_value`, exit 2; an item whose target the view lacks (spec sync 2b) — a field or
enumeration value of an unknown kind, an edge kind whose `src_kinds` or `dst_kinds` name an unknown kind: E105; an
enumeration value of a field the kind does not have: E101; an enumeration value of a field that is not an enumeration, or
a `default` that does not match the field's `type`: E103 — each exit 2, as §9.1's codes for the same names.

In fresh admission, after malformed-argument and duplicate-key checks, apply the existing-key restrictions, core
protections and ordinary item binding, target and type refusals in their existing order. Then check the project forest
qualifiers in [F08 §8.4.6] for each requested resulting active declaration. A symmetric project forest or one with a zero
bound is refused with `bad_value`, `case: shape`, exit 2 ([F19 §§10.2–10.3]). Use the existing envelope with no E405
item or statement coordinate. Existing item E405 coordinates still apply to their own refusals.

After the ordinary fresh context and writability checks, item and post-item schema-weakening checks, and commit-message
validation succeed, check the entire effective edited view for schema conformance ([F08 §8.6]). This check precedes a
successful dry reply or publication and applies whether `items` is empty or nonempty. The candidate includes untouched held
declarations and rows. Readable historical definitions and rows retain their held identity, and row eligibility and ordinary
row conformance follow [F08 §8.6].

A whole-view failure refuses the same candidate in dry and live execution. Use the Family W refusal envelope (§3.2) with
E405 `invariant`, exit 6, and the rule `schema conformance (I11)`. The message is
`Schema: schema conformance (I11) would be violated`, the sole detail line is `nothing was written`, and the code-specific
keys are `"statement":null` followed by `"written":false` ([LQ/errors §§5.5, 5.7]). The refusal publishes neither schema nor
data. An eligible exact keyed replay returns the held result under §7 without running the fresh checks.

**The commit.** `stmt_origin` `verb`, `stmt_sym` `schema`, no `stmt_hash`; the payload is §7.3's `payload(c)`
(open point 18). **Result.** Family W; `data` =
`{"items":[<key text>…]}`.

### 9.9 `Migrate`

Strengthening schema changes and the data migration they need ([AR §2.12], [F08 §8.1]).

| Argument | Type | Default | Meaning |
|---|---|---|---|
| `items` | array of item objects | required | edits or retirements of existing project declarations |
| `stmts` | array of data-level statements | `[]` | data changes made in the same commit (§9.2) |
| `message` | string | `""` | the commit message |

**Items.** Use §9.8's item names and member encoding for existing project kinds, fields, enumeration values and edge kinds
([F08 §8.1], §8.5). An edit carries `item`, the full item key and the changed members. Omission retains a member's value and
presence. A supplied value replaces it. An explicit `null` clears an independently optional member, such as `default`.
Treat `range_min` and `range_max` as one optional group ([F08 §8.5.2]): omit both to keep the range, supply both integers to
replace it, or supply both `null` to clear it. A single bound or a mixed integer/null pair is refused. `elem: null` keeps
its §9.8 meaning. The resulting declaration must satisfy schema validation. A retirement object carries only `item`, the
full existing item key and `retire: true`. It keeps the old declaration and its allocation identity and sets its retirement
flag. Other `retire` values and retirement objects with edit members are refused. Core protections and the separate query
and policy paths follow [F08 §8.1].

In canonical arguments and `payload(c)`, preserve omitted nested item members as absent and explicit nested nulls as
present. Command argument defaults, reference normalization and array order follow §§3.1, 5.6 and 7.3.

**Key selection.** An admitted explicit `ctx.key` takes precedence with either value of `ctx.no_dedupe`. With no explicit
key, use the default key unless `ctx.no_dedupe` is true (§§4.1, 7.1). `ctx.dry` keeps this selection. Unkeyed live and dry
execution binds time-qualified references with the ordinary live resolver. A keyed dry request with a comparable payload
and an eligible entry uses §7.4 rows 2–5, including replay or E408. A keyed dry miss with admissible arguments uses the
ordinary fresh dry path and reports the would-be diff on success. Dry writes no records.

**Type projection.** Establish the argument type before inspecting revision syntax (§§5.2, 9.1–9.2). Use the declared
kind for `create.fields` and the target kind for `set.fields`, including the kind of the relevant earlier `create` for a
`$name` target. An admitted `link.pinned` uses its position-defined commit-ref type. Check each scalar or set element in
the data statements whose ordinary binder invokes the commit-reference resolver. Text values and text-set elements keep
their decoded spelling as text.

In keyed Migrate, extend this commit-reference projection to a supplied non-null `resolve.value` when ordinary Resolve
key classification identifies a node field aspect and the applicable projection gives the field an active commit-ref
declaration for the node's kind. A key suffix alone cannot establish the aspect. Use the prospective edited schema and
ordered prefix bindings for fresh projection, or the applicable original entry and landed schemas and original-prefix
bindings for comparison. Use the same classification whether the conflict is present, absent at entry or would be
cleared by an earlier statement.

Projection runs no statements. Conflict presence and statement effects remain ordinary ordered execution checks. Apply the
first applicable refusal in projection order. A later projection refusal can precede a refusal that would arise from
an earlier statement during execution. Apply ordinary normalization refusals, including a binding
failure for a legal non-time selector, even if the conflict is absent or would be cleared. With admissible binding, a
fresh miss continues through ordinary admission and ordinary ordered execution, including `not_found` for a missing
conflict. Projected `resolve.value` arguments follow the same keyed selection, comparison and refusal order as other
projected commit references.

Text values, an unbound key and a field whose type cannot be established keep their ordinary paths. Status, hierarchy,
body, existence, observation, edge and counter aspects keep their ordinary binders. Side-taking, `repoint`, `drop` and
ordinary admitted null handling keep their existing paths. Flagged-edge, `SupersedeFork` and staging restrictions stay
at their ordinary stages. Ordinary Tx and other Resolve entry points keep their own binders.

For fresh projection use the prospective edited schema and ordered prefix bindings for new values. For a `null` removal
in `set.fields`, use the edited definition when active. The active entry definition can bind the removal when the migration
retired an ordinary stored field and thereby made the edited definition inactive. An absent entry remains absent. A new
non-null value requires an active edited definition. Projection establishes the argument structure and types needed for
normalization. Duplicate-item, strengthening, authorization, statement, conformance and effect checks remain at their
ordinary stages.

- With an explicit key, identify the otherwise eligible original candidate by that key. For comparison, use the original
  entry and landed schemas and the relevant original-prefix bindings for the submitted arguments. A supported historical
  type context governs even if a current field is absent or retyped, or the current branch can no longer admit the edits.
  Use fresh projection if there is no eligible candidate. An incomparable original projection ends comparison without
  trying fresh types.
- In default key mode, project prospectively before fresh admission and use admissible normalized input (§7.3) for the
  one ordinary key derivation and lookup. A refused projection supplies no canonical input or derived key and makes no lookup.
  If that lookup reaches an eligible entry, compare in that entry's original context as for an explicit candidate. The
  lookup is scoped to the ordinary branch-name key (§§7.2, 7.4). There is no search across other entries or second
  derivation to recover an entry the normal derivation did not reach.

**Comparison and refusal order.** Apply the ordinary envelope checks and caller resolution. Candidate lookup and forming
a comparison are distinct. A comparable payload for an eligible entry uses §7.4 rows 2–5 before the writing-context
refusals of §4.3 and before fresh admission, including in keyed dry mode. Ordinary retention, the default window and
orphan exclusion determine eligibility. The comparison rows determine the same-branch, absorbed-branch and mismatch
outcomes. On a miss, or when typing, parsing or the guard below prevents comparison, apply the §4.3 refusal rows first. If
those pass, return the applicable ordinary normalization refusal or the shape refusal below. An incomparable explicit
candidate yields neither replay nor E408. A miss with admissible arguments continues through ordinary fresh admission.

**Time selectors.** Use the complete decoded argument and the ordinary revision syntax ([F12 §§3.1–3.5],
[LQ/lexical §§7.3, 7.5–7.6]). Typing, complete syntax and structurally determined suffix applicability take priority for
the argument being checked. Invalid dates, trailing junk, counts outside the grammar and other malformed revisions retain
their ordinary parse or binder refusal. A reflog suffix after a commit or sequence literal, a time suffix after `~` or
`^`, and a second reflog suffix retain E301. For example, `main~1@2026-01-02` and `main@0@2026-01-02` retain E301.
Legal numeric-only selectors such as `main@0` keep their ordinary binding, normalization and refusals.

In a typed commit-reference argument of keyed Migrate, a complete ref-name or `HEAD` base whose first suffix is `@T`
and whose remaining suffixes, if any, are valid parent or ancestor suffixes requires a full commit ID in place of that
time selection. Apply this guard before checking live ref existence, attachment, wall cutoff, held moves or parent
availability. For example, `HEAD@2026-01-02^1` meets the guard, as does `HEAD@2026-01-02` when `HEAD` is detached, subject
to the writing-context refusal order above. Unkeyed binding of a detached `HEAD@T` retains ordinary E301.

For this guard, use the Family W error envelope (§3.2, [F19 §8.6]) and exit 2. The error has `code` and `name` both `bad_value`.
The `case` is `shape` ([F19 §§10.2–10.3]). Use the message `<field> expects <shape>; got <value>`, with the argument
coordinate as the field, `a full commit ID for a keyed time selection` as the shape, and ordinary F19 rendering of the
supplied argument as the value. Visit `stmts` positions in input order, typed members within a statement in bytewise name
order and set elements in input order. Report the first applicable refusal. A typing, syntax or structurally determinable
applicability refusal encountered first keeps its ordinary diagnostic. Coordinates include `stmts[2].pinned` and
`stmts[2].fields["evidence"][1]`, where `[1]` is the first supplied set element. Use `stmts[i].value` for the projected
Resolve value, for example `stmts[1].value expects a full commit ID for a keyed time selection; got HEAD@2026-01-02`.
All statement, item and element positions are 1-based. The coordinate appears only in `message`. Use the existing F19
common and code-specific keys.

For a supplied `items[].default` value in an already admitted ordinary path invoking the commit-reference resolver, apply
the same guard before `stmts`, visiting items and any set elements in input order. Use `items[i].default` or
`items[i].default[j]` with 1-based positions. A full-ID-only schema default path keeps its ordinary binding
([F08 §§5.1, 8.5.2]). The canonical-argument and validation rules above and in §§5.2, 5.5–5.6 and 7.3 still apply.

**Previously recorded entries.** Apply the same guard and refusal order after adoption, including retries of earlier entries.
The guard applies to a submitted time spelling under the reached entry's original type context, even if that spelling
originally landed and the entry is still in-window. A full-ID retry can replay when the entire canonical payload matches
and the ordinary §7.4 branch, window and orphan conditions hold. A default-key retry must first reach the entry through
the applicable branch-name key. Recovering the earlier spelling from the recorded pair is unnecessary. An eligible replay
returns the original `commit` and `rev_new` under §7.5 and reconstructs the original result lists as below. Replay skips
fresh admission and application and appends no records.

**Admission.** For a request proceeding to fresh admission, each canonical schema item key (§5.3,
[F08 §8.5]) may occur at most once in `items`. A repeated key is refused with `bad_value`, `case: shape`, exit 2
([F19 §§10.2–10.3]), before executing data statements or writing records. Malformed arguments, core-item protections,
existing-key restrictions and ordinary item binding, target and type refusals keep their existing order and precede the
forest qualifier check. After merging omitted and supplied members, check the project forest qualifiers of [F08 §8.4.6]
for every requested resulting active project declaration, including an equal declaration reasserted alongside a valid
edit to a different key. Use §9.8's shape refusal for an inadmissible pair or bound. A valid retirement object reaches
final conformance with its old declaration and allocation identity. Surviving eligible rows still follow that
declaration's rules under [F08 §8.6].

Only after these checks require at least one valid strengthening change in the net schema diff against the entry tip
before executing data statements. A valid `items` array that is empty or leaves the schema unchanged is refused with
`bad_value`, `case: shape`, exit 2 ([F19 §§10.2–10.3]), regardless of `stmts`. This refusal writes no records.
Projection, comparison and writing-context refusals follow the order above before fresh admission. An exact keyed replay
returns the original result under §7.5 before fresh admission.

An active legacy symmetric forest can be strengthened to `acyclic = none` and `max_depth = 0` with its symmetry and
`card` preserved. An active directed zero-bound forest can be strengthened to a positive bound with ordinary data edits
as needed. To retire an inadmissible active declaration with retained rows, first correct the declaration in a successful
migration, then retire it in a separate successful migration. An already-retired inadmissible declaration still in use has
no guaranteed ordinary repair. The ordinary active-definition and literal-target restrictions apply to attempted repairs.

**Data block.** Execute §9.2 statements in order on the candidate. Bind new values and new relationships against the edited
schema. For `unlink`, bind the stored kind name before matching rows, including when a match set is empty. Use the active
entry definition and its identity rules for eligible rows carried from the first parent, and the active edited definition
and its rules for rows inserted in the block. Match the current candidate and apply `EXPECT 1` to distinct matching rows.
If neither definition binds, use the ordinary binder refusal (§9.1). If the entry definition binds and an earlier `unlink`
removed the only matching row, a second consecutive `unlink` with valid targets fails `EXPECT 1` with E401. In
`set.fields`, a `null` removes an entry. Use the edited definition when active. The active entry definition can bind a
removal of an ordinary stored field retired by this migration. An absent entry remains absent; new non-null values require
an active edited definition. The ordinary target, authorization, guard and statement checks apply, including the
tombstone literal-target refusal on either endpoint.

Track first-parent row identity across the ordered statements. An authorized `unlink` under the active entry identity
removes the carried row. Removal alone passes the transition check below when it leaves zero carried rows of the kind.
An authorized `link` under the active edited definition is also allowed. Its surviving insertion is new even if it has
the same stored logical key and the final data-key diff is empty. The resulting candidate must still satisfy ordinary
conformance and the applicable forest graph checks.

**Effect.** Check I11 across the whole candidate, including untouched data, under the edited schema and [F08 §8.6]'s
retained-tombstone qualification after all ordered statements succeed. Apply this check also when `stmts` is omitted or
empty and include project forest kinds unrelated to the requested edits.

When an edit changes a symmetric project edge kind at entry to an active directed project forest of that kind, deferred
I11 requires zero surviving carried first-parent rows of the kind. The same rule applies to a legacy symmetric forest
and to entry from another symmetric mode. It applies even when the old UID order fits the edited direction. The
transition check is independent of graph eligibility and fails for every surviving carried row of the changing kind,
including a graph-ineligible survivor.

A successful write publishes one atomic commit (bulk class, §9.10) with `Schema` ops
of mode `strengthen` for the edits and the ordinary ops of `stmts`. This includes a schema-only change or one with
cancelling data changes. Dry execution and refusal leave the branch unchanged.

**Refusals.** Deferred I11 failure is E405, exit 6, with the rule `schema conformance (I11)` ([F19] open point 16),
`written: false` and at most ten diagnostic node IDs. For omitted or empty `stmts`, `statement` is `null`. For a nonempty
block, use the last statement's 1-based position. An E405 refusing an edit to a core item uses the offending 1-based position in `items`
([LQ/errors §§5.5, 5.7]). Actual statement refusals use their ordinary code-specific keys and coordinates. An earlier
statement refusal precludes deferred validation. A deferred failure publishes neither schema nor data.

| Forest failure in deferred I11 | Node IDs supplied |
|---|---|
| Multiple distinct parents | Every source child with multiple distinct parents of that kind |
| Cycle | Every node lying on a directed cycle of that kind, excluding nodes that merely lead into a cycle |
| Depth | Every child whose unique parent walk reaches a root in more than the bound. Cyclic and multiple-parent walks use their applicable witness rows. |
| Prohibited carried row | The stored source of each surviving carried first-parent row of the changing kind, independent of graph eligibility |
| Inadmissible declaration governing eligible rows | Every eligible surviving stored source governed by that declaration, including eligible tombstone IDs. Apply ordinary row checks independently. Forest orientation is undefined for the inadmissible declaration. |
| Inadmissible declaration without eligible rows | No ID. The active declaration still fails. An unused retired declaration passes this check. |

With no forest-related failure, use the ordinary deferred I11 path in full, including its precedence, witness selection,
order and limit. With a forest-related failure, collect all applicable forest witnesses. If ordinary deferred I11 also
contributes, obtain exactly the IDs the ordinary path would select for the same final candidate considering only ordinary
violations. A key can independently supply both ordinary and forest witnesses. Form the union of the selected ordinary
IDs and all forest witnesses, deduplicate by numeric `#N`, sort numerically and take the first ten. The combined cap
follows ordinary selection and complete forest witness determination. An empty union yields zero reported IDs. Keep the
existing diagnostic detail and JSON keys.

**The commit.** `stmt_origin` `verb`, `stmt_sym` `migrate`, no `stmt_hash` ([F06 §3.4]); payload `payload(c)`.

**Result.** Family W; `data` = `{"items":[<key text>…],"migrated":["#N"…]}`.

- `items` contains the distinct canonical keys of the requested project declarations changed in the net strengthening diff,
  in bytewise text order (§§5.3, 5.5).
- `migrated` contains the distinct IDs owning changes to canonical data keys in the net diff against the first parent
  (§5.7), in numeric order (§5.5). Evaluate each side in its own schema. Count the owner of a changed node data key, the
  child of a changed hierarchy key, and the canonical stored source of a changed edge key. Include implicit policy
  effects that change these keys. Schema keys, derived bookkeeping and mere statement participation contribute no IDs.
  For example, changing a default from 0 to 7 contributes no ID for a node whose entry was absent. An explicit stored 7
  must be removed by an admitted data statement, such as setting it to its new default ([F08 §6.2]); this removal
  contributes the owner. A stale redundant entry fails conformance.

A dry success uses the would-be diff. A keyed replay rebuilds both lists from the original commit and its first parent
under §7.5, even after the branch has advanced.

### 9.10 The bulk class

The commands whose commits may be bulk commits ([F17 §4.4] W1, [AR §4.3]): `Merge`, `MergeContinue`, `Sync`, `Revert`,
`CherryPick`, `Migrate`, `Mutation` `tx.rm` with `policy` = `cascade` through `ctx.door` = `cli`, `FileMv` of a directory,
`ImageImport` (open point 19). A bulk and an inline commit of one changeset are identical to every observer of this API
(class I): the reservation of a bulk commit ([F05 §9.27]) allocates the ids the inline commit would, in §9.6's order. Only a
bulk-class command that ends before its commit lands can leave a trace, its skipped ids (§6.7, §16.4; pass 1, P1-3). Every
other write command is an agent verb: above the inline bound it refuses with E501 (Rs, §16.4).

## 10. Coordination commands (group C)

The commands `Claim`, `Heartbeat`, `Release`, `Reclaim` and `Complete` are the procedures of [LQ/std §7.3]: each equals
`Mutation` with the procedure's name and the same arguments. Their result is family T; the procedure's rows are in `yields`.

### 10.1 `Claim` (`tx.claim`)

| Argument | Type | Default | Meaning |
|---|---|---|---|
| `ids` | array of nodes | none | task claims, by id |
| `next` | bool | false | claim the first ready task (`claim --next`) |
| `scope` | node | none | with `next`: a subtree |
| `role` | text | none | the role the lease grants; a role lease with `run` or `session` |
| `agent` | text | none | the holder of the new lease; default the caller's actor (CX-3) |
| `ttl` | duration or `"run"` | `lease.ttl-default` ([CFG]) | `"run"` makes the lease run-scoped |
| `start` | bool | false | also move an `open` or `reopened` task to `in_progress` |
| `run` | text | none | the run the lease is scoped to (`--run`) |
| `session` | bool | false | the orchestrator's session role lease (`--role orchestrator --session`) |

A `Claim` is a **task claim** — exactly one of `ids` and `next` = true, with `role` the role of the task leases and `run`
making them run-scoped to that run — or a **role-lease mint** — neither `ids` nor `next`, with `role` and exactly one of
`run` and `session`. Any other combination is `usage`, exit 2 (open point 41).

**Task claims.**
- Each task must be live on the claimer's branch (CX-2) and `ready` there with the claimer as the caller
  ([RULES/state-definition] PD-017, LF-003, LF-004): `unblocked`, no live lease of another holder, not excluded (I26′), and
  `defer_until` ≤ now (CK-7). The status clause of `unblocked` admits both `open` and `reopened`. The ordinary structural
  clauses still apply, including the container exclusion for a parent with live children. `gates` and `due` do not
  constrain `claim` ([AR §3.3] X5, [RULES/state-definition] PD-009 to PD-017).
- A task the same holder already holds a live lease on returns that lease and allocates nothing ("claiming again as the same
  holder is idempotent", [AR §6.2]).
- **Superseding** ([RULES/state-definition] LE-012; spec sync 2b). A task claim that grants a new lease on `#N` first ends, in
  its own group, every task lease on `#N` that has not ended and is not live (its anchor Dead, its deadline passed or its boot
  changed): one `Lease` record each, event 2, reason 4 ([F05 §9.4]), before the new lease's record. So `#N` never has two task
  leases that have not ended, and a Dead lease whose anchor lives again never gives the task a second live lease.
- `next` picks, among the ready tasks of the branch in `scope` that `fits_role(t, role)` ([LQ/std §4.1]), the one least by
  (`priority`, `#N`) (open point 11). No ready task: `ok`, no lease, `yields` rows empty, nothing recorded.
- The role of a task lease is `role`, else `developer` for a self-claim ([90 §4.3]); who may claim which is
  [RULES/role-write-policy] WM-001 to WM-003.

**Role leases.** `role` + `run`: a run-scoped role lease ([RULES/role-write-policy] WM-004). `role` = `orchestrator` +
`session`: the session role lease, bound to the minting thread where the harness names one (`LEASES.bound`), with the TTL
`lease.orchestrator-ttl` (its deadline decides liveness only where no slot anchors it or the slot table is unreadable,
[RULES/state-definition] LL-003 to LL-008), refused for a known subagent or a dispatched worker (WM-005).

**Each new lease** ([F05 §9.4] event 1, [F11 §6]):

| Field | Value |
|---|---|
| `lease_id` = `token` | `fence + 1`, allocated in `ids` order (§9.6) |
| `node`, `lkind` | the task and `task`; `#N` = 0 and `role` for a role lease |
| `role` | above |
| `holder` | `agent`, else the caller's actor |
| `anchor` | SL-1 (§6.3), for the caller's session |
| `expires`, `ttl_ms` | `after(now, ttl)` ([OS/clock §4.2]) and the TTL; `Stamp::NEVER` and 0 when run-scoped |
| `run` | the `#N` of the run named by `run` (§10.6); 0 = none |
| `branch` | the claimer's branch; for the session role lease it is recorded ([F05 §9.4] field 13 is always present) but fixes nothing (WR-005, §4.2 CX-2, §4.3 row 3) |
| `bound` | the session role lease: the minting thread's hash; else zero until CX-9 binds it |
| `root_session` | BLAKE3-128 of `codex:` + `ctx.meta.sessionId` for a Codex holder; else zero |
| `files_owned` | the task's `files_owned` globs ([70 S5]) |

**`start`.** The same command also commits the transition from `open` or `reopened` to `in_progress` on the branch
(door `claim-start`, [RULES/status-machines] DR-003), in the commit group with the `Lease` record.

**Records.** A lease group (`Lease` records, then `Idem`) without `start`; a commit group (the commit, its `Lease` records) with
it ([F05 §4.7]).

**Refusals.** A task that is not live or not ready: E404, exit 6, naming the failing clause (live, `unblocked`, leased by
`<holder>`, done or deleted on `<branch>`, excluded (I26′), deferred until) (open point 12); the minting and claiming
rows: E406, exit 6.

**Yields** (one row per lease, in allocation order; a lease the claim returned again counts in `ids` order):
`{"lease":"L-n","token":<int>,"branch":…,"expires":<deadline>,"task":<"#N" or null>,"role":…,"holder":…,
"anchor":"session"|"session-ttl"|"none","run":<name or null>,"reused":<bool>}` — [LQ/std §7.3]'s `lease`, `token`, `branch`,
`expires`, then this chapter's members; `reused` is true for a returned existing lease (the item field of §17.1).

### 10.2 `Heartbeat` (`tx.heartbeat`)

Argument `lease` (required). The lease must exist and not have ended; the caller need not present it. When the lease is
TTL-bound and due for renewal ([OS/clock §4.4]), a `Lazy` heartbeat record ([F05 §9.11], cause 1) moves `expires` to
`after(now, ttl)`; a lease whose deadline has passed and that has not ended (no one reclaimed it and no claim superseded it,
§10.1) is renewed by its holder with a durable `Lease` record of event 4 (I17′). A run-scoped lease has no deadline: nothing
is written. **Refusals.** An ended lease — a lease another claim of its task ended ([RULES/state-definition] LE-011, LE-012)
included — or one whose anchor is Dead: E407, exit 5. **Yields:** `{"lease":…,"expires":<deadline>,"renewed":<bool>}`.

### 10.3 `Release` (`tx.release`)

Argument `lease` (required), presented with its current token. One `Lease` record, event 2, reason 1 ([F05 §9.4]). The
`SubagentStop` hook releases through this command, so its release is reason 1 too; [F05 §9.4] assigns no record reason 8
(spec sync 2b). **Refusals.** An ended lease or a stale token: E407, exit 5. **Yields:** `{"lease":…}`.

### 10.4 `Reclaim` (`tx.reclaim`)

Arguments `older_than` (duration) or `run` (text), at most one; with neither, `older_than` is `lease.reclaim-older-than`
([CFG]; open point 37). It releases every task lease whose `claimed_hlc` is older than `older_than` (CK-6), whatever its
liveness, or every lease scoped to the run; one `Lease` record each, event 2, reason 3.
Rights: [RULES/role-write-policy] WM-008. **Yields:** one row per released lease, `{"lease":…,"task":<"#N" or null>}`, by lease
id.

### 10.5 `Complete` (`tx.complete`)

| Argument | Type | Default | Meaning |
|---|---|---|---|
| `id` | node | required | the leased task |
| `outcome` | `done`, `failed`, `abandoned` | required | [AR §6.2] |
| `summary` | text | `""` | the summary (`--summary -`) |
| `evidence` | array of text | `[]` | `commit:<sha>` or `#N` entries |
| `pack_digest` | text | none | the digest token its pack printed ([RULES/pack-classes] NR-001) |
| `move_lease` | ref | none | [AR §5a.4] |

`ctx.lease` must present the task's live lease with its current token (door `tx-complete`, [RULES/status-machines] DR-002).

**Effect** ([AR §6.2], [50 §4.2], [RULES/status-machines] CO-001 to CO-003 as confirmed here, open point 13):
1. The task's status becomes `done` on the lease's branch for every outcome, from `open`, `reopened` or `in_progress`.
   From `open` or `reopened` it takes the compound transition through `in_progress` in one commit. Its `resolution` becomes
   `completed` for `done`, `rework` for `failed` and `wontdo` for `abandoned`.
2. The lease is released into `settled`: a `Lease` record of event 2, reason 2, and the `settled` marker of MC-1, whose
   `outcome` byte ([F05 §9.5] field 11) records `done`, `failed` or `abandoned` and whose `holder` is the lease holder.
3. The commit message is `summary`; with evidence it is `summary`, an empty line, and `evidence: ` followed by the entries
   joined by `, ` (open point 14).
4. When the task's branch has a designated tree with links in the completed subtree, the link settle follows as a separate,
   CAS-guarded commit of the same command ([AR §6.2], [72 M11]; §12.6); at M0 over the simulated tree.
5. With `pack_digest`, the staleness notice of [RULES/pack-classes] NR-001 to NR-010 is computed; it never changes the write,
   its exit code or its payload (NR-009).

**Completion guards.** GD-001 and GD-002 ([RULES/status-machines]) apply to `Complete` and guarded `SET` into `done`.
GD-001 checks the exact set of live direct task children. Only `done` and `cancelled` count as finished, using the ordinary
provisional status of a conflicted child ([F12 §6.4]). GD-002 checks the incoming gating verdicts and flagged `gates` edges.
The `ready_to_close` rollup and saturated counts do not substitute for either guard. Under [F16] P-34, revalidate the
incoming live-child and gate memberships, including empty sets, and the member values and edge flags used by the guards.

**Refusals.** An unfinished child or a gating verdict is E404, exit 6, naming the child or verdict. A missing or inapplicable
lease or stale token is E407, exit 5. A malformed `pack_digest` is `usage`, exit 2 (NR-001).

**Yields:** `{"task":"#N","status":"done","ready":["#N"…],"outcome":…,"lease":…,"settle_commit":<commit or null>,
"changed_since_pack":<array or null>}` ([LQ/std §7.3]'s `task`, `status`, `ready`, then this chapter's members); `ready` is
the newly ready ids (§5.8); `changed_since_pack` holds
`{"id":"#N","change":"added"|"removed"|"changed","set":"K1"|"K1M"|"K2"|"K3"}` rows in NR-007's order, or null without a digest.
`commit` and `rev_new` of the result are the completing commit's. `ready` and `changed_since_pack` are not replayed: a
replay gives `[]` and null (§7.5).

### 10.6 Lease rules for every command that presents a lease

- **LP-1 (fencing).** The presented lease's current token is checked (I17′); a stale token is E407, exit 5.
- **LP-2 (renewal by use).** A write that presents a TTL lease due for renewal renews it: a `Lazy` heartbeat record of cause 2
  in the command's group ([AR §6.2], [90 §4.4]). A read never writes one (I-F5).
- **LP-3 (first write).** The first `set` under the presented task lease also moves the task from `open` or `reopened`
  to `in_progress` in the same commit ([RULES/status-machines] DR-004). Evaluate this rule against the candidate at that
  operation. The task must have an eligible source status, and the presented lease must still be live for that same task,
  pass LP-1 fencing, and authorize the `set` under the existing per-op policy. An earlier `Release` in the same `TX`
  ends that authority. A later `set` that depends on the ended lease follows the existing refusals. A later `set` with
  an independent session grant follows the ordinary per-op checks without the automatic transition from the ended lease.
- **LP-4 (`files_owned`).** A `set` of `files_owned` under the lease re-captures it: a `Lease` record of event 3, mask bit 0.
- **LP-5 (run names).** A run is named by the title of a live `run` node on the resolved branch; `run` arguments resolve by it
  (`not_found`, `what` = `run`, exit 3, when none; open point 15). `Claim` resolves `run` on the claimer's branch (CX-2);
  `Apply` resolves it on `ctx.branch` when given, else on the resolved branch (CX-2), and only then takes its batch branch
  from the run found (§9.4) (spec sync 2b).

### 10.7 `RunOpen`, `RunClose`

| Command | Arguments | Effect | Result `data` |
|---|---|---|---|
| `RunOpen` | `name` (text, required), `lane` (lane name), `harness`, `model`, `wf_id`, `bg_task_id`, `session_id`, `script_path`, `args_hash`, `journal_path`, `expected_artifacts` | one commit creating a `run` node: `title` = `name`, status `running`, the given fields ([F08 §9.3] `run`; `harness` and `model` per open point 15), `started` = now (CK-7), and a `runs_in` edge to the lane node of `lane`. A run node with this title already on the view: `name_taken`, exit 6 (open point 20). `stmt_origin` `verb`, `stmt_sym` `run open`, no `stmt_hash` | `{"run":"#N","name":…}` |
| `RunClose` | `name` (required), `outcome` (`green`, `red`, `stopped`, `died`) | one commit: status `outcome`, `ended` = now; I14's guard for `green`; then every lease scoped to the run is released (`Lease` event 2, reason 7) in the same group; `stmt_sym` `run close` | `{"run":"#N","status":…,"released":["L-n"…]}` |

Both are family W with `branch` = the resolved branch. Rights: [RULES/role-write-policy] WV-023 and its open point 27.

### 10.8 Markers in results

Every write result lists the `settled`, `deleted` and `cleared` entries its commits and ref moves wrote ([F13 §4.2] MC-1,
MC-5; [F05 §9.5] `mkind` 1 to 3) as
`{"kind":"settled"|"deleted"|"cleared","id":"#N","ref":<ref name>,"commit":<commit>,"outcome":<name or null>,"cause":"ops"|"undo"|"op-restore"|"branch-delete"|"fork"}`,
ordered by §5.5, where `ref` and `commit` name the marker's origin ([F11 §7]). Family T carries the listed entries in
`markers` ([LQ/envelope §7.7], which gives `kind`, `id`, `ref`; the other members are additive); family W in
`data.markers`. The holder-set and `nonlinear` entries (`mkind` 4 and 5) are cache bookkeeping and are not listed; the
runtime snapshot shows their effect (§15.7).

## 11. Version-control commands (group V)

Family W. Ref names, their validation (the ref-name rule of [80] X-F9, NFC on input) and revisions are [F12]'s. Every command
of this group that creates no commit writes an `Idem` record with an `IdemResult` (§17.1) when keyed. `stmt_origin` of the
commits of this group is `merge` for `Merge`, `MergeContinue` and `Sync`, and otherwise `verb` with `stmt_sym` = the verb as
[AR §7.1] spells it, its words joined by one space (`lane open`, `lane close`, `revert`, `cherry-pick`); none has a `stmt_hash`
([F06 §3.4]).

Unless a section says otherwise, the result's `branch` is the ref the command creates, moves, deletes, binds, checks out or
lands its commit on — `ref` of `WorktreeBind` and `Undo`, the checked-out ref of `Checkout` (null for a detached commit),
`into` of the merge family, `onto` of `Revert` and `CherryPick`, `main` for `LaneOpen` and `LaneClose` — and `rev` is that
ref's tip seq before the command, or, for a ref the command creates, its fork commit's seq. `OpRestore`, which moves several
refs, has `branch` and `rev` null.

### 11.1 `BranchCreate`

| Argument | Type | Default | Meaning |
|---|---|---|---|
| `name` | ref name | required | the new branch: `lane/<u>` or `plan/<u>` as written, any other name completed by [F12 §2.5] IN-3 (`lane/<name>`, or `plan/<name>` with `kind` = `plan`), after NFC normalisation (IN-1). Every rule and lookup uses the completed name: RN-1 to RN-8, the existing ref of RN-7 and RN-8, and the command's branch for idempotency (§7.4) (spec sync 2b) |
| `from` | revision | the resolved branch | a ref (its tip) or a commit |
| `kind` | `work` or `plan` | from the name: `plan` for `plan/…`, else `work` | must agree with the name ([AR §5a.1], IN-3) |

**Effect** ([AR §5a.3] "Fork", [AR §5d.1], [F11 §3]): a `RefUpdate` record (reason 1, create) with the new ref's absorbed
vector — the source ref's vector with `absorbed_new[source ref]` = the fork commit's `ref_seq` — and the `RefTable` entry, in one
ref group ([F05 §4.7]). The new ref's tip is the fork commit; its `ref_seq_next` starts at 1; its `ref_id` is `next_ref_id`. The
pin is engine-internal. No commit. **Refusals.** The rules RN-1 to RN-8 of [F12 §2.4], checked in that order, each exit 2 with
[F12]'s codes (its open point 16): RN-1 to RN-6 `bad_ref_name`, RN-7 (a live ref holds the name) `ref_exists`, RN-8
`ref_prefix`; a `from` that names nothing, or a ref without a commit: E301, exit 3 (open point 20). **Result.** `branch`
= the new ref, `rev` = the fork commit's seq; `data` = `{"ref":…,"ref_id":<int>,"kind":…,"fork":<commit>}`.

### 11.2 `BranchDelete`

Arguments `name` (required) and `force` (bool, `-D`). **Effect** ([AR §5a.9], [F13 §4.2] MC-5, [RULES/state-definition]
LE-008): a `RefUpdate` (reason 2) with the `RefTable` entry marked deleted; every task lease on the branch that has not ended,
whatever its liveness, released (`Lease` event 2, reason 5), while role leases, the session role lease among them, stay
(LE-008; spec sync 2b); the ref's pins released (engine-internal); the branch leaves the holder set of every marker it held
([RULES/state-definition] ME-005, for `-d` and `-D` alike): a marker another live work ref still holds stays active at its
origin, and one left with no holder is cleared (`Marker` records, cause 4), each `cleared` with a triage line.
**Refusals.** Without `force`, a branch whose tip `main` has not absorbed: `not_merged`, exit 6 (open point 20); `main`, a
staging ref (use `MergeAbort`), an `import/*` or an `orphans/*` ref ([F12 §2.6]): `usage`, exit 2; a name no live ref holds:
E301, exit 3. **Result.**
`data` = `{"ref":…,"ref_id":<int>,"dropped":{"commits":<int>,"completions":<int>,"deletions":<int>},"released":["L-n"…],
"markers":[…],"triage":[<text>…]}`: `dropped` counts the commits reachable from the branch and from no other live ref, and the
completions and deletions among them ([AR §5a.9]). `dropped` is not replayed: a replay gives `null` (§7.5), since
§17.1's items do not record it and the counts would have to be recomputed against the current refs (spec sync 2b).

### 11.3 `Checkout`

Arguments `target` (a revision, required) and `branch_new` (a ref name). **Key**: `ctx.client` or `MOIRAI_CLIENT` (kind
`client`); else, for `ctx.door` = `mcp`, the session key `session:<harness>:<id>`; else the directory `ctx.cwd` (kind
`directory`) ([AR §5a.4], [F11 §5.1]). **Effect**: a `ClientHead` record setting the key to the ref, or to a detached commit when
`target` is a commit; writing a directory key's row that changes its ref clears its designation ([F18 §3.5] last row). With
`branch_new`: `BranchCreate(branch_new, from: target)` and the checkout of the new ref, in one group. **Result.** `data` =
`{"key_kind":…,"key":<text>,"ref":<name or null>,"commit":<commit or null>,"designation_cleared":<bool>}`.

### 11.4 `WorktreeBind`, `WorktreeUnbind`

`WorktreeBind` takes `dir` (absolute path), `ref` and `replace` (bool); `WorktreeUnbind` takes `dir`. **Effect**: [F18 §3.5]'s
table and checks: a `ClientHead` record setting a `HEADS` row of kind `directory` ([F11 §5]) whose `BindingExt` is
`designated` when `dir` is a tree and carries the expected git ref and base from the tree's simulated git state (§6.6); with
`replace`, the displaced row is rewritten in the same group. **Refusals.** The I-F12 checks: `binding_conflict`, exit 5; a designation of a directory that is not a tree is not
refused: the result carries the warning `not_a_tree` ([F19 §10.4]). **Result.** `data` = `{"dir":…,"ref":…,"designated":<bool>,
"expected_ref":<text or null>,"base":<git id or null>,"replaced":[{"dir":…,"ref":…}…]}`; `WorktreeUnbind` `{"dir":…,
"removed":<bool>}`.

### 11.5 `LaneOpen`, `LaneClose`

`LaneOpen` takes `name` (required), `worktree` (absolute path, required), `git_branch` and `base` (a git commit prefix).
**Effect** — one group ([AR §4.5] "Flush grouping", [AR §7.6] step 3), in this order (spec sync 2b): first one commit on
`main` creating the `lane` node (below); then `BranchCreate(lane/<name>, from: main)`, which forks `lane/<name>` from that
commit (`data.fork`), so the lane holds its own lane node and `RunOpen` on the lane can add `runs_in`; then
`WorktreeBind(worktree, lane/<name>)` with the designation of [F18 §3.5] row `lane open`. The lane node: `title` = `name`, status `active`, `worktree_path` = the path value of `worktree` (root `abs`), `git_branch`,
`base_sha`, `store_branch` = `lane/<name>` ([F08 §9.3]). The idempotency pair is on that commit. **Refusals.** As
`BranchCreate` and `WorktreeBind`; `worktree` not a tree: exit 2 ([F18 §3.5]). **Result.** `branch` = `main`; `data` =
`{"lane":"#N","ref":"lane/<name>","ref_id":<int>,"fork":<commit>,"binding":<the WorktreeBind data>}`.

`LaneClose` takes `name` and `mode` (`close` or `freeze`). **Effect** ([AR §5a.9]): one commit on `main` setting the lane node's
status through the door `lane-close` ([RULES/status-machines], from every non-side lane state, `active` included, [AR §7.6]
step 8; spec sync 2b) — `merged` when `main` has absorbed the lane's tip, `abandoned` otherwise, `frozen` for `freeze`
([RULES/status-machines] open point 8) — and the removal of the lane's directory binding, in one group. **Result.** `branch` =
`main`; `data` = `{"lane":"#N","status":…,"unbound":<dir or null>}`.

### 11.6 `Tag`

Arguments `name` (the part after `tags/`, required), `commit` (default the resolved branch's tip), `message`, `pin` (bool).
**Effect** ([AR §5a.9]): a `RefUpdate` (reason 1) creating `tags/<name>` of kind `tag` at the commit, its `RefTable` entry with
the message, and with `pin` the pin (engine-internal) and the entry's `pinned` flag. `name` is completed by [F12 §2.5] IN-3
(`tags/` is prefixed unless present). **Refusals.** RN-1 to RN-8 as `BranchCreate` (`bad_ref_name`, `ref_exists`, `ref_prefix`,
exit 2); a `commit` that names nothing: E301, exit 3. **Result.** `branch` = the new tag, `rev` = its commit's seq; `data` =
`{"ref":"tags/<name>","commit":…,"pinned":<bool>}`.

### 11.7 `Merge`

| Argument | Type | Default | Meaning |
|---|---|---|---|
| `src` | ref | required | the source ref |
| `into` | ref | the resolved branch | the destination |
| `policy` | `delete-wins` or `resurrect` | per kind, `merge.policy.<kind>` ([CFG §10.13]; [RULES/merge-table] `auto-policy`) and the kind's existence policy ([F08 §9.1]) (review pass 2, S2-1) | `--policy` ([AR §5a.7]) |
| `strict` | bool | `merge.strict` ([CFG]) | conflicts stage too |
| `base` | commit | none | `--base` overrides the LCA |
| `message` | string | `""` | the merge commit's message |

**Effect** — [AR §5a.7] steps 0–8, with the recursive virtual base of [F12], the typed rules of [RULES/merge-table] and
[RULES/link-merge-rules], the validators in I37′ order ([F13 §5]), markers from the net ops (MC-1) and the absorbed vector of
step 7:
- **Up to date.** `src`'s tip is an ancestor-or-self of `into`'s tip: nothing is appended; `outcome` = `up-to-date`.
- **Sync first** (`into` = `main`, `src` a branch — `work` or `plan` — and `main`'s tip is not an ancestor of `src`'s
  tip): step 0's `sync` commit on `src`, then the merge commit on `main`, in one group; when the sync stages, the whole
  merge stages on `merge/<src>/from/main`. Step 0 runs with the merge's `policy` and `strict` over [F12 §4.3]'s base;
  `base` applies to the merge only, and a staged step-0 sync records no base ([F06 §4.4.16]). A tag, `import/*` or
  `orphans/*` `src` merges directly over [F12 §4.3]'s base; nothing is appended on it ([F12 §8.1]). When the sync
  stages, no merge is computed: the top-level `conflicts`, `violations` and `markers` are empty, `lca` is empty,
  `virtual_base` false, `staging_ref` names the sync's staging ref, and the staged conflicts and violations are reported
  once, in `sync.conflicts` and `sync.violations` (spec sync 2b).
- **Sync first with conflict values** (spec sync 2b; [AR §5d.3] case C7b, [RULES/delete-policy-matrix] XB-003, NX-055,
  NX-057): when step 0's sync lands (no structural violation, `strict` false) but leaves conflict values on `src`, the
  sync's group is appended on `src` alone and the merge is refused with `conflicted_src`, exit 6 (PR-003). The error
  envelope has no `data` ([F19 §8.6]): the `conflicted_src` error carries `sync` =
  `{"commit":…,"outcome":"landed","conflicts":[…],"violations":[]}` and `keys` ([F19 §10.3]). This is §2.3's one
  refusal that appends. The sync commit carries no idempotency pair and nothing is recorded for the merge's key (§7.4);
  a retry finds `src` conflicted and is refused by PR-003 before any sync.
- **Otherwise** one merge commit with two parents (`into`'s tip, `src`'s tip), always a new commit (open point 22), landing on
  `into` or, with a structural violation (or a conflict under `strict`), on `merge/<into>/from/<src>`.
- The merge commit carries the idempotency pair.

**Refusals.** A second merge of a pair whose staging ref is open: `staging_exists`, exit 6; a merge into `main` while `src` holds
unresolved conflicts: `conflicted_src`, exit 6; an unknown ref: E301, exit 3; `into` a tag, `import/*` or staging ref: E305,
exit 6. A staged outcome is exit 6 `staged` with the success keys (§2.3).

**Result.** `branch` = `into`; `data`:

| Member | Content |
|---|---|
| `src`, `into` | ref names |
| `outcome` | `landed`, `staged` or `up-to-date` |
| `sync` | null, or `{"commit":…,"outcome":"landed"\|"staged","conflicts":[…],"violations":[…]}` for step 0 |
| `lca` | the LCA commits, by generation then commit id |
| `virtual_base` | true when more than one LCA was merged into a virtual base |
| `conflicts` | `[{"key":<key text>,"class":<name>}…]` landed as conflict values ([F12] classes) |
| `violations` | `[{"key":<key text>,"class":<name>,"code":<int>,"description":<text>,"suggested":<text>}…]` ([F19 §12.6]) |
| `staging_ref` | the staging ref written, or null |
| `absorbed` | `into`'s (or the staging ref's) absorbed vector after the command: object ref name → `ref_seq` |
| `markers` | §10.8 |
| `affected` | the merge commit's `affected` ids |

These members are the items [60 §4.4] item 5 compares.

### 11.8 `MergeContinue`, `MergeAbort`

Both take `src` and `into` (default: the current branch's single open staging ref; with several, both are required: `usage`,
exit 2). `MergeContinue` re-runs [AR §5a.7] steps 5–8 against `into`'s current tip with the staged resolutions as an overlay; on
success it lands the merge commit on `into` and deletes the staging ref (a `RefUpdate`, reason 2) in one group; otherwise it
stages again. Its result is `Merge`'s, plus `stale_resolutions`: `[{"key":<key text>}…]`, one member per staged
resolution that did not apply ([F12 §9.4] step 2), `[]` when every one applied; each also raises the `stale_resolution`
warning of [F19 §10.4] (review pass 2, A2-6). The member is excluded from the comparison of §16.1 (§16.3). `MergeAbort`
deletes the staging ref (a `RefUpdate`, reason 2); `data` =
`{"staging_ref":…}`.

### 11.9 `Sync`

Arguments `lane` (default the resolved branch) and `check` (bool). `Sync` is `Merge(src: main, into: lane)` with a commit of kind
`sync` that stores the residue ([AR §5a.3]) and whose canonical changeset is the full state diff ([AR §4.6]). With `check`
nothing is appended (the verb's `--check`, used by hooks, [AR §5a.7] step 0). **Refusals.** As `Merge`; a sync of L while
`merge/<L>/from/main` is open: `staging_exists` (I41′); a sync of `main`: `usage`. `--refork` ([AR §5a.3]) is M3's (open point 26).
**Result.** `Merge`'s, `src` = `main`.

### 11.10 `Revert`, `CherryPick`

`Revert` takes `commit` (required), `onto` (default the resolved branch), `mainline` (1 only) and `message`; `CherryPick` takes
`commit`, `onto` and `message`. **Effect** ([AR §5a.5], I34′): the inverse of the commit's net ops (revert) or their three-way
application with base = its first parent (cherry-pick), through the validators; a commit of kind `revert` or `cherry-pick` whose
`origin` is the commit ([F06 §3.1]). A `NotFound` stages on `merge/<onto>/from/<commit>` ([F12] spells the ref); a `DATA`
mismatch lands a `FieldEdit` conflict value. **Refusals.** Reverting a `sync` commit, a merge without `mainline` 1, a commit with
a dependent set ([AR §5a.5]): `revert_refused`, exit 6, listing the dependents (open point 20); `mainline` other than 1:
`usage`. History commands never touch a tree ([40 §3.6]): reverting or cherry-picking a commit whose group carried an
`FsIntentDone` changes the graph only, and the result carries the warning `graph_only_revert`, which names `FileRevert`
(open point 38). **Result.**
`branch` = `onto`; `data` = `{"origin":<commit>,"onto":…,"outcome":"landed"|"staged","conflicts":[…],"violations":[…],
"staging_ref":…,"markers":[…],"affected":[…]}`.

### 11.11 `Undo`, `OpRestore`

`Undo` takes `ref` (default the resolved branch), `n` (default 1) and `expect` (a commit). **Effect** ([AR §5a.5]): a
`RefUpdate` (reason 3) moving the ref back to its value n moves ago, with its recomputed absorbed vector and `moves_back` = n;
the markers recomputed for every node whose hold differs between the old and the new tip (MC-5; [RULES/state-definition]
ME-006): the ref leaves the holder set of a hold it no longer has (`cleared` when no holder remains) and joins, or re-emits,
the marker of a hold it has again, each `settled`, `deleted` or `cleared` entry with a triage line. `expect`
absent means no check (open point 24). **Refusals.** `expect` differs from the tip: E402, exit 4; fewer than n moves: E301, exit
3; `R@n` is the zero value (the move that created the ref, or `main` before its first commit) or names a commit `gc` pruned:
E301, exit 3 ([F12 §3.5]; spec sync 2b). **Result.** `data` = `{"ref":…,"old":<commit>,"new":<commit or null>,"moved_back":<int>,"markers":[…],"triage":[<text>…]}`.

`OpRestore` takes `seq` (required). **Effect** ([AR §5a.5]): a ref move that no commit carries lies after the commit with the
greatest seq appended before it ([F05 §9.2]); `op restore s` restores every ref to its value just after commit s was
appended, replaying each ref's moves at or before s, so every move made since commit s — an earlier `op restore` among them
— is taken back, and `op restore <newest seq>` takes back every later ref move (spec sync 2b). One `RefUpdate` (reason 4,
`restore_seq`) per moved ref, the markers recomputed in both directions (MC-5); a ref created after `seq` is deleted, a ref
deleted after `seq` and still within its reflog window is restored (open point 23). A ref it deletes releases its task
leases as `branch -d` does ([RULES/state-definition] LE-008). **Refusals.** A target commit that `gc` pruned, or a `seq`
older than a moved ref's oldest held move: E301, exit 3; nothing moves (spec sync 2b). The **held** moves are
[F12 §3.5]'s, the moves whose records the store still holds: every move is held until a `Gc` run drops those older than
that run's reflog window ([F17 §11.2], §8.5), and a move younger than the window is always held; [AR §5a.2]'s 32 cached
moves are a cache and never bound them. The model and the engine apply the same rule, so the second refusal arises only
after a `Gc`.
**Result.** `data` = `{"seq":<int>,"moved":[{"ref":…,"old":<commit or null>,"new":<commit or null>}…],"markers":[…],
"triage":[…]}`.

## 12. File-link commands (group F; R4 at M0 visibility)

### 12.1 Visibility and common rules

- **At M0** the reference model implements this group as link intent over data: capture, registration, the intent protocol and
  exact-evidence resolution over the simulated trees and git histories of §6.5 and §6.6 ([60 §4.2] row "File links", WP-92).
  **The engine** implements the data of `FileAdd`, `LinkFile` and `UnlinkFile` at M2 (FL-3), `Check` at M4 and the rest at M6.
- **Tree.** The command's tree is CX-5's; its eligibility, the writer-tree predicate and freshness are [40 §5.1], [F18 §3.6] and
  [40 §5.3]. Roots: `project` is the tree's root, a named root comes from the user-scope `roots.<name>` ([CFG]), `abs` is a
  machine-local absolute path ([F08 §5.4.1]).
- **Path arguments** are texts resolved by [40 §3.8] and P1–P12 ([OS/path]); refusals `bad_path`, `nonportable_name`,
  `ambiguous_path` (exit 2).
- **Commits** of this group carry `relink` values of [F18 §5] and `path_moves` entries with CK-5's `hlc`.
- **Runtime rows** (`FILEOBS`, `PENDING`, `TREES` epochs, `FSINTENT`) are written as [F05 §9.15]–§9.26 state; they are never in
  `state(ref)` (I-F4), and of them only `FSINTENT` is in the runtime snapshot (§15.7).
- **Comparison** of tree-derived answers is subset consistency (§16.5).
- **Results.** `branch` is the caller's resolved branch (CX-2), on which the command's commits land, and `rev` its tip seq
  before the command. Path values in results are §5.2's `"<root name>:<path text>"`.

### 12.2 `FileAdd`

Arguments `paths` (array, required), `kind` (a file kind of `artifact_kind`), `root`. **Effect** ([40 §3.3], [F08 §11.2]): each
path is registered in the tree — an existing live file node is reported, not duplicated; a new one is created with its derived
uid, `oid` over its bytes ([F20 §2.3]) and, on the root's first file, the root node — in one commit; `stmt_origin` `file-verb`,
`stmt_sym` `add`. **Refusals.** A path not in the tree: `not_found` (`path`), exit 3. **Result.** `data` =
`{"files":[{"path":<path>,"id":"#N","created":<bool>}…]}`.

### 12.3 `LinkFile` (`tx.link_file`), `UnlinkFile` (`tx.unlink_file`)

`LinkFile` takes `node` (required), `specs` (array of anchor specs, required), `watch`, `planned`, `quote`, `end`. **Effect**
([40 §3.2], [40 §2.7], [F20 §6.1]): capture of each spec, then one commit with the file nodes (created or reused), the root node
on the root's first link, and the `at` edge with one anchor per spec (`AddEdge`, with `aN` allocated in spec order). A planned
link records the planning tree's HEAD in `observed_git`. `UnlinkFile` takes `node` and exactly one of `anchor` (`aN`) or `path`:
one commit removing that anchor, or every anchor into the file at the path, and the edge with its last anchor ([40 §3.2]).
**Refusals.** `anchor_spec`, `ambiguous_path`, `bad_path` (exit 2); `not_found` (`anchor`) for an `aN` the node does not
hold, and `not_found` (`edge`, `value` `<id> at <path>`) for a `path` to whose file the node has no `at` edge, a path that
names no file node included, exit 3 (the orchestrator's ruling R-74 of 2026-10-15). **Yields:** one row per anchor:
`{"file":"#N","path":<path>,"anchor":"a<n>","kind":<anchor kind>,"created":<bool>}` (`created` false for a de-duplicated capture,
[F08 §11.4]).

### 12.4 `FileMv`, `FileRm`, `FileRevert`: the intent protocol

`FileMv` takes `srcs` (array), `dst`, `git` (bool) and `retry_ms`; `FileRm` takes `paths`, `reason`, `replaced_by` (a path or
node), `trash`, `recursive` and `yes`; `FileRevert` takes `commit`, a commit whose group carried an `FsIntentDone` (else
`not_found`, `what` = `intent`, exit 3). `FileRevert` runs the inverse file-system operations of that intent through the same
protocol ([40 §3.6]): each moved item back from its destination to its source, each item a `trash` removal moved into the trash
back to its path; an item removed without `trash` has no bytes to restore and ends as `missing` (open point 38). The protocol is
[40 §3.4]–§3.6 at the logical level:

1. **Plan.** The tree must be the writer tree of the caller's branch (`not_writer_tree`, exit 5); sources exist; the destination
   does not; one volume (`cross_volume`, exit 7); an alias source is accepted only when the tree is fresh for the node
   (`not_fresh`, exit 6, [F19 §10.2]); both parent directories can be flushed: the plan calls `sync_dir` on the source and
   destination parents before the `FsIntent` group, and `Unsupported` or `AccessDenied` refuses with `no_dir_flush`, exit 7,
   before anything changes ([OS/project §6.2]; pass 1, P1-16; in the simulated tree, the `caps` of §6.5 say whether a directory
   flush is supported); affected nodes by path and aliases; affected globs by literal prefix. `FileRm` without `yes` stops
   here and returns the impact as a dry run (exit 0).
2. **Intent.** An `FsIntent` record in its own group; the command's intent slot (SL-3).
3. **File system.** The rename or deletion in the simulated tree (§6.5); `trash` moves into `trash/<intent>/<i>` ([F02 §5.4]).
   A failure after the intent writes `FsIntentAborted` (the outcome `refused`, §2.3).
4. **Commit.** One commit: `FileMv` sets each affected node's observation (`relink` `explicit/intent`, the old path added to
   `aliases`, `observed_git` = the tree's HEAD, `observed_blob` empty), adds for a directory the `explicit` `path_moves` entry,
   and rewrites globs; `FileRm` sets status `removed` with `reason` and `replaced_by` and re-points anchors ([40 §3.5] step 3);
   `FsIntentDone` is in the same group. Each node is guarded on its `rev_seq`. `stmt_origin` `file-verb`, `stmt_sym` `mv`,
   `rm`, or `revert` (open point 27).
5. **Several items.** Items that fail are reported and the rest commit; the command exits 8 ([40 §3.4], [F19 §7.1]).
6. **Crash.** With `EnvCrash` `in-next`, recovery follows [40 §3.4]'s table (roll forward after the re-barrier, abort,
   `ambiguous`, `missing`); the model decides it from the simulated tree.

**Result.** `data` = `{"intent":"i-<n>","items":[{"src":<path>,"dst":<path or null>,"outcome":"done"|"busy"|"exists"|"missing"
|"failed"}…],"repointed":["#N"…],"path_move":<pathmove or null>,"globs":[{"id":"#N","field":…,"from":…,"to":…}…],
"impact":<object or null>}`; `impact` only for a `FileRm` dry run (the lists of [40 §3.5] step 1).

### 12.5 `FileRelink` (`tx.record_move`), `LinksFix` (`tx.links_fix`)

`FileRelink` takes `from` and `to`: `to` must exist in the tree; one commit re-pointing the file node, provenance `owner/manual`
or `agent/manual` by the caller's role ([40 §3.6], [F18 §5]). `LinksFix` takes `target` (a node or `aN`) and `action` (`accept`,
`to`, `confirm`, `accept-replacement`, `drop`, `same-as`, `split`, `repin`, `pin`, `restore`, `prefix`) with `expect`, `to`,
`at`, `same_as`, `reason`, `replaced_by`, `from` as the action needs ([40 §3.7]). **Refusals.** `repin_needs_at`,
`confirm_refused`, `path_claimed` (exit 6); `accept` whose re-evaluated top proposal differs from `expect`: E404, exit 6.
**Yields:** `{"target":…,"action":…,"relink":<text or null>,"commit":<commit or null>}`.

### 12.6 `LinksSync` (`tx.links_sync`)

Arguments `scope`, `budget_ms`, `since`, `deep`, `all`, `force`. A settle point ([40 §3.7], [AR §5e.3], [F18 §2.6] I-F6): resolve
the scope against the tree, then one commit with every exact re-bind the write rule allows (writer tree, freshness, the quiescence
re-check — which a simulated tree, constant within a command, always passes — and the `rev_seq` guard), plus lazy `TreeReg` epoch
and `FileObs` rows; in a reader tree only `Pending` rows. **Yields:** `{"rebound":[{"file":"#N","from":<path>,"to":<path>,
"evidence":<token>}…],"pending":<int>,"states":{<state>:<count>…},"commit":<commit or null>}`.

### 12.7 `Check`

Argument `id` (required). Ancestry of the node's pinned git commit (`measured_on`, `observed_git_sha`) against the tip of the
bound worktree's git history (§6.6) ([AR §2.14] CM7); appends lazy `GitFacts` ancestry facts only ([F05 §9.25]) and never a
commit. **Result.** `data` = `{"node":"#N","commit":<git id or null>,"tip":<git id or null>,"verdict":"ancestor"|
"not-ancestor"|"unknown"}`.

## 13. Image commands (group I; M5)

The engine implements the Git image commands at M5 ([AR §5b.6]). Family W with `branch` and `rev` null (both act on
a set of refs), bulk class for `ImageImport`.

| Command | Arguments | Effect | Result `data` |
|---|---|---|---|
| `ImageExport` | `dest`, `refs` (glob list), `granularity` (`checkpoint`, `commit`), `object_format` (`sha1`, `sha256`), `create`, `if_older` (duration), `force` | [AR §5b.6] export; `GitMap` records; no commit. Quiet mode refuses without `force` | `{"dest":…,"refs":[{"ref":…,"git_commits":<int>,"head":<git id>}…],"cursor_seq":<int>}` |
| `ImageImport` | `from`, `refs`, `force` | [AR §5b.6] import: native commits verified, foreign commits recomputed by the typed rules, violations staged on `import/<ref>`; several refs → `partial` (exit 8) when some fail | `{"refs":[{"ref":…,"imported":<int>,"native":<int>,"foreign":<int>,"outcome":"applied"\|"staged","staging_ref":<name or null>}…]}` |

### 13.1 Typed native history admission in the reference Store (M0)

The reference Store has a permanent typed operation that admits one already decoded native commit at a time. The
domain is clean, moirai-origin `ordinary`, `merge`, `sync`, `revert` and `cherry-pick` commits with matching stated and
actual parent ids, including a clean re-import of such a history. The caller supplies the claimed id, the canonical
header, the decoded state and the typed context needed for validation and replay. The caller resolves the destination
landing refs, expected old tips, parent-before-child order and selected destination tip bindings before applying the
history. Existing ref creation (§11.1) may be interleaved as its fork commits become held.

For a new commit with parents, the chosen landing ref must have the candidate's actual first parent as its tip when it
lands. A new parentless ordinary commit lands as the root on `main` while it has no tip (§8.1). The expected tip is the
precondition for the implied commit ref move ([F06 §§4.3–4.4.2], [F16] P-69). The ordered parents come from the decoded
history. An informational source landing is carried as provenance ([F06 §4.4.12]). Selected tips are established by
successful commit landings, already-matching bindings or existing ref creation. Admission appends no independent move of
an existing ref to an already-held tip.

Resolve the actual parents to held records. Verify the claimed identity under [F07 §12.2] by reconstructing the
canonical form from the decoded header and the full diff from the first parent's state (empty at the root). Validate
the typed state under [AR §5b.6] step 4 before admission. A verified held id resolves to the existing commit and
preserves its landing and observations. It appends no commit or effects of a new commit ([F14 §10.9]). A candidate that
fails verification or validation, or a new candidate whose landing precondition fails, publishes nothing through this
operation. Group I specifies Git image selection, demotion, staging and partial outcomes.

A newly admitted commit preserves its canonical identity, ordered topology and state with destination-local
allocation, absorption, marker and feed effects under [F06], [F11], [F13] and [AR §5d.1]. Reuse existing uid bindings
and retain creator provenance ([F06 §7.4]). For a sync, the supplied context must identify its historical window
through the actual second parent. The full first-parent diff is item 10 and the replay is the window followed by the
residue ([F07 §10.5]). A revert or cherry-pick carries its full canonical origin id whether or not that origin is held
([F07 §3.9]).

Observe the result through ordinary `State`, `Runtime` and `History` (§§14–15). Keep the canonical `hlc`, draw
`append_hlc` from the destination sequence and account for the admitted `hlc` in later local commits under CK-4
(§6.2). The native record has `verified = 1`, `stmt_origin = import` without `stmt_sym` or `stmt_hash`, `actor_src = none`
and `idem = false` ([F06 §§3.4–3.5, 4.4.7–12]). Canonical actor, role and session come from the input. A carried
idempotency hint creates no local IDEM result. For merge and sync, `sync_base` identifies the actual second parent.

## 14. Observations (group O)

Observations append nothing ([40] I-F5) and are never keyed.

### 14.1 `Query`

Every read verb ([AR §7.7.2], [LQ/std §3]). Arguments: `name` and `params` (a named query), or `lq` or `ir` with `params`; `use`
(`--at`); `limit`; `cursor`; `mode` (`run`, `check`, `explain`, `profile`); `budget` (object); `ids` (bool); `bundle` (bool,
default false; with `name` only; reserved for M9–M10: the curation bundle of §14.6). **Semantics**: [50 §3]
and [LQ/std]; the view is `use`, else the resolved branch (CX-2, [50 §3.9]); tree-derived built-ins use CX-5's tree. **Result.**
Family R ([LQ/envelope §7]); refusals are LQ codes ([LQ/errors]); a budget cut is exit 10 with the rows before it.
**Appends.** A `Query` appends nothing, `pack` included ([40] I-F5). The C8 pack cursor ([AR §7.4]; [F05 §9.11] `feed` 2)
is appended by the layer that delivers the pack, the `SubagentStart` hook or the MCP server ([AR §5d.1]), never by the
verb (OQ-F-3, decided 2026-09-28 (b); open point 48).

### 14.2 `State`

Arguments `ref` (default the resolved branch) or `at` (a revision), and `parts` (array of `content`, `local`, `derived`; default
all). **Result.** Family X; `branch`, `rev` the view's; `data` = the snapshot of §15.2.

### 14.3 `Runtime`

No arguments. **Result.** Family X with `branch` and `rev` null (the runtime state is store-wide); `data` = the runtime
snapshot of §15.7.

### 14.4 `History`

Arguments `ref` (default: every ref) and `since_seq` (default 0). **Result.** Family X; `data` = §15.8's history snapshot of the
commits with seq above `since_seq` that are reachable from the ref (from any ref, reflog or pin without `ref`), and of the ref
moves.

### 14.5 `brief` and `pack`: proposed records (spec sync 3)

`brief` and `pack` are `Query` of their class queries ([LQ/std §5], [LQ/std §6]) rendered by the pack machine
([RULES/pack-classes]). Owner decision OQ-A-8 (c) makes the review queue visible ([AR §11]):
- **Packs** show a rule or decision in status `proposed` where its authoritative counterpart would appear (C2, C3 as a
  proposed owner ruling, C7, the hook packs' critical rules), marked `~proposed`, after the authoritative entries of its
  class, never protected and never counted as authoritative ([RULES/pack-classes] PT-033, PM-026 to PM-029, RN-018,
  HP-007; [F19 §4.7]).
- **The brief** gains the "proposed / needs review" line ([RULES/pack-classes] BR-012): the number of rules and decisions
  in status `proposed` in the brief's scope, the ids of the newest five, and the command that lists them all,
  `moirai q proposed` (with `scope=<N>` under `--scope`), which is `Query` of `std.proposed` ([LQ/std §4.24]). Example:
  `needs review: 7 proposed | newest #231 #229 #228 #212 #205 | list: moirai q proposed` ([F19 §4.7]). No line prints
  when the number is 0; the line is never dropped.

A record leaves the queue by a status write through the doors of [RULES/status-machines] (to `active` or `accepted`,
`rejected`, `retracted`, `archived`, `superseded`), under the role write policy and, for an owner-authority record while
`knowledge.owner-authority` is `strict`, only by the owner's own write ([RULES/role-write-policy] WR-015).

### 14.6 Curation bundles (reserved: M9–M10; [AR §11] #46; spec sync 3)

A curation task is the unit of work the curation pipeline of owner decision #46 gives one subagent: an **input bundle**
that moirai builds, an **answer** in `result.v1`'s `curation` member (§9.4), and its **submission** through
`apply --from` (§9.4). The bundle is `Query` with `name` = a work-list query and `bundle` = true; the CLI verb is
`moirai curate <name> [k=v …] [--limit N]`, whose stdout is the bundle as one JSON object. The queries that take a bundle
are `std.proposed` and the reserved work lists of [LQ/std §4.25] except `unharvested`, which is the harvest planner's list
(§8.8); any other `name` is `usage` (exit 2). A bundle is a pure read, deterministic for a view, its arguments and, for
link states, the tree. `data` is:

```
{"v":1,"query":"std.<name>","params":{<name>:<value>…},"branch":<ref>,"rev":<int>,"more":<bool>,
 "answer":{"schema":"result.v1","member":"curation","actions":[<action>…]},
 "items":[{"id":"#N","kind":<string>,"status":<string>,"rev":<int>,"authority":<string>,"criticality":<string>,
           "title":<string>,"abstract":<string or null>,"text":<string or null>,"applies_to":[<string>…],
           "labels":[<string>…],"links":[{"anchor":"aN","path":<string>,"state":<string>}…],
           "similar":[{"id":"#N","score":<float>}…],"row":{<column>:<value>…}}…]}
```

- `items` are the nodes of the query's first column, in its order, at most `limit` (default 10); `more` is true when the
  query had more rows. `rev` is the node's `rev` (the `if_rev` its action must carry, §9.4).
- `text` is the kind's text field (`text` of a rule, `what` of a decision, `failure_scenario` of a finding), else null.
  Bodies are not carried; a curator that needs one reads it with `moirai show <id> --full`.
- `links` are the node's `AT` anchors with their link states ([F18 §4.4]; `unverified` with no tree); `similar` holds at
  most three rows of `similar(id)` ([LQ/std §2.16]); `row` the query's other columns by name.
- `answer.actions` lists the actions of §9.4 that fit the query: `proposed`: `accept`, `reject`, `supersede`, `scope`,
  `abstract`, `keep`; `similar`: `supersede`, `retract`, `archive`, `keep`; `stale_link_rules`: `retract`, `archive`,
  `scope`, `keep` (a link is repaired by the file-link verbs, not by curation); `rules_unscoped`: `scope`, `keep`;
  `triage_notes`: `triaged`, `retract`, `archive`, `keep`; `long_bodies`: `abstract`, `keep`.

The curator's answer is one `result.v1` object with `task` null, `outcome` `none`, its run-scoped role lease and one
`curation` element per item it decided; an item it leaves out stays in the work list for the next bundle. The dispatcher
submits every curator's answer of a run in one `apply --from <adapter> --run <run>` batch (§9.4). **Engine from
M9–M10**; the model renders no bundle.

## 15. `state(ref)` and the snapshots

### 15.1 Definition

For a view V — a ref's tip, or a commit c named by `State.at` — `state(V)` is the logical state `state_at(c)` of [60 §4.2]
projected into three parts:

| Part | Content | Equal across stores holding c | Compared by |
|---|---|---|---|
| `content` | the portable versioned state: what canonical item 10 can express ([AR §4.6]), keyed by uid and by name | yes, in both anchor-text modes (I28′, I38′, I39′) | GT2, and GT8's state-identical gate through `content_digest` ([60 §3.6]) |
| `local` | store-local values that are deterministic in one stream: `#N`, `CREATOR`, the `rev`, `created` and `updated` seqs, anchor handles and anchor texts | no | GT2 |
| `derived` | the predicates of `P_F15` ([F13 §6.2]) at V | yes | GT2; `Verify` |

Tip-only runtime data — leases, markers, `ready`, `claimed`, `*_elsewhere` — is not state; the runtime snapshot (§15.7) holds it.
Tree-derived states are never in a snapshot.

### 15.2 The snapshot

`data` of `State` is one object:

| # | Member | Content | Hashed |
|---|---|---|---|
| 1 | `state` | `1`, the snapshot version | no |
| 2 | `ref` | the view's ref name, or null for a commit view | no |
| 3 | `commit` | the view's commit, or null for a ref with no commit | no |
| 4 | `content` | §15.3 | yes |
| 5 | `local` | §15.4 | yes |
| 6 | `derived` | §15.5 | yes |
| 7 | `digests` | `{"content":<64 hex>,"state":<64 hex>}` (§15.6) | no |

A part not requested by `State.parts` is null; `digests` are computed over the parts regardless.

### 15.3 `content`

`{"schema_version":1,"schema":[<item>…],"nodes":[<node>…],"schema_conflicts":[<conflict>…]}`

- **`schema`**: every schema item on V ([F08 §8.1]; the core schema is implied by `schema_version`), sorted by class (`kind`,
  `field`, `enum`, `edge`, `query`, `policy`: [F08 §8.5]'s class order) and then by key text (§5.3). An item object is `{"item":…,"key":<key text>, …}` followed
  by the members of [F08 §8.5] by name in that table's order, written as §9.8 writes them, with: symbol ids as their strings; `KindSet`s as
  `{"any":<bool>,"kinds":[<kind name>…]}`; `covers` as value names; the store-local members (`kind_id`, `edge_id`, an enumeration
  value's `value`, `ast_hash`) omitted; `retired` as a bool.
- **`nodes`**: every node that exists on V, live or tombstone, sorted by uid. A node object, members in this order:

| Member | Content |
|---|---|
| `uid` | `"#u:…"` |
| `kind` | the kind name ([F08 §9.1], or a project kind's name) |
| `existence` | `"live"` or `"deleted"` |
| `tombstone` | only when deleted: `{"reason":<text>,"replaced_by":<uid or null>}` ([F08 §3.5]) |
| `status`, `resolution` | names |
| `priority` | integer 0–4 |
| `criticality`, `confidence`, `authority` | names |
| `flags` | the set source-truth flags among `pinned`, `archived`, `frozen`, sorted ([F08 §3.2]) |
| `title` | the stored title, or null (a live artifact, [F08 §7.1]) |
| `parent` | the parent's uid, or null |
| `order` | the `order` text, or null |
| `fields` | object: every present field whose storage is `field` or `cold` ([F08 §8.4.2]), `order` excepted, name → value in §5.2's state form; members in bytewise order of the names |
| `body` | the 32-hex BLAKE3-128 of the body bytes, or null |
| `edges` | the node's out-edges on V, retained out-edges of a tombstone included (I39′): `{"kind":<stored name>,"dst":<uid>,"disc":<32 hex or null>,"props":{…}}` with `props` holding `flagged`, `pinned` and `anchor` (the anchor record of §5.4 **without** its texts) as present; sorted by (`kind`, `dst`, `disc`) |
| `conflicts` | the node's keys that hold a conflict value: `{"key":<the snapshot key text of §5.3 without the node part: existence, status, <field>, observation, body, parent, edge:<kind>:<dst uid>[:<32 hex anchor uid>]>,"class":<name>,"base":…,"ours":…,"theirs":…}`, sorted by `key`; the key's own member (`status`, a field, `body`, `parent`, an edge) holds the value the node's row holds while the conflict stands, which is [F12]'s (open point 31) |

- A tombstone keeps `kind`, `title` and its retained edges ([F08 §3.5]); its `status` and `resolution` are the kind's
  initial values and its header enumerations their defaults in `content`, since the canonical form and the tombstone file
  carry none of them ([F07 §6.4], [RULES/delete-policy-matrix] TB-012) and `content` must survive an image round trip;
  [F08 §3.5]'s row keeps them only for rendering (spec sync 2b). `fields` is `{}`, `body` null, `parent` null, `order` null.
- **`schema_conflicts`**: schema keys that hold a conflict value, as `conflicts` entries keyed by the key text of §5.3
  (`schema:…` or `query:…`), sorted by key.

### 15.4 `local`

`{"nodes":[{"uid":…,"id":"#N","created_by":<actor>,"created_role":<role>,"rev":<int>,"created":<int>,"updated":<int>,
"anchors":[{"uid":…,"handle":"a<n>","quote":…,"prefix":…,"suffix":…,"end":…}…]}…]}`, nodes sorted by uid, anchors by uid; an
anchor text member is omitted when the store does not hold it (`text_unavailable`, [F08 §10.3]).

The seqs are functions of V's history (open point 21). Let the **first-parent chain** of c be c, its first parent, that commit's
first parent, and so on to a root; the **net changeset** of a commit is against its first parent (for `sync` the full state
diff, [AR §4.6]):
- `rev` (`rev_seq`, the `--if-rev` target, [AR §3.1]): the seq of the newest commit on the chain whose net changeset changes a key
  that n owns ([F06 §2.3]);
- `created` (`created_tx`): the seq of the newest commit on the chain whose net changeset takes n's existence from absent to
  live or deleted. This seq is store-local, and the image's `created:` line is [F14 §6.3]'s creating commit K, the least (`gen`,
  id) one among the creating commits that V's history holds ([F14 §1]'s H(c), c the commit V names); for a uid′ that a re-key
  lands ([F12 §7.6]), its creating commits are the merges or `sync`s that re-key it (W3D-SF-7; the orchestrator's ruling R-52
  of 2026-10-13). `created` and the image's `created:` line name the same commit when V's first-parent chain holds K.
  When the chain does not hold K, `created:`
  names K and `created` names a commit on the chain: the merge or `sync` that brought n onto the chain (open point 21), or, when
  n also has a creating commit on the chain, that commit. A re-keyed uid′ follows the same rule, so its `created` is the
  re-keying merge or `sync` when the chain holds it;
- `updated` (`updated_tx`): the seq of the newest commit on the chain whose net changeset changes n's existence, hierarchy,
  status, body, a field or a counter.

### 15.5 `derived`

`{"nodes":[<entry>…]}`, one entry per **live** node, sorted by uid; an entry is `{"uid":…,"done":…,"unfinished":…,
"unblocked":…,"blocked":…,"open_blockers":…,"open_blockers_exo":…,"is_blocker":…,"children_total":…,"children_done":…,
"ready_to_close":…,"container":…,"suspect":…,"answered":…,"conflicted":…,"has_dangling":…,"depth":…}` with the definitions of
[F13 §6.2] and [RULES/state-definition] §4:
- `done` and `unfinished` are null for a kind without a status machine's `done` ([F08 §8.5.1] `has_done`), `answered` for a
  kind other than `question`;
- `unblocked` holds the structural clauses only. Its task status clause admits `reopened` and `open`. A `reopened` task
  has `done=false` and `unfinished=true`. `defer_until ≤ now()` is outside `P_F15`;
- the counters are exact counts; a stored `u16` saturates at 65,535 ([F08 §3.4]) and the snapshot carries the true value;
- `topo` is not in `derived` ([F13 §6.2]: only its validity is semantic).

### 15.6 Digests

```
content_digest = BLAKE3-256( lp("klotho-api-content-v1") ‖ lp(CJ(content)) )
state_digest   = BLAKE3-256( lp("klotho-api-state-v1") ‖ lp(CJ(content)) ‖ lp(CJ(local)) ‖ lp(CJ(derived)) )
```

`CJ` is §5.6, `lp()` and BLAKE3-256 are [F01 §6.3] and §7.1; the digests are written as 64 lower-case hexadecimal digits. Each
`CJ(…)` is below 2^32 bytes at every scale this API runs at (≈ 400 MB at 1e6 nodes, est.). Two views with equal digests have
equal snapshots except with probability 2^-128; GT2 compares `state_digest` after every write for every touched ref and the full
snapshot on a mismatch ([60 §4.4] item 2).

### 15.7 The runtime snapshot

`data` of `Runtime`; members in this order:

| Member | Content |
|---|---|
| `counters` | `{"commit_seq":…,"next_id":…,"next_anchor":…,"fence":…,"next_ref_id":…}` ([F04]) |
| `refs` | per ref, by `ref_id`: `{"ref_id":…,"name":…,"kind":…,"deleted":<bool>,"tip":<commit or null>,"tip_seq":<int or null>,"ref_seq_next":…,"fork":<commit or null>,"absorbed":{<ref name>:<ref_seq>…},"message":<text or null>,"pinned":<bool>}` ([F11 §3]) |
| `moves` | the ref moves that no commit carries, by the order they happened: `{"ref":…,"reason":"create"\|"delete"\|"undo"\|"op-restore"\|"park","old":…,"new":…,"actor":…,"hlc":<string>}` ([F05 §9.2]; `park` is the move of `orphans/<R>` to a commit whose ref CAS failed, reason 5, which the first appender whose scan meets it writes, [F16] P-70, [F12 §8.2]) |
| `leases` | every lease that has not ended, by (`#N`, lease id): `{"lease":"L-n","task":<"#N" or null>,"kind":"task"\|"role","role":…,"holder":…,"branch":…,"run":<name or null>,"token":…,"run_scoped":<bool>,"session_role":<bool>,"ttl_ms":…,"expires":<deadline>,"claimed_hlc":<string>,"anchor":{"kind":…,"session":<32 hex or null>},"bound":<32 hex or null>,"root_session":<32 hex or null>,"files_owned":[…],"live":"alive"\|"dead"\|"unknown"\|"deadline"}`; `live` is `lease-live` of [RULES/state-definition] at the current environment, `deadline` meaning not live only because its deadline passed ([RULES/state-definition] LE-009). `dead` is no end: a Dead lease stays listed and is judged again at every evaluation until an event ends it (the next claim of its task, LE-012; a release, a reclaim, a branch deletion), and shows `alive` again when its anchor lives (LE-009; spec sync 2b) |
| `markers` | every marker, by §5.5: `{"kind":…,"id":"#N","ref":<origin ref name>,"commit":<origin commit>,"outcome":<name or null>,"cause":"ops"\|"undo"\|"op-restore"\|"branch-delete"\|"fork","ref_seq":…,"actor":<name or null>,"seq":…,"hlc":<string>,"nonlinear":<bool>,"holders":[<ref>…],"active_on":[<ref>…]}` ([F11 §7]); `actor` is null where the row's `actor` is 0, that is on every entry but the `settled` one whose `complete` presented a lease ([F05 §9.5] field 9); `holders` are the live work refs that hold its origin, and `active_on` lists the live refs that have not absorbed it while it is active ([F13 §4.2] MC-4) |
| `exclusions` | every pair of a live ref R and a task `#N` with `excluded(R, #N)` of [F13 §4.1], by (ref name, `#N`): `{"ref":…,"id":"#N","held_on":[<ref>…]}`; the engine computes it from the marker cache, the model from the definition (MC-7, GT18) |
| `idem` | every entry within its retention window, by key: `{"key":<32 hex>,"payload":<32 hex>,"branch":…,"commit":<commit or null>,"default_key":<bool>,"append_hlc":<string>}` ([F11 §8]) |
| `heads` | every client head and binding, by (kind, key text): `{"kind":"directory"\|"client"\|"session","key":<text>,"ref":<name or null>,"commit":<commit or null>,"binding":<bool>,"designated":<bool>,"expected_ref":<text or null>,"base":<git id or null>}` ([F11 §5], [F18 §3]); a `session` row older than `idempotency.retention` (CK-6, [F11 §5] "Retention") is left out when the snapshot is read, whether or not a fold dropped it, so the snapshot does not depend on fold timing (spec sync 2b) |
| `alloc` | every allocated `#N` that is bound to a uid: `{"id":"#N","uid":…,"ref":<name>,"create_seq":…}` ([F11 §9]); a skipped id (an `ALLOC` hole, [F11 §9.1]) is not listed, and `counters.next_id` counts it |
| `intents` | every `FsIntent` of the last `gc.trash-expire` window: `{"intent":"i-n","op":…,"items":[…],"state":"open"\|"done"\|"aborted","outcomes":[…]}` ([F11 §12.7]) |
| `dropped` | every dropped body ([F06 §8.1]), by hash: `{"hash":<32 hex>,"reason":"secret"\|"private"\|"other"}`; `[]` when none (spec sync 3) |
| `quiet` | bool |
| `digest` | `BLAKE3-256( lp("klotho-api-runtime-v1") ‖ lp(CJ(<this object without digest>)) )`, 64 hex |

Excluded by construction: lsns (`emit_lsn`, `origin_lsn`, `tip_lsn`, `fork_lsn`), `ProcId`s, pins' file sets, the overlay and
total counters, `ops_since_fork`, `promoted_seg`, `base_pin`, the move cache, `config_gen`, `FILEOBS`, `PENDING`, `FPRINT`,
`DIRMAP`, `TREES`, `ANCHORRES`, `GITFACTS` (their effect on answers is compared by §16.5).

### 15.8 The history snapshot

`data` of `History` = `{"commits":[<commit>…],"moves":[<move>…]}`. `moves` lists the ref moves that no commit carries
(§15.7's `moves`), of the ref (every ref without `ref`), that lie after commit `since_seq` (§11.11), in the order they
happened, each `{"ref":…,"reason":"create"|"delete"|"undo"|"op-restore"|"park","old":<commit or null>,"new":<commit or null>,
"actor":…,"hlc":<string>,"after_seq":<int>}`, `after_seq` being the seq of the newest commit appended before it ([F05 §9.2];
spec sync 2b). `commits` are by seq; a commit object has the fields of [F06 §4.3] by name, values by §5:
`{"id","seq","ref","ref_seq","kind","import","parents":[<commit>…],"stated":[<commit or null>…],"gen","hlc","append_hlc",
"actor","actor_src","role","session","git":<object or null>,"message","schema_version","origin","foreign_git","verified",
"stmt_origin","stmt_sym","stmt_hash","idem":<bool>,"affected":["#N"…],"affected_complete":<bool>,"absorbed":<object or null>,
"sync_base":<commit or null>,"changeset_digest":<64 hex>,"orphan":<bool>}`. `changeset_digest` is [F07]'s; the model computes it
with its own canonical encoder ([60 §4.2]).

## 16. Comparing the model and the engine

### 16.1 What is compared

GT2 runs one stream on both and compares, per command ([60 §4.4] items 2 and 5, [AR §8.3] row "GT2 differential, runtime
tables included"):

1. the exit code;
2. on a refusal, the codes of the errors in order and their code-specific keys of [F19 §10.3], minus §16.3;
3. on success, the result envelope minus §16.3;
4. the id of every commit the command created;
5. after every write command, `state_digest` of every touched ref (the command's branch, every ref whose tip moved, every staging
   ref written) and the runtime digest; the full `State` and `Runtime` snapshots on a mismatch and every k commands, k being a
   harness parameter;
6. for `Merge`, `MergeContinue`, `Sync`, `Revert` and `CherryPick`, every member of their result (§11.7), which carries the
   items of [60 §4.4] item 5;
7. after every `EnvCrash`, the runtime snapshot, markers and leases included ([72 M1]).

The model's results reach the comparison through the testkit's converter (§1.2). Ordinary GT2 runs the JSON `api=1`
stream with no additional §6.6.1 input. The stream and class-V configuration are its determinants under DT-1, and
§16.5 applies. A local typed transcript has the separate replay contract in §6.6.1. Its ordinary command projection
alone does not carry its Git blob input or typed outcomes.

### 16.2 What the engine may not add

A member this chapter does not define is a comparison failure, except the additive members a later chapter registers under
[F19 §8.4] (which the comparison then covers or lists in §16.3).

### 16.3 Excluded members

| Where | Member | Why |
|---|---|---|
| every envelope | `budget` | engine work and memory accounting ([LQ/envelope §7.5]) |
| family R | `next`; `dropped` | the cursor bytes carry the engine's remaining work budget ([LQ/envelope §8.1]); `dropped` depends on rendering budgets. The rows of every page are concatenated and compared instead |
| families R and T | `reads` | rendering: the reading echo is the reference renderer's (WP-71a) |
| families R and T | the entries of `warnings` and `notices` whose code [LQ/errors §5.1] marks `product`, `renderer` or `reserved` (N13, spec sync 3) | the model raises only codes marked `model` |
| family T | `statements[].text` | the display printer's rendering ([LQ/gql-spelling §5]) |
| family W | `warnings` other than `hook_label_narrowed`, `two_harnesses`, `not_a_tree`, `graph_only_revert` (§11.10) | environment diagnostics of `doctor` |
| every error | `message`, `help`, `detail`, `suggest`, `span`, `expected` | texts ([60 §4.3]: CLI text rendering is outside the model) |
| error keys | `store_locked.*`, `fs_busy.retries`, `fs_busy.waited_ms`, `fs_busy.os`, `disk_full.os`, `internal.*`, `refused_location.*`, `sealed_size.*`, `store_corrupt.*` | engine and OS faults |
| `Maintain` | `data.ran` | class I |
| `BodyDrop` | `data.purged` | class I: the purge of the bytes ([F06 §8.1] DB-8) is engine work |
| `Verify` | `findings[].detail` | text |
| `BranchDelete`, `Undo`, `OpRestore` | `data.triage` | text; the markers and counts are compared |
| `ImageExport`, `ImageImport` | git object ids, `cursor_seq`, `git_commits` | the model produces no git bytes ([60 §4.3]); GT8 checks them |
| `Query` with `mode` `explain` or `profile` | everything but the exit code | the plan lines are not frozen ([LQ/envelope §10.2]) |
| `FileMv`, `FileRm`, `FileRevert`; `Runtime` `intents` | the intent id (`i-<n>`) | it is the lsn of the `FsIntent` record ([F05 §9.15]); intents are compared in the order they were opened |
| `MergeContinue` | `data.stale_resolutions` | the stale resolutions are the engine's overlay diagnostic of [F12 §9.4] step 2; the model does not produce the member (review pass 2, A2-6) |
| every envelope | the entries of `warnings` whose code is `stale_resolution`, `resolver_version`, `main_tree_unwritten` or `budget_clamped` ([F19 §10.4]) | environment and budget diagnostics of the engine, which the model does not raise (the family W row is the precedent; review pass 2, A2-6, A2-7) |

### 16.4 Outcomes that are not compared

When the engine's outcome is a resource-class refusal — E501 from `wmem` or from the inline bound of an agent verb
([F17 §4.4] W1, W2, W4), E502, E503, E504, `store_locked`, `outcome_pending`, `disk_full`, `fs_busy`, `durability_failure`,
`store_io_fault` — or `outcome_unknown` under `EnvCrash`, the command is not compared: the model applies nothing (for
`EnvCrash`, it adopts the candidate of §6.7; for a refused bulk-class command, it adopts the one of "nothing" and "nothing
but the command's reservation" of §6.7 that the engine's next `Runtime` snapshot shows), and the harness counts such
commands per run ([F17 §1.5] SP-2). A refusal from a
deterministic cap (`tx.max-statements`, `tx.max-ops`) is compared.

### 16.5 Subset consistency for tree-derived answers

For link and anchor states in `Query` results, and for the re-binds a `LinksSync` or a `Complete` settle writes, the engine's
answer must equal the model's or be more conservative, never a different target ([60 §4.2] row "File links", [40 §8.3.2] P11,
the order of conservativeness of [40 §8.3.2]). For a write, every re-bind the engine wrote must be one the model allows; the model
then applies exactly the engine's commit, so the streams stay in lock step.

### 16.6 Orders the engine chooses

A result whose order uses `topo` is compared with the rows that agree on every order key before `topo` taken as a set, and
each side's order checked to be a valid topological order ([F13 §6.2]: only `topo`'s validity is semantic) (open point 11).
`std.ready` no longer orders by `topo` ([LQ/std §4.1], `priority, id`; pass 1, A1-38), so its pages compare exactly.

### 16.7 Class-I invariance

The same stream under two profiles that differ only in class-I values gives the same compared data, commit ids and digests
([F17 §1.5] SP-1; [CFG §9.4] class I). GT2 draws each run's profile from the test profile or the production values
([60 §4.4] item 1).

## 17. Bytes and derivations this chapter owns

### 17.1 `IdemResult`: the `result` of an `Idem` record

[F05 §9.6] field 7 (`result`, `vbytes`) and [F11 §8] (`IDEM.result` with `result_inline`) hold these bytes. An `Idem` record is
written only by a keyed command that appends no commit (§7.4). A sequence table ([F01 §2.6]); symbol references resolve through
the enclosing record's `SymDefs` block or earlier definitions ([F05 §8.1]):

| order | name | encoding | present when | meaning |
|---|---|---|---|---|
| 1 | `n_sections` | `u8` | always | 1 to 4 |
| 2 | `sections` | `n_sections` × `Section` | always | strictly ascending by `rtype` |

`Section`:

| order | name | encoding | present when | meaning |
|---|---|---|---|---|
| 1 | `rtype` | `u8` | always | 1 `lease-grant`, 2 `lease-end`, 3 `ref-move`, 4 `head`; other values invalid |
| 2 | `n` | `uvar32` | always | ≥ 1 |
| 3 | `items` | `n` × the item of `rtype` | always | in the order the command's result lists them |

Item of `rtype` 1 (`lease-grant`; `Claim`):

| order | name | encoding | present when | meaning |
|---|---|---|---|---|
| 1 | `lease_id` | `uvar64` | always | the lease |
| 2 | `node` | `nodeid` | always | the task; 0 for a role lease |
| 3 | `branch` | `refid` | always | the lease's branch |
| 4 | `role` | `sym(role)` | always | the role granted |
| 5 | `holder` | `sym(actor)` | always | the holder |
| 6 | `expires` | `Stamp` (24 B) | always | the deadline at the grant; `Stamp::NEVER` when run-scoped |
| 7 | `ttl_ms` | `uvar64` | always | 0 when run-scoped |
| 8 | `run` | `nodeid` | always | the run node; 0 = none |
| 9 | `anchor_kind` | `u8` | always | 0 `none`, 1 `session`, 4 `session-ttl` |
| 10 | `reused` | `bool8` | always | 1 when the claim returned the holder's existing lease |

Item of `rtype` 2 (`lease-end`; `Release`, `Reclaim`): `lease_id` `uvar64`, then `reason` `u8`, the release reason of
[F05 §9.4] field 18.

Item of `rtype` 3 (`ref-move`; `BranchCreate`, `BranchDelete`, `Tag`, `Undo`, `OpRestore`, `MergeAbort`, `Checkout` with
`branch_new`): `ref_id` `refid`, `reason` `u8` ([F05 §9.2] field 1), `old` `cid32`, `new` `cid32`.

Item of `rtype` 4 (`head`; `Checkout`, `WorktreeBind`, `WorktreeUnbind`): `key_kind` `u8` ([F05 §9.3] field 2), `key` `b16`,
`op` `u8` (1 set, 2 remove), then when `op` = 1: `target_kind` `u8` (1 ref, 2 commit), `target_ref` `refid` (`target_kind` = 1)
or `target_commit` `cid32` (`target_kind` = 2), and `bflags` `u8` ([F05 §9.3] field 9) when `key_kind` = 1.

Rules: the bytes are consumed exactly; a value outside an enumeration, a reserved bit, an undefined symbol or bytes left over
make the `Idem` payload malformed with [F05 §5.4]'s consequence. A replay rebuilds the result `data` of §7.5 from these items and
the current names of the refs they reference.

### 17.2 Order keys

[F08 §5.4.4] leaves the generation of `order` keys to this chapter. The alphabet A is `0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ`
followed by `abcdefghijklmnopqrstuvwxyz` (62 digits); d(x) is a digit's index in A. Because A is in ascending ASCII order, the
bytewise order of keys is the order of the fractions 0.k₁k₂…kₙ in base 62. A key is non-empty and never ends in `0`.

```
between(a, b)            -- a: a key or ⊥ (the low end); b: a key or ⊤ (the high end); a < b
  = mid(a = ⊥ ? "" : a,  b = ⊤ ? nil : b)

mid(a, b)                -- a: digits (the empty string reads as 0); b: digits or nil (reads as 1); value(a) < value(b)
  if b ≠ nil:
    n := the length of the longest common prefix of b and pad(a), pad(a) reading a missing digit of a as '0'
    if n > 0: return b[0..n) ‖ mid(a[n..), b[n..))        -- a[n..) is empty when n ≥ len(a)
  da := len(a) > 0 ? d(a[0]) : 0
  db := b ≠ nil ? d(b[0]) : 62
  if db − da > 1:              return A[(da + db) div 2]
  if b ≠ nil and len(b) > 1:   return b[0..1)
  return A[da] ‖ mid(a[1..), nil)
```

The result k satisfies a < k < b bytewise and never ends in `0`. *(Informative)* `between(⊥, ⊤)` = `V`; `between(⊥, "V")` = `F`;
`between("V", ⊤)` = `k`; `between("V", "W")` = `VV`.

### 17.3 The store id

`store_id = BLAKE3-128( lp("klotho-api-store-id-v1") ‖ lp(u64le(seed)) ‖ lp(u32le(t)) )`, with t = 0, then 1, 2, … until the
value is not all zero ([F02 §4]). Only under the injected entropy; a production `init` draws the OS random source.

### 17.4 Random uids

The uid of the i-th node with `uid_derivation` = `random` ([F08 §2.2]) that command n creates (i from 0, in §9.6's order):

```
uid = BLAKE3-128( lp("klotho-api-uid-v1") ‖ lp(u64le(seed)) ‖ lp(u64le(n)) ‖ lp(u32le(i)) ‖ lp(u32le(t)) )
```

with t = 0, then 1, 2, … while the value is all zero or names a uid `UIDX` holds ([F08 §2.2] "drawn again"). A command that runs
its phase 1 again derives the same uids. Derived uids (file, root and anchor keys) never use this rule ([F08 §11]).

## 18. Doors

Every front end compiles each call to one command ([AR §7.7.2]: "every write verb … compiles to one LQ `TX` block"). The flags
every verb takes map to `ctx` (§4.1): `--branch`, `--lease`, `--agent`, `--client`, `--tree`, `--model`, `--idempotency-key`,
`--no-dedupe`, `--dry-run`, `--if-tip`.

| CLI verb ([AR §7.1]) | Command |
|---|---|
| `brief`, `pack`, `ready`, `blocking`, `blockers`, `show`, `find`, `tree`, `notes`, `stale`, `changes`, `stats`, `lane conflicts`, `conflicts`, `q`, `log`, `diff`, `blame`, `reflog`, `op log`, `file where`, `links check`, `links mentions`, `merge-check` (its preview part) | `Query` (the named query of [LQ/std §3]); `merge-check`'s merge preview is `Merge` with `ctx.dry` |
| `tx` | `Tx` (`lq`) |
| `add`, `set`, `link A --<kind> B`, `unlink A --<kind> B`, `move`, `reopen`, `doc patch`, `supersede`, `retract`, `answer`, `rm`, `resolve`, `rule`, `note`, `decision`, `finding`, `verdict`, `measurement` | `Mutation` with `tx.add`, `tx.set`, `tx.link`, `tx.unlink`, `tx.move`, `tx.reopen`, `tx.doc_patch`, `tx.supersede`, `tx.retract`, `tx.answer`, `tx.rm`, `tx.resolve`, `tx.remember` |
| `apply` | `Apply` (one command per run; several runs make the CLI's exit 8, [F19 §7.2] rule 4) |
| `migrate` | `Migrate` |
| `schema add` (the verb's name is M8's; proposal, open point 18) | `Schema` |
| `claim`, `heartbeat`, `release`, `reclaim`, `complete` | `Claim`, `Heartbeat`, `Release`, `Reclaim`, `Complete` |
| `run open`, `run close` | `RunOpen`, `RunClose` |
| `branch`, `branch -d`/`-D`, `checkout`, `worktree bind`/`unbind`, `lane open`, `lane close`/`freeze`, `tag`, `merge`, `merge --continue`/`--abort`, `sync`, `cherry-pick`, `revert`, `undo`, `op restore` | `BranchCreate`, `BranchDelete`, `Checkout`, `WorktreeBind`, `WorktreeUnbind`, `LaneOpen`, `LaneClose`, `Tag`, `Merge`, `MergeContinue`, `MergeAbort`, `Sync`, `CherryPick`, `Revert`, `Undo`, `OpRestore` |
| `link ID --at`, `unlink ID --at`, `file add`, `file mv`, `file rm`, `file relink --after`, `file revert`, `links sync`, `links fix`, `check` | `LinkFile`, `UnlinkFile`, `FileAdd`, `FileMv`, `FileRm`, `FileRelink`, `FileRevert`, `LinksSync`, `LinksFix`, `Check` |
| `image export`, `image import`; `image push`/`pull` (transport, then import) | `ImageExport`, `ImageImport` |
| `init`, `config set`/`unset`, `quiet`, `gc`, `backup`, `restore`, `repair`, `doctor --verify`, `body drop` | `Init`, `ConfigSet`/`ConfigUnset`, `Quiet`, `Gc`, `Backup`, `Restore`, `Repair`, `Verify`, `BodyDrop` (§8.7) |
| `harvest mark`, `harvest forget` (M9–M10) | `HarvestMark`, `HarvestForget` (§8.8) |
| `harvest list`, `curate` (M9–M10) | `Query` of `std.unharvested`; `Query` with `bundle` (§14.6) |
| `config get`/`list`/`check`, `doctor` (other modes, `--fsck`), `image doctor`/`show`/`gc`, `export`, `schema result-v1`, `integrate`, `hooks install`, `hook`, `mcp`, `links import` | none: front-end, integration and diagnostic verbs outside the `Store` API; `links import` (M9) issues `LinkFile` commands |

| MCP tool ([AR §7.2]) | Command |
|---|---|
| `brief`, `pack`, `get`, `query`, `changes`, `branch` | `Query` |
| `claim` | `Claim`, `Heartbeat` or `Release` by `action` |
| `complete` | `Complete` |
| `remember` | `Mutation` `tx.remember` |
| `write` | `Tx` (`lq`) with `tx`; `Mutation` with `name` and `params` |

Hooks that write: `SessionStart` (the settle: `LinksSync`; the orchestrator lease: `Claim` with `role` = `orchestrator`
and `session`), `SubagentStop` (`Release`, reason 1, §10.3; and the needs-triage notes of [RULES/role-write-policy]
WH-004 and [AR §7.5], written as `Mutation` `tx.remember` with a `note`; spec sync 2b). The stop writes one needs-triage
note per task lease it releases, as one `Mutation` each in ascending `lease_id` order (the owner's ruling R-127 of
2026-10-22, F2-Q7b; review pass 2, S2-13 and A2-8). Each note (spec sync 3) has the title `needs triage: <agent> stopped
holding <lease>`, `<lease>` that lease, cut to 200 bytes at a scalar boundary, the label `needs-triage`, an `ABOUT` edge
to that lease's task, and as its body the stopping agent's
`last_assistant_message`, cut at both ends to c = `hooks.subagent-stop.triage-max-bytes` bytes ([CFG §10.7]). When the
message's length L exceeds c, the body is its head, an LF, the line `[cut from <L> bytes]`, an LF and its tail. With m
the length of those middle parts, h = ⌊(c − m) / 2⌋ and t = c − m − h: the head ends at the last scalar boundary at or
before byte h, and the tail starts at the first scalar boundary at or after byte L − t, so the body never splits a UTF-8
scalar and never exceeds c. `std.triage_notes` lists such notes ([LQ/std §4.25]). The lazy records hooks append on their
own (`SessionMark`, cursors, evidence rows) change no compared state and are outside the API at M0 (open point 25).

## 19. Examples

`docs/spec/store-api/examples/*.json` hold informative examples ([F01 §2.1]). Each file is one JSON object
`{"example":<name>,"spec":<the sections it illustrates>,"setup":<the state the first step starts from, in words>,
"illustrative":[<what is a placeholder>],"steps":[{"command":<envelope>,"result":<envelope>}…]}`, pretty-printed; the
results are shown with insignificant whitespace, and their canonical form is §5.6. A file's steps continue the stream its
`setup` names, with that stream's command numbers `n`; most start from the stream of `02-tx-create.json` through `n` = 4
(open point 44).

**Computed values.** Every value that the rules of this chapter and the environment of §6 determine from the stream is
written as those rules give it: `n`, seqs, `#N`, lease ids and tokens, ref ids, order keys (§17.2), timestamps, `wall_ms`,
`boot_ns`, deadlines, the store HLC values of CK-4, key orders, keys, members and result families.

**Placeholders.** Values that a hash would give are placeholders chosen to read easily; they are not computed, and each file
lists its placeholders under `illustrative`:

| Value | Placeholder |
|---|---|
| the commit of seq s | `c`, then s as 8 lower-case hexadecimal digits, then 56 zeros, so its text form `c<8 hex>` shows the seq (`c00000003` for seq 3) |
| the uid of `#N` | `#u:` and N as 32 hexadecimal digits |
| the uid of anchor `aN` | `ac` and N as 30 hexadecimal digits |
| the store id | `5a` sixteen times |
| the `boot_hash` of boot k | `b` and k as 15 hexadecimal digits |
| every other digest, hash, git object id and `oid` | a two-digit pattern repeated to the value's length (`cd…cd`), `sha1:` before a git id |
| intent ids, budget values, error, warning, violation and triage texts, statement texts | as the file says |

Fixtures are written from the rules of this chapter, never from the examples. Where an example and a rule disagree, the rule
holds and the example is a finding.

| File | Shows | Families and groups |
|---|---|---|
| `01-init-and-clock.json` | `EnvClock`, `Init` with the test profile's values, `ConfigSet` (a success and a `config_value` refusal), `ConfigUnset` | X, W; E, S |
| `02-tx-create.json` | the base stream: `EnvSlots`, `Init`, the orchestrator's session role lease, a data-level `Tx` creating a parent, two ordered children and a `blocks` edge; an `E105` refusal | X, W, T; E, S, C, G |
| `03-set-guard.json` | `Mutation` `tx.set` with `if_rev`: a guard conflict (E401, exit 4), then success | T; G |
| `04-claim-complete.json` | `EnvSlots` with an alias, `Claim` with `start` and a `session` anchor through MCP with a Claude stamp, `EnvClock`, `Complete` with its marker, newly ready id and yields | X, T; E, C |
| `05-idempotency.json` | a replay, a payload mismatch (E408, exit 9), and a replay across a merged branch (§7.4 row 3) | T, W; G, V |
| `06-rm-policy.json` | `tx.rm` with `DRY`, a restricted delete (E409), then the delete with `replaced_by` and its `deleted` marker | T; G |
| `07-lane-merge.json` | `EnvTree`, `EnvGit`, `LaneOpen`, a lane claim and completion, a sync-first `Merge` that lands, `LaneClose` | X, W, T; E, V, C, G |
| `08-merge-staged.json` | a `Sync` staged by a `DanglingEdge` (exit 6), `tx.resolve` on the staging ref, `MergeContinue` | W, T; V, G |
| `09-undo.json` | `Undo` with `expect`, the recomputed `cleared` marker, and a stale `expect` (E402) | W; V |
| `10-caller-context.json` | lease-first branch resolution over `MOIRAI_BRANCH`, the environment-lease binding (CX-9) and its refusal, and an explicit branch that differs from a task lease (E407) | W, T; V, C, G |
| `11-state-snapshot.json` | `State` with its three parts and digests | X; O |
| `12-runtime-snapshot.json` | `Runtime` after a claim with `start`, with the CK-4 HLC values | X; O |
| `13-file-mv.json` | `EnvTree`, `EnvGit`, `WorktreeBind`, `LinkFile` with its root and file nodes, `FileMv` of a directory, a raw move and the `LinksSync` settle that re-binds it | X, W, T; E, V, F |
| `14-apply-batch.json` | `RunOpen`, a run-scoped task claim, a run-scoped role lease, `Apply` of two `result.v1` entries, `RunClose` | W, T; C, G |
| `15-lease-clock.json` | a TTL lease, its renewal by `Heartbeat`, its expiry across `EnvClock` advances, and a reboot | X, T; E, C |
| `16-image.json` | `Quiet`, `ImageExport` refused in quiet mode and forced, `ImageImport` | W; S, I |
| `17-query.json` | `Query` of a named query (node shape, a live cursor), of LQ text (table shape), and an `E101` refusal | R; O |
| `18-maintenance.json` | `Maintain`, `Gc`, `Backup` (a success and a `placement_refused` refusal), `Verify`, `Repair` | W; S |
| `19-schema-migrate.json` | `Schema` adding a field, a write of it, and `Migrate` narrowing its range with a data statement | W, T; G |
| `20-vcs-refs.json` | `BranchCreate` with namespace completion and a `bad_ref_name` refusal, `Checkout`, `Tag`, `Revert`, `CherryPick`, `BranchDelete` refused (`not_merged`) and forced | W; V |

## Coverage

| Item | Part covered here | Section |
|---|---|---|
| [60 §3.1] item 2: the logical `Store` API — typed commands, results in the `--json v1` data shape, `state(ref)`, the injected deterministic clock | complete | §1–§18 |
| [60 §4.4] items 1–5: the command stream, lock-step comparison, crash semantics, merges and recoveries | the stream, the environment events and the comparison with its exclusions; the harness mechanics are `moirai-testkit`'s (M1) | §2, §6, §16 |
| [60 §2.5] "Store parameters": semantic visibility | the API side: class-I invariance, class-V keys through `ConfigSet`; the parameters are [F17]'s | §8.2, §16.7 |
| [60 §2.5] "Derived-state semantics" | the `derived` part of `state(ref)`, newly ready ids at the tip; the semantics are [F13 §6]'s | §5.8, §15.5 |
| [60 §2.5] "Harness-agnostic interface and pure Rust": `LEASES` `kind`, `role`, `run`, `anchor`, `bound`; `actor_src`; the refusal code and texts | the values the commands write and the resolver that decides them; the layouts are [F05 §9.4], [F11 §6], [F06 §3.5] and the texts [F19 §11] | §4, §10.1 |
| [90 §10.1] "`LEASES` runtime rows" | the fields `Claim` writes; their form in the runtime snapshot | §10.1, §15.7 |
| [90 §10.1] "Holder anchor (X-F2)" | the anchor kind a claim takes (SL-1) and liveness over the injected slot table (SL-2); the bytes are [F03]'s | §6.3 |
| [90 §10.1] "Commit header" (`actor_src`) | the resolver row that sets it (CX-3) | §4.2, §4.4 |
| [90 §10.1] "Error table and refusal texts" | where E411, the two E407 refusals and E406 are raised; the texts are [F19 §11]'s | §4.3, §9.1 |
| [90 §10.1] "Output contract" | the result families; the byte rules are [F19]'s | §3 |
| [40] R-3 | the injected random-uid rule, for `random` kinds only; derived uids are [F08 §11]'s | §17.4 |
| [40] R-6 | the order in which `aN` handles are allocated | §9.6, §12.3 |
| [40] R-7 | which commands write `FsIntent`, `FsIntentDone`, `FsIntentAborted` and the lazy R4 rows | §12.4, §12.6 |
| [40] R-12 | I-F5 (observations append nothing), I-F6 (the settle write rule), I-F12 (the binding checks) as command behaviour; the invariants are [F18 §2]'s | §11.4, §12.6, §14 |
| [40] R-15 | `WorktreeBind` and `LaneOpen` as commands; the row is [F18 §3]'s | §11.4, §11.5 |
| [40] R-16 | the link object in results, with the members [F19 §8.8] leaves to this chapter | §5.4 |
| [40] R-17 | the `relink` values `FileMv`, `FileRelink` and `LinksFix` write; the vocabulary is [F18 §5]'s | §12.4, §12.5 |
| [50] F3 | named-query definitions through `define_query` and `drop_query` | §9.2 |
| [50] F10 | `stmt_origin`, `stmt_sym` and `stmt_hash` of every command | §9.1, §9.7, §11, §12 |
| [50] F14 | `append_hlc` under the injected clock | §6.2 CK-4 |
| [50] F15, F16 | `affected` in results; the `derived` part | §3.3, §15.5 |
| [50] F17 | `alloc` in the runtime snapshot | §15.7 |
| [50] F18 | `QueryInvalid` and `QueryCycle` as violations in merge results | §11.7 |
| [80] X-F2 | deadlines and anchors evaluated on the injected clock and slot table | §6.2, §6.3 |
| [80] X-F9 | the ref-name rule applied by `BranchCreate`, `Tag`, `LaneOpen`; the rule is [F12]'s | §11.1 |
| [F05 §9.6] delegation: the stored idempotency result | complete | §17.1 |
| [F06 §4.4.7], [F06 §5.5] delegations: the payload of a verb without a `TX` block; `pathmove.hlc` under the injected clock | complete | §7.3, §6.2 CK-5 |
| [F08 §5.4.4] delegation: order-key generation | complete | §17.2 |

No other [60 §2.5] row, R-item, F-item or X-F item is specified here: this chapter defines no on-disk structure other than
`IdemResult`.

## Holes

None. No value of this chapter is decided by an M0 measurement or benchmark. The names of [RULES/pack-classes]' digest
parameter (NR-001), first written there as a hole, are a naming decision, not a measurement; they are decided here (open
point 29).

## Open points for the review

1. **The JSON form of commit ids (conflict between spec files).** The A1 dispositions record A-m7 as "fixed (varied)": JSON
   carries `c` + 64 lower-case hex. [LQ/envelope §7.3], [LQ/errors §5.7] and [F12 §3.8] follow that, and this chapter
   follows the dispositions (§5.1). **Closed** (pass 1, S1-17, A1-16): [F19 §8.3] and its open point 24 now write `c` + 64
   lower-case hex digits too. Commit literals in arguments are [F12 §3.2]'s (7 to 64 digits), not the 4-digit minimum an
   earlier draft of §5.1 had.
2. **What this chapter closes.** [PLAN §3.3] assigns WP-25 no gap. The delegations of the written chapters are closed here: the
   `Idem.result` bytes ([F05 §8.7], §9.6) in §17.1; the payload of a verb that compiles to no `TX` block ([F06 §4.4.7]) in §7.3;
   `pathmove.hlc` under the injected clock ([F06 §5.5]) in CK-5; the order-key generation ([F08 §5.4.4]) in §17.2; the displayed
   run name ([F11] open point 4, [F19] open point 30): a run is named by its node's `title` (§10.6 LP-5, §10.7); the Store API form
   of `init --set` ([CFG] open point 11): `Init.params`, and `ConfigSet`/`ConfigUnset` between commands (§8.1, §8.2); `gc` as a
   GT2 command ([F17] OP-17-17): confirmed (§8.5); the `complete` outcomes ([RULES/role-write-policy] WS-004,
   [RULES/status-machines] CO-002, CO-003): point 13; the digest parameter's names ([RULES/pack-classes] NR-001): point 29.
3. **Family T readings** (§3.3). [LQ/envelope §7.7] does not say what `commit` holds for a write, a `DRY` or a replay; §3.3 reads
   it as the created commit, else the tip read, else the original. The appended key `yields` and the marker members `commit`,
   `outcome` and `cause` (§10.8) are additive under [F19 §8.4]. WP-19 folds them into [LQ/envelope §7.7], or states other forms
   that this chapter then cites.
4. **Diff rows** (§5.7). [LQ/std §2.9] gives the `diff` relation's columns without the aspect vocabulary or the value forms;
   §5.7 fixes them because family-T results carry them and GT2 compares them. Proposal for WP-19: [LQ/envelope §5.8] and
   [LQ/std] adopt §5.7's table.
5. **A write to a node that is not live on the view** (§9.1) exits 3: [AR §5d.3] L3 ("any write that assumed #40 (`set 40`,
   `link --blocks 40`, …) fails with exit 3/4") and [RULES/delete-policy-matrix] DP-003 ("the target must be live in the view;
   the tombstone is printed otherwise", exit 3) fix the exit code, and a guard on a live node (`--if-rev`) keeps exit 4. No
   error code carries it yet: [F19 §10.2]'s `not_found` excludes LQ node ids and [LQ/errors] has no exit-3 write code. This
   chapter uses `not_found` with `what` = `node` and N01's or N06's text as the detail; WP-18 extends `not_found`'s `<what>`
   list, or WP-19 assigns an LQ code at exit 3, and this chapter then cites it. An earlier draft read the case as E401 (exit 4),
   which contradicts both sources. **Pass 1 (A1-39): closed** by [F19 §10.2]'s `not_found` case for a node that is not live.
6. **The session's checkout in branch resolution** (§4.2 CX-2). [AR §5a.4] and [AR §7.2] say that unresolved MCP reads use the
   session's checkout; [90 §4.1]'s Branch row does not list it. It is placed before the `default-branch` key and used by
   `ctx.door` = `mcp` only.
7. **The `git` provenance group** (§4.4). [80 §2.10] P9 and [80 §3.1] X-F7 fix the spelling. The `worktree` symbol
   of [F06 §4.4.6] carries the resolved caller tree's canonical root text `c.text` ([OS/path §4.5], [F07 §3.6]).
   [F18 §2.4] exempts this provenance from I-F4. The tree display label of [F19 §4.3] is for result rendering.
8. **Key texts** (§5.3) follow [F12 §6.6], now written: `#N.existence` (an earlier draft of this chapter proposed `#N.exists`),
   `schema:enum:` (it proposed `schema:value:`), `query:<name>`, and the anchor handle `aN` as an `at` edge's discriminator. The
   snapshot form, with uids in place of `#N` and `aN`, is this chapter's, because `state(ref)` holds no store-local number;
   [F12] may adopt it if another chapter needs store-independent key texts. The diff aspects (§5.7) and the schema item class
   words (`enum`, §9.8, §15.3) use the same words.
9. **Injected entropy** (§6.4, §17.3, §17.4). A reproducible stream needs reproducible random uids and store ids. The derivations
   use the command number and the creation ordinal, so a phase-1 re-run derives the same values; production draws the OS random
   source ([F08 §2.2], [F02 §4]) and is unaffected. The model and the engine must both implement this test-only rule.
10. **Default keys and settles** (§7.1). A default key over an identical payload would replay a second `links sync` or `heartbeat`
    within `idempotency.default-window` although the tree or the clock changed. `LinksSync` therefore takes an explicit key only;
    `Heartbeat` and `Check` append only lazy records, which cannot carry the durable `Idem` record, and are never keyed.
    [AR §6.4] says "every write verb … takes a key"; the review confirms the exemptions.
11. **`topo` in orders** (§10.1 `next`, §16.6). `std.ready` orders by `priority, topo, id`; among ready tasks no precedence path
    exists (a ready task has no open blocker, is no container and has no ancestor with an open exogenous blocker), so any
    topological order is valid and `topo` only breaks ties arbitrarily between implementations. `Claim.next` therefore picks by
    (`priority`, `#N`), and the comparison treats `topo` ties as sets. Proposal for WP-19: replace `t.topo` in `std.ready`'s order
    by `t.id`. **Pass 1 (A1-38): adopted** in [LQ/std §4.1]; §16.6 keeps the set rule for other `topo` orders.
    **Decided 2026-09-28** (owner question OQ-F-2, option (a); `reviews/owner-questions.md`): `std.ready` orders by
    `priority, id`; [50 §4.1]'s text is edited at WP-81a.
12. **`claim` of a task that is not ready** is E404 (exit 6) with the failing clause (§10.1). [LQ/errors] adds the case text.
    **Pass 2 (A2-5): closed.** [LQ/errors §5.5] carries E404's claim case and §5.7 its JSON keys.
13. **`complete --outcome failed|abandoned`** ([RULES/status-machines] CO-002, CO-003; [RULES/role-write-policy] WS-004).
    Confirmed: every outcome writes status `done` ([AR §6.2]: "writes `done` on the lease's branch"; [50 §4.2]), so a failed task
    is excluded from dispatch until reopened. The outcome is recorded twice: in the versioned `resolution` (`completed`, `rework`,
    `wontdo`), which [F11] open point 1 expects, and in the `settled` marker's `outcome` byte ([F05 §9.5]). Conflict: [LQ/std §7.3]
    says `failed` and `abandoned` "release the lease without the transition"; [AR] wins ([F01 §2.4] rule 2), and WP-19 aligns
    [LQ/std §7.3]. The alternative (release without the transition) would leave a failed task `in_progress` and re-dispatchable.
    **Pass 1 (A1-36):** [LQ/std §7.3] is aligned.
14. **`complete`'s summary and evidence** (§10.5) become the commit message; the design names both flags but no carrier. The
    evidence line keeps the message one normalised text ([F07]) and adds no field.
15. **Run nodes** (§10.6, §10.7). [90 §7.1] has the run record its harness and model, which CX-6 reads; [F08 §9.3]'s `run` kind has
    no such fields. Proposal for WP-14: `harness` (`sym`, scalar, decl 29) and `model` (`sym`, scalar, decl 30). Runs are named by
    their title, unique among the view's run nodes (§10.7).
16. **A lease per call inside a batch** (§9.4). `Apply` completes several tasks, each under its own lease, in one block, but
    `tx.complete` takes the block's single `LEASE`. Proposal for WP-19: `tx.complete` gains `$lease: text? = NULL`, used only by
    `apply`'s expansion, so the batch keeps one `H`.
17. **`retract` and `answer`** ([LQ/std] open point 13) get the expansions of §9.7. `answer` creates the answering `note`
    because [RULES/status-machines] GD-003 requires a live `answers` edge; `--by` sets the note's `authority`.
18. **Weakening schema changes have no verb.** [AR §2.12] makes weakening changes apply at once, but neither [AR §7.1] nor LQ has
    a statement for adding a kind, field, value or edge kind. §9.8 defines the `Schema` command; M8 names its CLI verb (proposal
    `moirai schema add`), and its payload is `payload(c)`.
19. **The bulk class** (§9.10) adds `Revert` and `CherryPick` to [AR §4.3]'s list (import, `migrate`, `rm --cascade`, a directory
    `file mv`, long merges): both are orchestrator verbs whose changesets can be as large as a merge's.
20. **Refusal codes this chapter needs and [F19] lacks**: `name_taken` (exit 6: a run name in use, §10.7), `not_merged` (exit
    6: `branch -d` of an unmerged branch, [AR §5a.9]), `revert_refused` (exit 6: a `sync` commit, a merge without `--mainline 1`,
    a dependent set, [AR §5a.5]), `not_fresh` (exit 6: a `file mv` of an alias source the tree is not fresh for, [40 §3.4]), and
    `not_found`'s `what` = `node` (point 5). Ref and tag names use [F12]'s proposed codes instead (its open point 16:
    `bad_ref_name`, `ref_exists`, `ref_prefix`, all exit 2; an earlier draft of this chapter used `bad_value` and `name_taken`,
    exit 6, for them). WP-18 adds them to [F19 §10.2] and §7.3, or maps each onto an existing code. **Pass 1 (A1-39): closed**;
    [F19 §10.2] has every one of them with its text and exit code.
21. **`rev`, `created`, `updated`** (§15.4) are defined over the first-parent chain, which gives "after a merge, the merge
    commit's seq" ([AR §3.1]) and, for a `sync`, the sync commit's seq for the nodes `main`'s window changed. WP-13 and M2 confirm
    that the engine's by-reference expansion of sync windows sets the same values.
22. **No fast-forward** (§11.7). [AR §5a.7] always emits a merge commit; a merge whose source is already an ancestor of the
    destination appends nothing (`up-to-date`).
23. **`op restore`** (§11.11) is read as "every ref to its value at `seq`": refs created after it are deleted, refs deleted after
    it and still within the reflog window are restored. [AR §5a.5] says only "restores all refs to their values at `seq`".
24. **`undo --expect`'s default** is "the tip the client last read" ([AR §5a.5], N13f). The API keeps no per-client read memory:
    the front end passes that tip as `expect`, and an absent `expect` checks nothing.
25. **Lazy records written by hooks alone** (`SessionMark`, cursors, evidence rows) change no compared state and have no command at
    M0. M6 and M9 add them if a gate needs them in GT2 streams. The pack cursor of C8 is one of them: only the layer
    that delivers a pack appends it (OQ-F-3 (b), open point 48), and no M0 command is such a layer.
26. **`sync --refork`** ([AR §5a.3], optional, unexported lanes only) changes a lane's fork point; its logical effect on commit ids
    and the image is not stated in the design. It is left to M3's specification.
27. **`file revert`'s `stmt_sym`** is `revert`; [F06 §3.4] lists the file-verb words `mv`, `rm`, `add` and should add it.
28. **An empty `TX`** (§9.1): a block whose net changeset is empty and that emits no runtime record appends nothing, so no commit
    has an empty changeset. In `TX { REOPEN #12 REASON $reason; SET #12.done = true }`, if the guarded close restores the
    original status/resolution pair and no ancestor was reopened, only the task's `reopen_count` increment remains.
    A different close resolution keeps the net status pair change. If an ancestor was reopened, its net changes
    still land. Markers follow each node's net hold and origin ([F06 §7.8] NF-10, [F13 §4.2] MC-1).
29. **The digest parameter's names** ([RULES/pack-classes] NR-001, first written there as a hole) are decided with its candidates: the CLI flag `--pack-digest`, the MCP
    `complete` parameter `pack_digest`, and the `result.v1` field `pack_digest` (additive, `string` or `null`). The API argument is
    `Complete.pack_digest` (§10.5). R-MODEL has written the values into the table (review pass 1, S1-40).
30. **[F06 §11]'s example message** `claim --start` is illustrative: `Claim` with `start` writes an empty message (§9.1).
31. **Conflicted keys in `state(ref)`** (§15.3): the key's own member holds the provisional value the node's row holds while
    the conflict stands, which is [F12]'s and [RULES/merge-table]'s; the conflict itself is listed under `conflicts`.
32. **Two layouts of one anchor record.** [F06 §7.5.3] and [F08 §10.3] both lay out the anchor record, with different member sets
    and enumeration numbers (`akind` 0–5 against `kind` 1–6). The API names members and values by name and is unaffected; the
    review settles one owner ([F06] open point 15, [F08] open point 37). **Pass 1 (P1-1, S1-3, A1-2): closed**: [F08 §10.3].
33. **Two value-tag registries.** [F06 §5.1] (tags 0–14, `absent`, `false`, `true` as tags) and [F08 §5.1] (type ids 1–13 with the
    bool in bit 7) number the closed type set differently. The API's JSON is by type and unaffected; the review settles one.
    **Pass 1 (P1-1, S1-1, A1-1): closed**: [F08 §5.1] is the one registry.
34. **The marker's `outcome`.** [F05 §9.5] carries `complete --outcome` in the `Marker` record, and [F11 §7]'s row keeps only the
    status (`done`/`cancelled`). The runtime snapshot (§15.7) shows the record's `outcome` for `settled` markers; [F11] should keep
    it in the row, or the snapshot shows the status only. **Closed in pass 1, round 1 (A1-6):** [F11 §7] stores it at byte 36
    (`outcome`: 0 none, 1 `done`, 2 `failed`, 3 `abandoned`), beside `status` at byte 25; §15.7's `outcome` is that byte by name.
35. **Runtime-snapshot scope** (§15.7). The R4 evidence tables are excluded from the runtime digest because their answers are
    compared by subset consistency (§16.5); `intents` are included because `FsIntent` outcomes are durable facts ([AR §6.5]).
36. **Procedure yields** (§3.3, §10). [LQ/std §7.3] gives `tx.claim` the yields `lease, token, branch, expires` and
    `tx.complete` `task, status, ready`; the API's rows carry those columns first, in that order, and then members GT2 needs
    (`task`, `role`, `holder`, `anchor`, `run`, `reused`; `outcome`, `lease`, `settle_commit`, `changed_since_pack`). A `YIELD`
    in LQ text can name only [LQ/std]'s columns; WP-19 adds the others to [LQ/std §7.3] or states that the API's members are
    additive. Also for WP-19: [LQ/std §7.3]'s `tx.claim` default `$ttl = '15m'` is the production value of the key
    `lease.ttl-default`, which a store may change ([CFG]); the key governs (§10.1). **Pass 1 (A1-37):** [LQ/std §7.3]'s `$ttl`
    now defaults to `NULL`, meaning the key.
37. **`reclaim` without arguments** (§10.4). [CFG]'s `lease.reclaim-older-than` (default 30 min) is the bound of a `reclaim`
    given neither `--older-than` nor `--run`; an earlier draft of §10.4 required exactly one of them.
38. **`file revert` and plain history verbs over file-moving commits** (§11.10, §12.4). [40 §3.6] says `file revert` runs "the
    inverse filesystem operations" of a commit that carried `FsIntentDone`, and that a plain `revert` of such a commit warns.
    This chapter adds: an item removed without `--trash` cannot be restored and ends `missing`; the warning's name is
    `graph_only_revert` (text proposed for [F19 §10.4]: `warning[graph_only_revert]: <c8> moved files on disk; moirai file
    revert <c8> moves them back`), compared by GT2 because it depends only on the stream (§16.3). **Pass 1 (A1-39):** the text
    is [F19 §10.4]'s.
39. **One store HLC over semantic records — conflict with [F16] P-36** (§6.2 CK-4). [F16] P-36 assigns every append-time HLC
    of a group — a local commit's `hlc`, an imported commit's `append_hlc` and every [F05 §9] field described as "HLC at
    append", `Checkpoint.append_hlc` and `Lazy.hlc` included — from `h_last`, "the greatest append-time HLC in the scanned
    log", so all of them are strictly increasing in log order ([OS/clock §7] states the same rule). Under that rule a class-I
    `Maintain` (a `Checkpoint` record) between two commits in one millisecond, or anywhere while the
    clock runs behind the HLC after a backward wall step (fault-model item 7), raises the counter of the next commit's `hlc`,
    which is hashed (canonical item 3): the commit id then depends on engine-internal maintenance timing, against
    [F17 §1.5] SP-1, and a lazy record lost in a crash makes the engine's later commit ids differ from the model's
    (the model cannot predict either). CK-4 therefore advances one sequence over the semantic durable records only; the other
    records carry a value without advancing it, which gives up P-36's strict order across record kinds but keeps I43′
    (`append_hlc` strictly increasing in `seq` order). Resolution requested from WP-16: P-36's `h_last` becomes the greatest
    HLC of the semantic durable records of CK-4 (the scanner knows each record's kind), or [F16] states another rule under
    which SP-1 and crash determinism hold, and this chapter then cites it. A rejected alternative: advance the injected wall
    clock by 1 ms before every store command, which makes counters restart per command but fails after a backward step.
    An earlier draft of CK-4 drew commits and non-commit records from separate maxima, which left the `hlc` of `Lease`,
    `Marker`, `Idem` and `RefUpdate` records, and so the runtime digest, unspecified. **Pass 1 (S1-13, P1-5, A1-17):** the
    review confirms CK-4 as the rule and routes P-36's change to WP-16; [F06 §4.4.4] and [F07 §3.4] cite it, and CK-6 carries h
    across an epoch re-roll (P1-44). **Closed in round 1:** [F16] P-36 and [OS/clock §7] now state CK-4 over the two maxima
    `hlc_seq` (the semantic records) and `hlc_commit` (every commit's `hlc`), kept in `HEAD` ([F04 §5.15]) and in every extent
    head ([F05 §9.28]); CK-4's "h, and for a local commit also the greatest commit `hlc`" is the same rule.
40. **The session role lease has no branch** (§4.2 CX-2, §4.3 row 3, §10.1). [RULES/role-write-policy] WR-005 (citing
    [AR §7.3], "everything on any branch") says the orchestrator's session role lease "carries no branch, so its holder writes
    on any branch". [90 §4.1]'s Branch row lists "the presented lease's branch" without distinguishing lease kinds. This
    chapter follows WR-005: CX-2 skips a session role lease, and the explicit-branch refusal applies to task and run-scoped
    leases only; the `Lease` record still stores the minting branch because [F05 §9.4] field 13 is always present.
41. **`Claim` shapes** (§10.1). A task claim may name a `role` and a `run` (the dispatcher's bulk claim of [90 §7.1] step 2),
    which an earlier draft's "exactly one of `ids`, `next`, and `role` with `run` or `session`" excluded. The rule now separates
    task claims from role-lease mints by `ids`/`next`.
42. **`Apply` and run-scoped leases** (§9.4). Step 1 released the lease of a `none` entry and step 4 released every live
    run-scoped lease of the batch, so a run-scoped `none` entry would have been released twice with two reasons. Step 1 now
    releases only a TTL lease; a run-scoped one is released by step 4 (reason 6 `apply`).
43. **Schema item objects** (§9.8, §15.3). A field record of [F08 §8.5.2] has its own member `class` (the merge class), so the
    item class is carried as `item` (`kind`, `field`, `enum`, `edge`, `query`).
44. **The examples** (§19) were extended beyond the draft's list with `16-image.json` (group I), `17-query.json` (family R),
    `18-maintenance.json`, `19-schema-migrate.json` and `20-vcs-refs.json`, so that every command group and result family has at
    least one request and result. Every example value that the rules determine is computed; the rest are the placeholders §19
    lists. Values whose rules other chapters still leave open — the R4 observation values of `13-file-mv.json`, the `affected`
    sets of staged commits, the texts of errors whose templates [F19] has not frozen (`bad_ref_name`, `not_merged`) — are
    marked illustrative in their files.
45. **Pass 1 changes** (P1-1, P1-5, P1-12, P1-14, P1-16, P1-44, S1-44, A1-38, A1-39, A1-52). §5.2 cites [F08 §5.1] as the
    one value registry; CK-4 is confirmed as the HLC rule and CK-6 keeps h across epochs; `Init` refuses values that fail
    [F17 §3]'s constraints, and examples 01 and 02 now pass `store.commit.inline-max-bytes=4KiB` with their 64 KiB extent so
    that C-1 holds; §6.4 names the production seam `Entropy::fill_random`; `FileMv`'s plan refuses a project volume that cannot
    flush a directory (`no_dir_flush`) and a partial item set exits 8; §16.6 notes that `std.ready` no longer uses `topo`;
    the refusal codes of open points 5, 20 and 38 are [F19]'s; E408's `key` and `original` may be `null` ([LQ/errors §5.7]).
46. **Pass 1, round 1** (P1-5, S1-13, A1-17, A1-6, A1-38). CK-4 now states that [F16] P-36 and [OS/clock §7] carry the
    same rule, over `HEAD.hlc_seq` and `HEAD.hlc_commit` ([F04 §5.15]), and lists `Reserve` among the records that carry a
    value without advancing the sequence; open point 39 is closed. Open point 34 is closed by [F11 §7]'s `outcome` byte.
    CK-6 names the extent head that carries h across a re-roll (R-SPEC-P's edit, kept), and §11.4 describes the binding
    by `BindingExt.designated` (R-SPEC-R's edit, kept). The change of [50 §4.1]'s order (open point 11) was decided on
    2026-09-28 (OQ-F-2 (a): `priority, id`); [50 §4.1] is edited at WP-81a.
47. **Pass 1, round 2** (closure NC-2, NC-5; P1-3, S1-11, A1-12 residue; S1-17, A1-16 residue). Example
    `13-file-mv.json` captures a `quote` anchor with the spec `docs/api.md:3`, since the `path#H` form it used is refused
    while [F20 §6.1]'s interim scanner rule holds, and its `path_move` writes `from` and `to` as directory prefixes ending
    in `/` ([F08 §5.4.2]). The reservation of a bulk commit ([F05 §9.27], [F16] P-84) is the one way a command that did not
    land can still move `next_id` and `next_anchor`: §6.7 and §16.4 give the model the third candidate "nothing but the
    reservation" for a bulk-class command, §9.10 states that a bulk commit takes the ids an inline one would, and the
    runtime snapshot's `alloc` lists no skipped id. The `moves` member admits `park` ([F05 §9.2] reason 5). Open point 1
    is closed.
48. **Pass 1, round 3** (closure NC-8, the editorial residues of its §4.2, and R-SPEC-P's round-3 note). §9.1's E409 row
    names the lease and replacement cases, whose texts are [LQ/errors §5.5]'s. §6.7 names the counters a surviving
    reservation moves (`next_id`, `next_anchor`) and those it leaves where the not-applied state leaves them
    (`commit_seq`, `fence`, `next_ref_id`). §15.7's `park` is the move [F16] P-70 has the first appender whose scan meets a
    failed ref CAS write, the wording of [F11 §3.2]. **The C8 pack cursor:** [F05 §9.11]'s `feed` 2 record is the
    cursor, folded into [F11 §13.1]'s row. **Decided 2026-09-28** (owner question OQ-F-3, option (b);
    `reviews/owner-questions.md`): the layer that delivers the pack, the `SubagentStart` hook or the MCP server
    ([AR §5d.1]), appends the `feed` 2 cursor after delivery; the `pack` verb and every `Query` append nothing (§14.1,
    after [40] I-F5). No M0 command is a delivering layer (open point 25), so C8 is empty in the engine and in the model
    at M0 and GT2 compares it that way. [F05 §9.11] records the same decision; [RULES/pack-classes] PX-011 names the
    delivering layer instead of the verb (R-MODEL), and WP-81a edits [AR §7.4] C8.
49. **Spec sync 2b** (WP-90a, WP-90b, WP-91 and WP-22 findings). (a) **A sync-first merge whose sync lands conflict
    values** (§2.3, §11.7): the sync's group is kept on `src` and the merge refused `conflicted_src`, §2.3's one
    appending refusal, because [AR §5d.3] case C7b and [RULES/delete-policy-matrix] XB-003 and NX-055 (design rows) land
    the conflict on the lane through step 0; checking PR-003 before the sync would change a design row. (b) **Default
    keys** (§7.1–§7.4): `Sync`, `Merge`, `MergeContinue` and `Undo` take an explicit key only, whose own state checks
    make a keyless retry safe (for `Undo` only with `expect`); the default key hashes the command's branch, so one
    command on two branches runs twice, and in exchange §7.4's rows 3 and 5 (N13e's replay among them) reach a default
    key only when its branch name now names another ref, so a keyless retry across a branch change executes as new
    (the independent check of the sync; a caller that needs N13e passes an explicit key, as Workflow resumes and `Apply`
    do); the idempotency pre-check runs before §4.3's refusals, so a `Complete` retried
    after its applied candidate replays; a constant-default argument is dropped from `payload(c)`;
    `message` enters `H` as `MESSAGE`. (c) Leases: a claim ends
    the task's non-live leases (LE-012), renewal of an ended lease is E407, `BranchDelete` ends every task lease that has
    not ended and keeps role leases; `SubagentStop` releases with reason 1. (d) `LaneOpen` commits the lane node before
    the fork; `LaneClose` uses the door `lane-close`; `OpRestore` places commit-less moves after the newest commit
    before them, releases leases of refs it deletes and refuses pruned targets; `Undo` refuses a zero or pruned `R@n`.
    (e) §9.2 and §9.3: `create` with a position renders a `MOVE`; `resolve` takes `drop`; `delete` takes `reassign`;
    `reopen`'s reason lives in the statement. (f) §9.8: `policy` items, the members left open, the bad-target codes.
    (g) E411 applies to a caller with a session identity or `door` = `mcp`, so example 02 holds ([RULES/role-write-policy]
    WR-012, R-MODEL's RM-15). (h) CX-6 reads `run.model`; CX-7 reads `client.profile`. (i) Open point 15 is closed by
    [F08 §9.3] (`harness`, `model`); open point 16 by [LQ/std §7.3] `tx.complete`'s `$lease`.
50. **Spec sync 3** ([AR §11] #33, OQ-A-7; [F06 §8.1]). §8.7 `BodyDrop`, a group S command (engine from M2, with
    bodies): owner-attested only, CLI only, not keyed (a retry finds the hashes already dropped and writes nothing).
    §15.7's runtime snapshot gains `dropped`, so every runtime digest changes once for the new member; example 12 shows
    it empty. The model implements the command, the dropped set, the `body_dropped` refusals and the text rule's
    `TextHunk` for a dropped body ([F12 §7.5]); it executes no purge. The provenance group of [F06 §4.4.17] (OQ-A-9)
    adds no member to §15.8's commit objects until M9–M10 fill it. **After the independent check of the sync:** CK-4
    lists `BodyDrop` and the reserved `Harvest` among the semantic durable records, as [F16] P-36, [OS/clock §7] and
    [F04 §5.15] do, so a `BodyDrop` record raises the sequence and the next local commit's `hlc` follows it. §8.7 bounds
    `hashes` at 2,048, so a call writes at most one record, rather than as many W3-sized records as a large set needs:
    how many records a split writes depends on the record's encoding, which the model does not produce (SP-2), and each
    would draw a value of CK-4's sequence, so the model could not predict the later commits' `hlc`; one record also
    keeps a drop atomic. A dropped hash goes to `already` before the held-body check, so a hash whose `BLOBTAB` entry
    BD-6 no longer keeps is not `not_found`. `purged` and `backups` are defined for a call that writes no record, which
    still runs a pending purge, and `Verify` never reports a pending purge (§8.6).
51. **Spec sync 3, part B** ([AR §11] OQ-A-8 (c), #46; the TencentDB research of 2026-09-30). (a) **Proposed
    records** (§14.5): this chapter had no brief section, which [RULES/pack-classes] BR-012 cites for the listing
    command; §14.5 states what packs and the brief show, and the command is `moirai q proposed`, a `Query` of the new
    catalog query `std.proposed`. (b) **Knowledge status and `PATCH`** (§9.1, §9.2): a `Create` of a rule or decision
    takes GR-019's status under `knowledge.owner-authority`, and naming another status is E404; a `PATCH` whose removed
    text is empty or does not occur exactly once is E404 ([LQ/errors §5.5]). (c) **Reservations for M9–M10.** The
    harvest cursor (§8.8) is store-local runtime state rather than versioned data: a transcript is a file of one machine,
    its path means nothing in another clone or in the image, and a range must become durable in the same group as the
    batch that harvested it, which a runtime record in that group gives without a new node kind and its rule rows.
    Branch operations do not move it: a range whose batch commit no live ref reaches is "lost" and listed again, so a
    deleted lane never leaves bytes marked done whose records are gone, and a `gc` run's merge of adjacent ranges whose
    commits are fixed on `main` changes how the ranges are stored, never which bytes are done (§8.5, §8.8). Only `Apply`
    advances it, by adding a range, and an overlap refuses the batch at that `Apply`, so neither a resumed run nor a
    retry under a new key harvests a range twice; `HarvestForget` rewinds it, cutting the range that holds its `from`
    (§8.8; review pass 2, P2-11). The curation contract is the
    bundle (§14.6), `result.v1`'s `curation` member and `Apply` (§9.4); capture and harvest results use `proposals`,
    which GR-019 creates `proposed`, as owner decision #46 requires of pipeline output. `proposals` admits rules and
    decisions only: a note has no `proposed` status ([F08 §9.5]), the format question that [RULES/status-machines] open
    point 27 (a) records. (d) **§18**: the needs-triage note's title, label, edge and cut; the doors of `body drop`
    (missing since §8.7 was added), `harvest` and `curate`. (e) **§16.3** excludes notices marked `reserved`.
