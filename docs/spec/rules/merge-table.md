# Merge table: key class → merge rule → conflict class

| Field | Value |
|---|---|
| Status | draft, pass 1 pending |
| Work package | WP-90 (R-MODEL); consumed by WP-91 (merge, sync, revert, cherry-pick, the recursive virtual base) and WP-94 (suites) |
| Sources | [AR §2.5] T5; [AR §2.7] T7; [AR §2.12] T12; [AR §3.1]–[AR §3.6] data model; [AR §4.3] ops; [AR §4.5] step 4 markers; [AR §4.6] item 10 key classes; [AR §5a.1]–[AR §5a.8] VCS, merge algorithm and taxonomy; [AR §5b.6] steps 3–4 import merges; [AR §5d.1]–[AR §5d.3] runtime state and node 40; [AR §13] `merge.strict`, `merge.policy.<kind>`; [40 §2.2]–[40 §2.4], [40 §5.5] (link rules, in [RULES/link-merge-rules]); [50 §4.4] named queries; [50 §8.1] F3, F18; [60 §2.5] schema as data; [60 §3.4] the recursive virtual base and GT6; [60 §4.2], [60 §4.4] the model's algorithm and comparison; [72 M4], [72 M5] |
| Format | [RULES/README] |
| Cited as | [RULES/merge-table]; a row as [RULES/merge-table MR-024] |

## 1. What this table decides

For every key of a three-way merge — a merge, a `sync`, a revert, a cherry-pick, a merge inside the recursive virtual
base, or an import merge — this file decides:

- which **merge class** the key belongs to (`field-class`, `edge-class`, `merge-classes`);
- which **rule** gives the merged value (`merge-rules`, with `status-lattice`, `existence-policy` and `auto-policy`);
- which **conflict or violation class** the rule emits, and whether the merge lands or stages (`class-map`,
  `validators`, `land-or-stage`);
- how the **base** is chosen when there are several LCAs (`virtual-base`);
- what happens to **runtime state** that is never merged: leases, markers, absorbed vectors (`runtime-effects`).

The R4 link classes (`identity`, `observation`, `alias-set`, `glob-set`, `pathmove-set`, `derived-existence`, `anchor`)
have their rules in [RULES/link-merge-rules]; this file assigns fields to them and runs them inside the same procedure.

The reference model evaluates the decision tables as data ([60 §4.2]: "the merge table transcribed as data,
owner-signed") over three materialised states, never over op folds; the engine must produce the same keys, values,
conflicts, violations and land-or-stage decision ([60 §4.4] item 5). The typed merge rules are never a configuration key
([AR §13] "Never a key"); only `merge.strict` and the policy data `merge.policy.<kind>` vary them, and the model
implements every allowed value (AP rows).

## 2. How to read a row

**Inputs.** A merge has a destination *dst* (the ref being merged into, or the left operand of a virtual merge) and a
source *src*. For one key k:

- **o** ("ours") is k's value in the state at tip(dst);
- **t** ("theirs") is k's value in the state at tip(src);
- **b** is k's value in the base state: the single LCA, the recursive virtual base (§11) or `--base`.

A key is a key of the canonical net changeset ([AR §4.6] item 10): a field `(uid, field)`, the status `(uid, status)`
with its resolution, a counter `(uid, field)`, the body `(uid, body)`, an edge `(src uid, kind, dst uid, disc)`, the
existence `(uid)`, the hierarchy `(uid) → (parent uid, order)`, a schema item, or a conflict value. The six observation
fields of an `artifact` are **one** merge key ([40 §2.2]). Each `applies_to` is one field key, and each
`measurement.env_*` field is its own field key ([F08 §9.3]).

**Values.** `absent` is a value. Two values are equal if and only if their canonical encodings ([F07]) are
byte-equal ([F12 §7.3]). A conflict value `{class, base, ours, theirs}` is a value like any other. On an existence key it
also carries its provisional side `prov` (`ours` or `theirs`, set by RS-008, RS-010 or RS-015 from the policy in force),
and a `live` side carries its node image ([F06 §6.2]); both are part of the value and of its equality ([F12 §6.3],
[F12 §7.3]). A conflict value that a `conflicted-key` row takes unchanged (MR-001, MR-003, MR-004) keeps all its fields,
`prov` included: its `prov` names a side of the merge that made it, never of this merge ([F12 §6.3]). Where a plain
value of a conflicted key is needed (derived state, validators, RE-009), the rules use its provisional value: the side
`prov` names on an existence key; on every other key `ours`, or `theirs` when `ours` is `absent` ([F12 §6.3]). When b is
a conflict value, the `conflicted-key` rows compare b, o and t by [F12 §5.4]'s ≈ instead: two conflict values with equal
class and `base` whose `ours` and `theirs` are exchanged (on an existence key, with opposite provisional sides) are also
equal, so a side that left its own merge's conflict unresolved matches the virtual base's conflict value in either
orientation (MC-001; spec sync 2b).

**Evaluation.** PR rows give the order: re-keys, then existence keys, then every other key. For a key of class C the
model evaluates the `conflicted-key` rows first if b, o or t is a conflict value, and otherwise the rows of C in table
order; the first row whose `case` holds decides `result`, `conflict` and `disposition`. Every class's rows are
exhaustive (the last row's case is `both` or `any`).

**Dispositions.**

- `clean`: the key takes `result` and nothing is recorded.
- `value`: a value conflict; the key holds a conflict value and the node gets `conflicted`; the merge lands unless
  strict (LS rows) ([AR §5a.8] "value conflict").
- `structural`: a structural violation; the merge never advances dst and stages on `merge/<dst>/from/<src>`
  ([AR §5a.8] "structural violation").
- `hint`: a log line; the merge lands.
- `gap`: the design has no rule; the model raises `SpecGap(<row>)` ([RULES/README] §5).
- `none`: the row emits nothing (procedure rows).

**Kinds in FC and EP rows.** `*` means every kind; `doc/section` is a `doc` node with `doc_kind = section`;
`area/root` is the root node of R4 (an `area` whose schema row says `uid_derivation = root-key`, [40 §2.4]). The most
specific row wins: `area/root` over `area` over `*`.

**Basis.** `design`, `derived`, `proposed`, `gap` as defined in [RULES/README] §5. Every `proposed` and `gap` row
cites the open point that explains it.

## 3. Merge classes

<!-- table: merge-classes -->
| row | class | key_class | rules_file | basis | source | note |
|---|---|---|---|---|---|---|
| MC-001 | `conflicted-key` | conflict | merge-table | derived | [AR §4.6] item 10; [AR §5a.7] step 1; [60 §3.4] | Pre-class: its rows run before the key's own class whenever b, o or t is a conflict value, so conflict values merge like other values and the recursive-virtual-base rule of [60 §3.4] has one home. When b is a conflict value, its cases compare by [F12 §5.4]'s ≈ (§2; spec sync 2b). |
| MC-002 | `scalar` | field | merge-table | design | [AR §2.7]; [AR §5a.7] step 4 row "enum / number scalar" | Whole-value three-way merge: enums, numbers, booleans, refs, commit refs, paths, oids, symbols, single-line strings, and the list and struct values FC rows mark atomic. |
| MC-003 | `owner` | field | merge-table | design | [AR §2.7]; [AR §5a.7] step 4 row "owner-authority fields" | `owner_quote`: `main` wins when dst is `main`, otherwise `OwnerFieldEdited`. The scope of "owner-authority fields" is [OP-1]. |
| MC-004 | `authority` | field | merge-table | design | [AR §5a.7] step 4 row "owner-authority fields"; [AR §3.1] | The `authority` column: the owner rule when the value `owner` is involved, the scalar rule otherwise. |
| MC-005 | `status` | status | merge-table | design | [AR §2.7]; [AR §5a.7] step 4 row "status"; [AR §4.6] item 10 | Status and resolution are one key; the per-kind merge order is in `status-lattice`. |
| MC-006 | `counter` | counter | merge-table | design | [AR §2.7]; [AR §5a.7] step 4 row "counter"; [AR §3.1] | Fields whose merge rule is `Incr`; never conflicts. |
| MC-007 | `set` | field | merge-table | design | [AR §2.7]; [AR §5a.7] step 4 row "set" | Add-wins with removals relative to the base; never conflicts. |
| MC-008 | `text` | field, body | merge-table | design | [AR §2.7]; [AR §5a.7] step 4 row "text" | Line diff3 against the base: multi-line text fields and every body except doc sections. |
| MC-009 | `section-text` | body | merge-table | design | [AR §5a.7] step 4 row "text" | Bodies of doc sections: text plus the removed-text guard. |
| MC-010 | `hierarchy` | hierarchy | merge-table | design | [AR §2.7]; [AR §5a.7] step 4 row "parent / order"; [AR §4.6] item 10 | The key (uid) → (parent uid, order), merged by the per-key three-way rule with a cycle repair (RS-007 `threeway`; [AR §11] OQ-A-13). [AR §2.7] T7's wording of this class is edited at WP-81a. |
| MC-011 | `existence` | existence | merge-table | design | [AR §2.5]; [AR §5a.7] step 4 row "existence"; [AR §5d.3] | Nodes of kinds whose uid derivation is `random`. |
| MC-012 | `edge` | edge | merge-table | design | [AR §3.3]; [AR §5a.7] step 4 rows "structural edge …", "supersedes", "pinned_commit" | Every edge kind except `parent` (hierarchy) and `at` (anchor). Value: present with its properties, or absent. |
| MC-013 | `schema-item` | schema | merge-table | design | [AR §2.12]; [AR §5a.7] step 4 row "schema"; [60 §2.5] "Schema as data" | One row of a schema table: a kind, a field of a kind, an enum value of a field, an edge kind, or a policy row ([F08 §8.5.6]; spec sync 2b). |
| MC-014 | `query` | schema | merge-table | design | [50 §4.4]; [50 §8.1] F3; [AR §5a.7] step 4 row "R5 named-query definition" | One project named query, an atomic value (signature, shape, budget, text). |
| MC-015 | `identity` | field | link-merge-rules | design | [40 §2.2]; [40 §2.11] R-2 | Immutable identity inputs of derived-uid nodes. |
| MC-016 | `observation` | field | link-merge-rules | design | [40 §2.2]; [40 §5.5]; [40 §2.11] R-2 | The artifact observation composite: one merge key over `path`, `oid`, `bytes`, `observed_git`, `observed_blob`, `relink`. |
| MC-017 | `alias-set` | field | link-merge-rules | design | [40 §2.2]; [40 §5.5] | `aliases`: add-wins, plus the pre-composition paths of a composition. |
| MC-018 | `glob-set` | field | link-merge-rules | design | [40 §2.4]; [40 §5.5]; [72 M5] | Path globs: add-wins, entries composed through the other side's directory moves. |
| MC-019 | `pathmove-set` | field | link-merge-rules | design | [40 §2.4]; [40 §5.5]; [40 §2.11] R-5 | The root node's `path_moves`: add-wins union. |
| MC-020 | `derived-existence` | existence | link-merge-rules | design | [40 §2.3]; [40 §5.5]; [40 §2.11] R-3 | Nodes of kinds whose uid derivation is `file-key` or `root-key`. |
| MC-021 | `anchor` | edge | link-merge-rules | design | [40 §2.7]; [40 §5.5]; [40 §2.11] R-4, R-10 | `at` edges: the anchor uid is the discriminator and the value is the anchor selector block. |
| MC-022 | `derived` | none | none | design | [AR §3.5]; [AR §3.4] I9; [AR §5a.7] step 5 | Derived columns and flags are never merged; they are recomputed from the merged primary data (RE-009). |
| MC-023 | `runtime` | none | merge-table | design | [AR §5d.1]; [AR §3.4] I36′ | Store-level runtime state is never merged; its merge effects are the RE rows. |
| MC-024 | `none` | none | none | derived | [AR §3.1]; [AR §4.6] "Not hashed" | Bookkeeping columns and virtual fields that are not keys of the canonical changeset. |

## 4. Cases and results

<!-- table: cases -->
| row | case | classes | definition |
|---|---|---|---|
| CS-001 | `same` | * | o = t. Two `absent` values are equal. An empty value is `absent` in every state the rules read or produce: the empty text, the empty set and a counter of 0 are never values ([F08 §5.3], [F08 §6.2]; an empty body is no body, [F08 §7.2]). |
| CS-002 | `ours-only` | * | o ≠ b and t = b. |
| CS-003 | `theirs-only` | * | t ≠ b and o = b. |
| CS-004 | `both` | * | o ≠ b, t ≠ b and o ≠ t. After `same`, `ours-only` and `theirs-only` it is the only case left, so a class whose last row is `both` or `any` is exhaustive. |
| CS-005 | `any` | counter, set, hierarchy, alias-set, glob-set, pathmove-set | Always true. |
| CS-006 | `base-conflicted` | conflicted-key | b is a conflict value, o ≉ b, t ≉ b and o ≉ t (≈ of [F12 §5.4], §2): both sides changed the key since a conflict-valued base, to different values ([F12 §5.4] RVB-4). In practice the recursive virtual base of a criss-cross holds a conflict value on this key ([60 §3.4]). |
| CS-007 | `both-forward-comparable` | status | `both`, and: neither o nor t is a side state (SL `side = yes`); b is `absent` or a non-side state; b < o and b < t in the kind's merge order (the transitive closure of the SL `covers` relation). For this comparison an absent status key on a live task with definite `open/none` stands for `open`. Genuine absence, including a missing or deleted base task, lies below every non-side state. Key equality and conflict values retain canonical absence; o and t have different statuses; and those two statuses are comparable. Resolutions travel with their status and play no part in the order. |
| CS-008 | `dst-main-changed` | owner | dst is the ref `main` (never true inside a virtual merge, VB-007) and o ≠ t. |
| CS-009 | `dst-main-owner-involved` | authority | dst is the ref `main` (never inside a virtual merge), o ≠ t, and at least one of b, o, t is `owner`. |
| CS-010 | `both-owner-involved` | authority | `both`, and at least one of b, o, t is `owner`. |
| CS-011 | `both-diff3-clean` | text, section-text | `both`, and diff3 of (b, o, t) over the line diff of [F12] has no conflicting hunk and its result is at most 65,536 bytes, the bound of a text value and of a body ([F12 §7.5] "Length"; [F08 §5.3], [F08 §7.2]); `absent` is read as the empty text. A clean diff3 whose result is longer falls to the class's `both` row (`TextHunk`). On a body key, it also needs that none of b, o and t is a dropped body, a hash in the store's dropped set (PR-016; [F06 §8.1] DB-1): a dropped body has no readable lines, so diff3 is not run and the key falls to the class's `both` row, a `TextHunk` whose sides are the three hashes, as a result over the length bound does ([F12 §7.5] "A dropped body"; spec sync 3). Every other case of a body key compares hashes and reads no dropped set. |
| CS-012 | `both-guard-fail` | section-text | `both-diff3-clean`, and the removed-text guard fails for the diff3 result R: for S = o or S = t, the multiset of S's lines minus the multiset of R's lines is not contained in the multiset of b's lines (text a side had, the merge dropped, and the base never held). |
| CS-013 | `threeway-skipped` | hierarchy | RS-007's cycle repair reset this key to b in its step (1), or, under strict, skipped this two-sided key's three-way value in its step (2) (13.3 (b)); MR-039 stages it. A key whose value and fallback have the same parent, an order-only key among them, is never reset, and a key equal in b, o and t is never `threeway-skipped` (RS-007; [AR §11] OQ-A-13). |
| CS-014 | `deleted-vs-modified` | existence, derived-existence | b is live; one side's value is deleted; the other side's value is live, and that side changed at least one other key of the same uid since the base: a field, status, counter, body or hierarchy key of the uid, or an out-edge key whose source is the uid. In-edges belong to their sources and do not count; they meet VA-004 or become tombstone references ([AR §5d.3]). |
| CS-015 | `both-created` | existence | b is `absent`, and o and t are both live: one uid created on both sides. |
| CS-016 | `both-present` | edge, anchor | `both`, and o and t are both present: they differ only in their properties or anchor selectors. |
| CS-017 | `both-strengthen` | schema-item | `both`, and at least one of the changes b → o and b → t is a strengthening: any change other than adding a kind, a field or an enum value ([AR §2.12]). |
| CS-018 | `dropped-vs-modified` | query | `both`, and exactly one of o and t is `absent`: a `DROP QUERY` on one side and a change on the other. |
| CS-019 | `both-same-ast` | query | `both`, o and t are both definitions, and their canonical-AST hashes over the portable form are equal ([50 §4.4]). The following procedure applies only to the initial ordinary merge comparison and to its reconstruction or eligible refresh under [F12 §9.4] ([LQ/canonical-ast §7.2]). For that ordinary comparison, the whole o and t items each differ from b and from each other (CS-004), and b may be absent. For the initial ordinary comparison, bind both authored portable `DEFINE` forms in their recorded grammar versions against the same schema selected by the merge. For its reconstruction, use those versions and the same schema selected by continuation step 1 for both forms. For an eligible step-3 refresh, bind the same two authored alternatives against the same overlaid schema. In each of these ordinary binds, use [LQ/canonical-ast §5.4]'s reserved `parent` handling, spelling-category priority and direction, and compare display names ASCII-case-insensitively. In those ordinary binds, E119 applies when a written display lookup matches multiple distinct active declarations or when an otherwise unique lookup resolves to a declaration whose canonical display another distinct active declaration shares ([LQ/errors §5.3]). In this ordinary comparison, compare the hashes only after both bindings succeed. Other operations use the opening rule. |

<!-- table: results -->
| row | result | definition |
|---|---|---|
| RS-001 | `take-o` | The key's value is o. |
| RS-002 | `take-t` | The key's value is t. |
| RS-003 | `join` | The greater of o and t in the kind's merge order; the resolution travels with the status that wins. |
| RS-004 | `sum` | o + t − b, each `absent` read as 0, in checked i64 arithmetic; a sum of 0 is `absent` ([F07 §6.3], [F08 §6.2]). An overflow is a specification finding: the model panics. |
| RS-005 | `union3` | (b ∩ o ∩ t) ∪ (o − b) ∪ (t − b), each `absent` read as the empty set: an element survives unless a side removed it, and an element either side added is kept. Sorted as the set type's canonical encoding requires; an empty result is `absent` ([F08 §5.3]). |
| RS-006 | `diff3` | The merged text of the clean diff3 of CS-011; an empty result is `absent`, for a text field and for a body alike ([F12 §7.5] "Empty result"). |
| RS-007 | `threeway` | Computed once per merge, `sync`, virtual merge ([F12 §5.3] VM-7), revert and cherry-pick, after the re-key (PR-007) and over the re-keyed states. It decides the hierarchy key of every merged node, a node live in the result with no existence policy — not a node whose existence key an automatic side (AP-002, AP-003) decides on MR-002 or MR-005 while its flat sides are one live and one deleted, or on ordinary plain artifact LM-010 without a command override: that node is taken whole from that side, live with its keys or deleted, and counts as a node an existence policy fixed (PR-007; the owner's ruling R-109 of 2026-10-20) — ([F12 §7.4]; [AR §11] OQ-A-13: K2 with the exactness fixes F1 to F5; [OP-15]; [OP-35]). Its inputs are b, o and t (for a revert or a cherry-pick, those of its DM row), the effective strict and the origins (PR-016). **Values** (OQ-A-13 F3, 13.2 (a)). Values compare canonically. On a side where the node is not live the key holds `absent`, which equals no live value: a live root with no order is not `absent`. A key is touched on side S when S's value differs from b's. **Three-way.** The key takes o's value when o = t, t's when o = b, and o's when t = b. Otherwise the key is *two-sided*, and every other key is *determined*. **A reparent beats a reorder** (13.5 (b)). When b, o and t are live and exactly one side's value is order-only by state (its parent is b's, its order is not), a two-sided key takes the other side's value, whatever the origins; a revert and a cherry-pick included. **The later origin** (MR-040). Otherwise the side whose value has the later origin wins, t's on equal origins. **Origin** (13.4 (a)). The origin of a value is the (hlc, commit id) of the commit that produced it; ε gives (0, 0). The walk from a side's tip passes to the first parent over a commit whose net changeset leaves the key's (live, flat) value unchanged, and to the second parent at a two-parent commit that changed the key and holds its second parent's value. Any other commit that changed the key (a move, a revert, a delete or a revival) produced it. The commit a `merge --continue` lands is walked by the same rules, by state: a resolution whose value equals a parent's passes that parent's origin on, `base` included, and one whose value equals neither parent's produced the value (13.4 (a) read by state, the owner's ruling R-20 of 2026-10-12). The walk reads no `Resolve` choice, which is neither hashed nor exported ([F07 §11]; [F12 §6.7]), so two stores that hold the same commits compute the same origins ([F12 §5.6]). For a revert or a cherry-pick of C, src's origin is C's. In a virtual merge, dst's origin is the latest among the folded LCAs that hold the value, and (0, 0) when none does (VB-011). A both-same key's origin is the later of its two sides' (F2). **Cycle repair.** The result must be a forest. A node an existence policy fixed, and a tombstone, keeps its copied value and is never moved; a parent that is no result node ends a chain. Only a key whose value and fallback differ in parent takes part: order alone closes no cycle. The fallback is the other side's value for a two-sided key and b's for a determined key. **Step (1)** (F1, F4). While no choice of the two-sided keys gives a forest, let U be the nodes from which every choice leads into a cycle. Among the determined keys of U that lie on a cycle of the option graph restricted to U (F1), one is reset to b, by these tie-breaks in order: for a revert or a cherry-pick, a key only C changed; a one-sided key before a both-same one; a key whose b value's parent is a root or outside U; the latest origin, src's on equal origins; the least uid. That key is `threeway-skipped` (CS-013), and MR-039 stages it, silently inside a virtual merge. A cycle with no such key (only fixed nodes, untouched keys, keys whose value and fallback have the same parent, two-sided keys and keys already reset) is left as it is, and VA-005 stages it as `HierarchyCycle` (F4). **Step (2).** Then the two-sided keys are taken in ascending origin of their three-way value, least uid on a tie. Each keeps that value unless it leaves a node unable to reach a root that could before; otherwise it takes the other side's value. Outside strict, a key whose three-way value has a parent not live in the result, while the other side's value has a live parent or none, tries the other side's value first. **A skipped two-sided value** (13.3 (b)). A two-sided key that ends at the other side's value this way lands there. The reply carries one `MoveSkipped` hint (HT-004) naming the key, the side whose value landed and the reason (`cycle` or `dead-parent`), in canonical key order before V13's hints; there is none inside a virtual merge (VB-019). Under strict (`--strict` or `merge.strict`: a merge's, a `sync`'s, a step-0 sync's, or the staged group's of a continue; never a revert, a cherry-pick or a virtual merge), a `cycle` key is `threeway-skipped` instead: MR-039 stages it, the candidate holding the other side's value. Under strict the dead-parent preference is off, so the three-way value stays and VA-004 stages its `DanglingEdge`. **Guarantees** (F5, 13.2 (a)). Every key lands at its three-way value or, for a two-sided key, at the other side's value. A merge stages a `HierarchyCycle` on a key untouched on one side only when no forest keeps every such key at the other side's value (I25′ for hierarchy keys). The forest guarantee covers `HierarchyCycle` only: a `Cycle` (VA-003) or `DepthExceeded` (VA-005) that a two-sided choice causes stages as the validators find it. A merge whose base's commit is tip(dst) lands t's hierarchy, and a revert or a cherry-pick of a commit with no hierarchy entry lands o's. A key equal in b, o and t keeps its value and is never `threeway-skipped`, as [F12 §7.2] asks. |
| RS-008 | `policy` | `DeleteVsModify` on the existence key. The key holds the conflict value {DeleteVsModify, base b, ours o, theirs t}. The node's other keys take, provisionally, the values of the side the policy names: `delete-wins`, the deleting side (the node is deleted and keeps only its retained out-edges, [AR §3.4] I39′); `resurrect`, the modifying side (the node is live with that side's keys); `none`, dst's side. The policy is the kind's EP row unless `--policy` or `merge.policy.<kind>` overrides it (AP rows). In ordinary plain artifact LM-010, the value is emitted under the default or a provisional policy. An explicit `--policy` takes priority over every destination policy and emits this value even when an automatic side would choose the same provisional state (R-1061). No other conflict is emitted for the node's keys. A `live` side of the conflict value carries that side's node image, its value keys only ([F06 §6.2] `snap` = 1). A `resolve --take` towards a live side restores the value keys from that image, and the node's hierarchy key and out-edges from that side's state at the merge M that made the conflict value (the state of M's first parent for `ours`, of its second parent for `theirs`; a value a merge carried unchanged from a side is traced back to the merge that made it, [F12 §6.5]), as ordinary `Move`, `AddEdge` and `SetEdgeProps` ops of the `Resolve` commit, under the write path's checks ([F12 §6.5]; [OP-5]). |
| RS-009 | `conflict-value` | The key holds the conflict value {class, base b, ours o, theirs t}, the class taken from the row's `conflict` cell; the node gets `conflicted` (RE-008). |
| RS-010 | `conflict-as-class` | As `conflict-value`, with base b′, ours flat(o) and theirs flat(t) ([F12 §5.4] RVB-4): b′ is the `base` field of the conflict value b, and flat(v) is v when v is plain and v's provisional value ([F12 §6.3], §6.4) when v is itself a conflict value, so a conflict value never nests. Its class is found by evaluating the key's own class rows on (b′, flat(o), flat(t)), skipping every row whose disposition is not `value`: the first matching row's `conflict` cell is the class, or the class of b when no such row matches ([OP-18]). When the class is `DeleteVsModify` on an existence key and exactly one of flat(o), flat(t) is live, the node's other keys take RS-008's provisional state; otherwise they merge key by key as [F12 §6.3] states (the owner's ruling R-43 of 2026-10-13, OI-1g). The conflict value's provisional side is the side RS-008's policy names when exactly one of flat(o), flat(t) is live, and `ours` otherwise ([F12 §5.4], [F12 §6.3]). |
| RS-015 | `conflict-plain-base` | As `conflict-value`, with base b, ours flat(o) and theirs flat(t) (flat as in RS-010): b is plain and at least one of o, t is a conflict value ([F12 §5.4] "A plain base with a conflict-valued side"). Its class is found by evaluating the key's own class rows on (b, flat(o), flat(t)), skipping every row whose disposition is not `value`: the first matching row's `conflict` cell is the class, or, when no such row matches, the class of the side that holds a conflict value (o's when both do). On an existence key, the node's other keys and the conflict value's provisional side follow RS-010's last two sentences. The conflicted side's own conflict value stays readable as the `old` of the new `Conflict` op ([F12 §6.4]). |
| RS-011 | `keep-defined` | `DeleteVsModify` on a named query: the modified definition stays provisionally, and the key's conflict value records {base b, ours o, theirs t}. |
| RS-012 | `stage-take-o` | A structural violation: the staged candidate carries o for this key, and the merge commit on the staging ref holds one `Violation` op naming the key and b, o, t. |
| RS-013 | `stage-diff3` | A structural violation after a clean diff3: the staged candidate carries the diff3 result (`absent` when empty, as RS-006), and a `Violation` op names the key and b, o, t. |
| RS-014 | `gap` | No rule is specified: the model raises `SpecGap(<row id>)`. |

## 5. The merge rules

Rows are grouped by class; within a class the first matching row wins.

<!-- table: merge-rules -->
| row | class | case | result | conflict | disposition | basis | source | note |
|---|---|---|---|---|---|---|---|---|
| MR-001 | `conflicted-key` | `same` | `take-o` | - | clean | design | [60 §3.4]; [AR §5a.7] step 1; [F12 §5.4] RVB-1 | Two sides holding the same value never conflict, whatever the base holds: "resolved identically never conflict". A conflict value held by both sides stays, and no new `Conflict` op is emitted. Over a conflict-valued base the sides compare by ≈ (§2), so two exchanged orientations of one conflict are the same (spec sync 2b). On an existence key, the value is taken unchanged with its `prov` ([F12 §6.3]), and the node's other keys still merge key by key: with the value attached when its provisional value is live, and as a tombstone merge ([AR §3.4] I39′) when it is deleted ([F12 §6.3]; the owner's ruling R-43 of 2026-10-13, OI-1g). |
| MR-003 | `conflicted-key` | `ours-only` | `take-o` | - | clean | derived | [AR §5a.7] step 4; [AR §3.4] I25′; [F12 §5.4] RVB-3 | src did not touch the key since the base: dst's value stays. At a real LCA: a conflict value landed on dst stays, and a resolution made on dst stays. Over a conflict-valued (virtual) base: dst resolved it and src still holds the base's conflict value, in either orientation (≈, §2; spec sync 2b), so dst's resolution stands ([OP-18]). On an existence key, the value is taken unchanged with its `prov` ([F12 §6.3]), and the node's other keys still merge key by key: with the value attached when its provisional value is live, and as a tombstone merge ([AR §3.4] I39′) when it is deleted ([F12 §6.3]; the owner's ruling R-43 of 2026-10-13, OI-1g). |
| MR-004 | `conflicted-key` | `theirs-only` | `take-t` | - | clean | derived | [AR §5a.7] step 4; [AR §3.4] I25′; [F12 §5.4] RVB-2 | dst did not touch the key since the base: src's value lands. At a real LCA: a conflict value landed on src is carried to dst (into `main` only as PR-003 allows), and a resolution made on src lands. Over a conflict-valued (virtual) base: src resolved it and dst still holds the base's conflict value, in either orientation (≈, §2; spec sync 2b), so src's resolution lands ([OP-18]). On an existence key, the value is taken unchanged from src with its `prov` ([F12 §6.3]), and the node's other keys still merge key by key: with the value attached when its provisional value is live, and as a tombstone merge ([AR §3.4] I39′) when it is deleted ([F12 §6.3]; the owner's ruling R-43 of 2026-10-13, OI-1g). |
| MR-002 | `conflicted-key` | `base-conflicted` | `conflict-as-class` | - | value | design | [60 §3.4]; [AR §2.7]; [AR §5a.7] step 1; [F12 §5.4] RVB-4; [OP-18] | The base holds a conflict value and both sides changed the key since it, to different values: "two sides that resolved a criss-cross differently always conflict". A side that still holds the base's conflict value did not touch the key, so MR-003 or MR-004 decides it first (I25′). The class, the sides and the base come from RS-010. |
| MR-005 | `conflicted-key` | `both` | `conflict-plain-base` | - | value | derived | [F12 §5.4] "A plain base with a conflict-valued side"; [AR §5a.7]; [OP-18] | A plain base, both sides changed the key, and at least one side holds a conflict value. The design has no rule; [F12 §5.4] states RVB-4's flat form over the plain base (review pass 1, P1-21), so no merge input reaches `SpecGap`. The class, the sides and the base come from RS-015. |
| MR-006 | `scalar` | `same` | `take-o` | - | clean | design | [AR §5a.7] step 4 row "enum / number scalar" | "equal → take". |
| MR-007 | `scalar` | `ours-only` | `take-o` | - | clean | design | [AR §5a.7] step 4 row "enum / number scalar"; [AR §3.4] I25′ | "one side = base → take the other". |
| MR-008 | `scalar` | `theirs-only` | `take-t` | - | clean | design | [AR §5a.7] step 4 row "enum / number scalar"; [AR §3.4] I25′ | As MR-007. |
| MR-009 | `scalar` | `both` | `conflict-value` | FieldEdit | value | design | [AR §5a.7] step 4 row "enum / number scalar"; [AR §5a.8] | `FieldEdit{base, ours, theirs}`. |
| MR-010 | `owner` | `same` | `take-o` | - | clean | design | [AR §5a.7] step 4 row "owner-authority fields" | - |
| MR-011 | `owner` | `dst-main-changed` | `take-o` | - | clean | design | [AR §5a.7] step 4 row "owner-authority fields"; [AR §5d.2] | "`main` wins when dst = main": an edit of an owner field never reaches `main` through a merge. Nothing records the dropped change ([OP-1]). |
| MR-012 | `owner` | `ours-only` | `take-o` | - | clean | derived | [AR §3.4] I25′; [OP-1] | dst is not `main`: a one-sided change lands, because I25′ forbids a conflict on a key one side did not touch; "otherwise conflict" is read as "both changed". |
| MR-013 | `owner` | `theirs-only` | `take-t` | - | clean | derived | [AR §3.4] I25′; [AR §5d.2]; [OP-1] | As MR-012; this is how an owner ruling written on `main` reaches a lane at `sync`. |
| MR-014 | `owner` | `both` | `conflict-value` | OwnerFieldEdited | value | design | [AR §5a.7] step 4 row "owner-authority fields"; [AR §5a.8] | dst is not `main`. |
| MR-015 | `authority` | `same` | `take-o` | - | clean | design | [AR §5a.7] step 4 row "owner-authority fields" | - |
| MR-016 | `authority` | `dst-main-owner-involved` | `take-o` | - | clean | design | [AR §5a.7] step 4 row "owner-authority fields" | "`authority = owner`": `main` wins. |
| MR-017 | `authority` | `ours-only` | `take-o` | - | clean | derived | [AR §3.4] I25′ | - |
| MR-018 | `authority` | `theirs-only` | `take-t` | - | clean | derived | [AR §3.4] I25′ | - |
| MR-019 | `authority` | `both-owner-involved` | `conflict-value` | OwnerFieldEdited | value | design | [AR §5a.7] step 4 row "owner-authority fields"; [AR §5a.8] | dst is not `main`. |
| MR-020 | `authority` | `both` | `conflict-value` | FieldEdit | value | derived | [AR §5a.7] step 4 row "enum / number scalar" | Neither side nor the base is `owner`: the scalar rule. |
| MR-021 | `status` | `same` | `take-o` | - | clean | design | [AR §5a.7] step 4 row "status" | - |
| MR-022 | `status` | `ours-only` | `take-o` | - | clean | derived | [AR §3.4] I25′; [AR §5d.2] | A one-sided change lands, backward moves included. A recorded reopen lands when the other side keeps the full base pair. |
| MR-023 | `status` | `theirs-only` | `take-t` | - | clean | derived | [AR §3.4] I25′ | As MR-022. |
| MR-024 | `status` | `both-forward-comparable` | `join` | - | clean | design | [AR §5a.7] step 4 row "status"; [AR §5d.2] | Join two changed sides that advance from their actual base under CS-007. From `reopened`, `in_progress` vs `done` takes the `done` pair, including its resolution. |
| MR-025 | `status` | `both` | `conflict-value` | StatusFork | value | design | [AR §5a.7] step 4 row "status"; [AR §5a.8]; [AR §3.2]; [OP-3] | Side state vs forward move, incomparable states (`confirmed` vs `refuted`), `reopened` vs `done` when both changed from a live `open` base, `present` vs `removed`; also one status carried with two different resolutions ([OP-3]). |
| MR-026 | `counter` | `any` | `sum` | - | clean | design | [AR §5a.7] step 4 row "counter"; [AR §2.7] | "sum of both deltas over base"; never conflicts (X11). |
| MR-027 | `set` | `any` | `union3` | - | clean | design | [AR §5a.7] step 4 row "set" | "add-wins union with removals relative to base"; never conflicts. |
| MR-028 | `text` | `same` | `take-o` | - | clean | design | [AR §5a.7] step 4 row "text" | - |
| MR-029 | `text` | `ours-only` | `take-o` | - | clean | derived | [AR §3.4] I25′ | - |
| MR-030 | `text` | `theirs-only` | `take-t` | - | clean | derived | [AR §3.4] I25′ | - |
| MR-031 | `text` | `both-diff3-clean` | `diff3` | - | clean | design | [AR §5a.7] step 4 row "text"; [OP-13] | "line diff3 against the base blob", over [F12]'s line diff. |
| MR-032 | `text` | `both` | `conflict-value` | TextHunk | value | design | [AR §5a.7] step 4 row "text"; [AR §5a.8]; [F12 §7.5] "Length", "A dropped body"; [F06 §8.1] DB-7 | The conflict value holds the three whole texts; packs render the base text (N15). Also reached by a clean diff3 whose result exceeds 65,536 bytes (CS-011; [F12 §7.5] "Length"), and on a body key whenever b, o or t is a dropped body, where diff3 is not run: the sides are the three hashes, and a dropped side renders as [F06 §8.1] DB-6 says (CS-011; spec sync 3). |
| MR-033 | `section-text` | `same` | `take-o` | - | clean | design | [AR §5a.7] step 4 row "text" | - |
| MR-034 | `section-text` | `ours-only` | `take-o` | - | clean | derived | [AR §3.4] I25′ | - |
| MR-035 | `section-text` | `theirs-only` | `take-t` | - | clean | derived | [AR §3.4] I25′ | - |
| MR-036 | `section-text` | `both-guard-fail` | `stage-diff3` | RemovedTextNotInBase | structural | design | [AR §5a.7] step 4 row "text"; [AR §5a.8]; [OP-14] | "`doc.section` bodies also run the removed-text guard"; the guard's formula (CS-012) is [OP-14]. |
| MR-037 | `section-text` | `both-diff3-clean` | `diff3` | - | clean | design | [AR §5a.7] step 4 row "text" | - |
| MR-038 | `section-text` | `both` | `conflict-value` | TextHunk | value | design | [AR §5a.7] step 4 row "text"; [F12 §7.5] "A dropped body"; [F06 §8.1] DB-7 | The guard runs only on a clean diff3; a `TextHunk` value keeps all three texts and drops nothing. Also reached by a clean diff3 whose result exceeds 65,536 bytes (CS-011), and whenever b, o or t is a dropped body: diff3 is not run, so neither MR-036's guard nor MR-037 applies, and the sides are the three hashes (CS-011; spec sync 3). |
| MR-039 | `hierarchy` | `threeway-skipped` | `threeway` | HierarchyCycle | structural | design | [AR §5a.7] step 4 row "parent / order"; [AR §5a.8]; [AR §11] OQ-A-13; [OP-15]; [OP-35] | "a cycle-creating move is skipped and logged": a key that RS-007's cycle repair resets in its step (1) stages `HierarchyCycle`, which is structural, so the merge stages. A two-sided key whose three-way value would close a cycle lands at the other side's value with a `MoveSkipped` hint (HT-004) and reaches this row only under strict (13.3 (b)). An order-only key is never reset (RS-007). OQ-A-6 and OQ-A-11, which decided the replay this row stated before, are history ([OP-35]). |
| MR-040 | `hierarchy` | `any` | `threeway` | - | clean | design | [AR §2.7]; [AR §5a.7] step 4 row "parent / order"; [AR §11] OQ-A-13; [OP-35] | Two different values of one key do not conflict: the side whose value has the later origin wins, t's on equal origins (13.4 (a)), and a change of parent beats a concurrent order-only change (13.5 (b)). A commit that holds a parent's value passes that value's origin on (a sync, a merge into `main`, and a resolution whose value equals a parent's, whatever its choice); a move, a revert and a resolution whose value equals neither parent's produce a new one, so a side's own earlier move keeps its origin against a third branch (RS-007). |
| MR-041 | `existence` | `same` | `take-o` | - | clean | design | [AR §5a.7] step 4 row "existence" | Both live, or both deleted with the same reason and replacement. |
| MR-042 | `existence` | `deleted-vs-modified` | `policy` | DeleteVsModify | value | design | [AR §2.5]; [AR §5a.7] step 4 row "existence"; [AR §5d.3] | "`main` modified #40 → `DeleteVsModify` conflict value"; the provisional state follows EP and AP rows. |
| MR-043 | `existence` | `ours-only` | `take-o` | - | clean | design | [AR §2.5]; [AR §5d.3] | Deleted on dst while src only read the node: the delete wins ("`main` only read #40 → delete wins"). Also a creation or an `Undelete` on one side. |
| MR-044 | `existence` | `theirs-only` | `take-t` | - | clean | design | [AR §2.5]; [AR §5d.3] | As MR-043, from src. |
| MR-045 | `existence` | `both-created` | `stage-take-o` | IdCollision | structural | proposed | [AR §2.4]; [AR §5a.8]; [OP-27] | Two random 128-bit uids created on two sides are equal only by a fault; the design names `IdCollision` for import only. |
| MR-046 | `existence` | `both` | `take-o` | - | clean | proposed | [AR §4.6] item 10; [OP-7] | Both sides deleted the node, with different reasons or replacements: it is deleted with dst's `reason` and `replaced_by`. |
| MR-047 | `edge` | `same` | `take-o` | - | clean | design | [AR §3.3] | Set semantics per key. |
| MR-048 | `edge` | `ours-only` | `take-o` | - | clean | design | [AR §3.3]; [AR §3.4] I25′ | An edge added, removed or re-pinned on one side lands. A structural edge to a node the other side deleted is caught by VA-004; a historical one becomes a tombstone reference ([AR §3.4] I3). |
| MR-049 | `edge` | `theirs-only` | `take-t` | - | clean | design | [AR §3.3]; [AR §3.4] I25′ | As MR-048. |
| MR-050 | `edge` | `both-present` | `conflict-value` | FieldEdit | value | design | [AR §5a.7] step 4 row "pinned_commit on citations" | "theirs if ours = base, else conflict": both sides re-pinned one citation differently, or added one edge with different properties. |
| MR-051 | `edge` | `both` | `conflict-value` | FieldEdit | value | proposed | [AR §3.3]; [OP-8] | One side removed the edge while the other changed its properties. |
| MR-052 | `schema-item` | `same` | `take-o` | - | clean | design | [AR §2.12] | - |
| MR-053 | `schema-item` | `ours-only` | `take-o` | - | clean | design | [AR §2.12]; [AR §5a.7] step 4 row "schema" | A weakening lands; a strengthening lands and VA-010 re-validates the other side's data against it. |
| MR-054 | `schema-item` | `theirs-only` | `take-t` | - | clean | design | [AR §2.12]; [AR §5a.7] step 4 row "schema" | As MR-053. |
| MR-055 | `schema-item` | `both-strengthen` | `stage-take-o` | SchemaConflict | structural | design | [AR §2.12]; [AR §5a.7] step 4 row "schema" | "strengthening on both sides → `SchemaConflict`". Every change of a policy row ([F08 §8.5.6]) is a strengthening in CS-017's sense, so two sides that changed one row differently, a removal included, stage here and an effective policy is always plain (spec sync 2b). |
| MR-056 | `schema-item` | `both` | `stage-take-o` | SchemaConflict | structural | proposed | [AR §2.12]; [OP-16] | Both sides added one schema item (same name) with different definitions: "weakening changes union" cannot unite two definitions of one item. |
| MR-057 | `query` | `same` | `take-o` | - | clean | design | [50 §4.4] | - |
| MR-058 | `query` | `ours-only` | `take-o` | - | clean | design | [50 §4.4] | "a query defined or changed on one side lands"; so does a `DROP` on one side. |
| MR-059 | `query` | `theirs-only` | `take-t` | - | clean | design | [50 §4.4] | As MR-058. |
| MR-060 | `query` | `dropped-vs-modified` | `keep-defined` | DeleteVsModify | value | proposed | [50 §4.4]; [AR §5a.7] step 4 row "R5 named-query definition"; [OP-17] | The class is the design's ("`DROP` versus modify is `DeleteVsModify`"); the provisional state is proposed. |
| MR-061 | `query` | `both-same-ast` | `take-o` | - | clean | design | [50 §4.4]; [LQ/canonical-ast §7.2]; [OP-17] | Equal successful bindings in the ordinary comparison select the whole destination item. The comparison produces no conflict or violation. The selected item is subject to candidate V10 (VA-011). |
| MR-062 | `query` | `both` | `conflict-value` | FieldEdit | value | design | [50 §4.4]; [AR §5a.7] step 4 row "R5 named-query definition"; [LQ/canonical-ast §7.2]; [F19 §12.5.5]; [F19 §12.6] | The named-query definition is atomic. In the ordinary comparison, unequal hashes after two successful bindings and a failed authored comparison both produce a `FieldEdit` with the original whole base, destination and source items as alternatives, with destination effective. A failed comparison also contributes one structural `QueryInvalid` keyed by `query:<name>` for coalescing at V10 (VA-011). A surviving structural violation stages with exit 6 under either strictness and leaves the destination ref untouched. |

## 6. Status lattices

The merge order of each kind's statuses, from the "Status set (lattice order for merge)" column of [AR §3.2]. A row's
`covers` lists the statuses it lies immediately above; `side = yes` marks a side state, which is below or above
nothing and joins with nothing (CS-007). The status *machine* (which transitions a write may make, [AR §3.6]) is a
separate table (`status-machines.md`, planned); the two must agree where [AR §3.2] and [AR §3.6] agree ([OP-2]).

<!-- table: status-lattice -->
| row | kind | status | side | covers | basis | source | note |
|---|---|---|---|---|---|---|---|
| SL-001 | task | `open` | no | - | design | [AR §3.2] | - |
| SL-002 | task | `in_progress` | no | open, reopened | design | [AR §3.2]; [AR §5d.2] | - |
| SL-003 | task | `done` | no | in_progress | design | [AR §3.2]; [AR §5d.2] | `done` covers `in_progress` above the incomparable minima `open` and `reopened`. |
| SL-004 | task | `deferred` | yes | - | design | [AR §3.2] | `deferred → open` is a transition ([AR §3.6]), not an order. |
| SL-005 | task | `cancelled` | yes | - | design | [AR §3.2]; [AR §5d.2] | Counts as done for the virtual `done` field; `cancelled` vs `done` is a `StatusFork`. |
| SL-006 | task | `frozen` | yes | - | design | [AR §3.2] | "conflict against `done`". |
| SL-056 | task | `reopened` | no | - | design | [R-777] | Normal minimum alongside open. |
| SL-007 | doc | `draft` | no | - | design | [AR §3.2] | - |
| SL-008 | doc | `current` | no | draft | design | [AR §3.2] | - |
| SL-009 | doc | `superseded` | yes | - | design | [AR §3.2]; [AR §3.4] I6 | Set together with a `supersedes` edge. |
| SL-010 | doc | `archived` | yes | - | design | [AR §3.2] | - |
| SL-011 | note | `active` | no | - | design | [AR §3.2] | - |
| SL-012 | note | `superseded` | yes | - | design | [AR §3.2] | - |
| SL-013 | note | `retracted` | yes | - | design | [AR §3.2] | - |
| SL-014 | note | `archived` | yes | - | design | [AR §3.2] | - |
| SL-015 | rule | `proposed` | no | - | design | [AR §3.2] | - |
| SL-016 | rule | `active` | no | proposed | design | [AR §3.2] | - |
| SL-017 | rule | `superseded` | yes | - | design | [AR §3.2] | - |
| SL-018 | rule | `retracted` | yes | - | design | [AR §3.2] | - |
| SL-019 | rule | `archived` | yes | - | design | [AR §3.2] | - |
| SL-020 | decision | `proposed` | no | - | design | [AR §3.2] | - |
| SL-021 | decision | `accepted` | no | proposed | design | [AR §3.2] | - |
| SL-022 | decision | `rejected` | yes | - | design | [AR §3.2] | - |
| SL-023 | decision | `superseded` | yes | - | design | [AR §3.2] | - |
| SL-024 | question | `open` | no | - | design | [AR §3.2]; [OP-4] | - |
| SL-025 | question | `answered` | no | open | design | [AR §3.2]; [AR §3.5]; [OP-4] | "`answered` is derived from a visible `answers` edge". |
| SL-026 | question | `dropped` | yes | - | design | [AR §3.2] | - |
| SL-027 | finding | `open` | no | - | design | [AR §3.2] | - |
| SL-028 | finding | `confirmed` | no | open | design | [AR §3.2]; [AR §3.6] | - |
| SL-029 | finding | `refuted` | no | open | design | [AR §3.2]; [AR §2.7] | Incomparable with `confirmed`, so parallel refuters that disagree give a `StatusFork` (S12). |
| SL-030 | finding | `fixed` | no | confirmed | proposed | [AR §3.2]; [AR §3.6] I13; [OP-2] | Only `confirmed → fixed` is a transition. |
| SL-031 | finding | `deferred` | no | open | proposed | [AR §3.2]; [AR §3.6]; [OP-2] | - |
| SL-032 | finding | `withdrawn` | no | open | proposed | [AR §3.2]; [AR §3.6]; [OP-2] | - |
| SL-033 | verdict | `open` | no | - | design | [AR §3.2] | - |
| SL-034 | verdict | `accepted` | no | open | design | [AR §3.2] | - |
| SL-035 | verdict | `superseded` | yes | - | design | [AR §3.2] | - |
| SL-036 | measurement | `current` | no | - | design | [AR §3.2] | - |
| SL-037 | measurement | `moved_declared` | yes | - | design | [AR §3.2] | - |
| SL-038 | measurement | `retracted` | yes | - | design | [AR §3.2] | - |
| SL-039 | artifact | `planned` | no | - | design | [AR §3.2]; [40 §2.2] | - |
| SL-040 | artifact | `present` | no | planned | design | [40 §5.5] | "`planned` vs `present` → lattice join → `present`". |
| SL-041 | artifact | `removed` | yes | - | design | [40 §5.5] | vs `present`: `StatusFork`, never resolved by path presence. |
| SL-042 | run | `running` | no | - | design | [AR §3.2] | - |
| SL-043 | run | `green` | no | running | design | [AR §3.2] | The four end states are pairwise incomparable. |
| SL-044 | run | `red` | no | running | design | [AR §3.2] | - |
| SL-045 | run | `stopped` | no | running | design | [AR §3.2] | - |
| SL-046 | run | `died` | no | running | design | [AR §3.2] | - |
| SL-047 | lane | `active` | no | - | design | [AR §3.2] | - |
| SL-048 | lane | `ready_to_merge` | no | active | design | [AR §3.2] | - |
| SL-049 | lane | `merge_pending` | no | ready_to_merge | design | [AR §3.2] | - |
| SL-050 | lane | `merged` | no | merge_pending | design | [AR §3.2] | - |
| SL-051 | lane | `frozen` | yes | - | design | [AR §3.2] | - |
| SL-052 | lane | `abandoned` | yes | - | design | [AR §3.2] | - |
| SL-053 | lane | `measuring` | yes | - | design | [AR §3.2]; [AR §6.6] | Implies quiet mode. |
| SL-054 | area | `active` | no | - | design | [AR §3.2] | - |
| SL-055 | area | `archived` | yes | - | design | [AR §3.2] | - |

## 7. Existence policies and automatic resolution

`existence-policy` names, per kind, the provisional state a `DeleteVsModify` leaves (RS-008): `delete-wins` ("record
the lost edit", [04 §5] C2), `resurrect` ("modify resurrects"), or `none` (dst's state stands). The conflict value lands
in every case; the policy only decides what the node looks like until someone resolves it.

<!-- table: existence-policy -->
| row | kind | uid_derivation | policy | basis | source | note |
|---|---|---|---|---|---|---|
| EP-001 | task | random | delete-wins | design | [AR §5a.7] step 4 row "existence"; [AR §2.5] | "default: tasks delete-wins"; a deleted task stays out of `ready` everywhere. |
| EP-002 | doc | random | resurrect | design | [AR §5a.7] step 4 row "existence"; [AR §3.6] | "knowledge resurrect"; knowledge = note, rule, decision, doc ([AR §3.6]). |
| EP-003 | note | random | resurrect | design | [AR §5a.7] step 4 row "existence"; [AR §3.6] | As EP-002. |
| EP-004 | rule | random | resurrect | design | [AR §5a.7] step 4 row "existence"; [AR §3.6] | As EP-002. |
| EP-005 | decision | random | resurrect | design | [AR §5a.7] step 4 row "existence"; [AR §3.6] | As EP-002. |
| EP-006 | question | random | resurrect | proposed | [AR §5a.7]; [OP-5] | Neither a task nor knowledge in [AR §3.6]; resurrect loses nothing while the conflict stands. |
| EP-007 | finding | random | resurrect | proposed | [AR §5a.7]; [OP-5] | As EP-006; review evidence. |
| EP-008 | verdict | random | resurrect | proposed | [AR §5a.7]; [AR §3.3] "gates"; [OP-5] | A resurrected failing verdict keeps gating, in the spirit of X4 (a deleted gate never silently ungates). |
| EP-009 | measurement | random | resurrect | proposed | [AR §5a.7]; [OP-5] | As EP-006. |
| EP-010 | run | random | resurrect | proposed | [AR §5a.7]; [OP-5] | As EP-006; `runs_in`, `produced`, `consumed` stay valid. |
| EP-011 | lane | random | resurrect | proposed | [AR §5a.7]; [OP-5] | As EP-006; `merge_after` and `runs_in` stay valid. |
| EP-012 | area | random | resurrect | proposed | [AR §5a.7]; [OP-5] | As EP-006; `scoped_to` (restrict) stays valid. |
| EP-013 | area/root | root-key | none | proposed | [40 §2.4]; [40 §5.5]; [OP-5] | Derived-uid kind: existence rules in [RULES/link-merge-rules]; no automatic policy. |
| EP-014 | artifact | file-key | none | design | [40 §5.5] "existence" | Default `none` retains dst provisionally ([OP-5]). Ordinary plain LM-010 also admits the configured policies below (R-1061). |

`auto-policy` gives the five values (AP-001 to AP-005) of the opt-in per-kind key `merge.policy.<kind>` ([AR §13],
default `none`). The `--policy` flag on `merge` and `resolve --all` accepts only `delete-wins` or `resurrect`
([API §11.7], [F12 §6.5]). The model implements every per-kind value, swept pairwise with `merge.strict`
([AR §13] "Sweep plan").

<!-- table: auto-policy -->
| row | value | applies_to | effect | basis | source | note |
|---|---|---|---|---|---|---|
| AP-001 | `none` | value-conflicts | no-auto-resolution | design | [AR §13] policy data; [AR §5a.8] | The default for every kind: value conflicts land or stage by LS rows. |
| AP-002 | `ours` | value-conflicts | resolve-to-o | proposed | [AR §5a.8]; [AR §13]; [OP-26] | Opt-in per kind (the design's example: `ours` for rules): a value conflict on a key of that kind is not emitted and the key takes o: this merge makes no conflict value, and a side's conflict value the key takes is carried and reported as PR-011 states. On an existence key the node follows PR-007: on MR-042 it takes o's state whole; on MR-002 or MR-005, when the node's flat sides are one live and one deleted, it is taken whole from o, live with o's keys or deleted, and counts as a node an existence policy fixed (RS-007); when they are both live or both deleted, its other keys merge key by key. Ordinary plain artifact LM-010 with no command override also takes o whole and fixes the artifact for RS-007 (R-1061). Structural violations are never auto-resolved. |
| AP-003 | `theirs` | value-conflicts | resolve-to-t | proposed | [AR §5a.8]; [AR §13]; [OP-26] | As AP-002 with t (the design's example: `theirs` for findings), including ordinary plain artifact LM-010 with no command override. |
| AP-004 | `delete-wins` | existence | provisional-deleting-side | design | [AR §5a.7] step 4 row "existence" | Stored `delete-wins` retains `DeleteVsModify` with the deleting side provisional. `--policy delete-wins` overrides the EP row for this merge. On ordinary plain artifact LM-010 it also takes priority over any destination policy and retains the conflict (R-1061). |
| AP-005 | `resurrect` | existence | provisional-modifying-side | design | [AR §5a.7] step 4 row "existence" | As AP-004 with the modifying side provisional. On ordinary plain artifact LM-010 the explicit command takes priority over any destination policy and retains the conflict. |

## 8. Field and edge classes

Every stored field of the 13 core kinds ([AR §3.1], [AR §3.2], [40 §2.2]) with its merge class. The schema's field rows
carry the same class as data ([60 §2.5] "fields (type, lattice, class)"); the model builds its genesis schema from
[F08] and a model test checks that every core field's class there equals its row here. `type` is written as the
design writes it; its encoding in the closed type set is [F08]'s ([OP-11]).

<!-- table: field-class -->
| row | kind | field | type | class | basis | source | note |
|---|---|---|---|---|---|---|---|
| FC-001 | * | `uid` | u128 | identity | design | [AR §3.1] | "never changed"; the identity of every key. |
| FC-002 | * | `kind` | u8 | identity | derived | [AR §3.1]; [AR §4.6] item 10 | Fixed by `Create` (`created(kind)`); no op changes it. |
| FC-003 | * | `CREATOR` | struct | identity | design | [AR §3.1]; [50 §8.1] F4 | "set at `Create`, never changed". |
| FC-004 | * | `title` | text | scalar | proposed | [AR §2.6]; [AR §5b.2] rule 2; [OP-11] | One line of at most 200 B: a whole-value `FieldEdit`, not diff3. |
| FC-005 | * | `abstract` | text | scalar | proposed | [AR §2.6]; [OP-11] | One line; where it is stored is [F08]'s. |
| FC-006 | * | `status` | u8 | status | design | [AR §3.1]; [AR §5a.7] step 4 row "status" | - |
| FC-007 | * | `resolution` | u8 | status | design | [AR §4.6] item 10; [AR §4.3] `SetStatus` | Part of the status key ([OP-3]). |
| FC-008 | * | `priority` | u8 | scalar | design | [AR §5a.7] step 4 row "enum / number scalar" | - |
| FC-009 | * | `criticality` | u8 | scalar | design | [AR §5a.7] step 4 row "enum / number scalar" | - |
| FC-010 | * | `confidence` | u8 | scalar | design | [AR §5a.7] step 4 row "enum / number scalar" | - |
| FC-011 | * | `authority` | u8 | authority | design | [AR §5a.7] step 4 row "owner-authority fields" | - |
| FC-012 | * | `flags.pinned` | bool | scalar | derived | [AR §3.1]; [AR §5b.2] rule 2 | A source-truth flag. |
| FC-013 | * | `flags.archived` | bool | scalar | derived | [AR §3.1]; [AR §5b.2] rule 2 | A source-truth flag. |
| FC-014 | * | `flags.frozen` | bool | scalar | derived | [AR §3.1]; [AR §5b.2] rule 2 | A source-truth flag. |
| FC-015 | * | `flags.deleted` | bool | existence | design | [AR §3.1]; [AR §4.6] item 10 | The existence key. |
| FC-016 | * | `flags.suspect` | bool | derived | design | [AR §3.5] | - |
| FC-017 | * | `flags.has_dangling` | bool | derived | design | [AR §3.5]; [AR §3.4] I39′ | - |
| FC-018 | * | `flags.container` | bool | derived | derived | [AR §3.5]; [AR §5b.2] rule 2 | Not a source-truth flag. |
| FC-019 | * | `flags.conflicted` | bool | derived | design | [AR §3.5] | Set when the node holds a conflict value (RE-008). |
| FC-020 | * | `parent` | ref | hierarchy | design | [AR §5a.7] step 4 row "parent / order"; [AR §4.6] item 10 | One key with `order`. |
| FC-021 | * | `order` | text | hierarchy | design | [AR §4.6] item 10; [AR §5b.2] rule 4 | Fractional index. |
| FC-022 | * | `defer_until` | u32 | scalar | derived | [AR §3.1] | - |
| FC-023 | * | `due` | u32 | scalar | derived | [AR §3.1] | - |
| FC-024 | * | `body` | blob | text | design | [AR §5a.7] step 4 row "text"; [AR §4.6] item 10 | - |
| FC-025 | * | `topo` | u32 | derived | design | [AR §3.1]; [AR §3.4] I9 | - |
| FC-026 | * | `rev_seq` | u64 | none | design | [AR §5a.7] step 7 | Set to the merge commit's seq for every touched node (RE-007). |
| FC-027 | * | `created_tx` | u32 | none | derived | [AR §3.1] | - |
| FC-028 | * | `updated_tx` | u32 | none | derived | [AR §3.1] | - |
| FC-029 | * | `last_op_lsn` | u64 | none | derived | [AR §3.1] | - |
| FC-030 | * | `open_blockers` | u16 | derived | design | [AR §3.5] | - |
| FC-031 | * | `open_blockers_exo` | u16 | derived | design | [AR §3.5] | - |
| FC-032 | * | `children_total` | u16 | derived | design | [AR §3.5] | - |
| FC-033 | * | `children_done` | u16 | derived | design | [AR §3.5] | - |
| FC-034 | * | `done` | bool | none | design | [AR §3.1] | Virtual: reads and writes map to the status key; never stored. |
| FC-035 | task | `work_kind` | enum | scalar | design | [AR §3.2] | - |
| FC-036 | task | `phase_state` | enum | scalar | proposed | [AR §3.2]; [OP-28] | No merge lattice is declared for it. |
| FC-037 | task | `assignee` | sym | scalar | design | [AR §3.2] | Read-only on `plan/*` (VA-013). |
| FC-038 | task | `acceptance` | text | text | design | [AR §3.2] | - |
| FC-039 | task | `files_owned` | set<glob> | glob-set | design | [40 §2.4]; [40 §5.5] | - |
| FC-040 | task | `estimate` | u16 | scalar | design | [AR §3.2] | - |
| FC-041 | task | `reopen_count` | counter | counter | design | [AR §3.2]; [AR §3.6] | - |
| FC-042 | task | `reopen_if` | text | text | design | [AR §3.2] | - |
| FC-043 | task | `pre_registered` | bool | scalar | design | [AR §3.2] | - |
| FC-044 | task | `labels` | set | set | design | [AR §3.2] | - |
| FC-045 | doc | `doc_kind` | enum | scalar | design | [AR §3.2] | - |
| FC-046 | doc | `heading` | text | text | design | [AR §3.2] | - |
| FC-047 | doc | `order` | text | hierarchy | derived | [AR §3.2]; [AR §4.6] item 10 | The same key as FC-021. |
| FC-048 | doc | `revision` | u16 | scalar | design | [AR §3.2] | Increments on both sides conflict loudly as `FieldEdit`, never silently (X11). |
| FC-049 | doc | `changed_in_round` | u16 | scalar | design | [AR §3.2] | - |
| FC-050 | doc | `targets` | list | scalar | proposed | [AR §3.2]; [OP-11] | Atomic list value. |
| FC-051 | doc | `readiness` | list | scalar | proposed | [AR §3.2]; [OP-11] | Atomic list value. |
| FC-052 | doc/section | `body` | blob | section-text | design | [AR §5a.7] step 4 row "text" | - |
| FC-053 | note | `note_kind` | enum | scalar | design | [AR §3.2] | - |
| FC-054 | note | `symptom` | text | text | design | [AR §3.2] | - |
| FC-055 | note | `mechanism` | text | text | design | [AR §3.2] | - |
| FC-056 | note | `defence` | text | text | design | [AR §3.2] | - |
| FC-057 | note | `incidents` | counter | counter | design | [AR §3.2] | - |
| FC-058 | note | `applies_to.roles` | set | set | withdrawn | [AR §3.2]; [OP-12] | Per component. |
| FC-059 | note | `applies_to.phases` | set | set | withdrawn | [AR §3.2]; [OP-12] | Per component. |
| FC-060 | note | `applies_to.lanes` | set | set | withdrawn | [AR §3.2]; [OP-12] | Per component. |
| FC-061 | note | `applies_to.globs` | set<glob> | glob-set | withdrawn | [40 §2.4]; [72 M5]; [OP-12] | - |
| FC-139 | note | `applies_to` | set<sym> | glob-set | design | [F08 §5.4.6]; [F08 §9.3]; [F08 open point 10] | One tagged set. Only `path:` elements compose through directory moves. Empty means `*`. |
| FC-062 | note | `observed_git_sha` | oid | scalar | derived | [AR §3.2] | - |
| FC-063 | note | `review_after` | u32 | scalar | design | [AR §3.2] | - |
| FC-064 | rule | `text` | text | text | design | [AR §3.2]; [OP-1] | - |
| FC-065 | rule | `enforcement` | enum | scalar | design | [AR §3.2] | - |
| FC-066 | rule | `applies_to.roles` | set | set | withdrawn | [AR §3.2]; [OP-12] | - |
| FC-067 | rule | `applies_to.phases` | set | set | withdrawn | [AR §3.2]; [OP-12] | - |
| FC-068 | rule | `applies_to.lanes` | set | set | withdrawn | [AR §3.2]; [OP-12] | - |
| FC-069 | rule | `applies_to.globs` | set<glob> | glob-set | withdrawn | [40 §2.4]; [72 M5]; [OP-12] | - |
| FC-140 | rule | `applies_to` | set<sym> | glob-set | design | [F08 §5.4.6]; [F08 §9.3]; [F08 open point 10] | One tagged set. Only `path:` elements compose through directory moves. Empty means `*`. |
| FC-070 | rule | `since` | u32 | scalar | design | [AR §3.2] | - |
| FC-071 | rule | `rationale` | text | text | design | [AR §3.2] | - |
| FC-072 | rule | `owner_quote` | text | owner | design | [AR §5a.7] step 4 row "owner-authority fields" | - |
| FC-073 | decision | `context` | text | text | design | [AR §3.2] | - |
| FC-074 | decision | `what` | text | text | design | [AR §3.2] | - |
| FC-075 | decision | `why` | text | text | design | [AR §3.2] | - |
| FC-076 | decision | `tradeoff` | text | text | design | [AR §3.2] | - |
| FC-077 | decision | `alternatives` | list | scalar | proposed | [AR §3.2]; [OP-11] | Atomic list value. |
| FC-078 | decision | `owner_quote` | text | owner | design | [AR §5a.7] step 4 row "owner-authority fields" | - |
| FC-079 | question | `q_kind` | enum | scalar | design | [AR §3.2] | - |
| FC-080 | question | `asked_of` | enum | scalar | design | [AR §3.2] | - |
| FC-081 | question | `options` | list | scalar | proposed | [AR §3.2]; [OP-11] | Atomic list value; order matters. |
| FC-082 | question | `answer` | text | text | design | [AR §3.2] | Verbatim text. |
| FC-083 | finding | `local_id` | sym | scalar | design | [AR §3.2] | - |
| FC-084 | finding | `severity` | enum | scalar | design | [AR §3.2] | - |
| FC-085 | finding | `f_kind` | enum | scalar | design | [AR §3.2] | - |
| FC-086 | finding | `failure_scenario` | text | text | design | [AR §3.2] | - |
| FC-087 | finding | `what_needed` | text | text | design | [AR §3.2] | - |
| FC-088 | finding | `where` | struct | none | proposed | [AR §3.3]; [OP-31] | Not a stored field: `file:symbol@sha` is an `at` edge with a symbol anchor. |
| FC-089 | finding | `round` | u16 | scalar | design | [AR §3.2] | - |
| FC-090 | finding | `evidence` | text | text | design | [AR §3.2] | - |
| FC-091 | verdict | `role` | sym | scalar | design | [AR §3.2]; [OP-29] | Verdicts are immutable once written. |
| FC-092 | verdict | `round` | u16 | scalar | design | [AR §3.2]; [OP-29] | - |
| FC-093 | verdict | `raw_label` | text | text | design | [AR §3.2]; [OP-29] | - |
| FC-094 | verdict | `outcome` | enum | scalar | design | [AR §3.2]; [OP-29] | - |
| FC-095 | verdict | `return_to` | enum | scalar | design | [AR §3.2]; [OP-29] | - |
| FC-096 | verdict | `criteria` | text | text | design | [AR §3.2]; [OP-29] | - |
| FC-097 | verdict | `conditions` | text | text | design | [AR §3.2]; [OP-29] | - |
| FC-098 | measurement | `metric` | sym | scalar | design | [AR §3.2] | - |
| FC-099 | measurement | `value` | f64 | scalar | design | [AR §3.2] | - |
| FC-100 | measurement | `unit` | sym | scalar | design | [AR §3.2] | - |
| FC-101 | measurement | `target` | f64 | scalar | design | [AR §3.2] | - |
| FC-102 | measurement | `command` | text | text | design | [AR §3.2] | - |
| FC-103 | measurement | `measured_on` | oid | scalar | derived | [AR §3.2] | sha + algo. |
| FC-104 | measurement | `env` | struct | scalar | withdrawn | [AR §3.2]; [OP-11] | Atomic struct {host, profile, load, scale}. |
| FC-141 | measurement | `env_host` | sym | scalar | design | [F08 §9.3]; [F08 open point 10] | Independent scalar field for `env.host`. |
| FC-142 | measurement | `env_profile` | sym | scalar | design | [F08 §9.3]; [F08 open point 10] | Independent scalar field for `env.profile`. |
| FC-143 | measurement | `env_load` | enum | scalar | design | [F08 §9.3]; [F08 §9.4]; [F08 open point 10] | Independent scalar field for `env.load`. |
| FC-144 | measurement | `env_scale` | sym | scalar | design | [F08 §9.3]; [F08 open point 10] | Independent scalar field for `env.scale`. |
| FC-105 | measurement | `baseline` | ref | scalar | design | [AR §3.2] | - |
| FC-106 | artifact | `origin_path` | path | identity | design | [40 §2.2] | - |
| FC-107 | artifact | `origin_pred` | u128 | identity | design | [40 §2.2] | - |
| FC-108 | artifact | `root` | sym | scalar | design | [40 §2.2]; [OP-30] | [40]'s class, although `root` is a derivation input. |
| FC-109 | artifact | `path` | path | observation | design | [40 §2.2] | Member of the one composite key. |
| FC-110 | artifact | `oid` | oid | observation | design | [40 §2.2] | Member of the composite. |
| FC-111 | artifact | `bytes` | u64 | observation | design | [40 §2.2] | Member of the composite. |
| FC-112 | artifact | `observed_git` | oid | observation | design | [40 §2.2] | Member of the composite. |
| FC-113 | artifact | `observed_blob` | oid | observation | design | [40 §2.2] | Member of the composite. |
| FC-114 | artifact | `relink` | text | observation | design | [40 §2.2]; [40 §2.11] R-17 | Member of the composite. |
| FC-115 | artifact | `aliases` | set<path> | alias-set | design | [40 §2.2] | - |
| FC-116 | artifact | `artifact_kind` | enum | scalar | design | [40 §2.2] | - |
| FC-117 | artifact | `reason` | text | scalar | design | [40 §2.2] | [40]'s class `scalar`, not diff3. |
| FC-118 | artifact | `replaced_by` | ref | scalar | design | [40 §2.2] | - |
| FC-119 | artifact | `excerpt` | text | scalar | design | [40 §2.2] | [40]'s class `scalar`, not diff3. |
| FC-120 | artifact | `title` | text | none | design | [40 §2.2]; [AR §3.2] | Derived from `path`, not stored. |
| FC-121 | run | `wf_id` | sym | scalar | design | [AR §3.2] | - |
| FC-122 | run | `bg_task_id` | sym | scalar | design | [AR §3.2] | - |
| FC-123 | run | `session_id` | sym | scalar | design | [AR §3.2] | - |
| FC-124 | run | `script_path` | path | scalar | derived | [AR §3.2]; [AR §3.3]; [OP-32] | An `abs` artifact reference. |
| FC-125 | run | `args_hash` | sym | scalar | design | [AR §3.2] | - |
| FC-126 | run | `journal_path` | path | scalar | derived | [AR §3.2]; [AR §3.3]; [OP-32] | An `abs` artifact reference. |
| FC-127 | run | `started` | u64 | scalar | design | [AR §3.2] | - |
| FC-128 | run | `ended` | u64 | scalar | design | [AR §3.2] | - |
| FC-129 | run | `expected_artifacts` | set | set | design | [AR §3.2] | - |
| FC-130 | lane | `worktree_path` | path | scalar | derived | [AR §3.2]; [AR §3.3]; [OP-32] | An `abs` artifact reference. |
| FC-131 | lane | `git_branch` | sym | scalar | design | [AR §3.2] | - |
| FC-132 | lane | `base_sha` | oid | scalar | design | [AR §3.2] | - |
| FC-133 | lane | `tip_sha` | oid | scalar | design | [AR §3.2] | - |
| FC-134 | lane | `target_dir` | path | scalar | design | [AR §3.2] | - |
| FC-135 | lane | `store_branch` | sym | scalar | design | [AR §3.2] | - |
| FC-136 | area | `path_globs` | set<glob> | glob-set | design | [40 §2.4]; [40 §5.5] | - |
| FC-137 | area/root | `root` | sym | identity | proposed | [40 §2.3]; [40 §2.4]; [OP-30] | The derivation input of a root-key uid. |
| FC-138 | area/root | `path_moves` | set<pathmove> | pathmove-set | design | [40 §2.4]; [40 §5.5] | - |

Every edge kind of [AR §3.3] (25 kinds) with its class. `props` names the property block compared by CS-016;
`constraint` lists what VA rows check after the merge.

<!-- table: edge-class -->
| row | edge | edge_class | class | props | constraint | basis | source | note |
|---|---|---|---|---|---|---|---|---|
| EC-001 | `parent` | structural | hierarchy | - | forest, depth<=12 | design | [AR §3.3]; [AR §4.6] item 10 | Merged as the hierarchy key, never as an edge key. |
| EC-002 | `blocks` | structural | edge | flagged | precedence-acyclic | design | [AR §3.3]; [AR §3.4] I5′ | `flagged` marks a dangling blocker kept by `rm` ([AR §5b.2] rule 8). |
| EC-003 | `gates` | structural | edge | flagged | precedence-acyclic | design | [AR §3.3]; [AR §3.4] I5′ | - |
| EC-004 | `merge_after` | structural | edge | - | acyclic | design | [AR §3.3]; [OP-10] | - |
| EC-005 | `runs_in` | structural | edge | - | max-1 | design | [AR §3.3]; [OP-10] | - |
| EC-006 | `answers` | structural | edge | - | max-1-active | design | [AR §3.3]; [OP-10] | - |
| EC-007 | `scoped_to` | structural | edge | - | - | design | [AR §3.3] | - |
| EC-008 | `duplicate_of` | structural | edge | - | chain-1 | design | [AR §3.3]; [AR §3.4] I7; [OP-10] | - |
| EC-009 | `depends_on` | structural | edge | - | acyclic | design | [AR §3.3]; [OP-10] | - |
| EC-010 | `supersedes` | historical | edge | - | acyclic, max-1-active-superseder | design | [AR §3.3]; [AR §3.4] I6 | - |
| EC-011 | `derived_from` | historical | edge | pinned_commit | acyclic | design | [AR §3.3]; [OP-10] | "acyclic by construction" in one branch; two branches can close a cycle. |
| EC-012 | `cites` | historical | edge | pinned_commit | - | design | [AR §3.3] | - |
| EC-013 | `implements` | historical | edge | pinned_commit | - | design | [AR §3.3] | - |
| EC-014 | `refutes` | historical | edge | - | - | design | [AR §3.3] | - |
| EC-015 | `confirms` | historical | edge | - | - | design | [AR §3.3] | - |
| EC-016 | `verifies` | historical | edge | - | - | design | [AR §3.3] | - |
| EC-017 | `addresses` | historical | edge | - | - | design | [AR §3.3] | - |
| EC-018 | `about` | historical | edge | - | - | design | [AR §3.3] | "≤ 1 typical": not an invariant, not checked. |
| EC-019 | `discovered_from` | historical | edge | - | acyclic | design | [AR §3.3]; [OP-10] | As EC-011. |
| EC-020 | `produced` | historical | edge | - | - | design | [AR §3.3] | - |
| EC-021 | `consumed` | historical | edge | - | - | design | [AR §3.3] | - |
| EC-022 | `contradicts` | historical | edge | - | - | design | [AR §3.3]; [OP-25] | Symmetric for reading, one direction stored. |
| EC-023 | `mentions` | historical | edge | - | - | proposed | [AR §3.3]; [AR §5b.6] step 5; [OP-24] | Merged as ordinary keys; the write-time `#N` re-parse does not run at merge. |
| EC-024 | `relates` | historical | edge | - | - | design | [AR §3.3] | - |
| EC-025 | `at` | historical | anchor | anchor | at-least-1-anchor | design | [40 §2.8]; [40 §2.11] R-4 | Rules in [RULES/link-merge-rules]. |

## 9. Conflict and violation classes

The taxonomy of [AR §5a.8] with the rows that emit each class, and the three structural classes review pass 1 added
for validators the taxonomy left without one (CM-023 to CM-025; P1-21). Numeric codes are one `u8` space
([F19 §12.1]): [F12 §6.1] owns the value-conflict codes 1–63, [F19 §12.2] the structural codes 64–127 and [F19 §12.3]
the hint codes 128–191.

<!-- table: class-map -->
| row | conflict | kind | lands | emitted_by | basis | source | note |
|---|---|---|---|---|---|---|---|
| CM-001 | `FieldEdit` | value | yes | MR-009, MR-020, MR-050, MR-051, MR-062, DM-013, LM-006, LM-021, LM-022 | design | [AR §5a.8] | - |
| CM-002 | `StatusFork` | value | yes | MR-025 | design | [AR §5a.8] | - |
| CM-003 | `TextHunk` | value | yes | MR-032, MR-038 | design | [AR §5a.8] | - |
| CM-004 | `DeleteVsModify` | value | yes | MR-042, MR-060, LM-010 | design | [AR §5a.8] | - |
| CM-005 | `SupersedeFork` | value | yes | VA-006 | design | [AR §5a.8] | Where the value sits is [OP-9]. |
| CM-006 | `OwnerFieldEdited` | value | yes | MR-014, MR-019 | design | [AR §5a.8] | Only when dst is not `main`. |
| CM-007 | `DATA` | value | yes | - | proposed | [AR §5a.8]; [AR §5a.5]; [AR §2.7]; [F12 §6.1]; [OP-20] | The revert and cherry-pick case "before-image no longer matches"; emitted with the class of its key's `both` row (DM-013), `FieldEdit` for a scalar. `DATA` has no code and is never stored ([F12 §6.1]). |
| CM-008 | `PathClaim` | value | yes | VA-009, PC-002 | design | [AR §5a.8]; [40 §5.5] | - |
| CM-009 | `DanglingEdge` | structural | no | VA-004 | design | [AR §5a.8] | - |
| CM-010 | `Cycle` | structural | no | VA-003, VA-016 | design | [AR §5a.8] | - |
| CM-011 | `HierarchyCycle` | structural | no | MR-039, VA-001, VA-005 | design | [AR §5a.8]; [AR §11] OQ-A-13 | VA-001 reports the keys RS-007's cycle repair reset or, under strict, skipped ([F13 §5] V01); VA-005 reports a cycle RS-007 left (one with no repairable key, OQ-A-13 F4). |
| CM-012 | `IdCollision` | structural | no | MR-045, LM-026 | design | [AR §5a.8]; [AR §5b.6] step 4 | Named for import; the merge rows are proposed ([OP-27]). |
| CM-013 | `SchemaConflict` | structural | no | MR-055, MR-056, VA-010 | design | [AR §5a.8] | - |
| CM-014 | `RemovedTextNotInBase` | structural | no | MR-036 | design | [AR §5a.8] | - |
| CM-015 | `ImageParse` | structural | no | - | design | [AR §5a.8]; [AR §5b.6] step 4 | Import only; never emitted by a merge. |
| CM-016 | `NotFound` | structural | no | DM-012 | design | [AR §5a.8]; [AR §5a.5] | Revert and cherry-pick only. |
| CM-017 | `TombstoneRemoved` | structural | no | - | design | [AR §5a.8]; [AR §5b.6] step 2 | Import only: a hint, escalated when the node is referenced. |
| CM-018 | `QueryInvalid` | structural | no | VA-011 | design | [AR §5a.8]; [50 §8.1] F18 | - |
| CM-019 | `QueryCycle` | structural | no | VA-012 | design | [AR §5a.8]; [50 §8.1] F18 | - |
| CM-020 | `Duplicate` | hint | log | VA-014 | design | [AR §5a.8] | - |
| CM-021 | `Contradiction` | hint | log | VA-015 | design | [AR §5a.8] | - |
| CM-022 | `ForeignMerge` | hint | log | HT-003 | design | [AR §5a.8] | - |
| CM-023 | `DepthExceeded` | structural | no | VA-005 | derived | [AR §3.4] I4; [F19 §12.2] code 67; [F13 §5] V05 | Not in [AR §5a.8]'s taxonomy: I4 holds at every head (I12), so a candidate deeper than 12 stages (I37′). |
| CM-024 | `Cardinality` | structural | no | VA-007, VA-008 | derived | [AR §3.4] I7; [AR §3.3]; [F19 §12.2] code 68; [F13 §5] V07 | Not in [AR §5a.8]'s taxonomy: one class for the `duplicate_of` chain, `runs_in` and `answers` bounds. |
| CM-025 | `PlanMask` | structural | no | VA-013 | derived | [AR §3.4] I33′; [F19 §12.2] code 72; [F13 §5] V12 | Not in [AR §5a.8]'s taxonomy: a merge into `plan/*` that would write a masked field stages. |
| CM-026 | `MoveSkipped` | hint | log | HT-004 | proposed | [AR §11] OQ-A-13; [OP-23] | Not in [AR §5a.8]'s taxonomy. Its code is 132, the next free hint code of [F19 §12.3], which R-SPEC-F adds there. |

## 10. The merge procedure

<!-- table: procedure -->
| row | step | action | basis | source | note |
|---|---|---|---|---|---|
| PR-001 | 0 | sync-first | design | [AR §5a.7] step 0 | A merge into `main` whose src does not contain tip(main) first merges `main` into src (a `sync`, DM-002). Step 0 applies only when src is a branch (`work` or `plan`); for any other src (a tag, `import/*`, `orphans/*`) the merge runs without step 0, over PR-004's base, and nothing is written on src ([F12 §8.1], [F12 §9.6]; spec sync 2b). Both are computed before the writer byte and committed as one flushed group; if the sync stages, the whole merge stages; if it lands conflict values, its group alone is appended on src and PR-003 refuses the merge ([API §11.7] "Sync first with conflict values"). Afterwards LCA(src, main) = tip(main). |
| PR-002 | 0 | refuse-pair-staged | design | [AR §5a.7] step 8; [AR §3.4] I41′ | A second merge of one (dst, src) pair is refused while `merge/<dst>/from/<src>` exists; a sync of lane L is refused while `merge/<L>/from/main` exists; other pairs are never blocked. The refusal is [F19 §10.2] `staging_exists`, exit 6. |
| PR-003 | 0 | refuse-src-conflicted | proposed | [AR §5a.7] step 0; [OP-22] | A merge into `main` is refused while tip(src) holds an unresolved conflict value, with [F19 §10.2] `conflicted_src`, exit 6; `merge-check` lists them. |
| PR-004 | 1 | base | design | [AR §5a.7] step 1 | The base state: VB rows, or `--base <commit>`. |
| PR-005 | 2 | sides | derived | [AR §5a.7] step 2; [AR §4.6]; [60 §4.2] | The engine folds each side since the base (segment walk); the model materialises the states at tip(dst) and tip(src) and compares them key by key with the base state. Both give the same (b, o, t) because a net changeset is a state diff ([AR §4.6]). |
| PR-006 | 3 | base-per-key | design | [AR §5a.7] step 3; [AR §3.4] I25′ | b is the key's value in the base state, never an earliest before-image (N1). |
| PR-007 | 4 | existence-first | derived | [AR §5a.7] step 4; [AR §2.5]; [40 §5.5] | Re-keys (RK rows) run first, on side S's state. Then every existence key is decided (MR-041 to MR-046, LM-007 to LM-014). A uid whose existence row is `policy` fixes all its other keys by RS-008, and so does a new `DeleteVsModify` whose flat sides are one live and one deleted (RS-010, RS-015); so does the value an automatic side takes (AP-002, AP-003) on MR-042, where the node takes that side's state whole, on ordinary plain artifact LM-010 without a command override, and on MR-002 or MR-005 when flat(o) and flat(t) are one live and one deleted, where the node is taken whole from that side, live with its keys or deleted, and counts as a node an existence policy fixed (RS-007; the owner's ruling R-109 of 2026-10-20); an existence value that a `conflicted-key` row gives otherwise (MR-001 to MR-005), an automatic side's value (AP-002, AP-003) included when flat(o) and flat(t) are both live or both deleted, fixes none of the node's other keys, which merge key by key, with the value attached when its provisional value is live and as a tombstone merge when it is deleted ([F12 §6.3]; the owner's ruling R-43 of 2026-10-13, OI-1g). A uid deleted in the result keeps only its retained out-edges ([AR §3.4] I39′). All other keys follow. |
| PR-008 | 4 | per-key-rules | design | [AR §5a.7] step 4 | For each remaining key: its class from FC or EC rows (the observation composite as one key); the `conflicted-key` rows first when b, o or t is a conflict value; then the class's rows in table order. Disjoint keys commute. |
| PR-009 | 5 | apply | design | [AR §5a.7] step 5 | The results form a candidate state on dst's view; dst's ref does not move. |
| PR-010 | 6 | validate | design | [AR §5a.7] step 6; [AR §3.4] I37′ | VA rows by their `order`; derived state is recomputed where a check needs it (RE-009). |
| PR-011 | 7 | emit | design | [AR §5a.7] step 7 | One merge commit with parents (tip(dst), tip(src)); its net ops are the state diff against tip(dst); one `Conflict` op per value conflict; one `Violation` op per structural problem; `affected`; markers (RE-003); dst's new absorbed vector (RE-006). |
| PR-012 | 8 | land-or-stage | design | [AR §5a.7] step 8 | LS rows. |
| PR-013 | 8 | resolve | design | [AR §5a.7] step 8; [F12 §6.5] | `resolve <key>` with `--take` ours, theirs or base, or `--value V`, and `resolve --all --policy P`, append `Resolve` commits on the staging ref. A take towards a live side of a `DeleteVsModify` also restores the node's hierarchy key and out-edges (RS-008). |
| PR-014 | 8 | continue | derived | [AR §5a.7] step 8; [F12 §6.5]; [F12 §9.4]; [LQ/canonical-ast §7.2]; [F19 §12.5.5]; [F19 §12.6] | `merge --continue` recomputes the operation against the current tip(dst) with the staged commit's own arguments, its `--base`, policy override and effective `strict` ([F06 §4.4.16]), and re-runs PR-009 to PR-012 with the resolution overlay and refresh below. Resolved keys include eligible `Resolve` ops with `new` equal to `old` and admitted companion keys of direct resolutions. A carried `Resolve` in the first staged commit remains in its changeset and is excluded from the resolved keys and resolver selection and supplies no `stale_resolution` warning. Direct resolutions and carried resolutions of later staged commits are eligible. For each key, select the newest eligible resolver in staging-ref `ref_seq` order and compare the key's whole value at the current dst to that at the first parent of the latest staged commit strictly preceding that resolver. On a difference, keep the recomputed value, emit one `stale_resolution` warning for the key and skip older resolvers. An applying key takes its value from tip(G) except for an ordinary comparison-eligible query whose selected resolver is a direct same-key `Resolve` with a later staged commit, when a different applying non-query schema resolution changes its comparison schema inputs and its other binding inputs, including query dependencies used by the binder, stay fixed. In that case use its recorded `Resolve.new` ([F12 §9.4] step 2). Reconstruct each ordinary named-query comparison disposition from step 1's complete operation states. An applying explicit query resolution, including an admitted confirmation, supersedes that disposition and goes to final validation without refresh. For an unresolved query eligible for step 1's ordinary comparison, refresh only when a different applying non-query schema resolution changes its comparison schema inputs and its other binding inputs, including query dependencies used by the binder, stay fixed. Compare the same two authored alternatives in their recorded grammar versions against the same overlaid schema. Replace the provisional query item, comparison-created `FieldEdit` and comparison-origin `QueryInvalid` together using CS-019 and the applicable MR-061 or MR-062 outcome. Other unresolved queries retain their step-1 comparison dispositions. On a key the overlay set, drop step 1's conflict value, the typed rules' violations, V01's key (a key RS-007's cycle repair reset or, under strict, skipped: MR-039) and the key's `MoveSkipped` hint. Keep every other step-1 structural violation subject to the query refresh rule (MR-036, MR-039, MR-045, MR-055, MR-056, DM-012) and any declaration-report retention exception specified in [F12 §9.4]. Run the validators on the final candidate over the operation's own base, state(D₁) and state(P₂) (for revert or cherry-pick, the DM row's base and source). At V09, regenerate declaration findings when [F12 §9.4] requires it. At V10, coalesce surviving comparison findings with final candidate findings (VA-011). |
| PR-015 | 8 | abort | design | [AR §5a.7] step 8 | `merge --abort` deletes the staging ref; no marker was written for it (RE-004). |
| PR-016 | * | pure | design | [AR §5a.7] step 6; [40 §5.5]; [AR §3.4] I28′, I30′; [F12 §7.1] | The merge reads neither the file system nor git. Its result is a function of the base, dst and src states, whether dst is `main`, the effective strict, the origins RS-007 reads ([AR §11] OQ-A-13 13.4 (a)), the store's set of dropped bodies ([F06 §8.1] DB-1), which only the text rule reads (CS-011; [F12 §7.5] "A dropped body"; spec sync 3), and these tables; conflicts only the file system can settle land as values ([RULES/link-merge-rules] LV rows). The origins are those of each side's value of every merged hierarchy key that a side changed: RS-007 reads them for its two-sided keys and for the determined keys its cycle repair ranks (a one-sided key's side, both sides of a both-same key). Each origin reads the (hlc, commit id), net changeset and parents of the commits on the key's origin walk, and the second parent's value of it at a two-parent commit that changed the key; for a revert or a cherry-pick of C, src's origin is C's (hlc, commit id); for a virtual merge, dst's origins read the folded LCAs. |
| PR-017 | * | order-independent | derived | [60 §3.4] GT6 | The result does not depend on the order in which keys are visited; RS-007's step (2) order (ascending origin, then least uid) is a function of the inputs. |

Validators run on the candidate in this order ([AR §3.4] I37′, [AR §5a.7] step 6). `order` is the position of the
validator V01–V13 of [F13 §5] that the row realises, whose order is normative: violations and conflicts are emitted in
it, and within one position in canonical key order ([F13 §5] VO-2; review pass 1, P1-21). The model checks each by
recomputation over the whole candidate ([60 §4.2]: DFS over the combined graph), never incrementally.

<!-- table: validators -->
| row | order | check | emits | disposition | basis | source | note |
|---|---|---|---|---|---|---|---|
| VA-001 | 1 | threeway-skipped-keys | HierarchyCycle | structural | design | [AR §5a.7] step 6; [AR §3.4] I37′; [F13 §5] V01 | The `threeway` result (RS-007) is applied before anything else; the keys its cycle repair reset or, under strict, skipped are MR-039's. |
| VA-002 | 2 | derive-implied-exogenous-edges | - | none | design | [AR §5a.7] step 6; [AR §3.4] I5′; [F13 §5] V02 | Implied edges {X→D : blocks(X,P), X ∉ subtree(P), D ∈ subtree(P)} over the merged hierarchy. |
| VA-003 | 3 | precedence-acyclic | Cycle | structural | design | [AR §5a.7] step 6; [AR §3.4] I5′; [F13 §5] V03 | blocks ∪ gates ∪ child→parent ∪ implied edges must be acyclic. |
| VA-004 | 4 | structural-endpoints-live | DanglingEdge | structural | design | [AR §5a.7] step 6; [AR §3.4] I2; [AR §5d.3]; [F13 §5] V04 | A live, unflagged structural edge with a deleted endpoint. Historical edges are exempt (tombstone references, I3). Suggested resolution: the edge kind's delete policy, or `--replaced-by`. Outside strict, a two-sided hierarchy key whose three-way value's parent is deleted, while the other side's value has a live parent or none, lands at the other side's value with a `MoveSkipped` hint, unless that value would leave a node unable to reach a root that could before. Under strict, and in that exception also outside strict, the three-way value stays, with no hint, and stages here (RS-007; 13.3 (b)). A key one side moved under a deleted parent stages here. |
| VA-005 | 5 | forest-depth | DepthExceeded, HierarchyCycle | structural | derived | [AR §3.4] I4; [F13 §5] V05; [F19 §12.2] code 67; [F12 §7.9]; [OP-10] | `parent` must stay a forest of depth ≤ 12. Every cycle V05 finds is `HierarchyCycle`, keyed by the hierarchy key of its least uid ([F12 §7.9]): a cycle RS-007 left (one with no repairable key, OQ-A-13 F4), one that an applying resolution closes at `merge --continue` ([F12 §9.4]), and one a candidate's `Move` ops close. A depth above 12 is `DepthExceeded`. I4 holds at every head (I12), so a deeper candidate stages; the `Violation` op's key is the hierarchy key of the least uid deeper than the bound ([F12 §7.9]). |
| VA-006 | 6 | one-active-superseder | SupersedeFork | value | design | [AR §5a.7] step 4 row "supersedes"; [AR §3.4] I6; [F13 §5] V06 | "second active superseder → `SupersedeFork`"; where the value sits is [OP-9]. |
| VA-007 | 7 | duplicate-of-canonical | Cardinality | structural | derived | [AR §3.4] I7; [F13 §5] V07; [F19 §12.2] code 68; [F12 §7.9]; [OP-10] | The target of `duplicate_of` must be canonical; two sides can build a chain of two, which stages. Key: the greatest offending edge key in canonical order ([F12 §7.9]). |
| VA-008 | 7 | structural-cardinality | Cardinality | structural | derived | [AR §3.3]; [F13 §5] V07; [F19 §12.2] code 68; [F12 §7.9]; [OP-10] | `runs_in` ≤ 1 per run, `answers` ≤ 1 active per question; a candidate above either bound stages. Key: as VA-007. |
| VA-009 | 8 | path-claims | PathClaim | value | design | [AR §5a.7] step 6; [AR §3.4] I-F1; [40 §5.5]; [F13 §5] V08 | Details in [RULES/link-merge-rules] PC rows. |
| VA-010 | 9 | schema-conformance | SchemaConflict | structural | design | [AR §5a.7] step 6; [AR §2.12]; [F13 §5] V09 | Every node of the candidate conforms to the merged schema. |
| VA-011 | 10 | named-queries-bind | QueryInvalid | structural | design | [AR §5a.7] step 6; [50 §4.4]; [50 §8.1] F18; [F13 §5] V10; [F19 §12.5.3]; [F19 §12.5.5]; [F19 §12.6] | Parse each query in candidate V10 scope using its recorded grammar version and bind it against the candidate schema and other named queries ([F19 §12.5.3]). Apply the E119 duplicate-display rule to every in-scope query of an ordinary merge's selected candidate or final overlaid continuation candidate, including queries ineligible for authored comparison or refresh. Use the same rule in the suggestion probes for those candidates ([F19 §12.6]). Coalesce the candidate findings and surviving comparison-origin findings into one `QueryInvalid` per query key, ascending bytewise by query name at the V10 slot, including when candidate V10 is skipped. Use candidate V10's first diagnostic when it reports the key. Otherwise use the first diagnostic of the first failing authored alternative in destination, source order. [F19 §12.6] governs the description and suggestion. |
| VA-012 | 11 | named-query-call-graph | QueryCycle | structural | design | [AR §5a.7] step 6; [50 §4.4]; [50 §8.1] F18; [F13 §5] V11 | The named-query call graph stays acyclic. |
| VA-013 | 12 | plan-read-only | PlanMask | structural | derived | [AR §5a.7] step 6; [AR §3.4] I33′; [F13 §5] V12; [F19 §12.2] code 72; [F12 §7.9]; [OP-10] | On `plan/*`, `status`, `resolution`, `assignee` and claims are read-only; a merge into `plan/*` that would write one of them stages. Key: the masked key ([F12 §7.9]). |
| VA-014 | 13 | duplicate-hint | Duplicate | hint | design | [AR §5a.7] step 6; [AR §5a.8]; [F13 §5] V13 | Trigger: HT-001. |
| VA-015 | 13 | contradiction-hint | Contradiction | hint | design | [AR §5a.7] step 6; [AR §5a.8]; [F13 §5] V13 | Trigger: HT-002. |
| VA-016 | 3 | other-kinds-acyclic | Cycle | structural | proposed | [AR §3.3]; [F13 §5] V03; [F19 §12.2] code 65; [OP-10] | `merge_after`, `depends_on`, `supersedes`, `derived_from` and `discovered_from` are declared acyclic but are not in I37′'s list; checked at V03's position, with V03's class. |

The land-or-stage decision. *strict* is `--strict` or the store key `merge.strict` (default `false`, [AR §13]); a
command-line flag outranks the key. `merge --continue` takes the effective `strict` its staged commit recorded
([F06 §4.4.16]; PR-014), not the key's value at the continue.

<!-- table: land-or-stage -->
| row | violations | conflicts | strict | outcome | basis | source | note |
|---|---|---|---|---|---|---|---|
| LS-001 | >=1 | any | any | stage | design | [AR §5a.7] step 8; [AR §2.7] | The merge commit lands on `merge/<dst>/from/<src>` (a sync of lane L on `merge/<L>/from/main`); dst is untouched; exit 6 with the violations and suggested resolutions. |
| LS-002 | 0 | >=1 | yes | stage | design | [AR §5a.7] step 8; [AR §13] `merge.strict` | - |
| LS-003 | 0 | >=1 | no | land-conflicted | design | [AR §5a.7] step 8; [AR §5a.8] | The merge commit lands on dst; nodes with conflict values get `conflicted` and leave `ready`. |
| LS-004 | 0 | 0 | any | land | design | [AR §5a.7] step 8 | - |

## 11. The recursive virtual base

The rule of [60 §3.4] and [AR §5a.7] step 1 (I31′ as amended). The model computes it by definition: full ancestor
sets, maximal common ancestors, and each LCA's state materialised and merged by these same tables, recursively
([60 §4.2]).

<!-- table: virtual-base -->
| row | condition | outcome | basis | source | note |
|---|---|---|---|---|---|
| VB-001 | always | lcas=maximal(ancestors(dst)&ancestors(src)) | design | [AR §5a.7] step 1; [60 §4.2] | Ancestors-or-self of tip(dst) and tip(src); the LCAs are the maximal elements of their intersection. |
| VB-002 | base-flag | base=state(flag) | design | [AR §5a.7] step 1 | `--base <commit>` overrides; no virtual base is computed. |
| VB-003 | lca-count=0 | base=empty-state | proposed | [OP-19] | Unrelated histories (possible after importing a foreign root): the base holds no node, schema item or query. |
| VB-004 | lca-count=1 | base=state(lca) | design | [AR §5a.7] step 1; [AR §3.4] I25′ | The daily case. |
| VB-005 | lca-count>=2 | order=gen-asc,id-asc | design | [AR §5a.7] step 1; [60 §3.4] | "in generation order (ties by lowest commit id)"; commit ids compared bytewise. |
| VB-006 | lca-count>=2 | base=fold(V1=state(L1),Vk=merge(V(k-1),Lk)) | design | [AR §5a.7] step 1; [60 §3.4] | "merged pairwise … by these same typed rules and the result is the base". Each inner merge has dst = V(k−1) and src = Lk, and its own base is the virtual base of that pair, computed recursively over the DAG extended by the virtual commits (a virtual commit's parents are V(k−1) and Lk). |
| VB-007 | virtual-merge | dst-main=false | proposed | [OP-19] | Inside a virtual merge no dst is `main`: MR-011 and MR-016 never apply there. |
| VB-008 | virtual-merge | dst=V(k-1),src=L(k) | proposed | [OP-19] | Direction matters for the rows that prefer dst: MR-046, MR-061, LM-004, LM-014. |
| VB-009 | virtual-merge | validators=not-run | proposed | [OP-19] | A virtual base need not satisfy invariants; only the final candidate is validated, and a virtual merge never stages. |
| VB-010 | virtual-merge | conflicts=kept-as-values | design | [AR §5a.7] step 1; [60 §3.4] | A key the inner merge leaves in conflict holds that conflict value in the base. |
| VB-011 | virtual-merge | origins=folded-lcas | proposed | [F12 §5.3] VM-7; [AR §11] OQ-A-13; [OP-19] | For RS-007 inside a virtual merge, dst's values take the latest origin among the folded LCAs that hold them, else (0, 0), and src's are its LCA's ([F12 §5.2]). A virtual merge resets and skips silently and gives no hint ([F12 §5.7] VBC-10; VB-019). |
| VB-012 | virtual-merge | link-rules=apply | derived | [40 §5.5]; [60 §3.4] | Composition and re-key ([RULES/link-merge-rules]) run inside virtual merges like every other rule. |
| VB-019 | virtual-merge | auto-policy=ignored | proposed | [F12 §5.3] VM-2; [OP-19] | No automatic policy applies inside a virtual merge: `merge.policy.<kind>`, `--policy` and `--strict` of the outer command are ignored, and a `DeleteVsModify` takes the kind's EP row from the schema of the virtual merge's dst state. An automatic `ours`/`theirs` there would pick one LCA's value by generation order, the silent choice the virtual base exists to prevent, and the base would depend on the command line. |
| VB-013 | vb-conflict | same=clean | design | [60 §3.4] | MR-001: "two sides that resolved it identically never do". |
| VB-014 | vb-conflict | differ=conflict | design | [60 §3.4]; [F12 §5.4] RVB-4 | MR-002: "two sides that resolved a criss-cross differently always conflict", read as "both sides changed the key since the virtual base and differ" ([OP-18]). |
| VB-018 | vb-conflict | one-side-untouched=other-side | derived | [AR §3.4] I25′; [F12 §5.4] RVB-2, RVB-3; [F12 §5.7] VBC-3; [OP-18] | MR-003 and MR-004: a side that still holds the virtual base's conflict value, in either orientation ([F12 §5.4]'s ≈), did not touch the key since the base, so the other side's value lands, clean, as at a real LCA, for both lanes of VBC-3 (spec sync 2b). |
| VB-015 | property | independent-of-lca-enumeration-order | design | [60 §3.4] GT6 | Follows from VB-005's total order. |
| VB-016 | property | agreed-untouched-key-never-conflicts | design | [60 §3.4] GT6 | "a key both LCAs agree on and neither side touched never conflicts". |
| VB-017 | daily-path | sync-first=single-lca | design | [AR §5a.7] step 0 | After PR-001 the LCA of a merge of a branch into `main` is tip(main); the virtual base arises only in cross-lane and branch-of-branch merges (CM9), and in a merge into `main` of a tag or an `import/*` or `orphans/*` ref, which runs without step 0. |

## 12. Derived merges

Every three-way operation is one of these rows: the same rules with different inputs. `vbase` is the base of §11
computed for the row's dst and src.

<!-- table: derived-merges -->
| row | operation | dst | src | base | special | basis | source | note |
|---|---|---|---|---|---|---|---|---|
| DM-001 | merge | tip(dst) | tip(src) | vbase | - | design | [AR §5a.7] | - |
| DM-002 | sync | tip(lane) | tip(main) | vbase | - | design | [AR §5a.3]; [AR §5a.7] step 0 | `sync` = `merge main --into <lane>`; dst is the lane, never `main`. The engine stores only the residue; the canonical op list is the full state diff ([AR §4.6], [72 M5]). |
| DM-003 | cherry-pick | tip(R) | state(c) | state(p1(c)) | DM-012, DM-013, DM-016 | design | [AR §5a.5] | "3-way apply of the commit's changeset with base = its first parent onto R's view". |
| DM-004 | revert | tip(R) | state(p1(c)) | state(c) | DM-012, DM-013, DM-016, DM-017 | design | [AR §5a.5]; [60 §4.2]; [F06 §7.10] | The inverse changeset as a three-way apply; before-images make it exact. A node c created is never made absent (DM-017). |
| DM-005 | revert-merge-mainline-1 | tip(R) | state(p1(c)) | state(c) | DM-012, DM-013, DM-016, DM-017 | design | [AR §5a.5] CL8; [F06 §7.10] | The merge record stores the merged ops with before-images. |
| DM-006 | revert-merge-mainline-2 | - | - | - | refuse | design | [AR §5a.5]; [F19 §10.2] `revert_refused` | "`--mainline 2` is refused": [F19 §10.2] `revert_refused`, exit 6. |
| DM-007 | revert-sync | - | - | - | refuse | design | [AR §5a.5]; [F19 §10.2] `revert_refused` | A sync stores only the residue; use `undo` on the lane. Refused with `revert_refused`, exit 6. |
| DM-008 | revert-with-dependents | - | - | - | refuse | design | [AR §5a.5]; [F19 §10.2] `revert_refused` | Refused with the dependent set when a later commit on R depends structurally on the reverted one: it added a structural edge to, or a child of, a node the reverted commit created; it completed a task the reverted commit reopened; or it resolved a conflict the reverted commit introduced. The refusal is [F19 §10.2] `revert_refused`, exit 6. |
| DM-009 | virtual | V(k-1) | L(k) | vbase | VB-007, VB-009 | design | [60 §3.4] | §11. |
| DM-010 | foreign-merge-import | state(p1) | state(p2) | vbase | DM-014, DM-015 | design | [AR §5b.6] step 3; [AR §3.4] I30′ | A two-parent foreign git commit is imported as a moirai merge computed by these rules. |
| DM-011 | import-merge | tip(ref) | tip(import/ref) | vbase | - | design | [AR §5b.6] step 4 | A clean imported chain behind a moved local ref: `merge import/<ref> --into <ref>`, its LCA at the last common exported commit; `image.import-merge = stage` stages instead. |
| DM-012 | revert-or-cherry-pick | - | - | - | notfound | proposed | [AR §5a.5]; [AR §3.4] I34′; [OP-21] | `NotFound` (structural; staged on `merge/<R>/from/<commit>`): src changes a key whose uid, or for an edge whose source or destination uid, is live in the base but deleted or absent on dst. |
| DM-013 | revert-or-cherry-pick | - | - | - | data | proposed | [AR §5a.5]; [AR §2.7]; [OP-20] | The `DATA` case is the `both` case of the key's class; for `scalar` keys it lands as `FieldEdit` (MR-009). |
| DM-014 | foreign-merge-import | - | - | - | texthunk-from-foreign-tree | design | [AR §5b.6] step 3 | For a `TextHunk`, a line present in the foreign file and in exactly one side is taken as that side's resolution; any remaining disagreement is a conflict value. |
| DM-015 | foreign-merge-import | - | - | - | counters-from-typed-merge | design | [AR §5b.6] step 3; [AR §3.4] I30′; [F14 §11.2] | Counters come from the typed merge (MR-026) of the parents' imported states over their LCA, never from a text merge or from the foreign file's ledger lines: when both parents merged one shared increment, the union of their ledger lines counts it twice (spec sync 2b; [AR §5b.6] step 3's "union of the `incr` ledger lines" is edited at WP-81a). |
| DM-016 | revert-or-cherry-pick-pruned | - | - | - | refuse | derived | [F06 §4.4.15]; [F06 §7.10]; [F19 §10.2] `commit_pruned` | A commit `gc` pruned to its header has no ops or before-images, so it is never reverted or picked: [F19 §10.2] `commit_pruned`, exit 3, before any state is read (review pass 1 round 2, S1-21 and A1-5). |
| DM-017 | revert-creation | - | - | - | src-absent-reads-inverse | proposed | [F06 §7.10] "`Create` → `Delete`", "`CreateDeleted` has no inverse"; [F12 §7.8]; [OP-33] | On an existence key whose base value (state(c)) is not `absent` and whose src value (state(p1(c))) is `absent`, c brought the node into being, and a revert never makes a node `absent`: when c created it live, src reads as the tombstone that [F06 §7.10]'s inverse `Delete` writes, `deleted(kind, "", none)` (`reason` 0, `replaced_by` 0), so the node is deleted (CS-014 and DM-012 apply as to any delete); when c took it from `absent` to `deleted` (`CreateDeleted`), src reads as b, so dst's value stays and no existence op is emitted. The node's other keys follow their own rows. |

## 13. Runtime and derived state

Leases, markers and the rest of the store-level runtime state are never merged ([AR §5d.1], I36′). A merge affects
them only through the commit it lands.

<!-- table: runtime-effects -->
| row | class | effect | basis | source | note |
|---|---|---|---|---|---|
| RE-001 | lease | not-merged | design | [AR §5d.1]; [AR §3.4] I36′ | Leases are store-wide and keyed by (#N, lease id); a merge never creates, moves or releases one. |
| RE-002 | marker | not-merged | design | [AR §5d.1]; [AR §3.4] I36′ | `settled`, `deleted` and `cleared` markers are never versioned or exported. |
| RE-003 | marker | follow-hold-changes | derived | [AR §4.5] step 4; [AR §5a.7] step 7; [72 M4]; [RULES/state-definition ME-001]; [RULES/state-definition ME-002]; [RULES/state-definition ME-003]; [RULES/state-definition ME-004] | The landing commit changes the marker cache exactly where dst's hold of a node changes between tip(dst) and the merge commit (its net ops against tip(dst)): a hold the merge itself produced originates a marker (ME-001); a hold taken from src joins the holder set of src's origin (ME-002, ME-003), so a merge propagates a completion and does not originate it again; a hold that ends leaves its holder set, and `cleared` is written for the marker key (#N, origin ref, origin commit) only when no holder remains (ME-004). Review pass 1 (S1-16) adopted this origin reading. |
| RE-004 | marker | none-on-staging | design | [AR §5a.7] step 7; [72 M4] | A commit on a staging ref emits no marker; the landing commit of `merge --continue` does. |
| RE-005 | absorbed | src-seq-and-max | design | [AR §5a.7] step 7; [AR §5d.1]; [RULES/state-definition VR-003] | dst's new vector: `absorbed_dst[src] = ref_seq(tip src)`, every other entry the maximum of both sides' entries. This equals VR-003's pointwise maximum whenever tip(src) landed on src. |
| RE-006 | absorbed | recorded-in-commit | design | [AR §4.3] `n_absorbed`; [AR §5a.7] step 7 | The merge and sync records carry dst's vector after the commit. |
| RE-007 | rev_seq | merge-seq | design | [AR §5a.7] step 7 | `rev_seq` of every touched node becomes the merge commit's seq, above both inputs. |
| RE-008 | conflicted | set-on-conflict-value | design | [AR §3.5]; [AR §5a.7] step 8 | A node that holds a conflict value is `conflicted` and out of `ready`; `resolve` clears it. |
| RE-009 | derived | recompute | design | [AR §3.5]; [AR §3.4] I9; [60 §4.2] | `open_blockers`, rollups, `suspect`, `has_dangling`, `unblocked`, `is_blocker` and `topo` are recomputed from the merged primary data; the model recomputes them from scratch. |
| RE-010 | affected | complete-or-flagged | design | [AR §3.4] I42′; [50 §8.1] F15, F16; [F13 §6.3]; [F17 §8.2] | `affected` names every node whose derived predicates changed, or the commit has `affected_complete = 0`, which happens only when the number of nodes whose `suspect` value changed (S(c)) exceeds `store.suspect-budget` ([F13 §6.3], [F17 §8.2]; [RULES/delete-policy-matrix] DS-010). |
| RE-011 | idempotency | not-merged | design | [AR §5d.1]; [AR §6.4] | Keyed by branch; a replay on a branch the original was merged into returns the original result (N13e). |
| RE-012 | alloc-uidx | not-merged | design | [AR §5d.1]; [40 §2.3] | `#N` allocation is store-wide; a re-keyed node gets a new `#N` (RK-008). |
| RE-013 | refs-heads-pins | not-merged | design | [AR §5d.1] | Refs, client heads, pins, `gitmap`, the alias map and caches are runtime. |
| RE-014 | r4-runtime | not-merged | design | [AR §5d.1]; [AR §3.4] I-F4 | `TREES`, `FILEOBS`, `PENDING`, `FSINTENT`, `FPRINT`, `JOURNALCUR`, `DIRMAP`, `PREFIXEV`, `GITFACTS`, `ANCHORRES`. |
| RE-015 | i26 | model-evaluates-definition | design | [AR §3.4] I26′; [60 §4.2]; [72 M4] | The model decides `ready` and `claim` exclusion from I26′'s state definition over all live refs; RE-003's markers are only compared with the engine's ([60 §4.4] item 5). |

## 14. Hints

<!-- table: hints -->
| row | hint | trigger | basis | source | note |
|---|---|---|---|---|---|
| HT-001 | `Duplicate` | same-kind-same-title-same-parent | proposed | [AR §5a.8]; [11 §5.4] step 5; [OP-23] | Two live nodes of one kind with equal titles under one parent after the merge, at least one added by the merge. |
| HT-002 | `Contradiction` | active-rules-same-applies_to-contradicts-or-same-heading | proposed | [AR §5a.8]; [11 §5.4] step 5; [OP-23] | Two active rules with equal `applies_to` joined by a `contradicts` edge, or with identical headings. |
| HT-003 | `ForeignMerge` | foreign-two-parent-import | proposed | [AR §5a.8]; [AR §5b.6] step 3; [OP-23] | Logged when DM-010 imports a foreign merge. |
| HT-004 | `MoveSkipped` | two-sided-value-skipped | proposed | [AR §11] OQ-A-13; [OP-23]; [OP-35] | One line per two-sided key that RS-007 lands at the other side's value (its step (2)): `<key> took <side>; <other> skipped (<reason>)`, `<side>` `ours` (dst) or `theirs` (src), `<reason>` `cycle` or `dead-parent`. The lines come before V13's hints; there is none inside a virtual merge (VB-019), and under strict the key stages instead (MR-039, VA-004). Its code is 132 in [F19 §12.3] (CM-026). |

## 15. Source map

Every row of the design's merge tables, with the rule rows that realise it. The model checks only that the cited rows
exist; the owner uses this table to check that nothing was dropped.

<!-- table: source-map -->
| row | source_row | realized_by | note |
|---|---|---|---|
| SM-001 | AR-5a.7-r01-status | MR-021, MR-022, MR-023, MR-024, MR-025, SL-001 | [AR §5a.7] step 4 "status (per-kind lattice from the schema)"; with every SL row. |
| SM-002 | AR-5a.7-r02-scalar | MR-006, MR-007, MR-008, MR-009 | "enum / number scalar". |
| SM-003 | AR-5a.7-r03-counter | MR-026 | "counter (`Incr`)". |
| SM-004 | AR-5a.7-r04-set | MR-027 | "set". |
| SM-005 | AR-5a.7-r05-text | MR-028, MR-031, MR-032, MR-036, MR-038 | "text", with the removed-text guard. |
| SM-006 | AR-5a.7-r06-parent-order | MR-039, MR-040, VA-001 | "`parent` / `order`". |
| SM-007 | AR-5a.7-r07-existence | MR-041, MR-042, MR-043, MR-044, EP-001, AP-004, AP-005 | "existence"; with every EP row. |
| SM-008 | AR-5a.7-r08-structural-edge-to-deleted | VA-004 | "structural edge to a node deleted on the other side". |
| SM-009 | AR-5a.7-r09-supersedes | VA-006 | "`supersedes`". |
| SM-010 | AR-5a.7-r10-owner-authority | MR-010, MR-011, MR-014, MR-016, MR-019 | "owner-authority fields". |
| SM-011 | AR-5a.7-r11-schema | MR-052, MR-053, MR-055, VA-010 | "schema". |
| SM-012 | AR-5a.7-r12-pinned-commit | MR-048, MR-050 | "`pinned_commit` on citations". |
| SM-013 | AR-5a.7-r13-r4-composite | LM-001, LM-004, LM-005, LM-006 | R4 observation composite. |
| SM-014 | AR-5a.7-r14-r4-existence | LM-007, LM-008, LM-010 | R4 existence of derived-uid kinds. |
| SM-015 | AR-5a.7-r15-r4-status | MR-024, MR-025, SL-040, SL-041 | R4 artifact status. |
| SM-016 | AR-5a.7-r16-r4-root-path | VA-009, PC-001, PC-002 | R4 (root, exact path). |
| SM-017 | AR-5a.7-r17-r4-anchors-globs-pathmoves | LM-016, LM-017, LM-018, LM-019, LM-021 | R4 anchors, globs, `path_moves`. |
| SM-018 | AR-5a.7-r18-r5-named-query | MR-057, MR-058, MR-060, MR-061, MR-062, VA-011, VA-012 | R5 named-query definition. |
| SM-019 | AR-5a.7-step0-sync-first | PR-001, VB-017 | - |
| SM-020 | AR-5a.7-step1-lca-rvb | VB-001, VB-004, VB-005, VB-006, VB-013, VB-014, VB-018 | - |
| SM-021 | AR-5a.7-step6-validators | VA-001, VA-002, VA-003, VA-004, VA-009, VA-010, VA-011, VA-012, VA-013, VA-014 | I37′ order. |
| SM-022 | AR-5a.7-step7-emit | PR-011, RE-003, RE-004, RE-005, RE-007 | - |
| SM-023 | AR-5a.7-step8-land-or-stage | LS-001, LS-002, LS-003, LS-004, PR-013, PR-014, PR-015 | - |
| SM-024 | AR-5a.8-taxonomy | CM-001, CM-009, CM-020 | With every CM row. |
| SM-025 | AR-5d.3-node-40-at-merge | MR-042, MR-043, VA-004, EC-012 | "main only read #40 → delete wins"; "modified → `DeleteVsModify`"; "structural edge → `DanglingEdge`"; historical edges become tombstone references. |
| SM-026 | 50-4.4-versioning-and-merge | MR-058, MR-060, MR-061, MR-062, VA-011, VA-012 | [50 §4.4] "Versioning and merge". |
| SM-027 | 60-3.4-rvb | VB-005, VB-006, VB-013, VB-014, VB-015, VB-016, VB-018 | [60 §3.4] "The recursive virtual base" and its GT6 properties; VB-018 reads its "conflicts whenever they differ" with I25′ ([OP-18]). |
| SM-028 | AR-5a.5-revert-cherry-pick | DM-003, DM-004, DM-005, DM-006, DM-007, DM-008, DM-012, DM-013, DM-016, DM-017 | - |
| SM-029 | AR-5b.6-import-merges | DM-010, DM-011, DM-014, DM-015 | I30′. |
| SM-030 | AR-11-33-dropped-body-merge | CS-011, MR-032, MR-038, PR-016 | Owner decision #33 (OQ-A-7): a body key whose case needs diff3 while b, o or t is a dropped body takes a `TextHunk` whose sides are the hashes ([F12 §7.5] "A dropped body"; spec sync 3). |

## Coverage

Rule tables specify semantics, not bytes; the byte layouts of the values and codes named here are in [F06]
(`Conflict`, `Violation`, `Resolve` ops), [F07] (the canonical key classes), [F08] (the schema's class and
`uid_derivation` columns) and [F12] (the conflict-class enum). Rows of the M0 checklists this file covers:

| Checklist row | Covered by |
|---|---|
| [60 §2.5] "Schema as data": fields (type, lattice, class); edges (class) | `field-class`, `edge-class`, `status-lattice`, `merge-classes` |
| [60 §2.5] "Canonical form" item 10 key classes (as merge keys) | §2, `merge-classes` |
| [50 §8.1] F3: a named query is one atomic value for merge | MR-057 to MR-062 |
| [50 §8.1] F18: `QueryInvalid`, `QueryCycle` and the named-query merge validator | VA-011, VA-012, CM-018, CM-019 |
| [40 §2.11] R-2: merge classes `observation` and `identity` in the schema's merge-class enum | MC-015, MC-016, FC-106 to FC-114 |
| [40 §2.11] R-3: the merge re-key rule | MC-020; rules in [RULES/link-merge-rules] |
| [40 §2.11] R-12: I-F1 at merge | VA-009 |
| [60 §3.4]: the recursive virtual base | `virtual-base`, MR-001 to MR-004 |
| [AR §3.4] I25′, I31′, I34′, I36′, I37′, I41′ | MR rows (I25′), VB-005/VB-006 with MR-001 to MR-004 and VB-018 (I31′), DM-012/DM-013 (I34′), RE-001/RE-002 (I36′), `validators` (I37′), PR-002 (I41′) |
| [AR §11] #33, OQ-A-7: a dropped body in the text rule ([F12 §7.5] "A dropped body", [F06 §8.1] DB-7; spec sync 3) | CS-011, MR-032, MR-038, PR-016, SM-030; GT2 compares the model's result with the engine's from M2, when the engine has bodies ([API §2.2]) |

No X-F row and no [90 §10.1] item concerns merge rules.

## Holes

None. No merge rule depends on a value an M0 measurement decides: `store.kahn-fallback-edges` changes only how the
engine checks VA-003, not the result, and the model always checks by full recomputation.

## Open points for the review

Each point names the rows it affects and the chapter or WP that owns the final text.

1. **Scope of "owner-authority fields"** (MC-003, MC-004, MR-010 to MR-020, FC-064, FC-072, FC-078). [AR §5a.7] lists
   "owner-authority fields (`authority = owner`, `owner_quote`)". This table takes the narrow reading: the
   `owner_quote` field, and the `authority` field whenever `owner` is involved. The broad reading — every field, the
   status and the body of a node whose `authority` is `owner` — would also protect a rule's `text` from a lane's edit,
   which fits "a lane may never override an owner ruling" ([11 §5.4]). Two further choices: "otherwise conflict" is
   read as "both sides changed" (I25′ forbids a conflict on a one-sided change), and when dst is `main` a lane's change
   is dropped with no record, because the taxonomy has no hint for it. The owner chooses the reading; a hint class for
   the drop would be [F12]'s.
2. **Finding lattice** (SL-027 to SL-032). [AR §3.2] writes `open < (confirmed | refuted) < (fixed | deferred |
   withdrawn)`, which makes `refuted < fixed`: a side that refuted and a side that confirmed and fixed would join
   silently to `fixed`, the S12 hazard. [AR §3.6] allows `open → deferred | withdrawn` and only `confirmed → fixed`.
   This table uses the order of [AR §3.6]'s transitions (fixed above confirmed only; deferred and withdrawn above open
   only), so every disagreement is a `StatusFork`. [AR §3.2]'s notation is corrected by WP-14.
3. **Status and resolution** (MR-025, FC-007). The status key carries the resolution ([AR §4.6] item 10). Equal
   statuses with different resolutions (for example `done/completed` and `done/duplicate`) are treated as a
   `StatusFork`; the design is silent.
4. **Question `answered`** (SL-024, SL-025). [AR §3.2] and [AR §3.5] derive `answered` from a visible `answers` edge,
   while [AR §3.6] writes it as a transition. If the stored status never holds `answered`, SL-025 is unreachable and
   `answered` is derived only. WP-14 decides whether `answered` is stored.
5. **`DeleteVsModify` details** (RS-008, EP-006 to EP-014, MR-042). (a) The design names defaults only for tasks
   (`delete-wins`) and knowledge (`resurrect`); every other random-uid kind is proposed `resurrect` because the conflict
   value always lands, so resurrecting loses nothing and keeps structural referrers valid. (b) With the default
   `none` for `artifact` and root nodes, dst's state stands provisionally. For ordinary plain artifact LM-010, R-1061
   allows destination `ours` or `theirs` to take the whole artifact without a command override, fixing it for RS-007.
   A stored provisional policy retains the conflict, and an explicit command retains it with its selected provisional
   side regardless of the destination policy. Contextual validation still applies. (c) Under `delete-wins` the conflict value must
   keep the modifying side's other keys, or `resolve --take` cannot restore them. **Settled** (review pass 1, S1-22):
   a `live` side carries its node image of value keys inside the closed set ([F06 §6.2] `snap`, [F06 §6.3]); the
   hierarchy key and the out-edges, which the image does not hold, are restored from that side's state at the
   merge that made the conflict value by ordinary ops of the `Resolve` commit ([F12 §6.5]; RS-008). No hashed byte changes, and the model
   computes the same side state from history. (d) A tombstone `.moi` file keeps no fields ([AR §5b.2] rule 8), so the
   `conflict existence` line of a provisionally deleted node needs a place in the image. **Settled** by [F14 §6.8.1]: a
   provisionally deleted node is a tombstone file carrying its `conflict existence` line.
6. **"Modified" for `DeleteVsModify`** (CS-014). Defined as any change to a key whose first component is the uid,
   out-edges included and in-edges excluded. This matches [AR §5d.3]'s three cases (read, modified, structural edge
   added) and is proposed as their exact boundary.
7. **Both sides deleted, differently** (MR-046). The node is deleted with dst's `reason` and `replaced_by`. The
   alternative is a `FieldEdit` on the existence key, which would need a conflict on a tombstone (point 5 d).
8. **Edge removed on one side, re-pinned on the other** (MR-051; also LM-022 for anchors). Proposed `FieldEdit` on the
   edge key, so neither the removal nor the re-pin is lost silently. Add-wins would keep the edge; remove-wins would
   drop the re-pin.
9. **Where `SupersedeFork` sits** (VA-006, CM-005). Two superseders are two different edge keys, while a conflict value
   needs one key. Proposed: the value sits on the src-side superseder's edge key (base `absent`, ours `absent`, theirs
   present). WP-12 fixed that key form ([F12 §6.2]). This file first also proposed that both superseders be
   `conflicted`; it now follows [F12 §6.3], where `conflicted` follows key ownership, so only the src-side superseder
   (the owner of the edge key) is flagged, and flagging the other would need a derived rule beyond ownership ([F12] open
   point 7).
10. **Validator classes the taxonomy lacks** (VA-005, VA-007, VA-008, VA-013, VA-016). [AR §5a.8] names no class for a
    forest deeper than 12 (I4), a `duplicate_of` chain of two (I7), `runs_in` or `answers` cardinality, or a merge that
    would write read-only fields on `plan/*` (I33′). Proposed: structural classes, since each breaks an invariant that
    I12 requires at every head. **Settled** in review pass 1 (P1-21): [F19 §12.2] assigns `DepthExceeded` (67),
    `Cardinality` (68) and `PlanMask` (72), [F12 §7.9] gives their `Violation` keys and [F13 §5] V05, V07 and V12 emit
    them; VA-005, VA-007, VA-008 and VA-013 now emit them (basis `derived`), CM-023 to CM-025 list them, and the `order`
    column takes [F13 §5]'s positions. Separately, VA-016 proposes that every
    edge kind declared acyclic be checked with `Cycle`, because two branches can close a cycle that each branch's
    "acyclic by construction" cannot see.
11. **Field types outside the closed type set** (FC-004, FC-005, FC-050, FC-051, FC-077, FC-081, FC-104, FC-139–144).
    The closed type set of [AR §3.1] has no list, struct or symbol type, yet [AR §3.2] declares `list<…>` and struct fields and
    `sym` fields. Proposed: lists and structs merge as atomic scalars; `sym` fields are scalars. `title` and
    `abstract` are single-line and merge as scalars (`FieldEdit`, not `TextHunk`); the `.moi` conflict key for `title`
    is WP-15's. WP-14 maps each field to the closed set.
    [F08 §9.3] and [F08 open point 10] settle the former `applies_to` and `env` struct mappings. Each `applies_to`
    becomes one tagged `glob-set` field (FC-139, FC-140), and `measurement.env` becomes four independent scalar
    fields (FC-141–144), withdrawing FC-104.
12. **Emptying the whole `applies_to` scope** (FC-058–061, FC-066–069, FC-139, FC-140). [F08 §5.4.6], [F08 §9.3]
    and [F08 open point 10] settle the field shape: each scope is one tagged `glob-set`, with composition only for
    `path:` elements. The component rows are withdrawn. An empty scope means `*`: with base {X}, one side removes X
    and the other adds Y. Ordinary set merging yields {Y}, which narrows the widening to all. The review still
    decides whether emptying the whole scope should conflict with a concurrent modification.
13. **diff3 must be one specified function** (MR-031, CS-011). Whether diff3 finds a conflict depends on the line
    diff. The model and the engine agree only if [F12] specifies the diff (FL-1's histogram diff) and the hunk rule
    exactly; the model then implements that text independently. Answered by [F12 §7.5] (the line diff HD and diff3).
14. **Removed-text guard** (CS-012, MR-036). The design names the guard without a formula. Proposed: for each side S,
    the lines S has and the merged text lacks (as multisets) must all be in the base. A correct diff3 always passes, so
    the guard catches hunk misalignment and repeated lines. [F12 §7.5] states the guard over its lines.
15. **Hierarchy details** (RS-007, MR-039, MR-040, CS-013, VB-011, HT-004). **Decided by OQ-A-13** (the owner,
    2026-10-07; applied in wave 3e): RS-007 is `threeway`, a per-key three-way rule by state with a cycle repair
    ([AR §11] OQ-A-13: K2 with the exactness fixes F1 to F5). A key takes the value of the side that changed it. A key
    both sides changed to different values takes the value with the later origin, t's on a tie, unless exactly one side
    only reordered it, when the other side's reparent wins (13.5 (b)). The origin of a value is the commit that produced
    it, read by state: a commit that holds a parent's value passes it on (a sync, a merge into `main`, a resolution
    whose value equals a parent's, whatever its choice), and a move, a revert or a resolution whose value
    equals neither parent's produces a new one (13.4 (a) read by state, the owner's ruling R-20 of 2026-10-12). When the
    result is not a forest, the repair resets to b one determined key on a cycle that no choice of the two-sided keys
    avoids, chosen by its tie-breaks, and that key stages (MR-039). A two-sided key whose value would leave a node
    unable to reach a root, or is under a deleted parent while the other side's value has a live parent or none, lands
    at the other side's value with a `MoveSkipped` hint (HT-004), and under strict it stages instead (13.3 (b)). A
    two-sided key whose value is under a deleted parent keeps that value when the other side's value would leave a node
    unable to reach a root: it gets no hint, and VA-004 stages it, also outside strict. A key equal in b, o and t keeps
    its value. RS-007 states the rule in full.
    **History** (spec sync 2b, the WP-91 review, fix and closure; [F12 §5.3] VM-7, [F12 §7.4]), which OQ-A-13 replaced:
    per-commit steps. Each commit a side made since the base that has hierarchy entries is one step keyed by its (hlc,
    commit id) and valued in that commit's state; after a step that leaves a cycle, the step's moves are undone least
    uid first, and a key whose last move was undone is `kleppmann-skipped`. The
    first draft gave each key one move, its side's final value keyed by the newest commit that changed it; moves of one
    commit then shared a key and the uid tie-break ordered them, so a parent/child swap made in one `TX` was skipped,
    and a side that restructured over several commits met cycles its own history never had (a three-commit restructure
    staged `#1.parent HierarchyCycle` on `sync` and on the merge into `main`). A one-step-per-order-key reading (moves
    with one (hlc, id) applied together) fixed only the first; per-commit steps contain it within a commit and replay a
    linear chain of single-parent commits from the base through that side's own forests, so, merged into a dst that made
    no commit since the base, it never skips (RS-007; the known cases outside it are open point 35). Since
    [AR §11] OQ-A-11, a merge whose base's commit is tip(dst) replays nothing and takes src's hierarchy, every other
    merge replays from the replay start R, a commit every replayed commit descends from, and the (0, 0) step covers a
    side value that no step of that side since R sets; a revert or a cherry-pick starts from o instead (open point 35
    (ii), spec sync 3). "Skipped and logged" is read together with `HierarchyCycle` being structural: the move is undone
    in the staged candidate and the merge stages.
16. **Schema merge details** (MR-055, MR-056, CS-017). Two different definitions of one new item are proposed as
    `SchemaConflict`; identical strengthenings on both sides are `same` and clean. Enum integers are "never reused"
    ([AR §3.4] I11), but two lanes that each add an enum value may pick the same integer; whether enum integers are
    allocated store-wide, like `#N`, is WP-14's.
17. **Named queries** (MR-060, MR-061). Proposed: under `DROP` versus modify, the modified definition stays until
    resolved. MR-061 is settled in [LQ/canonical-ast §7.2]: equal successful bindings in the ordinary comparison select the whole destination item.
18. **Merging over conflict values** (MR-001 to MR-005, RS-010, VB-014, VB-018). Settled in review pass 1 (S1-15) with
    [F12 §5.4] RVB-1 to RVB-4. [60 §3.4] and [AR §5a.7] step 1 say a key whose virtual-base value is a conflict value
    "conflicts whenever they differ". Read literally, a side that still holds the base's conflict value (it never
    touched the key) would conflict with a side that resolved it, which I25′ forbids and which MR-004 does not do at a
    real LCA. The rows now run in the order MR-001 (same: clean), MR-003 and MR-004 (one side untouched: the other
    side's value lands, clean), MR-002 (both changed and differ: conflict), so the sentence reads "conflicts whenever
    both sides changed it and they differ" (VB-018). MR-002's conflict value takes the inner base b′ (b's
    `base` field), the flat sides and the class of the key's value rows on them, else b's class (RS-010), so it never
    nests. [60 §3.4], [AR §5a.7] step 1 and [AR §3.4] I31′ should be edited to that wording at WP-81a, and [60 §3.13] GT6
    gains the property "one side untouched → the other side's value" ([F12 §5.7] VBC-3). The rows changed, so the owner
    re-signs this file (V3). MR-005 (a plain base, both sides changed, one holding a conflict value) was a gap; review
    pass 1 (P1-21) adopted [F12] open point 3 as [F12 §5.4]'s normative rule, and MR-005 now takes it through RS-015:
    the plain base b, the flat sides, the class of the key's value rows on them, else the conflicted side's class (o's
    when both are conflicted). RS-010 and RS-015 give an existence key's provisional state as [F12 §5.4] does. The
    owner re-signs the rows (V3). Spec sync 2b (WP-91 review): over a conflict-valued base the rows compare by
    [F12 §5.4]'s ≈, which also equates a conflict value with its exchanged orientation; with byte equality a lane that
    left its own merge's conflict unresolved would be clean in one LCA order and a spurious MR-002 conflict in the
    other, so VBC-3 held for one lane only (§2, MC-001, CS-006).
19. **Recursive virtual base details** (VB-003, VB-007 to VB-011, VB-019). Proposed: no common ancestor means an empty
    base; inside a virtual merge dst is never `main`, validators do not run, dst is the earlier fold, dst's origins are
    the folded LCAs' (VB-011; OQ-A-13), and no automatic
    policy or outer `--strict` applies (VB-019, added for [F12 §5.3] VM-2 and [F12] open point 8). [F12 §5.3] VM-1 to
    VM-8 state the same rules.
20. **`DATA` versus `FieldEdit`** (CM-007, DM-013). [AR §2.7] and [AR §5a.5] record a `DATA` mismatch "as a
    `FieldEdit` conflict value", while [AR §5a.8] lists `DATA` as a class. This table emits `FieldEdit`; WP-12 decides
    whether `DATA` keeps an enum code. **Decided** by [F12 §6.1] (open point 5 there): `DATA` has no code; the case is
    stored with its key's `both` class and told apart by the commit's kind (CM-007).
21. **`NotFound` in state terms** (DM-012). The design states it on ops ("a `RemoveEdge`/`SetField` whose target …
    no longer matches"); the model works on states. The state-based definition is proposed.
22. **Conflicted nodes and merges into `main`** (PR-003, MR-004). [AR §5a.7] step 0 says the merge "can still be
    refused for unresolved `conflicted` nodes on src". Proposed: always refused, so conflicts are resolved on the lane
    and never land on `main` from a lane.
23. **Hint triggers** (HT-001 to HT-004). [AR §5a.8] names HT-001 to HT-003; their triggers come from proposal B
    ([11 §5.4] step 5), which the design of record did not adopt word for word. HT-004's class name and trigger are
    R-MODEL's proposal for [AR §11] OQ-A-13 13.3 (b).
24. **`mentions` at merge** (EC-023). Proposed: `mentions` edges merge as ordinary keys, and the write-time `#N`
    re-parse does not run on merged bodies, as on import ([AR §5b.6] step 5, CL2).
25. **`contradicts` stored in one direction** (EC-022). Two lanes may add A→B and B→A, which are two keys. Proposed:
    the write path stores a symmetric kind with the lower uid as source, so both sides produce one key (WP-14).
26. **Values of `merge.policy.<kind>`** (AP-001 to AP-005). The per-kind key takes `none`, `ours`, `theirs`,
    `delete-wins` and `resurrect` (PV-011). The `--policy` flag on `merge` and `resolve --all` accepts only
    `delete-wins` or `resurrect` ([API §11.7], [F12 §6.5]). An automatic `ours` or `theirs` makes no conflict value.
    A side's conflict value it takes is carried and reported as PR-011 states. On ordinary plain artifact LM-010,
    R-1061 gives the explicit merge command precedence over a destination policy, including `ours` and `theirs`.
    The command retains the conflict with its selected provisional side. Without a command override, `ours` or
    `theirs` fixes the whole artifact, while default `none` and stored provisional policies retain the conflict.
    WP-18 registers the key.
27. **`IdCollision` in a merge** (MR-045). Proposed as a structural violation for two creations of one random uid,
    which only a fault can produce.
28. **`phase_state` has no lattice** (FC-036). It merges as a scalar; the "14 states" of [AR §3.2] do not state a
    merge order.
29. **Verdicts are immutable** (FC-091 to FC-097). Writes are refused after creation, so a merge sees two-sided
    changes only on `status`; the text rows are listed for completeness.
30. **`root` fields** (FC-108, FC-137). [40 §2.2] classes an artifact's `root` as `scalar` although it is a uid
    derivation input; no verb changes it. The root node's `root` is proposed `identity`. WP-14 aligns the two.
31. **`finding.where` with a section reference** (FC-088). `file:symbol@sha` is an `at` edge ([AR §3.3]); the edge kind
    for a section reference is not named. WP-14.
32. **`abs` artifact fields** (FC-124, FC-126, FC-130). [AR §3.3] says `lane.worktree_path` and `run.script_path`/
    `journal_path` "are `abs` artifacts"; whether the field holds a path or a ref to an artifact node is WP-14's. Either
    way the class is `scalar`.
33. **Reverting a creation** (DM-017; review pass 1 round 2, residue of S1-6 and A1-4). A revert is a three-way apply
    with base state(c) and src state(p1(c)), so for a node that c created, src holds `absent` and `theirs-only` would
    make the node absent, a state no op of [F06 §7.4] can write ([F12 §7.8]). [F06 §7.10] inverts a `Create` to a
    `Delete` and gives `CreateDeleted` no inverse ("a revert leaves the tombstone"); DM-017 states that in state terms.
    The tombstone's `reason` and `replaced_by` are those of [F06 §7.10]'s inverse `Delete`: the empty reason and no
    replacement, as R-MODEL proposed (review pass 1 round 3, closure NC-9; R-SPEC-F's alignment edit).
34. **Empty merge results** (CS-001, CS-011, RS-004 to RS-006, RS-013; review pass 1 round 2, residue of S1-1 and
    S1-34). The rules produce `absent`, never an empty value: a sum of 0, an empty `union3` and an empty diff3 result
    are `absent` ([F08 §5.3], [F08 §6.2], [F12 §7.5]), so the model's states compare with the engine's canonical states
    byte for byte. [F12 §7.5]'s length bound is part of the case `both-diff3-clean`: a clean diff3 longer than 65,536
    bytes is a `TextHunk`, as [F12 §7.5] says.
35. **Spurious replay results** (RS-007, MR-039, MR-040, CS-013; closed by OQ-A-13). **Closed** by the owner's
    decision of 2026-10-07 ([AR §11] OQ-A-13), applied in wave 3e: RS-007 decides each hierarchy key by state and no
    longer replays commits, so none of the cases below arises as stated. Under `threeway`:
    - (i): a sync resolved to `ours` keeps #1 at the root in the later merge with lane/y, which lands #2 under #4
      (`suite::vcs::a_key_a_sync_resolved_to_ours_keeps_its_value_in_a_later_merge`); a sync and a merge resolved to
      `ours` pass a value's origin on, so a third branch's later move still wins
      (`suite::vcs::a_third_branchs_later_move_still_wins_over_a_synced_lanes_earlier_one`,
      `suite::vcs::a_sync_that_holds_mains_value_of_a_key_passes_its_origin_on`,
      `suite::vcs::a_merge_resolved_to_ours_inside_the_merged_branch_passes_its_origin_on`);
    - (ii): a revert or a cherry-pick of a commit with no hierarchy entry lands o's hierarchy
      (`suite::vcs::a_cherry_pick_of_a_commit_with_no_move_keeps_dsts_hierarchy`), and a revert or a cherry-pick of a
      move takes the later origin, C's against dst's
      (`suite::vcs::a_revert_or_cherry_pick_of_a_move_takes_the_later_origin`,
      `suite::vcs::a_cherry_pick_takes_the_later_origin_of_a_key_dst_moved`);
    - (iii): of a cycle's keys, a key both sides set alike is reset only after the one-sided ones, even when its origin
      is the latest: in both tests the later one-sided key is reset and only its key stages
      (`suite::vcs::a_key_both_sides_set_alike_is_not_reset_before_a_one_sided_one`,
      `merge::tests::a_cycle_repair_resets_a_one_sided_key_before_a_both_same_one`);
    - (iv): a `--base` merge and a virtual merge decide by state like any other; inside the virtual base the cycle
      repair is silent (`suite::vcs::vbc_10_a_cycle_in_the_virtual_base_is_skipped_silently`; VB-011);
    - (v): E1 to E4 land (`suite::vcs::a_clean_sync_first_merge_into_main_takes_the_lanes_hierarchy`,
      `suite::vcs::a_sync_resolved_to_ours_then_merged_into_an_unmoved_main_lands_the_lane`,
      `suite::vcs::a_second_sync_after_a_sync_resolved_to_ours_lands_clean`,
      `suite::vcs::a_merge_that_lands_the_later_move_then_merged_into_an_unmoved_main_lands_the_lane`, where E4's merge
      now lands with no resolution); both shapes of E5 land
      (`suite::vcs::a_sync_after_a_merge_that_landed_the_later_move_lands_the_lane`,
      `suite::vcs::a_sync_after_a_sync_that_kept_the_lanes_later_move_lands_every_later_sync`); and E6 stages
      `#4.parent` as a genuine cycle, which `--take theirs` resolves while #3 keeps the value b, o and t hold
      (`suite::vcs::a_cross_lane_merge_after_a_resolved_sync_keeps_a_key_all_three_states_hold`). OQ-A-13 13.2 (a)
      settles E5 and E6, and RS-007 never resets a key equal in b, o and t, as [F12 §7.2] asks (W3C-ARB-3);
    - (vi): an order-only key never takes part in the cycle repair
      (`merge::tests::a_cycle_repair_never_resets_an_order_only_key`,
      `merge::threeway::tests::an_order_only_key_is_never_reset`);
    - the properties `suite::vcs::a_lane_merged_into_an_unmoved_main_takes_its_hierarchy` and
      `suite::vcs::a_lane_that_kept_its_own_moves_against_a_merged_lane_lands_on_an_unmoved_main` hold, and
      `suite::rs007eval::rs007_eval_absolute_acceptance` measures OQ-A-13's absolute acceptance over random histories.
    The (hlc, commit id) order now only compares origins (MR-040); whether [F14]'s import checks refuse a native commit
    whose `hlc` does not exceed each parent's (W3C-ARB-7, below) is decided: not checked ([F14 §10.9], [F14]
    open point 53). Commit c3e1657 of the repository is the reproducible reference of the replay, which OQ-A-13's
    fallback K4 would rebuild.
    **History (as wave 3c left it)** (spec sync 2b: WP-91 fix 2, the WP-91/92 sync closure and its arbiter ruling;
    decided by the owner on 2026-10-06, OQ-A-6 (a), applied in spec sync 3, and OQ-A-11, applied in wave 3c, except E5
    of (v)). The test names below are those of wave 3c. As spec sync 2b left it, RS-007 replayed every side from B,
    made a two-parent commit a step only for its first-parent keys and undid every move of a cycle-closing step, and
    three known cases gave a hierarchy result that the sides' histories do not call for. The owner took Option A, with
    case (i) in its narrow form, and the reference model followed it in wave 3b ([m0/PLAN §5]); the review of wave 3b
    found its limit, (v), and a further case, (vi), which OQ-A-11 decided with the reading of "moved" in (i).
    Wave 3d found that the model's prototype of OQ-A-12 does not meet its acceptance (`wave-3d-verify.md`), and that
    every replay variant measured on one harness leaves avoidable `HierarchyCycle` stagings and silent wrong landings
    of keys only one side changed (`wave-3d-alternatives.md`); the owner decided OQ-A-13 on 2026-10-07 to replace the
    replay with a per-key three-way rule and a cycle repair, which wave 3e applied (above).
    (i) **A two-parent commit inside one side.** A merge or `sync` that kept its first parent's value of a key the
    merged branch had changed (for example after resolving a skip to `ours`) was no step for that key, so the merged
    branch's move could be that key's last step and win. Example: lane/x puts #2 under #1; main then puts #1 under #2;
    `sync lane/x` stages `#1.parent HierarchyCycle`, which is resolved to `ours` (#1 at the root, #2 under #1). lane/y,
    forked before main's move, puts #2 under #4 after lane/x's move and before main's. `merge lane/x --into lane/y`
    replayed lane/x's move, lane/y's move and main's move; main's move, #1 under #2, then closed no cycle and applied,
    so the merge landed clean with #1 under #2, which neither lane holds. **Decided:** a two-parent commit is also a
    step for the hierarchy keys where its state differs from its second parent's, limited to keys that a commit of
    A(p₂) \ A(p₁) moved, "moved" read recursively (below). In the example the sync's step sets #1 back to the root after
    main's move, and the merge lands #1 at the root and #2 under #4 (lane/y's later move, MR-040). The broad form (every
    key where the state differs from the second parent's) was not taken: it re-keys a side's own earlier moves to the
    merge commit's (hlc, commit id), so a routine `sync` could make that older move beat a third branch's later one,
    against MR-040.
    **"Moved" reads "is a step key of"**, recursively (decided by OQ-A-11 11.3 (a)): a merge inside the merged branch
    counts with its own second-parent keys, since its step can be the key's last one too. The literal narrow form counts
    only a commit's first-parent hierarchy keys as its moves; the recursive reading also counts an inner merge's
    second-parent keys, which that merge kept rather than moved. Example where the two differ, in (hlc, commit id) order
    Y, X, L, N, M, with #1 under #3 and #2, #3 at the root in the base: lane/b puts #2 under #1 (Y); main puts #1 under
    #2 (X); `sync lane/b` (N) replays Y and then X, whose move closes #1 → #2 → #1 and is undone, and `#1.parent` is
    resolved to `ours`, so N holds #1 under #3 and #2 under #1, and N's step keys are {#1} under either reading (X moved
    #1). lane/a, forked at X, puts #3 under #1 (L). `merge lane/b --into lane/a` (M) replays from X: Y's move closes #2
    → #1 → #2 and is undone, L applies, N's #1 under #3 closes #1 → #3 → #1 and is undone; both keys stage and are
    resolved to `ours` (#1 under #2, #2 at the root, #3 under #1). M's state differs from N's at #1, #2 and #3; of the
    commits of A(N) \ A(L), Y has the step key #2 and N the step key #1 but moved nothing against its first parent, so
    M's second-parent keys are {#2} under the literal reading and {#1, #2} under the recursive one. main then makes a
    commit with no hierarchy entry and lane/a syncs: the sync replays Y, L, N and M from X, and Y's and N's moves are
    undone again. Under the recursive reading M's step sets #1 under #2 and #2 at the root, both no-ops that apply, so
    the sync lands lane/a's own hierarchy. Under the literal reading M's step sets only #2, #1's last move is N's undone
    one, and the sync stages `#1.parent HierarchyCycle` on a key that main has not moved since X and that lane/a already
    holds. The example is computed under RS-007 as spec sync 3 stated it, replaying from B; under the replay start of
    (v) its merge M and the later sync replay from the fork instead, and the model test
    `suite::vcs::a_merge_inside_the_merged_branch_counts_with_its_second_parent_keys` shows a step key that only the
    recursive reading gives. The recursive reading keeps the boundary that MR-040's argument against the broad form
    rests on, read as "a key some step of the merged branch sets": a side's own move that no step of the merged branch
    sets keeps its (hlc, commit id). PR-016 and [F12 §7.1] name the history it reads.
    (ii) **A revert or a cherry-pick.** RS-007 replayed every step from B, and a pick's B = state(p₁(C)) is not where
    dst's commits start (nor a revert's B = state(C) when dst's commits since C do not all descend from C), so dst's own
    commits replayed from B could close a cycle they never met, even when C has no hierarchy entry. Example: lane/a puts
    #1 under #2, then sets #4.priority (C); main puts #2 under #1, then #1 under #3; picking C onto main staged
    `#2.parent HierarchyCycle` with #2 at the root. **Decided:** a revert or a cherry-pick starts from o's (parent,
    order), dst has no step, and src's one step (C's) leaves out each key that a dst commit after C, by (hlc, commit
    id), set; neither side has a (0, 0) step. The pick in the example has no step and lands main's hierarchy with C's
    priority.
    (iii) **A no-op move in a step that closes a cycle.** The undo exempted no move, so a move that sets the value its
    node already holds could be the least uid on the cycle: undoing it changed nothing, but its key became
    `kleppmann-skipped`. Example, with #1's uid below #2's: ours, in one commit, puts #3 under #2 and #1 under #3;
    theirs, in a later commit, puts #1 under #3 and #2 under #1. Both `#1.parent` and `#2.parent` staged, although both
    sides hold #1 under #3. **Decided:** a move that sets its node's current value is never undone and does not make its
    key `kleppmann-skipped`. In the example only `#2.parent` stages, the sides' real disagreement; if ours then puts #2
    under #4 in a still later commit, nothing stages.
    (iv) **`--base` and a virtual base.** As spec sync 3 left them, their steps started from B, with the (0, 0) steps,
    and a side's commits since the chosen commit, or since an inner base, that do not all descend from it could close a
    cycle they never met. OQ-A-11 11.1 (B) is stated over A(B), which [F12 §5.2] defines for every base, so RS-007
    applies its replay start to them as to a single-LCA base: the replay starts from state(R), R taken inside A(B) ∩
    A(o) ∩ A(t), so every replayed commit descends from R; inside the recursive virtual base each virtual merge takes
    the replay start of its own pair (VB-011, [F12 §5.3] VM-7), and a `--base` that names tip(dst) makes the merge
    one-sided (A). The decision names (v) only; that (B) as stated covers (iv) too is the wave 3c reading, which the
    arbiter's check of (B) confirms (`docs/spec/reviews/wave-3c-arbiter.md`). The (0, 0) step stays, for a side value
    that no step of that side since R sets: the model's suite, its GT18 histories included, met no history in which it
    is non-empty in wave 3c, and a proof that it never is would let a later spec sync drop it.
    (v) **The limit of the narrow form.** A two-parent commit re-asserts only keys that its second parent's branch
    moved. A key it kept from its first parent is not re-asserted, so when the replay undoes the first-parent side's
    move of that key, the key ends `kleppmann-skipped`. That happens when the move was made on a state that B does not
    hold (a commit of A(side) \ A(B) that does not descend from B, which every `sync` leaves behind it, because its
    second parent becomes the next base), or when the move closed a cycle in that commit's own merge and the resolution
    kept it. OQ-A-6 (a) expected three model tests to flip; under the narrow form two do (the pick of (ii) and the no-op
    move of (iii)), and the third, E2 below, still stages. The owner question's recommendation counted on Option A
    fixing the daily sync-then-merge path; E1 and E2 show that it does not, with or without a resolution (review
    RS-007-A).
    - **E1**, with no resolution: lane/x puts #2 under #3, then #1 under #2, then #2 back at the root; main puts #3
      under #1. `merge lane/x --into main`: step 0's sync lands clean (#1 under #2, #3 under #1), and its step holds
      only #3. The merge then replays lane/x's moves from main's state, where #1 under #2 closes the cycle #1 → #2 → #3
      → #1 and is undone. Nothing re-asserts #1, so the merge stages `#1.parent HierarchyCycle`, although dst made no
      commit since the base and main never moved #1. This is the default `merge --into main` on the most common
      workflow: a structural staging on a key that one side never touched, against the intent of I25′.
    - **E2**: (i)'s example up to the sync, then lane/x puts #1 under #3: `merge lane/x --into main`, with main
      unchanged since the sync, replays lane/x's first move from B (main's move, #1 under #2), where it closes a cycle
      and is undone. The sync's step re-asserts only #1, which main moved, so the merge still stages `#2.parent
      HierarchyCycle` with #2 at the root, although lane/x holds #2 under #1 and main never moved #2.
    - **E3**: the same history, but main next makes a commit with no hierarchy entry and lane/x syncs again: that sync's
      B is main's first move as well (the first sync's second parent), and it stages the same key. This is the daily
      path "sync, resolve, keep working, sync", and the merge is two-sided.
    - **E4**, a history whose commits all descend from B: lane/b puts #1 under #2; lane/a, forked at the same commit,
      then puts #2 under #1 and later #1 under #3; `merge lane/b --into lane/a` stages `#2.parent` (lane/a's move closed
      the cycle), which is resolved to `ours`. Merging lane/a into an unmoved `main` replays lane/a's first move after
      lane/b's, undoes it again, and the merge commit's step re-asserts only #1.
    The broad form of (i) re-asserts these keys, at the cost to MR-040 stated under (i). The options put to the owner
    were (A) the one-sided merge, (B) the replay start, (C) the broad form of (i) and (D) a two-parent commit that is
    also a step for each hierarchy key that its merge's resolutions set (the resolved keys of [F12 §9.4] step 2), which
    needs those keys recorded with the commit: (A) covers E1, E2 and E4, (B) E1, E2 and E3, (C) all four, and (D) with
    (B) all four without re-keying a side's other moves.
    **Decided** (OQ-A-11 11.1: (A) together with (B)). (A): when the base's commit is tip(dst), every hierarchy key
    takes src's value without a replay. Such a merge is one-sided: dst touched no key since the base, so I25′ forbids a
    conflict on any key, and (A) is what I25′ asks of it for the hierarchy keys. It covers every merge of a branch into
    `main` after step 0's sync, unless `--base` names a commit other than tip(main) (VB-017), so E1, E2 and E4. (B): the
    replay starts from R, the greatest commit of A(B) ∩ A(o) ∩ A(t) that every other commit of A(o) ∪ A(t) descends from
    or is an ancestor of (ε when none is), and replays the commits of both sides since R, so no commit is replayed on a
    state that lacks the history it was made on; the commits that qualify are pairwise comparable, so R is unique, and
    it is the base's commit whenever every commit since a single-LCA base descends from it, so (B) changes no merge
    whose sides start at its base. It covers E1, E2 and E3. The decided words "(the commit the replay starts from,
    chosen over a criss-cross as I31′ chooses a base)" need no choice under this statement (`wave-3c-arbiter.md`
    W3C-ARB-8): a commit that every commit since B descends from is not enough, since the replay also takes the commits
    of A(B) \ A(R), and they must descend from R too; with x and y off F, `main`'s C merging both, a lane forked at x
    and synced at C, and one more commit on each side, the next sync's base is C and both F and x are commits every
    commit since C descends from, but starting at x would replay y on state(x), which y was not made on, while R = F.
    Over a criss-cross (L₁ and L₂ off C₂, merged into each other both ways) the LCAs are incomparable, so no LCA
    qualifies and R = C₂, below both, with nothing to choose. The model's tests: E1
    `suite::vcs::a_clean_sync_first_merge_into_main_takes_the_lanes_hierarchy`, E2
    `suite::vcs::a_sync_resolved_to_ours_then_merged_into_an_unmoved_main_lands_the_lane`, E3
    `suite::vcs::a_second_sync_after_a_sync_resolved_to_ours_lands_clean`, E4
    `suite::vcs::a_merge_resolved_to_ours_then_merged_into_an_unmoved_main_lands_the_lane`, with the properties
    `suite::vcs::a_lane_merged_into_an_unmoved_main_takes_its_hierarchy` (widened: lane/x may merge lane/y any number of
    times, resolving to `ours`) and
    `suite::vcs::a_lane_that_kept_its_own_moves_against_a_merged_lane_lands_on_an_unmoved_main`, and R against its
    definition on random DAGs (`vcs::tests::the_replay_start_meets_its_definition_on_random_dags`). With (A) switched
    off in the model, E1 to E3 still land through (B) and E4 stages, as OQ-A-11 expected, and the second property finds
    E4's shape. Cost: R precedes every commit of both sides that does not descend from the base, so the replay of a lane
    that has synced reaches back before its commits from before its last sync, to its fork point when `main` holds none
    of its commits, and covers `main`'s commits since then, on every sync; each commit's step keys are still computed
    once and kept (PR-016), but [AR §5a.7] step 3's daily-path bound (the LCA within 4k ops of a pin) does not bound the
    replay, which the merge's work budget ([F12 §5.5a]; [F17 §4.4] W1, W2) must name and the engine must measure on a
    long-lived lane when it implements RS-007 (`wave-3c-arbiter.md` W3C-ARB-10).
    - **E5, still open**: E4's history on a two-sided merge. After E4's `merge lane/b --into lane/a`, resolved to
      `ours`, `main` makes a commit with no hierarchy entry and lane/a syncs. The sync is not one-sided (lane/a made
      commits since the base, the fork), and every commit descends from the fork, so R is the base and the replay meets
      again the cycle the merge resolved: lane/a's #2 under #1 is undone, nothing re-asserts it, and the sync stages
      `#2.parent HierarchyCycle`, although `main` never moved #2
      (`suite::vcs::a_sync_after_a_merge_resolved_to_ours_stages_the_kept_move` pins it). The same happens on the path
      "sync, resolve to `ours`, sync" when the lane's own move is the later one (`wave-3c-arbiter.md` W3C-ARB-2):
      `main` puts #2 under #1; lane/x puts #1 under #2 and then #2 under #3; the sync undoes lane/x's first move and
      stages `#1.parent`, resolved to `ours`, and its step re-asserts only #2; every later sync replays from the fork,
      since lane/x's first move does not descend from its base, and stages `#1.parent` again, until the lane merges into
      an unmoved `main`, which (A) makes one-sided
      (`suite::vcs::a_sync_after_a_sync_that_kept_the_lanes_later_move_stages_it_on_every_sync`). (B) covers E3 only in
      E3's order, where `main`'s move is the later one. The rule before wave 3c staged both shapes alike. E5 sits on two
      daily paths, and GT6's I25′ property (M3) would meet it, a structural staging on a key that one side never
      changed. (C), the broad form of (i), and (D), recording the keys a merge's resolutions
      set, cover it; OQ-A-11 took neither. (D) is a format addition, so it can be taken only before the format freeze
      (WP-81b) or in a later format version; the owner decides whether E5 is settled before the freeze.
    - **E6, still open** (`wave-3c-arbiter.md` W3C-ARB-1): the replay from R stages a key that b, o and t all hold,
      where the replay from B landed. Tasks #1 to #4; lane/y puts #2 under #3 (Y1); lane/x puts #1 under #3; `main` puts
      #4 under #2; lane/x puts #3 under #4 (X2); `main` puts #2 under #1; `merge lane/x --into lane/y` lands; `sync
      lane/x` stages `#2.parent`, resolved to `ours`. `merge lane/y --into lane/x` has the base X2, and b, o and t all
      hold #3 under #4; Y1 does not descend from X2, so R is the fork; X2's and the cross merge's #3 under #4 each close
      a cycle through #2 and are undone, the sync puts #2 at the root, and the merge stages `#3.parent HierarchyCycle`
      with #3 at the root, a value none of b, o and t holds
      (`suite::vcs::a_cross_lane_merge_after_a_resolved_sync_stages_a_key_all_three_states_hold`). The replay from B
      lands it with lane/x's hierarchy, so (B) is not monotone against it: the arbiter's random search found three such
      histories in 1,950, against nine where (B) lands what the replay from B stages, and none when every staging is
      aborted rather than resolved. Against I25′ (#3 is untouched on both sides) and [F12 §7.2] ("a key equal in all
      three keeps its value"), which RS-007 contradicts for hierarchy keys (W3C-ARB-3): until the owner decides, RS-007
      decides every hierarchy key of a merged node and [F12 §7.2] names the exception. (C) covers E6 and (D) does not;
      a hierarchy key equal in b, o and t that keeps its value and is never `kleppmann-skipped`, the replay deciding the
      others with I37′'s cycle check as the backstop (W3C-ARB-3 (b)), covers it too and changes RS-007's results.
    - **Hlc order.** A replayed commit's ancestors apply before it only if the (hlc, commit id) order puts them first:
      [F06 §4.4.4] gives that for local, foreign and import-checkpoint commits, and a native import keeps the `hlc` its
      origin store gave it by the same rule, but the importing store does not check it (W3C-ARB-7). Whether [F14]'s
      import checks refuse a native commit whose `hlc` does not exceed each parent's is decided: not checked
      ([F14 §10.9], [F14] open point 53).
    (vi) **A move that changes only its node's order.** A hierarchy value is (parent, order), so a move that reorders a
    node under the same parent changes its node's value and can be undone, although a move that keeps its node's parent
    cannot close a cycle: the forest argument needs only the parent changes. Example, with #1's uid below #2's: the base
    has #1 under #3; ours (commit 10) puts #3 under #2; theirs (commit 20), in one transaction, gives #1 a new order
    under #3 and puts #2 under #1. Theirs' step closes the cycle #2 → #1 → #3 → #2. #1's reorder, the least uid on the
    cycle, is undone first, which leaves the cycle in place, and then #2's move: both `#1.parent` and `#2.parent` stage,
    although both sides keep #1 under #3. **Decided** (OQ-A-11 11.2 (a)): the undo takes only the step's moves that
    changed their node's parent; a move that keeps its node's parent and changes only its order closes no cycle, is
    never undone and never makes its key `kleppmann-skipped`. The example now stages only `#2.parent`, and #1 takes
    theirs' order (`merge::tests::a_cycle_closing_step_never_undoes_an_order_only_move`).
    **Decision record** (2026-10-06, [AR §11] OQ-A-11, "record it as recommended"): 11.1 (A) together with (B), with (A)
    alone as the fallback if (B) could not be stated exactly before the merge table's V3 signature; 11.2 (a); 11.3 (a).
    Wave 3c applied it: RS-007, MR-039, MR-040, CS-013, PR-016, VB-011, open point 15 and this point; [F12 §5.3] VM-7,
    [F12 §7.1] and [F12 §7.4]'s row "Kleppmann steps"; and the model (`Dag::replay_start`, the one-sided merge in
    `plan_merge`, the parent-only undo in `kleppmann`). A spec arbiter checked the statement before the V3 signature
    (`docs/spec/reviews/wave-3c-arbiter.md`) and ruled that (B) is stated exactly, so the fallback was not needed, and
    that its use for `--base` and the virtual base ((iv)) is within the decision. The check stays open on three findings
    for the owner before the V3 signature: E6 (W3C-ARB-1), E5's second shape (W3C-ARB-2), and which rule decides a
    hierarchy key equal in b, o and t (W3C-ARB-3); its minor findings are applied (`spec-sync-3c.md`).
