# fixtures/carrier: the gate-0 carrier fixtures

| | |
|---|---|
| Title | Git commits of the image, one or more per commit kind and carrier row of [F14 §12.6]: native exports (ordinary, merge, sync, revert, cherry-pick, import-checkpoint), foreign commits, checkpoint commits, re-exports with `Klotho-Foreign-Git` and `Klotho-Parent`, both demotions (a rebuilt id that differs from `Klotho-Commit`, and a `Klotho-Ops` that differs from the entry count), both anchor-text modes and a SHA-256 destination; each with its commit object, both trees and the canonical bytes its carriers rebuild |
| Work package | WP-21, second part: `carrier/` (R-FIX; [PLAN §3.2] item 1). `moi/` is the other half of this part |
| Acceptance | E3: WP-95's ABNF check passes every `.moi` file under `carrier/*/new/` and `carrier/*/old/` and re-derives the canonical items from the trailers; WP-91 reproduces every `changeset-digest` and `commit-id`. Gate 0 ([F14 §12.6], [AR §5b.7]) runs on these cases at M5. **Frozen for M5** ([PLAN §3.2] WP-21): a change needs a specification change that moves a byte |
| Separation | S1 ([PLAN §3.1]): written from the specification text only. The author read no line of `moirai-format-oracle`, `moirai-model`, `moirai-toylog` or any product crate, and ran no project code. The cases were produced by throw-away scripts: an exporter of [F14] (trees, provenance and ledgers by §6.3 and §6.5, commit objects and trailers by §10) over the synthetic histories of `fixtures/canonical/` and new ones, and an importer that rebuilds every item from the carriers of §12 alone. Every native case verifies (its rebuilt id equals its `Klotho-Commit`), every native case of `fixtures/canonical/` keeps its id there, and git itself agrees with every tree and commit id: each destination was written to a scratch bare repository with `git hash-object -w` and passed `git fsck --strict` (SHA-1 and SHA-256) |
| Sources | [F14 §10]–§12 (normative for the commit objects, trailers and the reconstruction), §3–§9 (trees and `.moi` bytes); [F07] (items, entries, C, `changeset_digest`, `commit_id`; §5 message normalisation; §12 ids per kind); [F06 §4.4.4] (the foreign `hlc`); [F08 §11] (derivations); [RULES/link-merge-rules] PC-002 (PathClaim); [RULES/merge-table] MC-014 (named queries); [git-objects] |
| Status | Written against the specification after review pass 1 (owner answers of 2026-09-28); updated for spec sync 2b (`docs/spec/reviews/spec-sync-2b.md`): the case `demoted-ops` and the widened class `demoted` (S2B-R-12), §8's findings settled; updated for spec sync 3 (`docs/spec/reviews/spec-sync-3.md`): destination D, S1's body drop and the group "+ dropped bodies" of [F14 §12.6]: `dropped-line`, `dropped-texthunk`, `dropped-reencode` and the support case `lane-t-1` (S3-R-16) |

Every value is synthetic: no owner data, no real paths, users or hosts; the store ids, the other store's commit ids and the observed git ids are labels hashed. `.gitattributes` gives `fixtures/** -text`: every byte is kept.

## 1. Destinations and stores

A destination is one git repository ([F14 §13.2]). The cases come from eight:

| Destination | Object format | Anchor-text mode | Written by | Cases |
|---|---|---|---|---|
| A | sha1 | full | store S1 (native exports) and by hand (`hand-edit`, `demoted`, `demoted-child`, `demoted-ops`) | the local history, R4, R5, trailers, the foreign hand edit, the demotions, the dropped bodies (`lane-t-1`, `dropped-reencode`, `dropped-texthunk`) |
| D | sha1 | full | store S1 after its body drop | `dropped-line` (parent `root`, the same git object as A's: root's tree holds no dropped body) |
| C | sha1 | hash-only | store S1 | `anchor-full-hash-only`, `anchors-plus-hash-only` (parent chain `root` → `anchor-full-hash-only`) |
| H | sha1 | full | by hand | `defaults-explicit` (parent `root`) |
| F | sha1 | — | people with git (no trailer) | `foreign-root`, `foreign-child`, `foreign-clock-behind`, `foreign-merge` (ref `lane/tracker`) |
| K | sha1 | full | a store S3 at checkpoint granularity (ref `plan/storage`) | `checkpoint-first`, `checkpoint-first-sym`, `checkpoint-next`, `checkpoint-undo` |
| B | sha256 | full | store S2 (native re-exports) | `b-root`, `b-foreign-root`, `b-checkpoint-first`, `b-demoted`, `b-demoted-child` |
| N | sha1 | full | store S4 (native exports, ref `main`) | `nc9-create`, `nc9-revert` |

- **S1**, the local store, holds the histories of `fixtures/canonical/commits.cases`, the `delete` and `undelete` cases of `tombstones.cases`, and the histories of `anchors.cases` and `normalisation.cases` (`defaults-omitted`), and twelve new commits: `anchors-plus`, `r4-register`, `r4-claim`, `r4-merge`, `q-define`, `q-change`, `q-lane`, `q-merge`, `trailers-json`, the commits P (`pre-demote`) and Y (`demote-child`) whose exports a person rewrote in destination A, and the commit Z on `lane/ops` (parent `root`), whose export's `Klotho-Ops` trailer a person rewrote in A (`demoted-ops`; Z is exported nowhere else, so no twin arises). Its node files' `created:`, `updated:` and `deleted:` lines and its ledgers are the functions of its commit graph ([F14 §6.3], §6.5). The case `root` is one git commit in A, C and H (its tree has no anchor line). After every export above, S1's owner drops `ordinary`'s body (#1's body, hash `6d1aec75c193e1f1e47212b4598b9887`, reason `secret`; [F06 §8.1] DB-3); exports already written are not rewritten (DB-10). S1 then writes `ordinary`'s commit to D (`dropped-line`), and three more commits to A: `lane-t-1` on `lane/t` (BranchCreate from `root`), `dropped-reencode` on `lane/d` (BranchCreate from the commit `ordinary`) and `dropped-texthunk`, the merge of `lane/t` into `lane/d` (spec sync 3). Their trees write the dropped body as its hash and reason ([F14 §3.3], §6.8, §6.9).
- **S2** is a fresh store that imports A, C, D, H, F and K and re-exports five commits to B; D's `dropped-line` is a twin of A's `ordinary` ([F14 §10.9]). S3 (the writer of K) is not in the fixtures: its commit ids in K (`Klotho-Head`, `Klotho-Folded`, provenance lines, ledger tokens) are unhashed labels that an importer keeps ([F14 §11.3]).
- **S4** is a fresh synthetic store. On `main`, `nc9-create` creates one task and `nc9-revert` reverts that creation. The first export adds the image marker and the live node file, whose `created:` and `updated:` lines identify `nc9-create`. The second export changes only that node file, preserving the title and recording `nc9-revert` in `deleted:`.
- The importer's view of a commit (the `p-state` and `q-state` of a case) is always S2's: the states it builds from the trees ([F14 §11.1]–§11.2).

## 2. A case directory

| File | Contents |
|---|---|
| `commit` | the git commit object's content, byte for byte (without git's `commit <len>` NUL header); its object id is SHA-1 or SHA-256 of `commit <len>` NUL and these bytes, by the destination's format |
| `tree.lst` | the commit's tree, recursively: one line `<mode> <type> <oid>` HT `<path>` per entry, a tree before its entries, in git's entry order. The mode is the one written into tree objects (`40000`, `100644`), not `git ls-tree`'s display form `040000` ([F14 §3.2]) |
| `parent-tree.lst` | the first parent's tree, in the same form (absent for a commit without a parent) |
| `new/<path>` | every blob of `tree.lst` that is not in `parent-tree.lst` with the same id |
| `old/<path>` | every blob of `parent-tree.lst` that is not in `tree.lst` with the same id (changed or removed) |
| `case.txt` | the expectations (§3) |

`new/` and `old/` are the touched blobs: the diff item 10 is built from ([F14 §11.1]: an unchanged blob contributes no entry). The full states of both sides are the `p-state` and `q-state` blocks.

## 3. `case.txt`

The framing is `fixtures/canonical/INDEX.md` §2.1's; blocks are ASCII with JSON escapes.

| Directive | Kind | Meaning |
|---|---|---|
| `case` | line | the case name (the directory name) |
| `source`, `note` | line, repeatable | the sections the case rests on; commentary |
| `destination` | line | `<name> <object format> <anchor-text mode>` (§1) |
| `class` | line | what [F14 §10.9] makes of the commit: `native` (verifies), `demoted` (a native candidate whose rebuilt id differs from its trailer, or whose `Klotho-Ops` is not the entry count ([F14 §12.1]); `native-commit-id` may then equal `trailer-commit`), `foreign`, `checkpoint` (a checkpoint candidate) |
| `git-commit`, `git-tree` | line | the commit's and its root tree's object ids |
| `git-parent` | line, repeatable | a git parent's object id and the case that holds it, in order |
| `trailer-commit` | line | the `Klotho-Commit` value (native candidates) |
| `touched-new`, `touched-old` | line | the number of files under `new/` and `old/` |
| `p-state`, `q-state` | block | the importer's states at the first parent and at the commit, in the notation of `fixtures/canonical/INDEX.md` §3 with `fixtures/moi/INDEX.md` §3's extensions |
| `base-state`, `theirs-state` | block | `foreign-merge` only: the merge base and the second parent, for the typed merge that gives its item 10 |
| `native-entries`, `native-commit`, `native-commit-id` | block, block, line | `demoted` only: the native reconstruction, which fails (`demoted`) or which a `Klotho-Ops` mismatch overrides without hashing (`demoted-ops`: its id equals `trailer-commit`) |
| `entries` | block | informative: item 10's entries, `fixtures/canonical/INDEX.md` §4.1 |
| `digest-input` | block, hex | normative: the bytes whose BLAKE3-256 is `changeset-digest` ([F07 §10.4]) |
| `entry-count`, `changeset-digest` | line | n; the digest |
| `commit` | block | items 1–9 as values (`fixtures/canonical/INDEX.md` §4.2), as the importer rebuilds them (for a demoted commit: its foreign derivation) |
| `c`, `commit-id` | block (hex), line | normative: C ([F07 §3.1]) and its BLAKE3-256 |
| `canonical` | line | `<file> <case> commit-id`: `fixtures/canonical/cases/<file>` holds the same commit (same id); `<file> <case> changeset-digest`: it holds the same item 10 only (a foreign or checkpoint case whose item 9 there is a label) |
| `same-id`, `same-changeset` | line, repeatable | another case with the same commit id, or the same item 10 |

## 4. How a harness uses the cases (gate 0)

1. **Objects.** Hash `commit` and every file of `new/` and `old/`; rebuild the tree ids of `tree.lst` from its entries: they must equal `git-commit`, `git-tree` and the listing's blob ids.
2. **Classify** the commit by [F14 §10.9] and read its trailers (§10.4); the class must equal `class`.
3. **States.** Parse the `.moi` files of `new/` and `old/` ([F14 §6]–§9); with the unchanged files of the first parent (the `p-state`) they give the `q-state` ([F14 §11.1]–§11.2; for a removed live file, §11.2's foreign row).
4. **Item 10.** The entries of `q-state` against `p-state` ([F07 §10]) must encode to `digest-input`; for `foreign-merge`, the typed merge of `base-state`, `p-state` and `theirs-state` gives the `q-state` first.
5. **Items 1–9** from their carriers ([F14 §12.1]): trailers for a native commit; the git commit and the marker for a foreign or checkpoint commit ([F07 §12.3], §12.4, with [F06 §4.4.4]'s `hlc` over the parents' `hlc`, which the parents' cases give). They must equal the `commit` block; C must equal `c`.
6. **Verdict.** A `native` case's `commit-id` equals `trailer-commit`; a `demoted` case's `native-commit-id` does not, or its `Klotho-Ops` is not the entry count ([F14 §12.1]; `native-commit-id` may then equal `trailer-commit`), and its `commit-id` is its foreign id. Cases named in `same-id` share `commit-id`; `canonical` names the case of `fixtures/canonical/` with the same id or item 10.

The parents' ids a case needs (item 2 and the foreign `hlc`) are the `commit-id` and `commit` block of the case each `git-parent` names; a stated id that differs from the parent's own id comes from `Klotho-Parent` (`b-demoted-child`) or from the parent's `Klotho-Commit` (`demoted-child`).

## 5. The cases

| Case | Dest | Class | Kind | Parents | Entries | `commit_id` (first 16) | New | Old |
|---|---|---|---|---|---|---|---|---|
| `root` | A | native | ordinary | 0 | 23 | `3a76e82c33297e93` | 7 | 0 |
| `ordinary` | A | native | ordinary | 1 | 6 | `1d8a1ee4895447b7` | 1 | 1 |
| `revert` | A | native | revert | 1 | 6 | `6055a9e55df0eb7d` | 1 | 1 |
| `main-c3` | A | native | ordinary | 1 | 3 | `1fc39939d58ac95c` | 3 | 3 |
| `lane-x-1` | A | native | ordinary | 1 | 7 | `aaecb32434cf0493` | 4 | 3 |
| `lane-x-2` | A | native | ordinary | 1 | 2 | `a004f4e517952b0a` | 1 | 1 |
| `lane-z-1` | A | native | ordinary | 1 | 4 | `9a0c73755b87ae60` | 2 | 1 |
| `cherry-pick` | A | native | cherry-pick | 1 | 4 | `27449bab1edabcb7` | 2 | 1 |
| `merge` | A | native | merge | 2 | 7 | `1f643aa2122b4649` | 4 | 3 |
| `lane-y-1` | A | native | ordinary | 1 | 3 | `c7a1cc4a1517935f` | 3 | 3 |
| `sync` | A | native | sync | 2 | 8 | `f490ab52cfd7fb87` | 2 | 2 |
| `delete` | A | native | ordinary | 1 | 9 | `5979346a32f5e110` | 1 | 1 |
| `undelete` | A | native | revert | 1 | 9 | `9eed960e69d1c82c` | 1 | 1 |
| `anchor-full` | A | native | ordinary | 1 | 13 | `1e26cf836cda8354` | 3 | 1 |
| `anchor-texts-added` | A | native | ordinary | 1 | 1 | `1d3849763034f055` | 1 | 1 |
| `anchors-plus` | A | native | ordinary | 1 | 29 | `87cd762b535e0a73` | 5 | 3 |
| `defaults-omitted` | A | native | ordinary | 1 | 4 | `c557d1397882f7eb` | 1 | 0 |
| `r4-register` | A | native | ordinary | 1 | 16 | `7ceced131ffc81f2` | 3 | 2 |
| `r4-claim` | A | native | ordinary | 1 | 9 | `2a48da3db6a77d11` | 1 | 0 |
| `r4-merge` | A | native | merge | 2 | 12 | `20d2ebfa6b50d5e0` | 2 | 1 |
| `q-define` | A | native | ordinary | 1 | 2 | `7440455f9d495de4` | 2 | 0 |
| `q-change` | A | native | ordinary | 1 | 2 | `23c5525d44274f09` | 1 | 2 |
| `q-lane` | A | native | ordinary | 1 | 2 | `5d4a7ab140bae95e` | 2 | 2 |
| `q-merge` | A | native | merge | 2 | 2 | `ad959ab654e2545d` | 2 | 1 |
| `trailers-json` | A | native | ordinary | 1 | 2 | `cc975c4a9ace52bb` | 2 | 2 |
| `anchor-full-hash-only` | C | native | ordinary | 1 | 13 | `1e26cf836cda8354` | 3 | 1 |
| `anchors-plus-hash-only` | C | native | ordinary | 1 | 29 | `87cd762b535e0a73` | 5 | 3 |
| `defaults-explicit` | H | native | ordinary | 1 | 4 | `c557d1397882f7eb` | 1 | 0 |
| `hand-edit` | A | foreign | ordinary | 1 | 11 | `6017ef6159c4170f` | 2 | 3 |
| `demoted` | A | demoted | ordinary | 1 | 2 | `26ffeb994a140e81` | 1 | 1 |
| `demoted-child` | A | native | ordinary | 1 | 1 | `eee95dbd316213c2` | 1 | 1 |
| `demoted-ops` | A | demoted | ordinary | 1 | 1 | `e54bead4d217a19b` | 1 | 1 |
| `checkpoint-first` | K | checkpoint | checkpoint | 0 | 24 | `4b8252e33b2bde05` | 7 | 0 |
| `checkpoint-first-sym` | K | checkpoint | checkpoint | 0 | 24 | `c829ba710544ab49` | 7 | 0 |
| `checkpoint-next` | K | checkpoint | checkpoint | 1 | 10 | `d8f319656e78eccd` | 3 | 3 |
| `checkpoint-undo` | K | checkpoint | checkpoint | 1 | 10 | `ce2aad40d718582c` | 3 | 3 |
| `foreign-root` | F | foreign | ordinary | 0 | 6 | `50a13d75db5cc44f` | 3 | 0 |
| `foreign-child` | F | foreign | ordinary | 1 | 1 | `e0961d7626ac6045` | 1 | 1 |
| `foreign-clock-behind` | F | foreign | ordinary | 1 | 1 | `c292998ba5a125e6` | 1 | 1 |
| `foreign-merge` | F | foreign | merge | 2 | 1 | `7554b0af32911f9c` | 1 | 1 |
| `b-root` | B | native | ordinary | 0 | 23 | `3a76e82c33297e93` | 7 | 0 |
| `b-foreign-root` | B | native | ordinary | 0 | 6 | `50a13d75db5cc44f` | 3 | 0 |
| `b-checkpoint-first` | B | native | checkpoint | 0 | 24 | `4b8252e33b2bde05` | 6 | 0 |
| `b-demoted` | B | native | ordinary | 1 | 2 | `26ffeb994a140e81` | 1 | 1 |
| `b-demoted-child` | B | native | ordinary | 1 | 1 | `eee95dbd316213c2` | 1 | 1 |
| `lane-t-1` | A | native | ordinary | 1 | 1 | `f0545204a3fc5e27` | 1 | 1 |
| `dropped-reencode` | A | native | ordinary | 1 | 1 | `df49ccee2eb26b63` | 2 | 2 |
| `dropped-texthunk` | A | native | merge | 2 | 1 | `4a579b7a36efd457` | 1 | 1 |
| `dropped-line` | D | native | ordinary | 1 | 6 | `1d8a1ee4895447b7` | 1 | 1 |
| `nc9-create` | N | native | ordinary | 0 | 2 | `cea1412e9ab71e91` | 2 | 0 |
| `nc9-revert` | N | native | revert | 1 | 1 | `b2ac54c23f4f24b4` | 1 | 1 |

Twins with one id: `anchor-full` = `anchor-full-hash-only`, `anchors-plus` = `anchors-plus-hash-only`, `defaults-omitted` = `defaults-explicit`, `root` = `b-root`; `demoted-child` = `b-demoted-child`, `demoted` = `b-demoted` (foreign id), `foreign-root` = `b-foreign-root`, `checkpoint-first` = `b-checkpoint-first`, `dropped-line` = `ordinary` (the `--- dropped` line in place of the body section; `ordinary`'s case is frozen and does not name its twin). `checkpoint-first-sym` has `checkpoint-first`'s item 10 and another id (item 9 is its own git id), and `demoted-ops` has the item 10 of `demoted-child` and `b-demoted-child` with its own foreign id. The table holds 51 cases.

## 6. Coverage

### 6.1 The gate-0 rows of [F14 §12.6]

| Row | Cases |
|---|---|
| `ordinary` | `ordinary` (one parent; `Klotho-Git-Head` and `Klotho-Git-Base`; a field, a status, a ledger line, a body, `edge cites … pin=`) |
| `merge` | `merge` (`conflict field.estimate class=FieldEdit`; clean keys from each side); also `r4-merge`, `q-merge` |
| `sync` | `sync` (8 entries against a residue of 1 key; `Klotho-Sync-Base`) |
| `revert` | `revert` (the inverse of `ordinary`), `undelete`, `nc9-revert` (the inverse of `nc9-create`) |
| `cherry-pick` | `cherry-pick` |
| foreign | `hand-edit` (one parent, no trailer: a CR LF file, reordered lines, a ledger line with a non-commit token, a removed node file); `foreign-root`, `foreign-child`, `foreign-clock-behind`; `foreign-merge` (item 10 from the typed merge) |
| import-checkpoint | `checkpoint-first` (no parent), `checkpoint-next` (a previous checkpoint as parent, `Klotho-Folded` n = 2), `checkpoint-undo` (n = 0, +) |
| + re-exports | `b-foreign-root` (a foreign commit with `Klotho-Foreign-Git`), `b-checkpoint-first` (an import-checkpoint commit with `Klotho-Head`, `Klotho-Folded`, `Klotho-Foreign-Git`), `b-demoted-child` (the child of a demoted parent with `Klotho-Parent`); `demoted`, `demoted-child`, `b-demoted` |
| + demotion | `demoted` (a rebuilt id that differs from `Klotho-Commit`) and its native re-export `b-demoted`; `demoted-ops` (a `Klotho-Ops` one above the counted entries while the rebuilt id equals `Klotho-Commit`: demoted without hashing, [F14 §10.9], §12.1; spec sync 2b) |
| anchors | `anchor-full` and `anchor-full-hash-only` (a `range` anchor and a `quote` anchor with an empty prefix, one id); + `anchors-plus` and `anchors-plus-hash-only` (a `symbol` anchor with a scope and an occurrence, a `lines` anchor with a window, an anchor with `pred` and `marker`, a Latin-1 text, a `heading` and a `file` anchor, a repin) |
| tombstones | `delete` (flagged and historical retained edges), `undelete`, `nc9-revert` (live → tombstone with empty reason and no replacement), `merge` (X1 landed from the absent state; + T3's tombstone carrying `conflict existence`), `lane-x-1`, `lane-x-2`, `hand-edit` (a foreign removal) |
| normalisation | `defaults-explicit` (explicit defaults in the image and a message part that N normalises: the same id as `defaults-omitted`); `foreign-root` (N_imp of CR LF and trailing SP), `foreign-child` (FF → U+FFFD), `demoted` and `b-demoted` (a message that keeps an old trailer paragraph) |
| order | `checkpoint-first` (FA holds all eight key classes; two nodes; a symmetric edge; a schema field and a named query) and `checkpoint-first-sym` (the symmetric edge written from the other endpoint: the same item 10) |
| + R4 | `r4-register` (a file node with `origin_pred`, `aliases` and `observed_blob`; a root node gaining a `path_moves` entry; a `relink` change), `r4-merge` (`conflict observation class=PathClaim` on two nodes) |
| + R5 | `q-define` (defined), `q-change` (changed and dropped), `q-merge` (`FieldEdit` on a definition and `DeleteVsModify` with an absent side) |
| + trailers | `trailers-json` (`Klotho-Actor: "[bot] ci"`, a `Klotho-Worktree` with an HT); `revert` and others without git provenance; every `b-*` case in the SHA-256 destination B |
| + dropped bodies | `dropped-line` (`ordinary`'s commit in destination D after the drop: #1's body written as the `--- dropped` line, the same `commit_id` as `ordinary`); `dropped-texthunk` (a body `TextHunk` with the side `dropped:6d1aec75…:secret`; its second parent is the support case `lane-t-1`); `dropped-reencode` (#1's file re-encoded after the drop, with no item-10 entry for it; the commit also changes #2's `estimate`, since no commit has an empty changeset, R-63 Q5) |

### 6.2 Specification sections

| Section | Cases |
|---|---|
| [F14 §3] tree, fan-out, modes and order | every `tree.lst` |
| [F14 §3.3] reuse, the dropped-bodies exception | `dropped-reencode` (a file re-encoded after the drop: a changed blob, no entry) |
| [F14 §4] marker | every tree; B's markers name sha256 |
| [F14 §6.3] provenance lines | every native tree; the override of an import-checkpoint (`b-checkpoint-first`) |
| [F14 §6.5] ledgers | `ordinary`, `revert`, `delete`, `undelete`, `trailers-json`, `hand-edit`, `checkpoint-*`, `b-checkpoint-first` |
| [F14 §6.8] a dropped body side | `dropped-texthunk` |
| [F14 §6.9] the dropped line | `dropped-line`, `dropped-reencode` |
| [F14 §8] refs row files | `checkpoint-*` |
| [F14 §9.1] superset | `hand-edit`, `defaults-explicit`, `foreign-*` (no provenance lines) |
| [F14 §10.1]–§10.2 commit bytes and identities | every case; an empty role (`<@klotho.invalid>`) in `b-demoted` and `b-checkpoint-first` |
| [F14 §10.3] separation of the trailer block | every native case; `demoted`, `b-demoted`, `demoted-ops` |
| [F14 §10.4]–§10.5 trailers and order | every native case; `Klotho-Parent` in `b-demoted-child`; `Klotho-Idem` in `ordinary`, `trailers-json` |
| [F14 §10.7] checkpoint commits | `checkpoint-*` |
| [F14 §10.9] classification | every case (`class`); demotion by an id mismatch (`demoted`) and by a `Klotho-Ops` mismatch without hashing (`demoted-ops`); a message part that fails [F07 §5.1] step 1 has no case ([F14 §12.6] asks for none) |
| [F14 §11.2] file transitions | `hand-edit` (live → absent), `merge` (absent → tombstone), `delete`, `undelete`; dropped bodies, whose hash is the body key (`dropped-line`, `dropped-reencode`, `dropped-texthunk`) |
| [F14 §12] carrier table | every case |
| [F07 §12.2]–§12.5 ids per kind | native, foreign, checkpoint and demoted cases |

## 7. Rows of `docs/spec/COVERAGE.md`

| Row | Fixture |
|---|---|
| 60-I2-Gate0 | `fixtures/carrier/*/` (§6.1) |
| 60-AR-Image | `fixtures/carrier/*/commit`, `new/`, `old/` |
| 60-AU-Image | `fixtures/carrier/anchor-full*/`, `anchors-plus*/` |
| R-4, R-10, R-11 | `fixtures/carrier/anchors-plus/`, `anchors-plus-hash-only/` |
| R-2, R-5, R-17 | `fixtures/carrier/r4-register/`, `r4-merge/` |
| F3 | `fixtures/carrier/q-define/`, `q-change/`, `q-merge/` |

## 8. Findings and gaps

Found while authoring and filed with the review; the last column gives each one's status after spec sync 2b (`docs/spec/reviews/spec-sync-2b.md`). The cases follow the settled text.

| # | Where | Finding or gap | Cases | Status |
|---|---|---|---|---|
| C-1 | [F07 §5.2], §5.3 | A native import applies N to the message part; if §5.2's refusal of a last paragraph that begins with `Klotho-` applied there, a demoted commit re-exported natively (its message keeps its old trailer paragraph, [F07 §12.5]) could never verify. The cases read N at a native import as steps 1–4 of §5.1, with only step 1 able to demote (§5.3's last paragraph); §5.3 should say so | `b-demoted` | settled by S2B-F-15 ([F07 §5.3]: a native import applies steps 1–4 of §5.1, only step 1 can fail, and no §5.2 refusal applies) |
| C-2 | [F14 §11.2] row live → absent | `repoint-or-flag` edges "stay with `flagged`"; [F08 §8.4.6]'s default policy keeps them flagged only when the source was an open blocker and removes them otherwise. The removed node of `hand-edit` is an unfinished blocker, so both readings agree here | `hand-edit` | settled by S2B-R-24 ([F14 §11.2]: each kind's `on_src` under its default policy; `repoint-or-flag` stays `flagged` only for an open blocker in the first parent's state); `hand-edit` holds under it |
| C-3 | [F14 §10.9], [F10 §7] | A native git commit whose `Klotho-Commit` the store already holds from another git commit of the same destination (a hand-written twin of an exported commit) is not addressed: `gitmap` maps one git id per commit and destination. The twins here sit in different destinations (`defaults-explicit` in H) | `defaults-explicit` | settled by S2B-R-25 ([F14 §10.9] "twin": nothing is appended; the first mapping stays and `image doctor` reports the twin); the twins here sit in different destinations, and `demoted-ops`'s commit Z is exported nowhere else |
| C-4 | [F14 §6.6], §9.1 | `checkpoint-first-sym` relies on reading a symmetric edge from its larger endpoint's file (`fixtures/moi/INDEX.md` §6 M-6) | `checkpoint-first-sym` | settled by S2B-R-22 ([F14 §6.6], §9.1 rule 10) |
| C-5 | `fixtures/canonical/` | Part 1 stored the named query `stale_blockers` as a bare query; [F14 §7.2.2] and [LQ/lexical §10.2] store the whole `define_stmt`. Corrected there (G-6 of its INDEX): `checkpoint-first`, `checkpoint-first-sym` and `checkpoint-next` have new ids | `checkpoint-*` | not routed: a record of a correction made in `fixtures/canonical/`, no specification change |
| C-6 | [F14 §12.6] row R4 | The `PathClaim` state of `r4-merge` follows [RULES/link-merge-rules] PC-001, PC-002 (each claiming node's observation key holds {base, ours, theirs} of its own composite); the case asserts the carriers, not the merge, and carries no merge rows | `r4-merge` | not routed: a note on what the case asserts, no specification change |

The project-kind status rule of spec sync 2b (S2B-F-19, `fixtures/moi/INDEX.md` §6 M-2) touches no case here: no carrier tree holds a project kind, and the `status:` lines of core kinds are unchanged.
