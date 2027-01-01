# fixtures/canonical: canonical-form fixtures

| | |
|---|---|
| Title | The golden fixtures of the canonical form: the byte stream of item 10 (`changeset_digest`) and of the commit-id input C for every commit kind, the full and hash-only anchor forms, message normalisation, defaults and key order |
| Work package | WP-21, first part: `canonical/` (R-FIX; [PLAN §3.2] item 1). `r4/` is the other half of this part; `carrier/` and `moi/` are the second part (`fixtures/carrier/INDEX.md`, `fixtures/moi/INDEX.md`) |
| Acceptance | E3: WP-91 (the reference model's independent encoder) reproduces every `changeset_digest` and `commit_id` here |
| Separation | S1 ([PLAN §3.1]): written from the specification text only. The author read no line of `moirai-format-oracle`, `moirai-model`, `moirai-toylog` or any product crate, and ran no project code. Every hash was computed by throw-away scripts that implement only what the chapters say; the scripts' BLAKE3 was checked against the BLAKE3 reference implementation (the C code published with the `blake3` crate) over the standard test-vector inputs, and against [F07 §16]'s empty-input digest. The scripts also reproduce every informative byte example of [F07 §16], [F08 §5.6] and [F08 §11.2] |
| Sources | [F07] (normative for every byte here); [F01 §5]–§7 (integers, `lp()`, hashes); [F06 §3], §4.4.4, §6–§7 (kinds, the foreign `hlc`, key values, ops); [F08 §5], §6, §9–§11 (values, defaults, the core schema, edges, anchor records, derivations); [F12 §6]–§7 (conflict classes, provisional values, the merge contract); [RULES/merge-table] (MR, DM, RS rows) |
| Status | Written against the specification after review pass 1 (owner answers of 2026-09-28). A specification change that moves a byte updates the cases it touches (commit subject `WP-21:` or `WP-73:`) |

The consumers are the reference model's encoder and commit ids (WP-91), later the engine's canonical encoder (M1–M3), and
WP-21's second part, which re-expresses these commits as `.moi` trees and trailers (`carrier/`, [F07 §14]). Every value
is synthetic: no owner data, no real paths, users or hosts.

## 1. Files

| Path | Cases | What it asserts |
|---|---|---|
| `cases/commits.cases` | 11 | One synthetic history (§5): the store's root commit, an ordinary commit with git provenance, a revert, a cherry-pick, a merge with value conflicts, a sync whose item 10 is larger than its residue, and the lane commits they build on |
| `cases/tombstones.cases` | 4 | A delete with a flagged and a historical retained out-edge; its inverse undelete; creation of a root task and the inverse Delete that leaves its tombstone |
| `cases/anchors.cases` | 3 | A file node, a root node and two anchors (a `quote` anchor with an empty prefix, a `range` anchor), held with their texts and as digests only: same entries and same id; texts added to hash-only anchors make no entry |
| `cases/foreign.cases` | 4 | Foreign commits: a root, a child with an ill-formed message byte, a child whose committer clock is behind its parent's, and a two-parent commit whose item 10 comes from the typed merge |
| `cases/checkpoint.cases` | 3 | Import-checkpoint commits: a first checkpoint (no parent) that is also the key-order case, the same checkpoint with a symmetric edge written from the other end, and a checkpoint with a previous checkpoint as parent |
| `cases/normalisation.cases` | 27 | Explicit defaults against omitted ones (same id); 25 cases of `N` and `N_imp` ([F07 §5]) |
| `cases/values.cases` | 60 | Unit encodings: every `cv` tag, the per-class state values, counter deltas, `cstate`, node images, selector blocks and schema items |

`.gitattributes` gives `fixtures/** -text`: every byte of these files is kept as written.

## 2. The case format

### 2.1 Framing

The framing is that of `fixtures/lq/INDEX.md` §2.1: a `.cases` file is UTF-8 text with LF line ends, a sequence of cases
`%% case <id>` … `%% end`; lines outside a case are comments (`#`). A **line directive** is `%% <name> <value>`; a **block
directive** is `%% <name>` alone on its line, and its block is every following line up to the next line that starts with
`%% `. Line directives marked repeatable may occur several times, in order. Only `source` and `note` lines and comments
hold bytes outside ASCII; every text inside a block is ASCII, with JSON `\u` escapes.

### 2.2 Directives

| Directive | Kind | Meaning |
|---|---|---|
| `source` | line, repeatable | The specification sections the case rests on |
| `note` | line, repeatable | Commentary |
| `p-state` | block | The state at the commit's **first parent** (§3); empty for a commit without a parent. For a merge, sync, revert or cherry-pick it is also **o**, the destination's state ([RULES/merge-table] §2) |
| `q-state` | block | The state at the commit (§3) |
| `base-state`, `theirs-state` | block | Merge-family cases only: **b** and **t** of the three-way merge that produced the q-state (the DM row in the notes says which states they are) |
| `merge-rows` | block | Informative: for each key the merge decided, the [RULES/merge-table] row or case that decided it (`ours-only`, `theirs-only`, `MR-009`, …); keys equal on all three sides are not listed |
| `residue` | block | Informative, `sync` only: the keys of the stored residue (the keys whose merged value differs from what `main`'s window alone yields, [F07 §10.5], [AR §4.6]), rendered as entries |
| `entries` | block | Informative: the entries of item 10 in their order ([F07 §10.3]), one per line, rendered as §4.1 says |
| `digest-input` | block, hex | Normative: `lp("klotho-changeset-v1") ‖ E_1 ‖ … ‖ E_n ‖ u64(n)` ([F07 §10.4]), one comment line before each part |
| `entry-count` | line | n |
| `changeset-digest` | line | BLAKE3-256 of the `digest-input` bytes, 64 hex digits |
| `git-commit` | block | Foreign and checkpoint cases: the git commit the items are derived from (§4.3) |
| `message-input-hex` | block, hex | `defaults-*` cases: the message as the caller gave it; `N` of it ([F07 §5.1]) is the stored message |
| `commit` | block | Items 1–9 as values (§4.2) |
| `c` | block, hex | Normative: the commit-id input C ([F07 §3.1]), one comment line naming each item |
| `commit-id` | line | BLAKE3-256 of the `c` bytes, 64 hex digits |
| `function` | line | `normalisation.cases`: `N` ([F07 §5.1]–§5.2) or `N_imp` ([F07 §5.3]) |
| `input-hex`, `output-hex` | block, hex | The message bytes before and after the function |
| `input-text`, `output-text` | line | Informative: the same bytes as a JSON string, when they are UTF-8 and short |
| `output-length` | line | The length of the output in bytes |
| `refused` | line | `N` refuses the message with this case of [F19] `bad_value` ([F07 §5.2], open point 15): `message-utf8`, `message-length` or `message-trailer` |
| `encoding` | line | `values.cases`: which encoding the input is given in (§4.4) |
| `input` | block | `values.cases`: the value in the notation of §3 |
| `hex` | block, hex | `values.cases`: the expected bytes |
| `length` | line | The length of `hex` in bytes |

### 2.3 Hex blocks

Hexadecimal digits in byte order, lower case; whitespace between digits is ignored; `;` starts a comment that runs to the
end of the line. A line of the form `<hex> * <n>` stands for n copies of the bytes `<hex>` (used for messages of 64 KiB).

## 3. The state notation

A state block describes the versioned state of one view as a set of nodes and schema items. It is this directory's
notation, not the image's: [F14]'s `.moi` form of the same states is WP-21's second part.

### 3.1 Tokens

A line is a sequence of tokens separated by one space. A token that contains a JSON string (RFC 8259, ASCII with `\u`
escapes) runs to the string's closing quote, so a string may contain spaces (`quote="a b"` is one token). `<uid>` is 32
lower-case hex digits ([F08 §2.2]); `<hex64>` is a full commit id; `-` is "none". Names (kinds, fields, enumeration values,
edge kinds, statuses, resolutions) are bare.

### 3.2 Nodes and keys

```
node <uid> <kind>                                   a live node
node <uid> <kind> deleted <reason-json> <uid|->     a tombstone: its reason and replaced_by (uid or -)
  status <status> <resolution>
  parent <uid|-> <order-json|->                     the hierarchy key: parent uid and order key
  field <name> <value>                              §3.3
  counter <name> <int>                              the counter's total
  body <json>                                       the body text (the key is BLAKE3-128 of its UTF-8 bytes)
  edge <edge-kind> <dst-uid> [pin <hex64>] [flagged]
  at <dst-uid> <anchor-uid> <anchor attributes>     an at edge key; the anchor uid is the discriminator (§3.4)
  conflict <key> <class> [prov ours|theirs]         §3.5
```

Key lines are indented by two spaces and belong to the node line above them. A tombstone has only `field title` lines
(the title kept at deletion; for an `artifact`, the last path text) and `edge` lines (its retained out-edges, [F07 §6.4]).

### 3.3 Values

```
absent
bool true | bool false
int <decimal i64>
f64 <16 hex digits>                  the IEEE 754 binary64 bit pattern, most significant digit first
enum <name>
text <json>                          the interned and inline forms of text are one value ([F07 §7.1])
set <elem> <count> <payload>...      elem: int enum text ref commit path oid pathmove; unordered here
ref <uid>
commit <hex64>
path <root> <json>
oid <algo> <hex>                     algo sha1 (40 hex digits) or sha256 (64)
pathmove <hlc: 16 hex> <class> <root> <from-json> <root> <to-json> <git>      git: - or <algo>:<hex>
```

A set payload is the value without its type word (two tokens for `path` and `oid`, seven for `pathmove`); the canonical
order ([F07 §2.4]) is the encoder's job. Fields typed `sym` ([F08 §5.1]) are written with `text` values.

### 3.4 Anchors

The attributes of an `at` line (and of an edge side `present anchor …`) are `key=value` tokens, the anchor record of
[F08 §10.3]:

| Attribute | Value |
|---|---|
| `kind`, `mode`, `watch` | names; `watch` is always written |
| `resolver` | decimal |
| `captured` | 32 hex digits ([F08 §11.4]); `pred=<32 hex>` when present |
| `scope` | the scope value's bytes in hex ([F08 §10.3.1]) |
| `quote`, `prefix`, `suffix`, `end` | the texts as JSON strings (a store that holds the texts) |
| `quote_h`, `prefix_h`, `suffix_h`, `end_h` | the BLAKE3-128 digests in hex (a hash-only store, `text_unavailable`) |
| `occurrence` | decimal |
| `hint` | `<first>-<last>` |
| `window` | the window value W in hex ([F20 §2.7.3]) |
| `span_hash` | 16 hex digits, the `u64` value most significant digit first |
| `blob`, `git` | `<algo>:<hex>` |
| `marker` | a JSON string |

An absent attribute is absent in the record.

Every content-derived selector of an anchor (the quote, prefix, suffix and end texts and their digests, `hint`,
`occurrence`, `window` and `span_hash`) and the file node's `bytes` and `oid` are stated values of the record. They
satisfy [F08 §10.3] V and C, and `captured` and the anchor uid follow [F08 §11.4] from the stated texts, or are stated
where a case says so. They are not the output of a [F20 §6.1] capture over any content, and no capture or resolve check
applies to them. Capture and resolve fixtures over a stated text depend on the holes of [F20 §6] and are written after
the fill ([F01 §2.5], WP-20b). [F07] hashes the stated values as bytes.

### 3.5 Conflict values

```
  conflict <key> <class> [prov ours|theirs]
    base <side>
    ours <side>
    theirs <side>
```

`<key>` is `existence`, `status`, `hierarchy`, `field <name>`, `observation`, `body` or `edge <edge-kind> <dst-uid>
[<disc-uid>]`; `<class>` is a conflict class name of [F12 §6.1]; `prov` is given exactly on an existence key. A side is
written in the form of its key class:

| Key class | Side |
|---|---|
| existence | `absent`, `live <kind>` followed by its node image as lines indented by six spaces (`status`, `field`, `counter`, `body` or `body-hash <32 hex>`), or `deleted <kind> <reason-json> <uid|->` |
| status | `absent` or `<status> <resolution>` |
| hierarchy | `absent` or `<uid|-> <order-json|->` |
| field | a value (§3.3) |
| observation | `absent` or six values separated by ` | `: `path`, `oid`, `bytes`, `observed_git`, `observed_blob`, `relink` |
| body | `absent`, a JSON text, or `hash <32 hex>` |
| edge | `absent` or `present [pin <hex64>] [flagged] [anchor <attributes>]` |

A conflict line replaces the key's value: the node carries no plain line for that key. A node whose existence key holds a
conflict is written with its **provisional** existence ([F12 §6.3]): a tombstone line under `delete-wins`, and its other
keys as that side left them.

### 3.6 Schema items

```
schema field <kind|*> <name> type=<t> elem=<t|-> class=<merge class> storage=<s> decl=<n> optional=<bool>
       index=<i> coerce=<c> one_line=<bool> ascii=<bool> retired=<bool> [range=<min>..<max>] [default <value>]
schema query <name> lq=<n> params=<json> shape=<json> budget=<json> text=<json>
schema kind <name> retired=… uid_derivation=… root_variant=… existence_policy=… title_derived=… immutable_fields=… has_done=… done_derived=…
schema enum <kind|*> <field> <value> retired=… sort_rank=<n> side=… done=… covers=<name>,…|-
schema edge <name> retired=… eclass=… on_dst=… on_src=… acyclic=… card=… max_depth=<n> uid_derivation=… props=…
       symmetric=… same_kind=… lq_name=… src_kinds=any|<kind>,… dst_kinds=… reverse_names=<name>,…|- reading=<json>
```

(Each is one line.) Every item is a project item of [F08 §8.5] with its store-local parts omitted; `kind`, `enum` and
`edge` items occur only in `values.cases`.

### 3.7 From a state to its canonical state

A harness computes CS(V) ([F07 §6]) from a state block with the core schema of [F08 §9] and the block's schema items:

1. Each node line gives the existence key: `live(kind)`, or `deleted(kind, reason, replaced_by)`.
2. Each key line of a live node gives the key [F07 §6.2] assigns: `status` the status key, `parent` the hierarchy key,
   `field` a field key, `counter` a counter key, `body` the body key, `edge` and `at` edge keys owned by the source.
3. A value is **absent**, and makes no key, when it is empty (text `""`, a set of 0 elements, a body `""`, a counter of
   0), when it equals its field's default in the effective schema ([F07 §6.3]), and for the status line when it is the
   kind's initial status with resolution `none`. `f64` `8000000000000000` (−0.0) enters as +0.0.
4. A symmetric edge (`contradicts`, `relates`) is a key of the endpoint whose uid is bytewise smaller, whichever node line
   it is written under ([F07 §6.6]).
5. A conflict line gives the key's value; while an observation key holds one, the six member field keys are absent.
6. A tombstone's keys are its existence key, its title and its retained edges ([F07 §6.4]).

## 4. Entries and commits

### 4.1 The `entries` block (informative)

One line per entry, `<key> = <value>`, where `<key>` is `<uid> existence|status|hierarchy|observation|body`,
`<uid> field <name>`, `<uid> counter <name>`, `<uid> edge <edge-kind> <dst-uid> <disc|->` or `schema <item class> <key
components>`. A counter's value is its signed delta; a conflict value is `conflict <class> base (<side>) ours (<side>)
theirs (<side>) [prov <side>]`, a node image in brackets; a schema value is `present` or `absent`. The `digest-input`
block is normative: each entry's bytes follow the comment line that names its key.

### 4.2 The `commit` block

| Line | Item ([F07 §3.1]) |
|---|---|
| `kind <name>` | 1 |
| `parent <hex64>` | 2: one line per parent, in order (none for a root commit) |
| `hlc <16 hex>` | 3: the `u64` value, most significant digit first |
| `actor <json>`, `role <json>`, `session <json>` | 4 |
| `git-head <algo> <hex>` or `-`, `git-branch <json>`, `git-worktree <json>`, `git-base <algo> <hex>` or `-` | 5; `git_algo` is derived by [F07 §3.6] |
| `message <json>` | 6: the stored message, the output of `N` or `N_imp` |
| `schema-version <n>` | 7 |
| `origin <hex64>` or `-` | 8 |
| `foreign <algo> <hex>` or `-` | 9 |

Item 10 is `changeset-digest`. The `c` block is these items encoded by [F07 §3.1], in order.

### 4.3 The `git-commit` block

For a foreign or import-checkpoint commit, the git data its items come from ([F07 §12.3]–§12.4):

| Line | Meaning |
|---|---|
| `object-format <algo>` | the destination's object format |
| `oid <hex>` | the git commit's own object id (item 9) |
| `parent <hex64> hlc <16 hex>` | per git parent, in order: the moirai id this store holds for it and that commit's `hlc` |
| `committer-time <T>` | the committer timestamp in seconds ([F06 §4.4.4]) |
| `author-email-hex <hex>` | foreign commits: the bytes between `<` and `>` of the author line |
| `message-hex <hex>` | a foreign commit's whole message; a checkpoint commit's message part before its trailer block (the part [F14] separates) |
| `marker-schema-version <n>` | the `schema-version:` of the tree's `.klotho-image` marker (item 7) |

### 4.4 `values.cases`

`encoding` names the input's form and the bytes expected:

| `encoding` | Input | Bytes |
|---|---|---|
| `cv` | a value (§3.3) | [F07 §7.1] |
| `existence`, `status`, `hierarchy`, `observation`, `body`, `edge` | a side of that key class (§3.5) | the class's value encoding, [F07 §7.2], §8.1 |
| `delta` | a signed decimal | [F07 §7.5] |
| `cstate` | a conflict group without its node (§3.5) | [F07 §7.3] |
| `selector` | `anchor <attributes>` (§3.4) | the selector block, [F07 §8.2] |
| `schema-item` | a schema line (§3.6) | `sf` = 1 and the item value, [F07 §9.2]–§9.6 |

## 5. The history

The commit cases form one history per repository; each case's `p-state` equals its first parent's `q-state`.

| Case | File | Kind | Parents | Entries | `commit_id` (first 16 digits) |
|---|---|---|---|---|---|
| `root` | `commits.cases` | ordinary | — | 23 | `3a76e82c33297e93` |
| `ordinary` | `commits.cases` | ordinary | `root` | 6 | `1d8a1ee4895447b7` |
| `revert` | `commits.cases` | revert | `ordinary` | 6 | `6055a9e55df0eb7d` |
| `main-c3` | `commits.cases` | ordinary | `revert` | 3 | `1fc39939d58ac95c` |
| `lane-x-1` | `commits.cases` | ordinary | `ordinary` | 7 | `aaecb32434cf0493` |
| `lane-x-2` | `commits.cases` | ordinary | `lane-x-1` | 2 | `a004f4e517952b0a` |
| `lane-z-1` | `commits.cases` | ordinary | `ordinary` | 4 | `9a0c73755b87ae60` |
| `cherry-pick` | `commits.cases` | cherry-pick | `main-c3` | 4 | `27449bab1edabcb7` |
| `merge` | `commits.cases` | merge | `cherry-pick`, `lane-x-2` | 7 | `1f643aa2122b4649` |
| `lane-y-1` | `commits.cases` | ordinary | `ordinary` | 3 | `c7a1cc4a1517935f` |
| `sync` | `commits.cases` | sync | `lane-y-1`, `main-c3` | 8 | `f490ab52cfd7fb87` |
| `delete` | `tombstones.cases` | ordinary | `ordinary` | 9 | `5979346a32f5e110` |
| `undelete` | `tombstones.cases` | revert | `delete` | 9 | `9eed960e69d1c82c` |
| `nc9-create` | `tombstones.cases` | ordinary | — | 2 | `cea1412e9ab71e91` |
| `nc9-revert` | `tombstones.cases` | revert | `nc9-create` | 1 | `b2ac54c23f4f24b4` |
| `anchor-full` | `anchors.cases` | ordinary | `root` | 13 | `1e26cf836cda8354` |
| `anchor-hash-only` | `anchors.cases` | ordinary | `root` | 13 | `1e26cf836cda8354` |
| `anchor-texts-added` | `anchors.cases` | ordinary | `anchor-full` (= `anchor-hash-only`) | 1 | `1d3849763034f055` |
| `defaults-explicit` | `normalisation.cases` | ordinary | `root` | 4 | `c557d1397882f7eb` |
| `defaults-omitted` | `normalisation.cases` | ordinary | `root` | 4 | `c557d1397882f7eb` |
| `foreign-root` | `foreign.cases` | ordinary | — | 6 | `067dccdf77db3413` |
| `foreign-child` | `foreign.cases` | ordinary | `foreign-root` | 1 | `71c40e0770385870` |
| `foreign-clock-behind` | `foreign.cases` | ordinary | `foreign-root` | 1 | `76b1197a7f3becbc` |
| `foreign-merge` | `foreign.cases` | merge | `foreign-child`, `foreign-clock-behind` | 1 | `0227ca5ff0bdde93` |
| `checkpoint-first` | `checkpoint.cases` | checkpoint | — | 24 | `b34cd3c4ee2bc4e2` |
| `checkpoint-first-sym` | `checkpoint.cases` | checkpoint | — | 24 | `b34cd3c4ee2bc4e2` |
| `checkpoint-next` | `checkpoint.cases` | checkpoint | `checkpoint-first` (= `checkpoint-first-sym`) | 10 | `8df6b58cd7a0aee8` |

Three pairs share an id by design: `anchor-full`/`anchor-hash-only`, `defaults-explicit`/`defaults-omitted` and
`checkpoint-first`/`checkpoint-first-sym`. The local history is main = `root` → `ordinary` → `revert` → `main-c3` →
`cherry-pick` → `merge`, with lanes x (`lane-x-1`, `lane-x-2`), y (`lane-y-1`, `sync`) and z (`lane-z-1`) forked at
`ordinary`, and side branches for `delete`/`undelete`, the anchor cases and the defaults pair. In the separate synthetic store
S4, `main` runs `nc9-create` → `nc9-revert`. The foreign and checkpoint cases are separate repositories.

### 5.1 How a harness uses the cases

1. Hash `digest-input` and `c` with BLAKE3-256 and compare with `changeset-digest` and `commit-id` (any BLAKE3
   implementation will do; this checks the fixture, not the encoder).
2. **Encoder.** Build CS(P) and CS(Q) from `p-state` and `q-state` (§3.7), compute the entries of [F07 §10.1] and encode
   them: the bytes must equal `digest-input`. Encode C from the `commit` block and `changeset-digest`: the bytes must equal
   `c`.
3. **Merge-family cases** (WP-91's merge, E5): the typed three-way merge of `base-state`, `p-state` (o) and `theirs-state`
   must give CS(`q-state`); `merge-rows` names the rows expected to decide each key.
4. **Derived items.** For `git-commit` cases, derive items 1, 3, 4, 6, 7 and 9 from the block ([F07 §12.3]–§12.4) and
   compare with `commit`. For `message-input-hex`, `N` of it must equal `message`.
5. **Pairs.** The cases of each same-id pair must give identical `digest-input` and `c`.
6. `values.cases` and the message cases of `normalisation.cases` are unit tests of single functions.

## 6. Coverage

### 6.1 The gate-0 fixture rows ([F07 §14.4])

| Row | Cases |
|---|---|
| `ordinary` | `commits.cases` `ordinary` |
| `merge` | `commits.cases` `merge` (FieldEdit on a field; theirs' clean key T2.status; ours' clean keys N1.symptom, D1.tradeoff, D2) |
| `sync` | `commits.cases` `sync` (8 entries, a residue of 1 key) |
| `revert` | `commits.cases` `revert` (the inverse of `ordinary`); `tombstones.cases` `undelete` (the inverse of a delete), `nc9-revert` (the inverse of a creation) |
| `cherry-pick` | `commits.cases` `cherry-pick` |
| foreign | `foreign.cases` (`foreign-merge`: item 10 from the typed merge) |
| import-checkpoint | `checkpoint.cases` `checkpoint-first` (no parent), `checkpoint-next` (a previous checkpoint as parent) |
| anchors | `anchors.cases` `anchor-full`, `anchor-hash-only` (a `range` anchor and a `quote` anchor with an empty prefix); `anchor-texts-added` |
| tombstones | `tombstones.cases` `delete` (flagged `blocks`, historical `cites`), `undelete`, `nc9-revert` (empty reason, no replacement, retained title); `commits.cases` `merge` node X1 (a tombstone landed from the absent state) |
| normalisation | `normalisation.cases` (the §5.4 messages are `n-crlf-trailing` … `n-trailer-not-first-line`; `defaults-explicit` = `defaults-omitted`) |
| order | `checkpoint.cases` `checkpoint-first` (three nodes; all eight classes on the file node; two `at` keys ordered by disc; schema entries after node entries, field before query) and `checkpoint-first-sym` (the symmetric edge written from the other end) |

### 6.2 Specification sections

| Section | Cases |
|---|---|
| [F07 §2.1]–§2.5 (framing, names, store-local numbers, set order, domains) | every `digest-input` and `c`; `values.cases` `cv-set-*`, `cv-ref`; `commits.cases` `merge` (prov and class by name) |
| [F07 §3] (items 1–10) | every `c` block; item 5 in `ordinary` and `anchor-full`; item 8 in `revert`, `cherry-pick` and `undelete`; item 9 in `foreign.cases` and `checkpoint.cases` |
| [F07 §4] (kinds) | `ordinary`, `merge`, `sync`, `revert`, `cherry-pick`, `checkpoint` across the files |
| [F07 §5] (messages) | `normalisation.cases`; `foreign-root`, `foreign-child` (N_imp); `defaults-explicit` (N) |
| [F07 §6.1]–§6.2 (keys and classes) | `checkpoint-first` |
| [F07 §6.3] (defaults, empty values) | `root`, `defaults-explicit`, `defaults-omitted` |
| [F07 §6.4] (tombstones) | `delete`, `undelete`, `nc9-revert`, `lane-x-1`, `lane-x-2`, `merge` |
| [F07 §6.5] (conflict values) | `merge` (FieldEdit, DeleteVsModify), `sync`, `checkpoint-first` (observation), `checkpoint-next` (its resolution); `values.cases` `cstate-*` |
| [F07 §6.6] (edges, symmetric kinds) | `ordinary`, `delete`, `checkpoint-first`, `checkpoint-first-sym` |
| [F07 §7.1] (`cv`) | `values.cases` `cv-*` |
| [F07 §7.2]–§7.5 (class values, `cstate`, images, deltas) | `values.cases`; `merge` (images with `snap` = 1) |
| [F07 §8.1] (edge values) | `values.cases` `edge-*`; `ordinary` (pin), `delete` (flagged) |
| [F07 §8.2]–§8.3 (selector block; full and hash-only) | `anchors.cases`; `checkpoint-first` (occurrence, pred, marker); `values.cases` `selector-*` |
| [F07 §9] (schema items) | `checkpoint-first` (a field and a named query); `values.cases` `schema-*` |
| [F07 §10] (entries, order, digest, sync) | every commit case; `sync` for §10.5 |
| [F07 §12.1] (local commits) | `commits.cases`, `tombstones.cases`, `anchors.cases` |
| [F07 §12.3] (foreign) | `foreign.cases` |
| [F07 §12.4] (import-checkpoint) | `checkpoint.cases` |
| [F07 §13] (ops to entries: Create, Delete, CreateDeleted, Undelete, Conflict, Resolve) | `root`, `delete`, `merge` (X1), `undelete`, `merge`, `checkpoint-next` |
| [F06 §4.4.4] (foreign `hlc`) | `foreign-root`, `foreign-clock-behind` (parent term), `checkpoint-next` |
| [F08 §11.2]–§11.4 (derived uids in use) | `anchors.cases`, `checkpoint.cases` (the derivations themselves are `fixtures/r4/`) |

### 6.3 Rows of `docs/spec/COVERAGE.md`

The fixture column of these rows can cite (R-SPEC fills the column):

| Row | Fixture |
|---|---|
| 60-AR-Canonical | `fixtures/canonical/cases/commits.cases`, `fixtures/canonical/cases/values.cases` |
| 60-I2-Gate0 | `fixtures/canonical/cases/*.cases` (§6.1); the carriers are `fixtures/carrier/` |
| 60-AU-Canon-digest | `fixtures/canonical/cases/commits.cases` (every `digest-input`) |
| 60-AU-Canon-lineorder | `fixtures/canonical/cases/checkpoint.cases` (`checkpoint-first`) |
| 60-AU-Canon-anchordigest | `fixtures/canonical/cases/anchors.cases` |
| R-1 | `fixtures/canonical/cases/values.cases` (`cv-path`, `cv-oid-*`, `cv-pathmove-*`, `cv-set-pathmove`) |
| R-2 | `fixtures/canonical/cases/checkpoint.cases` (the observation composite) |
| R-4, R-10 | `fixtures/canonical/cases/anchors.cases`, `fixtures/canonical/cases/values.cases` (`selector-*`) |
| R-5 | `fixtures/canonical/cases/checkpoint.cases` (the root node and `path_moves`) |
| F3 | `fixtures/canonical/cases/checkpoint.cases` (`checkpoint-first`: the named query item), `fixtures/canonical/cases/values.cases` (`schema-query`) |

## 7. Findings and gaps

Found while authoring; to be filed with the review. The cases follow the reading stated here until it is resolved.

| # | Where | Finding or gap | Cases |
|---|---|---|---|
| G-1 | [F07 §7.1] tag 4 vs §9.3 `default` | Tag 4 (`counter`) occurs "only inside a node image", but a field item's `default` is a `cv` of the field's declared type, so a project `counter` field with a default has no stated tag (4, or 3 as an `int`) | the project counter field `artifact.hits` has no default |
| G-2 | [F07 §10.5] | "What `main`'s window alone yields at the lane" is not defined in state terms. The informative `residue` block reads it as the lane state with each key that `main` changed in its window set to `main`'s value (a counter: the lane's total plus `main`'s delta) | `commits.cases` `sync` |
| G-3 | [F07 §14.4] row normalisation | "A default written explicitly in the image" is an image-level case; this directory states it at the state level (explicit default values in a state block). Closed by WP-21's second part: `fixtures/carrier/defaults-explicit` is the image-level twin (the same id as `defaults-omitted`) | `normalisation.cases` `defaults-*` |
| G-4 | [F08 §10.3.1] interim rule | Until [F20] Appendix A is complete no writer records a scope and no `symbol` or `heading` anchor is captured. Commit cases use `quote` and `range` anchors without a scope; the one scope value (`values.cases` `selector-quote-full-options`) encodes a scope as an imported anchor keeps it | — |
| G-5 | [F07 §8.2] anchor selectors, [F20 §6.1] | The anchors' content-derived selectors (the quote, prefix, suffix and end texts and their digests, `hint`, `occurrence`, `window` and `span_hash`) and the file node's `bytes` and `oid` are stated values (§3.4); this part of WP-21 does not derive them from file content ([F20 §2.7]–§2.8, §6.1), and no capture or resolve check applies to them ([F01 §2.5]). In `checkpoint.cases` the anchors' shared `captured` is stated too ([F08 §11.5]). Correction (wave 3b, spec arbiter ruling): this row, §3.4 and the case notes named only `window` and `span_hash` as stated, and `anchors.cases` described a registration with two captured anchors; the stated values contradict [F20 §6.1] for every fill of its holes. Only the descriptions changed: every case is byte-identical | `anchors.cases`, `checkpoint.cases` |
| G-6 | [F14 §7.2.2], [LQ/lexical §10.2], [LQ/canonical-ast §8.1] | Correction (WP-21, second part). The named query `stale_blockers` was stored as a bare query (`MATCH … RETURN t, u`); the stored text of a named query is the whole `define_stmt` in portable form, which the image checks against `name:`, `params:`, `shape:` and `budget:`. The text is now `DEFINE QUERY stale_blockers() SHAPE table BUDGET light AS { … }`: the `changeset_digest` and `commit_id` of `checkpoint-first` and `checkpoint-first-sym` changed (`acc5b76f…`), `checkpoint-next` changed its id through its parent (`263c02ad…`; its item 10 did not change), and `values.cases` `schema-query` changed its bytes. Every other case is byte-identical | `checkpoint.cases`, `values.cases` `schema-query` |


## 8. I31′ independent virtual-base witness

`i31-virtual-base-v1.cases` uses the `i31-virtual-base-v1` schema below. It sits outside `cases/` and is a single explicit model test input. The cases and acceptance procedure in §5.1 are unchanged. The artifact has 3,284 bytes, 64 LF-terminated lines, a maximum line length of 115 bytes excluding LF, and SHA-256 `7ED78A168238E2EDA59C1D8BD1BC034541BB33AA9845DE607B71914C19D1CF49`.

Read at most 4,097 bytes and reject a file larger than 4,096 bytes. Require ASCII printable bytes and LF only, exactly 64 lines, at most 128 bytes before each LF, and a final LF. Reject padding, blank lines, extra comments, trailing bytes, unknown versions and unrecognized records. A single space separates tokens. The fixed title line below is one literal.

The first line is `# schema i31-virtual-base-v1`. Two cases follow, `%% case criss-cross` and `%% case nested`, in that order. Each has the four bare block directives below once and in order, then `%% end`.

| Directive | Records |
| --- | --- |
| `%% task` | Exactly `1a000000000000000000000000000001 task "I31 synthetic task" int 7`. All states have the same live rootless task, initial open with default resolution, title and typed estimate 7. |
| `%% dag` | `<label> <id64> <parents> : <priority-state>`, 8 rows then 11. Labels are distinct within each graph. IDs are distinct full lowercase 64-digit hex strings. Parents are `-` for R, one earlier label, or two distinct earlier labels in stored order. Infer one-based local sequence from row order and generation from the DAG. The state is `value enum Pn` or `conflict FieldEdit enum Pn enum Pn enum Pn`, where each n is 0–4, and the conflict sides are base, ours and theirs. |
| `%% queries` | `<query-id> <dst-tip> <src-tip>`, six rows then one. Tips are distinct known labels. |
| `%% expect` | 18 rows then 5. For each query in order, one `<query-id> lcas <labels>`, one or three `<query-id> fold <prefix labels> / <inner labels> / <priority-state>` rows, then one `<query-id> result <clean\|field-edit> <priority-state>`. Lists are nonempty ordered distinct known labels. A clean result has a plain value and no new priority conflict. A field-edit result has the specified priority key, class and ordered flat sides. |

The exact insertion orders are `R B A X Y X2 U V` and `R B A D C E0 E P Q T W`. Reject unexpected graph, vertex or query IDs, missing or surplus rows, unknown or forward parent labels, duplicate IDs or fold prefixes, record reordering, and wrong typed forms.

| Query ID | Result |
| --- | --- |
| `equal` | Clean P0 |
| `dst-holds-forward` | Clean P4 |
| `dst-holds-reverse` | Clean P0 |
| `src-holds-forward` | Clean P4 |
| `src-holds-reverse` | Clean P0 |
| `different` | New priority FieldEdit, base P1, ours P0, theirs P4 |
| `nested-order` | Clean P3 |

The first six queries expect outer LCAs A,B and the fold A,B over R. The last expects C,D,E, with C and D earlier in generation than E despite E's smaller ID. Both tied pairs have full-ID order opposite their insertion order. Its logical folds are A,B over R, then C,D over A,B, then C,D,E over A,B. Each outer selection is observed even if the typed A,B subfold is memoized. This topology exercises the recursive left fold; its final two inner maximal sets do not discriminate alternative ancestor-closure implementations.

The independent vector follows [F12 §§4.2–4.3, 5.1–5.4] and [F13 §3.5] I31′. The model's dedicated test-only reader constructs the typed DAG from input records and uses the separately authored expectation records only to check actual selection, intermediate states and final typed merge. The abstract IDs carry no F07 hash claim and no Store publication. This fixture does not replace the ordinary E5 Store tests or the M3 gates.


## 9. I41′ standalone staging-pair isolation

`i41-staging-pair-v1.cases` is a standalone semantic VCS fixture under WP-21. It uses the canonical case envelope and a dedicated test-only replay of ordinary model operations. Its explicit path sits outside the `cases/` inventory used by the existing canonical byte and ID cases. Acceptance requires the independent named replay, with actual observations for each of the 13 steps. It exercises F13 §3.5 I41′, F12 §§2.2, 4.3, 8.1–8.2, 9.1–9.2 and 9.5, F19 §§10.2–10.3, F07 §10.5 and CFG §10.11. The accepted bytes have SHA-256 `9C54F5ADE66BA367F1506C4ADF186A853E95202FF529AFE7885293ED1F2D4A2A`.

Read at most 1,685 bytes and reject input beyond 1,684 bytes or without EOF. Require printable ASCII and LF only, exactly 52 LF-terminated records, a final LF and at most 77 bytes per line before LF. Reject empty lines. Tokenize with single ASCII spaces, with at most 14 tokens per line and at most 24 bytes per token. Reject missing, empty, extra or reordered fields or records, unknown operations, unresolved aliases and content after the exact end marker.

Start with `%% case i41-staging-pair-v1`. The bare block directives occur once in the order below. Finish with `%% end`. Input records and expected observations are separate.

| Block | Records and meaning |
| --- | --- |
| `setup` | Eight successful operations. Configure and read back `merge.strict=true`, create the root task T, set its title and fork or edit the literal work lanes using known aliases. |
| `initial` | The ordered heads of main, lane/a, lane/b and lane/c, then the empty live stage set. |
| `steps` | Thirteen consecutive two-digit numbers with `merge <src> <dst> <base>`, `set <ref> T title <value>`, `sync <lane>` or `abort <src> <dst>`. A base of `auto` omits the explicit base. Ref operands are main, lane/a, lane/b and lane/c. |
| `results` | Thirteen records giving step, exit code, outcome, event alias, four real heads in initial order, the complete comma-separated live stage alias set and a write assertion. Outcomes are staged, staging_exists, set, synced and aborted. `zero` requires an authoritative committed-write observation. `-` omits only that numeric assertion. |
| `stages` | Seven records giving stage alias, full live name, commit kind, two ordered parent aliases, source commit alias, node, key, typed conflict class, base/ours/theirs text and structural violation count. |
| `clean-sync` | One record giving commit alias, destination, kind, ordered parents, source commit alias, node, field, old/new values, commit whose state equals the result, derived residue marker, and conflict and violation counts. |

Each `stages` record's sixth field names the source commit identity and agrees with the second parent. Compare actual ordered parents and observed source identity on every row. For Sync, also compare actual stored model `sync_base` to that source commit identity using the model's internal representation. For ordinary Merge, use the actual second parent to verify the source. Apply the same Sync-only stored-field check to `clean-sync`. F12 §§8.1 and 9.2 specify `id16(source)` in the format header. These fixture fields are semantic observations.

Bind each staged alias to its observed ref identity and tip. Compare the complete live staging inventory and the four real heads at every step. Check the exact title conflict and structural violation count. S1, S2, S3 and S6 exercise the ordinary Merge source projection. S4, S5 and S7 exercise the stored Sync-field projection. Aborting S4 removes only that stage. S7 reuses its name with a distinct ref identity. Clean Csync advances only lane/c, with the exact title change from one to two, a reconstructed state equal to M2, empty derived residue and zero conflicts and violations.

## 10. I43′ global append clock

`i43-append-hlc-v1.cases` is a standalone canonical semantic case for F13 §3.6 I43′. Its named consumer reads this sibling of `cases/` directly. The gate-0 canonical collection in §6.3 is unchanged.

The exact version line is `i43-append-hlc-v1`. Require EOF after four rows in A, B, A, B order, five LF terminators including the final LF, and printable ASCII apart from LF. Probe at most 171 bytes, reject more than 170 bytes, and reject any line longer than 37 bytes before LF. Each row has five tokens separated by exactly one ASCII space. There are no comments, optional fields, padding, signs or surplus input.

| Column | Meaning |
| --- | --- |
| Lane | A is `main`; B is `lane/clock`. |
| Wall milliseconds | Positive unpadded 13-digit ASCII decimal. The exact schedule is W, W, W−1, W+1, with W = 1790000010000. |
| Expected global sequence delta | One ASCII digit, relative to the actual seed commit. |
| Expected stored append physical milliseconds | Positive unpadded 13-digit ASCII decimal. |
| Expected stored append counter | Canonical unsigned ASCII decimal, one to five digits in 0–65535. |

Seed one ordinary node and fork B at that seed. Confirm both packed HLC maxima are below `W << 16` before the first measured write. For each row, check that setting the wall sample leaves global commit sequence and append clock unchanged. Apply one ordinary title edit with a distinct value to the selected ref. Observe the actual returned commit's ref, global sequence and stored `append_hlc`. Compare the seed-relative sequence and both parts of the stored clock to the typed expectations from the file. The deltas are 1, 2, 3, 4 and the stored pairs are (W, 0), (W, 1), (W, 2), (W+1, 0). Equal and backward wall samples advance the counter; the forward sample resets it in this case. F13 requires non-decrease; the exact progression here follows F16 P-36 under the controlled setup.

The static Store F records separately show carried import origin decreasing from sequence 1 to 2 while stored append time increases. This supports the distinction between the two clock fields. The standalone case exercises local edits and observed store-wide ordering across refs.

## 11. I37′ validator ordering

`i37-validator-order-v1.cases` is a standalone canonical semantic case for F13 §3.5 I37′ and §5 V01–V03 and VO-1. The named consumer reads this sibling of `cases/` directly.

Probe at most 513 bytes before decoding. Reject input over 512 bytes. Require EOF, printable ASCII plus LF, exactly 22 nonempty LF-terminated lines and at most 64 bytes before each LF. Use exactly one ASCII space between tokens. Start with `i37-validator-order-v1`, then read the exact `%% case <name>` blocks in order `implied-added`, `implied-removed`, `joint-repair`. Each contains `base`, `src`, `dst`, `expect`, then respectively one, zero and two `violation` records, followed by `%% end`. Require complete consumption. Comments, padding, empty fields and extra input are invalid.

P, D and X are distinct live default-open tasks, with X always a root. Each of `base`, `src` and `dst` lists P's parent (`-` or D), D's parent (`-` or P), and two presence bits (0 or 1) for the explicit edges X blocks P and D blocks X in that order. Build the base and apply each tip's ordinary edits relative to it. Each `expect` line gives `staged` or `landed`, the same four structural fields, then `X:D` or `-` for the extra inherited precedence relation. Compare actual stored parents and explicit blocks after V01 selects or repairs the hierarchy, and actual derived precedence from V02. X:D is derived from X blocks P when D is under P.

The `violation` fields are code, typed key, provenance and two endpoints. `64 P.parent - - -` denotes the hierarchy repair. `65 edge:X:blocks:P implied X D` denotes the explicit carrier key with an implied cycle-closing X-to-D witness. Resolve the role names to the actual node tokens. Compare the exact ordered V01/V03 codes and typed keys and the actual native cycle description, whose implied form is `<X> implied <D> closes a cycle of the precedence graph (I5')`. Code 65 also admits `direct X P` on the same carrier as a grammar-valid wrong expectation. Its description uses `<X> blocks <P>` in the same position, so the negative reaches the description comparison even when the code and carrier agree.

The additive case stages only the implied precedence cycle. The removal case lands with both explicit blocks and no extra inherited X:D. Require a normal merge with ordered destination/source parents, destination advance, unchanged source and no live stage, conflict or violation. The joint case stages hierarchy repair 64 followed by cycle 65. For both staged cases check the actual staged result and unchanged real heads, with no value conflicts or extra violations or hints. These ordinary merge observations exercise the validator precedence rule.

## 12. I8 status machine

`i8-status-machine-v1.cases` is a standalone canonical semantic case for F13 §3.3 I8 and §6.2. The named consumer reads it as a sibling of `cases/`. The case supplies expected observations for a fixed ordinary Store scenario.

Start with `i8-status-machine-v1`. Probe at most 769 bytes before decoding and reject input over 768 bytes. Require EOF, only printable ASCII plus LF, exactly 22 nonempty LF-terminated lines, a final LF and at most 64 bytes before each LF. Use one ASCII space between tokens and require complete consumption and the prescribed row order. The case has no comments, padding or extra records.

| Record | Expected observations |
| --- | --- |
| `child`, `gate` | LQ refusal code and exact blocking task or verdict role. Bind the actual target and blocker identities in the full native diagnostic. |
| `rollup` | P's stored status and resolution, total and finished direct children, and the ready-to-close bit. |
| `closed`, `reopen` | Node role, stored status and resolution, and total reopen count. Closed roles are L/P/G, and reopen roles are L/P/G/U/S. Counts are canonical ASCII decimals from 0 to 99. |
| `direct`, `repeat` | Native LQ refusal code. |
| `binding` | Native LQ refusal code, role P for the blank-reason binding, and the complete native detail as a single-space-separated ASCII suffix. |
| `join`, `fork` | The landed status pair, or the conflict class, typed status-key role and base/destination/source pairs in that order. |
| `domain` | Status selector and expected checker result. Selectors in order are reopened, blocked, ready, stale and claimed. |

LQ refusal codes use E and three ASCII digits. Status pairs use the case vocabulary open, reopened, in_progress, done and cancelled with resolution none or completed. The ready bit is 0 or 1. The native conflict class is StatusFork. Each value participates in its actual observation comparison.

U is the still-open ancestor of G and P, with L and S under P. Cancel S by its legal door. Use the same privileged ordinary `SET done=true` to refuse premature completion of P while L is open, to complete L, and to test the gated and ungated P completions. After completing L, observe P open/none with both children virtually finished. In an isolated continuation install an unflagged live gates edge from the new open fail_fixable verdict V to P. Verify P's stored pair and rollup again before the same SET fails naming V. In the ungated continuation explicitly complete P and G.

From the completed state, refuse a direct SET to reopened. In a single ordinary MATCH/CASE REOPEN clause bind exactly the actual L and P, with a nonblank reason for L and only a blank reason for P. Compare the full native blank-reason diagnostic. Then ordinary explicit REOPEN of L reopens L/P/G with resolution none and one counter increment each. U and S keep their prior pairs and counts. Use a fresh repeat request and verify that each refusal leaves the actual tip, global sequence, relevant stored state and committed feed intact.

Fork separate ordinary lane pairs from the actual reopen commit. Verify real base, input pairs and ordered destination/source parents. The comparable in_progress and done merge lands done/completed. The in_progress and cancelled merge lands a typed StatusFork at L.status with the observed directional values. Use the actual legal reopened logical state and four independent copies changing only L's plain stored status for the domain checks. The same invariant checker accepts the legal state and rejects each substituted status with a diagnostic identifying L and the offending token. These checks cover logical state and ordinary model behavior.

## 13. I33′ plan write mask

`i33-plan-mask-v1.cases` is a standalone canonical semantic case for F13 §3.4 I33′ and §5 V12. The named consumer reads it as a sibling of `cases/`. The case supplies expected observations for fixed ordinary Store operations.

Start with `i33-plan-mask-v1`. Probe at most 1537 bytes before decoding and reject input over 1536 bytes. Require strict UTF-8, no BOM or CR, exactly 23 nonempty LF-terminated lines, a final LF and EOF. Limit each line to 128 bytes before LF. The only non-ASCII character allowed is the single U+2032 in the cycle detail's `I5′` suffix. Require single ASCII spaces between tokens, fixed record order and complete consumption. Compare native details without normalization. Substitute the actual displayed node tokens for the designated role slots in the cycle, self-parent and bad-gates details.

| Records | Observations |
| --- | --- |
| `base`, `work-status`, `work`, `work-assignee`, `work-claim` | Actual ground state and ordinary Work controls. Check the stored status/resolution and assignee values, and the actual Claim grant. |
| `status`, `claim`, `combined`, `resolution-plan`, `resolution-work`, `assignee` | Native refusal code, exit, metadata and exact detail. A minus denotes empty keys. Otherwise require the stated statement ordinal and written Boolean. |
| `graph`, `cycle-root`, `cycle`, `self`, `bad-gates` | Accepted typed relations, the actual detached node and the native direct validation refusals. Check witness direction and role identities. |
| `source`, `stage`, `destination`, `clean-merge` | Observed assignee values and separate staged and landed merge observations, including the typed violation key and the landed edge. |

On the actual Plan ref check direct masks for status, claims, resolution and assignee. The combined status/resolution Set identifies the status mask. The same standalone resolution change on Work reaches GR-014, while the matched combined and status-only Work writes land. Check the matched Work assignee write and real Claim grant in their separate continuations. Around each refusal compare the real tip, global sequence, stored graph and fields, runtime and feed.

On Plan, admit T parent P, T blocks P and V gates T with their actual endpoints. In an isolated checkpoint detach T and verify that both tasks are roots and the two precedence edges still exist. The reverse blocks attempt produces the direct I5′ cycle refusal. The self-parent attempt gives E405, and the task-to-task gates link gives E106 for the invalid endpoint kind. Verify the complete diagnostics and unchanged committed effects for each attempt.

In one ordinary Work fork from the observed Plan graph tip, set T.assignee to bob and merge back into Plan. Require the actual stage, the single structural PlanMask/72 on T.assignee, ordered destination/source parents and unchanged real Plan assignee and tip. Use a separate equivalent continuation for the Work fork that adds V gates P. Require the ordinary clean merge to land that actual edge with its ordered parents and preserved masked values. These observations cover the logical write mask and merge outcomes.

## 14. I8 Question lifecycle

`i8-question-lifecycle-v1.cases` is a standalone canonical semantic case for the Question transitions in F13 §3.3 I8. Its named consumer reads it as a sibling of `cases/`.

Start with `i8-question-lifecycle-v1`. Probe at most 769 bytes before decoding and reject input over 768 bytes. Require EOF, printable ASCII plus LF, exactly 15 nonempty LF-terminated lines, a final LF and at most 96 bytes before each LF. Use one ASCII space between tokens, fixed record order and complete consumption. Comments, padding and extra records are invalid. The fixed ordinary scenario supplies the operations and the file supplies expected observations.

| Record | Expected observations |
| --- | --- |
| `question` | Phase, stored Question status and resolution, Note liveness, existence of its live answers edge, and derived done. Read the stored pair and the actual derivation separately. |
| `counter` | Question role and expected source-field and canonical-key presence for `reopen_count`. An absent key and a stored zero are distinct. |
| `sentinel` | The separate task role, stored pair and logical counter value. Compare its actual before and after state, including counter field presence. |
| `domain`, `invalid` | Native logical checker outcomes for actual legal Question states and a copied state with the substituted status. Resolve the diagnostic's Question role slot to its actual node ID. |

The seed holds an open Question with no answer text or edge. Create the sole live Note-to-Question answers edge in an edge-only commit and observe derived done true while stored status is open and answer text is absent. An ordinary answering write supplies text and uses guarded `SET done=true` to store answered. Copy this actual answered checkpoint into two continuations. Explicit REOPEN returns the Question to open with the Note and edge still live. The default Delete of the sole answer tombstones the Note, removes the edge and returns the Question to open in the same commit. Both preserve the answer text. Derived done follows the actual live edge and is true in the REOPEN continuation and false in the Delete continuation. The modeled canonical Status entry for open is absent. In an independent seed continuation drop the Question by its ordinary door and then explicitly reopen it, with no live answer edge in either state.

The closed Task parent and child form their own legal hierarchy. Their stored pairs, task relationship and counter representations are unchanged across the Question effects. Check absence of a Question counter in the live source state and modeled canonical change. Apply the same existing logical checker to actual open, answered and dropped Question states and to an otherwise equal copy with only the task-only reopened source status substituted. The negative checks the exact Question kind and observed identity in the diagnostic.

## 15. I26′ ready markers

i26-ready-markers-v1.cases is a standalone canonical semantic case for F13 §3.4 I26′ and §4.1, §4.2, plus API §10.1 and §15.7. It records actual readiness, finite task lease expiry, definition-derived marker exclusions, the maintained marker cache lifecycle, and a separate aged marker observation.

The case is fixed to 54 printable ASCII records with LF endings and a final LF. Its observations include actual marker keys and fields, holder and active_on sets, absorbed vectors, origin sequence, native exclusion and blocking results, typed Claim refusals, and lease and clock readings. The consumer checks the actual Runtime projection and independent definition output separately; the fixture supplies expected observations only.
## 16. I34′ directional revert and cherry-pick

`i34-directional-v1.cases` is a standalone canonical semantic case for F13 §3.5 I34′, F12 §§6.1 and 9.6, and the DM-012 and DM-013 merge rows. The named consumer reads it as a sibling of `cases/`. Each row supplies expectations for a separate, fixed ordinary Store replay on one Task. The fixture has SHA-256 `03C315CDF6C3E6DD6D2F02477520847CDA1136B64D667AB1B4DA4F60ABDBE0DF`.

Start with `i34-directional-v1`. Probe at most 356 bytes and require EOF within 355 bytes. Require five nonempty LF-terminated records, each with at most 90 bytes before LF. Use printable ASCII and exactly one ASCII space between tokens. Read the cherry-pick and revert `not-found` rows, then the cherry-pick and revert `data` rows. Reject padding, comments and surplus input.

| Shape | Fields after operation and shape |
| --- | --- |
| `not-found` | Typed task key, `staged`, exit code, `NotFound`, violation code, before/origin/written global sequence numbers, retained tombstone priority. |
| `data` | Typed task key, `ok`, exit code, `FieldEdit`, before/origin/written global sequence numbers, old destination value, base, ours and theirs. |

The key tokens are `task.field.priority`, `task.field.title` and `task.existence`. Numbers are canonical unsigned ASCII decimal. Exit is 0–255, violation is 1–255 and each sequence is 1–99. Priority tokens are `absent` or `P0`–`P4`. Bind the task role to the actual node identity. `data` names a scenario shape. Its saved conflict class is `FieldEdit`.

For structural rows check the sole saved `NotFound` and its typed key, the retained tombstone priority and the unchanged `main` tip and state. Require `merge/main/from/<commit>`, using the actual selected commit’s canonical ID for `<commit>`. Check the fork and sole parent at the old `main` tip, ref sequence 1, saved operation and selected origin. For DATA rows check the saved conflict’s old value and ordered base, ours and theirs, its agreement with the materialized conflict, the saved operation and origin, and the sole advancement of `main`. Require zero structural violations and no stage in the DATA rows. A separate reply conflict on task existence cannot supply the saved `NotFound` observation.

## 17. I1 id uniqueness

`i1-ids-unique-v1.cases` is a standalone canonical semantic case for row `F13-I1` of
`docs/spec/COVERAGE.md`, [F13 §3.1] I1, with [F08 §2.1]–§2.2, §11.2–§11.3, [F11 §9] and
[F06 §7.4]. It is a sibling of `cases/` and sits outside the `cases/` inventory; its named consumer
reads it as a sibling of `cases/` and reads its bytes at test time. The fixture supplies expected
observations for a dedicated test-only drive of the model's allocation operation and its invariant
predicate over synthetic stores with one or more refs; the fixture performs no allocation, hashing or
derivation itself. The artifact has 7,935 bytes, 217 LF-terminated lines (217 LF bytes, 0 CR bytes),
a maximum line length of 172 bytes excluding LF, a final LF and printable ASCII only, and SHA-256
`8779086EFA7F85359B365F43175F8F8EC0B991352DE5620B899B1DED2B149E6C`.

The first line is `# schema i1-ids-unique-v1`. Nine cases follow in order: `alloc-sequence`,
`branch-distinct-n`, `delete-no-reuse`, `known-derived-reuse`, `unmerged-lanes-derived`,
`uid-distinct-mapping`, `domain-duplicate-uid`, `domain-reused-n` and
`domain-derived-realloc`. Each case is framed `%% case <id>` ... `%% end`, with one `%% source`
line and the block directives `%% commits`, `%% expect`, `%% store`, `%% heads`, `%% mutants` and
`%% verdict` once each in that order.

`%% commits` holds `<label> <ref> <parent> <ops...>` records with
`create <uid> <kind> <random|root|file>` and `delete <#N>` ops, starting from an empty store with
`next-id` 1, the empty commit `base` and ref `main` at `base`; allocation is store-wide across
refs and commit states are branch-local. `%% expect` gives each commit's allocated `#N` per create
and resulting `next-id`; `%% store` gives the final `next-id`, `ALLOC` `#N`→uid (`alloc <#N> <uid>`)
and `UIDX` uid→`#N` (`uidx <uid> <#N>`) projections; `%% heads` gives each ref's tip and state
nodes with live or `:deleted` liveness. `%% mutants` is `none` or one or more
`<mutant-id> bind next-id <n> alloc <#N>=<uid>... uidx <uid>=<#N>...` records: each states the
complete resulting `next-id`, `ALLOC` and `UIDX` bindings of a mutant copy and leaves every commit
state, ref tip and head as in the legal store (`alloc` pairs in ascending `#N` order, `uidx` pairs
in ascending bytewise uid order). `%% verdict` states `legal accept` plus one `reject` per mutant,
computed from the store's allocation bindings over the store's final `next-id` for I1's own
statement alone (not composed with I35′), with no diagnostic text. The three domain cases assert
the allocation-binding violations negatively: two `#N` sharing one uid, a uid that does not map
back to its `#N`, a `#N` outside `1..next-id`, and a known derived uid given a fresh `#N` instead
of its `UIDX` one. The fixture asserts no diagnostic text, no derivation value, no writer-byte
concurrency, no import or GC behavior and no checkpoint fold; those remain outside the fixture and
with the gates of [F13 §3.1] I1.

## 18. I25′ ordinary merge of Task estimates and hierarchy

[`i25-untouched-merge-v1.cases`](i25-untouched-merge-v1.cases) is a standalone WP-21 semantic fixture
and a sibling of `cases/`. It supplies a synthetic recipe and independently derived expectations for
seven ordinary merges. The four scalar cases cover net equality after inverse edits, exact held
nonancestor bases selected on each side and a both-changed conflict at the implicit LCA. The three
hierarchy cases cover a conserving repair with and without strict mode and an unavoidable one-sided
reset. The authorities are F13 §3.5 I25′ and §5 V01/V05, F12 §§4.3, 7.2–7.4, 7.8 and 8.1,
F08 §§5.4.4, 6.2, 9.2–9.3 and 10.1, F06 §4.4.4, Store API §6.2 CK-4 and §§9.5, 11.7 and 17.2,
F19 §§7.1 and 12.2–12.4, and merge-table MR-006–MR-009, MR-039, RS-007 and HT-004.

The header is `i25-untouched-merge-v1`. Each case starts with `%% case <id>` and ends with `%% end`.
Require EOF within 4,096 bytes, at most 128 bytes before any LF and exactly 109 nonempty records in
file order. Use printable ASCII, one space between tokens and a final LF. Reject CR, BOM, padding,
blank lines, comments and unknown, duplicate, missing, reordered or surplus records. The accepted bytes
total 2,106 with 109 LF bytes, no CR bytes and a maximum record length of 58 bytes before LF.
SHA-256 is `4924546FA8308BCDCB77A009B1F51A836AB17E164F1BF3121B03774CDF8A073F`.

For each case, bind the Task roles to live nodes in a fresh store at seed L. Fork O at `lane/x` and
T at `lane/y` from L, and also fork X and Y in the three base-selection cases. Apply each edit or
move as a separate commit in file order. Merge T into O with the recorded base selector and strictness.
Compare the observed selected-base, O and T snapshots to the input rows, including the sentinels
that distinguish the exact X and Y tips. Compare the typed result and complete state delta against old
O, including absence and the `FieldEdit` with ordered base, ours and theirs integer sides, empty side
images and an absent provisional side. For hierarchy, compare parent and order together, bind order
references to the same Task's observed input order and check that `none` is absent. Check the repaired
forest and the full diagnostic collection, including the typed key and the reply-only `MoveSkipped`
hint (132) or saved V01 `HierarchyCycle` violation (64) where indicated. Each merge writes a commit with
parents `(old O, old T)`. The five landed cases advance `lane/x` with exit 0. The two staged cases write
`merge/lane/x/from/lane/y` with exit 6 and keep `lane/x` at old O. Check that `main`, `lane/y` and any
X and Y refs retain their old tips.

Acceptance requires the seven independent WP-91 replays to read this exact path at test time and
check their own case against observed state, delta, diagnostics and ref effects.

## 19. I25′ ordinary merge ownership and DeleteVsModify

[`i25-mr042-ordinary-v1.cases`](i25-mr042-ordinary-v1.cases) is a standalone WP-21 semantic fixture beside `cases/`. The 36 synthetic cases cover an outgoing structural edge, an incoming structural edge, an incoming historical citation, a survivor that edits only its peer, an edited Task priority and an edited Note title. Each family uses both delete orientations and the default, explicit delete-wins and explicit resurrect policies in that order. The authorities are F13 §3.5 I25′ and §5 V04, F12 §§7.2–7.3, F07 §§6.2–6.6 and 10.1, F08 §3.5, Store API §11.7, F19 §12.2 and merge-table CS-014, RS-008, MR-042–044, MR-048–049, EP-001/003, AP-001/004/005, PR-004/006–008/010–011, VA-004 and LS-001/003–004.

Require the version line `i25-mr042-ordinary-v1`, the exact ordered header and 36 named records in file order. The header and cases each have 15 tab-separated fields. Require printable ASCII in the fields, a final LF, 4,643 bytes and exactly 38 nonempty lines, with at most 205 bytes before any LF and 156 before a case LF. Reject CR, BOM, padding, quotation, blank lines, comments and unknown, duplicate, missing, reordered or surplus records. SHA-256 is `3BBB60E67F39194500BEB9EB4D1A87A8E43FCCD028C00460A90E932D167D3327`.

Begin each replay from copies of B, D and S. B has distinct live root target T and Task peer P with no edges, P title `peer`, and either Task T with title `target` and priority P1 or Note T with title `old`. Lane/x tip D deletes T with reason `gone`, no replacement or release and default delete handling. Lane/y tip S adds, in family order, `T blocks P`, `P blocks T` or `P cites T` with default properties, sets P title to `peer edit`, sets T priority to P0, or sets T title to `new`. D and S each have B as their only parent. Use B as the implicit common base, without a destination policy override or strict mode.

The replay binds T and P to the actual live inputs and checks the ordered B/dst/src conflict sides and value-only images, selected provisional state, structural and historical edge ownership, and separate typed and validated diagnostic lists. `first_parent_keys` records exactly the canonical state delta against old dst. `target_field` means T.priority for any Task family and T.title for any Note family. Deleted Task priority is absent in canonical state. The ordinary Delete keeps P1 in the cold column for rendering. A deleted Note keeps its title. Verify the commit and ordered parents on its recorded ref, the ordinary landing or staging outcome, and preservation of the untouched refs. Acceptance requires the independent WP-91 replay to read this exact path at test time and check all 36 named cases.

## 20. I5′ non-leaf move reclassifies a retained blocker

[`i5-nonleaf-move-v1.cases`](i5-nonleaf-move-v1.cases) is a standalone WP-21 semantic fixture beside `cases/`. It supplies expectations for two ordinary typed Store `Tx` outcomes under F13 §3.2 I5′, §5 VO-3 and §6.2. The WP-94 consumer reads this exact path at test time.

Start with `i5-nonleaf-move-v1`. Probe at most 513 bytes before decoding and require EOF within 512 bytes. Require 14 nonempty LF-terminated records, at most 64 bytes before each LF and only printable ASCII within records. Use one ASCII space between tokens in the fixed record order below. Reject CR, BOM, padding, blank lines, comments and surplus input.

| Records in file order | Fields |
| --- | --- |
| `checkpoint parents`, `checkpoint blocks`, `checkpoint blockers` | Parents of P, C, B, X in order (`-` means root); the complete stored `blocks` set as unflagged `src:dst` pairs in role order; `open_blockers`, `open_blockers_exo`, `blocked` triples for P, C, X in that order. |
| `refusal` | Error code, exit, statement ordinal, `written`, refusal rule, `no-commit`, global commit sequence delta and next ref sequence delta. `acyclic-precedence` denotes the ordinary I5′ rule family. |
| `unlink` | Result, commit kind, exit, global commit sequence delta and next ref sequence delta. |
| `unlinked parents`, `unlinked blocks`, `unlinked blockers` | The same three projections after the separate unlink transaction. |
| `move` | The same result and sequence fields as `unlink`. |
| `moved parents`, `moved blocks`, `moved blockers` | The same three projections after the accepted move. |
| `moved delta` | The sole committed graph change, with key family, task, old parent and new parent. |

Use role tokens P, C, B and X, a literal `-` for an absent parent and `true` or `false` for Booleans. Numbers are unpadded unsigned decimal in 0–255, with a positive statement ordinal. The error code is E followed by three digits. Committed outcomes use `ok` and `ordinary`. Each `blocks` record is a sorted, duplicate-free list of pairs. Within each observation group, compare the values to independently read Store results.

Use the same deterministic setup in fresh Work stores. Create four distinct live default-open Tasks with P a root, C and B under P and X under B, without explicit positions. Commit `X blocks P` and `C blocks X` in the setup. Bind the task roles to the returned identities. P has a direct open blocker inside its subtree. Detaching B leaves X under B, makes `X blocks P` exogenous to P and implies X to C. The retained `C blocks X` closes the cycle. Require one ordinary refusal with the stated exit, code and metadata. Compare the actual tip and visible committed State, Runtime and History to the checkpoint, including parent and order keys, both stored edges, the blocker projections and both sequences. The refusal check binds the rule family without choosing the reported edge or requiring a staged V03 witness.

From the same checkpoint recipe separately commit `unlink C blocks X`, observe its ordinary commit and all `unlinked` projections, then submit the identical single-statement `move B` with a null parent. Observe the actual returned and stored move commit with the unlink tip as its sole parent and the stated sequence advances. Require exactly the graph delta on B's hierarchy key, with order absent, and the complete landed hierarchy and stored block set. `X blocks P` retains its endpoints and properties. P has one direct and one exogenous open blocker. C has zero direct open blockers and is blocked by inheritance. Compare committed effects via the typed Store response and its State, Runtime and History observations.

## 21. I5′ ordinary container link reaches a grandchild

[`i5-deep-link-v1.cases`](i5-deep-link-v1.cases) is a standalone WP-21 semantic fixture beside
`cases/`. It supplies three ordinary typed Store `Tx` outcomes under F13 §3.2 I5′, §5 VO-3 and §6.2.
The WP-94 consumer reads this exact path at test time.

Start with `i5-deep-link-v1`. Probe at most 641 bytes before decoding and require EOF within 640
bytes. Require 17 nonempty LF-terminated records, at most 64 bytes before each LF and only printable
ASCII within records. Use one ASCII space between tokens in the fixed record order below. Reject CR,
BOM, padding, blank lines, comments and surplus input.

| Records in file order | Fields |
| --- | --- |
| `parents` | Parents of P, C, D and X in order (`-` means root). The same hierarchy holds throughout. |
| `clear blocks`, `clear precedence`, `clear blockers` | Complete stored `blocks` set, complete directed precedence endpoints and `open_blockers`, `open_blockers_exo`, `blocked` triples for P, C, D and X in order, at the setup with no stored blocks and after the separate unlink. |
| `own-refusal` | Error code, exit, statement ordinal, `written`, rule family, `no-commit`, global commit sequence delta and next ref sequence delta for the isolated own-descendant link. |
| `return-link` | Result, commit kind, exit, global commit sequence delta and next ref sequence delta for adding the return block. |
| `checkpoint blocks`, `checkpoint precedence`, `checkpoint blockers` | The three `clear` projections with the return block committed. |
| `deep-refusal` | The same fields as `own-refusal` for the external link against the return-block checkpoint. |
| `unlink`, `link` | The `return-link` fields for removing the return block and then accepting the external link, in separate commits. |
| `landed blocks`, `landed precedence`, `landed blockers` | The three projections after the accepted external link. |
| `landed delta` | Sole committed graph effect of the accepted external link: edge kind, `src:dst`, old value and new value. |

Use role tokens P, C, D and X. Pair sets use `src:dst` in ascending ASCII endpoint order, with
no duplicates and `-` for the empty set. All stored blocks are unflagged. A precedence row is
the set of endpoint pairs from the actual combined graph, with repeated endpoints counted once.
The separate stored-edge row pins the edge kind. For numbers, use unpadded unsigned decimal in
0–255 and a positive statement ordinal. Booleans are `true` or `false`. The error code is E followed
by three digits. Committed outcomes use `ok` and `ordinary`. The ordinary rule token
`acyclic-precedence` denotes the I5′ family.

Create the same four distinct live default-open Tasks on fresh Work refs. P and X are roots, C is
under P and D is under C, without explicit positions. Bind roles to the created identities and
observe the `clear` state. In the own-descendant case, attempt only `P blocks D` from that
checkpoint. The only return path is D to C to P through the two parent arcs.

For each external-link case, first commit `D blocks X` separately and observe all `checkpoint`
projections. On this checkpoint, the proposed `X blocks P` closes a cycle through the implied
arc from X to D and the retained block from D to X. The paths through P and C cannot close it.
The two refusals preserve the actual tip and visible committed State, Runtime and History, including
the hierarchy and order keys, stored edges, blocker observations and both sequences. Compare the
ordinary refusal family and metadata while leaving the reported arc unspecified.

In the accepted case start from the same return-block checkpoint, commit `unlink D blocks X`,
observe the `clear` state, then commit the same single-statement `link X blocks P`. Observe the
returned and stored ordinary commits and their respective sole parents. Compare the `landed`
values to actual Store observations. Both C and D have zero direct open blockers and inherit
blocking from P. The full precedence projection includes the implied X to C and X to D arcs.
The link's sole committed graph delta adds the unflagged X to P block. Hierarchy and order remain
identical across all steps.

## 22. I-P3 inverse adjacency across a commit and two Work refs

[`ip3-inverse-adjacency-v1.cases`](ip3-inverse-adjacency-v1.cases) is a standalone WP-21
semantic fixture beside `cases/`. The WP-94 consumer reads this exact path at test time.
F13 §3.2 I-P3 and F09 §7.1 define the ordinary directed edge and parent observations.

Start with `ip3-inverse-adjacency-v1`, then `roles A B P Q`. Probe at most 513 bytes before
decoding and require EOF within 512 bytes. Require 17 nonempty LF-terminated records of
printable ASCII, up to 64 bytes before each LF. Use one ASCII space between tokens.
Reject CR, BOM, padding, blank lines, comments and surplus input.

Read the groups `history`, `changed` and `peer` in that order. In each group read the
following five records. The group and the field name are separate tokens.

| Field in group order | Meaning |
| --- | --- |
| `out` | Complete stored `blocks` rows for the four live Tasks, encoded as `source:destination`. |
| `in` | Complete incoming stored `blocks` rows, encoded as `destination:source`. |
| `parents` | Forward parent of A, B, P and Q in order. A literal `-` means no parent. |
| `children` | Complete reverse parent membership, encoded as `parent:child`. |
| `title-b` | B's actual title as one ASCII letter followed by zero to 31 ASCII letters or hyphens. |

Pair rows take one to four role pairs in strictly ascending ASCII endpoint order, or a single
`-` for an empty set. A role missing in the first position of a pair row has no entries in
that direction. Role labels bind actual Task identities. All stored blocks are unflagged.
Obtain each actual direction through its own observation of the selected view and require
the four Tasks to be present with their original identities. Compare both actual directions
to the fixture values. Separately compare the actual direction sets as inverses.
Check duplicates and unexpected endpoints before comparing sets.

Commit four default-open Tasks on an ordinary Work context, with A under P and the other
three roots. Set B's title to `Peer`. Commit the sole directed block `A blocks B` and record
that exact commit as `history`. Create the two Work refs from that same commit. In one ordinary
transaction on the changed ref, unlink `A blocks B`, link `B blocks A`, and move A under Q.
On the peer ref, change only B's title to `Peer-edited` in an ordinary transaction.

Require both new tips to differ from each other and from the shared commit, each with the
shared commit as its sole parent. Read the actual tips and the historical commit after both
writes. Old incoming and child entries disappear in the changed tip. The peer tip has the
same adjacency as the historical commit and its own changed title. The historical commit
retains its original adjacency and title. These are visible graph observations. The product
CSR representation and its dedicated verification remain under the gates in F13 §3.2.

## 22a. I-F3 anchor adjacency across two unlinks

[`if3-anchor-adjacency-v1.cases`](if3-anchor-adjacency-v1.cases) is a standalone WP-21 semantic
fixture for F18 §2.3, F08 §8.4.6 and F13 I-F3. The WP-94 test reads this exact path at run time.
Probe at most 257 bytes and require EOF within 256 bytes. Require 11 nonempty LF-terminated
printable ASCII records, up to 64 bytes before each LF, with one ASCII space between tokens. Reject
CR, BOM, tabs, padding, blank lines, comments and surplus input. Read `if3-anchor-adjacency-v1`,
`roles S D` and `link S at D a b`, then the initial observations, `unlink S at D a` and the partial
observations, and `unlink S at D b` and the final observations. `S` is a live Task, `D` a distinct
live file node, and `a` and `b` are distinct synthetic anchor labels. For each state, `keys` gives
the complete pair's discriminator-to-owner rows as `S:at:D:<disc>=<owner>` in ascending
discriminator order without duplicates, or `-` for none. `adjacency` gives the observed pair
`S:at:D` or `-` for absence. Two keyed owners establish the initial adjacency, unlinking `a` leaves
only `b` and the adjacency, and unlinking `b` leaves an empty key set and no adjacency. Compare key
ownership and visible adjacency against their respective observations of the same view.

## 22b. I-F12 ordinary writer designation

[`if12-writer-designation-v1.cases`](if12-writer-designation-v1.cases) is a standalone WP-21
semantic fixture. The WP-94 consumer reads `fixtures/canonical/if12-writer-designation-v1.cases`
at test time. F18 §2.12 and §§3.4–3.6, F13 §3.9 (I-F12), API §11.4 and the R-12 row in
`docs/spec/COVERAGE.md` describe the designation rule and its coverage.

Start with ordinary branches `main` and `topic`, an empty designation relation, and no effective
`files.main-tree` designation. A and B label distinct synthetic top-level trees with no Git
state. Bind A to `main`, refuse B for the already designated branch and reject A for `topic`
because A is already designated for `main`. Each refusal preserves A's designation and names
the existing tree or branch, respectively. Replace A with B for `main`, with A's `main` pair as
the only displacement and B's `main` pair as the only remaining designation. A keeps its
`main` target with the designation flag cleared. Both trees have absent captured refs and bases
throughout. Canonical identity, nested-tree exclusion and the same-group physical rewrite
require dedicated evidence.

Probe at most 513 bytes before decoding and require EOF within 512 bytes. Require exactly nine
nonempty LF-terminated printable ASCII records, up to 64 bytes before each LF, with one ASCII
space between tokens. Reject CR, BOM, tabs, leading or trailing padding, blank lines, comments
and surplus input. Require `if12-writer-designation-v1` followed by the four `bind` and
`designations` steps in order, one `designations` record immediately after each `bind`.

```text
bind <tree> <branch> <true|false> ok <true|false> <displaced>
bind <tree> <branch> <true|false> binding_conflict 5 <witness>
designations <tree> <branch>
```

Trees are `A` or `B`, and branches are `main` or `topic`. The input boolean is `replace`, and
the `ok` boolean is `designated`. A displaced list is `-` for empty or `<tree> <branch>` for
one pair. A witness is `tree <tree>` or `branch <branch>` at either refusal. Each
`designations` row gives the entire relation as one designated pair. Parse expectations as
data and compare them to the typed observations.

## 22c. I-F1 ordinary exact-file reuse

[`if1-file-reuse-v1.cases`](if1-file-reuse-v1.cases) is a standalone WP-21 semantic fixture for
F18 §2.1, F13 §3.9 (I-F1) and API §12.2. The WP-94 consumer reads this exact path at run time
and compares parsed expectations to typed observations.

Probe at most 257 bytes and require EOF within 256 bytes. Require exactly nine nonempty
LF-terminated printable ASCII records, up to 64 bytes before each LF, with one ASCII space
between tokens. Reject CR, BOM, tabs, leading or trailing padding, blank lines, comments and
surplus input. Read the literal `if1-file-reuse-v1`, `seed R <path>` and the literal `live 0`,
then two groups of `add`, `reply <created> <id>` and a `live` record. The basename is 1–32 bytes
from `[a-z0-9._-]` except `.` and `..`. Both reply records accept `true` or `false`. The first
reply requires `A`, and the second accepts `A` or `other`. Each post-call observation accepts
`live 0`, `live 1 A`, `live 1 other` or `live 2 A other`.

`R` labels a synthetic root, and `seed` supplies the parsed basename in one fresh branch/writer
tree. Each `add` executes a distinct, ordinary single-path `FileAdd` against the same root, path
bytes and source file. Check the single reply row's path, creation flag and identity. Bind `A`
to the first returned identity. `other` represents an identity distinct from `A`. Before the
first call and after each call, independently enumerate the current branch view's `present`
and `planned` file nodes matching the exact root and path bytes. Compare the node count before
deduplication and compare the identities separately. The canonical case observes zero nodes
before the first call, creation with one live node `A`, then reuse with that same live node.

## 22d. I-F14 ordinary file re-registration

[`if14-registration-v1.cases`](if14-registration-v1.cases) is a WP-21 fixture for the ordinary
registration clause of F18 §2.14 and F13 §3.9 (I-F14), using API §§12.2 and 12.4. The paired WP-94
acceptance test `suite::files::if14_ordinary_registration_after_removal` opens the exact path
`fixtures/canonical/if14-registration-v1.cases` from the repository root with `File::open` at
runtime. An absent file fails at that open with the relative path and `NotFound`. An opened
malformed file fails validation before any command runs.

Read at most 385 bytes and require EOF within 384 bytes. Require exactly 14 nonempty LF-terminated
printable ASCII records of at most 64 bytes before each LF, with one ASCII space between tokens.
Reject CR, BOM, tabs, leading or trailing padding, blank lines, comments and surplus input. After
`if14-registration-v1`, `roles A B` and `key R notes.txt`, the records in order are `write sample`,
`before files`, `add first`, `initial result`, `initial files`, `rm confirmed non-trash`,
`removed files`, `write sample`, `add second`, `final result` and `final files`. A `result` supplies
a role (`A` or `B`) and a creation flag (`true` or `false`). A `files` record supplies the complete
expected exact-key projection as `-` or one or two `<role>:artifact:<status>` rows in role order
without duplicates. The allowed statuses are `present` and `removed`.

Bind `R` once to the configured project root in an isolated synthetic writer tree. Both writes use
the same sample and the literal path bytes `notes.txt`. Use two distinct ordinary single-path
`FileAdd` requests and one `FileRm` for the same key with `yes=true`, `trash=false`, `recursive=false`,
a synthetic reason and no replacement. Compare the returned path, node number and creation flag
from each add. Independently read committed State before the first add and after each command.
Require the branch revision to advance at each command. Match the root name and raw path bytewise
and include status-`removed` rows. Bind `A` to the first observed node number and UID and retain
that pair through removal. After the second add, require the saved pair and bind `B` from the other
actual row. Require both of its identity components to differ from `A`. Compare the six parsed
observations in trace order after binding the identities.

The canonical trace starts with an empty exact-key projection. The first add creates `A`, removal
retains `A` with status `removed`, and the second add creates `B` with status `present` while `A`
stays `removed`. The fixture covers the ordinary registration of one plain file at the same path
on a single branch. The role labels refer to opaque observed identities. See F18 §2.14 for the
engine-deletion, merge and restoration cases.

## 22e. I-F12 ordinary nested worktree writer designation

[`if12-nested-writer-designation-v1.cases`](if12-nested-writer-designation-v1.cases) is a WP-21
fixture for exact tree designation under F18 §2.12 and §§3.4–3.6, F13 §3.9 (I-F12) and
API §11.4. The paired WP-94 test `ordinary_if12_nested_worktree_writer_designation_from_fixture`
opens `fixtures/canonical/if12-nested-writer-designation-v1.cases` from the repository root at
runtime.

Read at most 513 bytes before decoding and require EOF within 512 bytes. Require exactly 14
nonempty LF-terminated printable ASCII records, up to 64 bytes before each LF, with one ASCII
space between tokens. Reject CR, BOM, tabs, leading or trailing padding, blank lines, comments,
unknown tokens, surplus records and a missing final LF. Read the literal
`if12-nested-writer-designation-v1`, two `tree` records, then `bind row row writer writer` and
`bind row row writer writer writer` in order.

```text
tree <tree> <absolute-root> <head> <base>
bind <tree> <ref>
row <tree> -
row <tree> <ref> <true|false> <head> <base>
writer <tree> <ref> <true|false>
```

`parent` and `child` identify independently registered synthetic Git top-level trees. The child
root is a strict, component-wise descendant of the parent root. Root tokens are absolute,
slash-separated paths whose nonempty lowercase ASCII segments may contain internal hyphens.
Both trees have the same git-present symbolic HEAD bytes `ref: refs/heads/shared-head` and the
same resolved head commit, represented by `shared-base`. Keep that simulated Git state fixed
throughout. The ref tokens `topic` and `review` resolve to the ordinary Work refs `lane/topic`
and `lane/review`. Start with those refs and `main`, empty exact binding rows for both roots,
and no effective `files.main-tree`.

Use a successful typed `WorktreeBind` with `replace=false` for each `bind`. Each `row` reads
an exact directory key. `-` means the row is absent. A present row checks the target ref,
designated flag, captured short Git ref and captured base commit. Each `writer` independently
checks the effective writer predicate using the named top-level tree's own identity and
symbolic state and the explicit ordinary Work ref supplied by the record.

After binding `parent` to `topic`, expect its exact designated row and an absent child row.
The parent is a writer for explicit `topic` and the child is a reader for that same ref.
After binding `child` to `review`, expect the original parent row and a distinct designated
child row for `review`, both with the shared captured metadata. The parent still writes
`topic`, the child still reads `topic`, and the child writes `review`. The fixture covers
ordinary designation for independently identified nested trees under explicit ref contexts.

## 22f. I-F7 ordinary simulated path absence

[`if7-explicit-absence-v1.cases`](if7-explicit-absence-v1.cases) is a standalone WP-21 semantic
fixture for F18 §2.7, F13 §3.9 (I-F7), and API §§6.5, 7.1, 12.2 and 12.6. A paired WP-94
consumer opens `fixtures/canonical/if7-explicit-absence-v1.cases` at run time.

Probe up to 385 bytes and require EOF within 384 bytes. Require exactly 11 nonempty
LF-terminated printable ASCII records, up to 64 bytes before each LF, with one ASCII space
between tokens. Reject CR, BOM, tabs, leading or trailing padding, blank lines, comments,
unknown tokens and reordered, missing or surplus records. Validate the entire file before
replay. Read the records in this order.

```text
if7-explicit-absence-v1
key R notes.txt
write sample
tree <file|absent>
add A
before A <present|removed>
omit-path
tree <file|absent>
links-sync
settled <missing|ok> <0|1>
after A <present|removed>
```

Bind `R` to the configured project root on a fresh ordinary writable branch with an
isolated simulated writer tree and the effective default `files.deletion-inference = explicit`.
Use the literal raw path `notes.txt` and the ASCII sample `ordinary-absence` followed by LF.
Keep Git observations fixed and scope the scenario to one plain artifact with no alternate
candidate, move or competing claimant.

Apply the simulated write and independently observe the exact tree key. Execute an ordinary
single-path `FileAdd` and require one created reply for that path. Read committed branch State,
bind `A` to the observed node number and UID, and compare the artifact kind, root, raw path
and versioned status to the setup and `before` expectation. Apply the `EnvTree` path-absence
operation for `omit-path` and independently observe the exact key again. This operation
changes the simulated tree. Physical file deletion belongs to a separate test scope.

Run one fresh ordinary `LinksSync` without an idempotency key and with a scope that visits
the sole artifact while its path is absent. Compare `settled` to the typed state and count
returned by that settle. Then read committed branch State by the saved identity, including
all versioned statuses. Require the same node number, UID, kind, root and raw path and compare
its versioned status to `after`. The canonical case expects `file` then `absent` from the
tree, one typed `missing` observation from settle, and the same artifact versioned `present`
before and after the settle.

## 22g. I-F4 ordinary mtime exclusion

[`if4-ordinary-mtime-v1.cases`](if4-ordinary-mtime-v1.cases) is a standalone WP-21 semantic
fixture for F18 §2.4 and F13 §3.9 (I-F4). A paired WP-94 consumer opens
`fixtures/canonical/if4-ordinary-mtime-v1.cases` at run time.

Probe up to 385 bytes and require EOF within 384 bytes. Require exactly ten ordered
nonempty printable ASCII records, a final LF, at most 64 bytes before each LF, and one
ASCII space between tokens. Reject CR, BOM, tabs, leading or trailing padding, blank lines,
comments, unknown record names, wrong arity, and duplicate, missing, reordered or surplus
records. Validate the entire input before constructing either Store. Read the records in
this order.

```text
if4-ordinary-mtime-v1
move <from> <to>
body <token>
clock <seed-ms> <move-ms> <settle-ms>
arm A rename <mtime-ns>
arm B rename-rewrite <mtime-ns>
first A ordinary <count> <from> <to>
first B ordinary <count> <from> <to>
typed-changesets <equal|different>
canonical-inputs <equal|different>
```

Use distinct exact root-relative basenames for `move`, each 1–32 bytes from `[a-z0-9._-]`,
excluding `.` and `..`. Paths in `first` use the same basename grammar. The body is a
1–32-byte token from `[a-z0-9_-]` followed by one LF in the bytes written. The clock operands
are strictly ascending, positive, unpadded 13-digit wall milliseconds in range for the
simulated nanoseconds and commit clock. Each `arm` mtime is a positive, unpadded 19-digit
decimal in range for the simulated nanoseconds. Each `first` count accepts `0` or `1`.
Compare counts and relations as parsed expectations.

Prepare two independent fresh ordinary Stores with matching simulated writer-tree setups,
one configured root and a writable Work ref, with both paths absent. Set and confirm the
parsed seed clock in each Store, write the decoded body to the source with the birth-time
override absent, then observe an absent destination and the source bytes and timestamps.
Both source timestamps equal the seed milliseconds multiplied by 1,000,000. At the same
sample, use ordinary single-path `FileAdd` to register the source as a plain artifact.
Require creation, a landed seed in each Store, matching observed file identities, and
matching versioned parent inputs before settling.

Set and confirm the parsed move clock in each Store. Both arms rename the source to the
destination. B immediately overwrites the destination with the same decoded bytes at that
sample. Independently observe source absence and equal destination paths, bytes, size, file
identity, birth time and other stat fields apart from mtime. Keep the tree and Git context
fixed. Compare the two distinct observed mtimes with their respective `arm` values.

Set and confirm the parsed settle clock in each Store and run the first fresh ordinary
`LinksSync` with a scope visiting the artifact and no idempotency key. Compare the full
unfiltered `rebound` array length with the `first` count before requiring a single rebind.
Check its registered identity and both paths. Require each reply's commit to be the new
branch tip, ordinary and with the preceding tip as its only parent. Verify that the landed
file is present with the same identity and body at the expected destination and that the
versioned header inputs, including the hashed clock and parent identities, agree across arms.

Read each landed commit from its own Store. Require nonempty full typed first-parent
changesets and compare the entire values, including their stored before/after values,
against `typed-changesets`. Separately compare the complete F07 §3.1 commit-input byte
sequences C against `canonical-inputs`. The checked-in case expects one rebind from
`before.txt` to `after.txt` in each ordinary landing and equality in both comparisons.
These observations exercise I-F4 for the varied mtime in those two representations on the
ordinary settle path.

## 22h. I-F14 explicit derived-file undelete and ordinary re-key

[`r4c13-derived-restore-rekey-v1.cases`](r4c13-derived-restore-rekey-v1.cases) is a
standalone WP-21 semantic fixture for F18 §2.14 and the delete matrix's UD-007 and XB-007.
F06 §§7.4 and 7.10, F07 §10.1 and API §11.10 define explicit restoration through Revert of
a graph Delete. F08 §§11.2–11.3, API §9.6, F12 §§6.2–6.3 and 7.6, and the link rules LC-003,
LM-007, RK-003–RK-008, RK-010 and PC-001–PC-005 define the two absent-base merge cases
and the observation keys of the path claimants. The paired WP-94 consumer opens the whole
fixture at run time.

### Record sequence

Probe up to 4,609 bytes and require EOF within 4,608 bytes. Require exactly 119 nonempty,
printable ASCII records, each terminated by LF and at most 112 bytes before LF. Use one
ASCII space between tokens. Reject CR, BOM, tabs, leading or trailing padding, blank lines,
comments, wrong arity, and unknown, missing, duplicate, reordered or surplus records.
Validate the entire fixture before starting a Store. Each line below is one required record.
Words outside angle brackets are literals, and each angle-bracketed field consumes one token.
Repeated `row` or `tomb` records in one phase have distinct, ascending node numbers.
A phase's row and tomb numbers must be disjoint. The two `conflict` records have distinct,
ascending numeric owners. The two consecutive `add-result lane/y F` records in the last
case refer to the first and second registration on y, in that order.

```text
r4c13-derived-restore-rekey-v1
common-input
root project
tasks <title> <title> <title>
common-expect
tasks <n> <n> <n>
root <n> <uid> area project root:project
case ud-007-derived-file-revert
input
tree main main
file N <path>
add main N <bytes>
delete main N <reason> -
revert main delete-N
expect
inventory before <count> <count>
add-result main N <n> <bool>
inventory registered <count> <count>
row registered <n> <uid> artifact <status> project <path> <opt-n> <path>
inventory deleted <count> <count>
tomb deleted <n> <uid> artifact <path> <reason> <opt-n>
existence delete-N <n> <op> <side> <side>
existence revert-N <n> <op> <side> <side>
reverted main <origin> <revert-outcome> <count> <count> - <n>
marker delete-N <marker-kind> <n> main <origin> ops -
marker revert-N <marker-kind> <n> main <origin> ops -
inventory restored <count> <count>
row restored <n> <uid> artifact <status> project <path> <opt-n> <path>
tree-result main N same-bytes
end
case xb-007-engine-deleted
input
fork lane/x main
fork lane/y main
tree lane/x x
tree lane/y y
file F <path>
file G <path>
add lane/x F <bytes>
add lane/x G <bytes>
anchor lane/x 2 F file
mention lane/x 3 G
add lane/y G <bytes>
add lane/y F <bytes>
delete lane/y F <reason> -
delete lane/y G <reason> -
merge A lane/x lane/y
merge B lane/y lane/x
expect
inventory lca <count> <count>
add-result lane/x F <n> <bool>
add-result lane/x G <n> <bool>
add-result lane/y G <n> <bool>
add-result lane/y F <n> <bool>
inventory x-parent <count> <count>
row x-parent <n> <uid> artifact <status> project <path> <opt-n> <path>
row x-parent <n> <uid> artifact <status> project <path> <opt-n> <path>
edge x-parent <n> at <n> captured-file
edge x-parent <n> mentions <n> empty
inventory y-before-deletes <count> <count>
row y-before-deletes <n> <uid> artifact <status> project <path> <opt-n> <path>
row y-before-deletes <n> <uid> artifact <status> project <path> <opt-n> <path>
inventory y-parent <count> <count>
tomb y-parent <n> <uid> artifact <path> <reason> <opt-n>
tomb y-parent <n> <uid> artifact <path> <reason> <opt-n>
edge-count y-parent <count>
existence delete-F <n> <op> <side> <side>
existence delete-G <n> <op> <side> <side>
landing A lane/x lane/y <merge-outcome> <count> <count> -
landing B lane/y lane/x <merge-outcome> <count> <count> -
inventory landed <count> <count>
tomb landed <n> <uid> artifact <path> <reason> <opt-n>
tomb landed <n> <uid> artifact <path> <reason> <opt-n>
row landed <n> <uid> artifact <status> project <path> <opt-n> <path>
row landed <n> <uid> artifact <status> project <path> <opt-n> <path>
edge landed <n> at <n> same-anchor-block
edge landed <n> mentions <n> empty
end
case xb-007-status-removed
input
fork lane/x main
fork lane/y main
tree lane/x x
tree lane/y y
file F <path>
add lane/x F <bytes>
mention lane/x 3 F
add lane/y F <bytes>
file-rm lane/y F <reason> - yes no-trash
add lane/y F <bytes>
merge C lane/x lane/y
expect
inventory lca <count> <count>
add-result lane/x F <n> <bool>
add-result lane/y F <n> <bool>
add-result lane/y F <n> <bool>
inventory x-parent <count> <count>
row x-parent <n> <uid> artifact <status> project <path> <opt-n> <path>
edge x-parent <n> mentions <n> empty
inventory y-before-rm <count> <count>
row y-before-rm <n> <uid> artifact <status> project <path> <opt-n> <path>
rm-result lane/y F <item-outcome>
tree-result lane/y F absent-after-rm
status file-rm-F <n> <status> <status>
inventory y-after-rm <count> <count>
row y-after-rm <n> <uid> artifact <status> project <path> <opt-n> <path>
inventory y-parent <count> <count>
row y-parent <n> <uid> artifact <status> project <path> <opt-n> <path>
row y-parent <n> <uid> artifact <status> project <path> <opt-n> <path>
edge-count y-parent <count>
landing C lane/x lane/y <merge-outcome> <count> <count> -
inventory landed <count> <count>
row landed <n> <uid> artifact <status> project <path> <opt-n> <path>
row landed <n> <uid> artifact <status> project <path> <opt-n> <path>
row landed <n> <uid> artifact <status> project <path> <opt-n> <path>
edge landed <n> mentions <n> empty
conflict PathClaim <observation-key>
conflict PathClaim <observation-key>
end
```

| Field | Admitted tokens |
|---|---|
| `n`, `count`, `opt-n`, `uid` | One digit from `1`–`8`, one digit from `0`–`3`, an `n` or the literal `-`, and exactly 32 lowercase hex digits, respectively. `opt-n` is used for a row's predecessor or a tombstone's replacement. `-` means absent, with no alternate spelling. A present replacement or predecessor uses the bare decimal, without `#`. The three input deletes and the input FileRm specify no replacement with a literal `-`. |
| `title`, `reason` | 1–32 ASCII bytes matching `[a-z][a-z0-9-]*`. Common titles are distinct. |
| `path` | 1–32 bytes for the whole root-relative path. Each component uses `[a-z0-9._-]+`, with `/` as delimiter. Empty, `.` and `..` components are invalid. The two file roles in the engine-deleted case have distinct paths. |
| `bytes` | 2–32 pairs of lowercase hex digits. Decode the pairs in order to printable ASCII text followed by a single LF (the last pair is `0a`). The two original writes of each file in a fork case agree. The second write on y in the status-removed case differs from the original. |
| `bool`, `status`, `op`, `side` | `true` or `false`; `present`, `planned` or `removed`; `Delete` or `Undelete`; `live` or `deleted`, respectively. |
| `origin`, `marker-kind` | `delete-N` or `revert-N`; `deleted` or `cleared`, respectively. Commit role names bind to observed commit IDs within the current replay. |
| `revert-outcome`, `merge-outcome`, `item-outcome` | `landed` or `staged`; `landed`, `staged` or `up-to-date`; `done`, `busy`, `exists`, `missing` or `failed`, respectively. |
| `observation-key` | Exact API key text `#<n>.observation` (API §5.3 and F12 §6.6), with the `n` token between the literal `#` and `.observation`. |

### Replay and evidence

Use a fresh ordinary Store per replay. Create the three Tasks in input order without
edges. In the fork cases use BranchCreate twice from the same three-Task tip before
registering any file. For each tree tag create a distinct simulated non-Git top level
with EnvTree, create the input paths' parent directories, and bind the actual top level
to its ref with WorktreeBind. The tree starts with no files and supports directory
flush. Use its writer-tree context for file commands. An `add` writes the decoded
bytes to the declared path, then invokes one ordinary FileAdd. The first file
registration on each view establishes its project root holder. Compare the holder
with the common root row and require its globally reused identity and number on both
forks. Before registration observe the absence of that holder and all artifacts.
`delete` is an ordinary graph Tx delete. `anchor` is a bare-path LinkFile.
`mention` sets the source title to `see #<observed original file number>` so the write
creates the edge by F08 §10.4. Use direct Work-to-Work Merge with `strict=false`,
the actual LCA and default policy.

Compare the parsed expectations to actual replies, State, Runtime or the stored
commit, as appropriate. For `add-result`, compare the complete single-file reply,
including the resolved path, number and Boolean. For `inventory`, count all artifact
rows with live existence (including `removed`) and all artifact tombstones, in that
order. Join State content and local numbering through their UIDs. A `row` gives
number, UID, kind, versioned status, root, origin path, predecessor number and current
path after its phase. Compare the stored predecessor UID to the UID paired with that
expected number. A `tomb` gives number, UID, kind, saved path as title, reason and
replacement after its phase.

Use public History (API §§14.4 and 15.8) for serialized commit headers, including
kind, ref, origin, ordered parents and affected numbers. History also reports a
changeset digest. Use the consumer's in-process read of the typed operations retained by the Store,
selected by the actual returned commit ID, for `existence` and `status` records and
for the stored conflict keys. Check those operations separately from the public
History header and from State snapshots of the actual first parent and landed
commit. In particular the F06 `Undelete` variant, owner number, tombstone reason,
replacement and restored image must come from the stored typed operation. Verify
the ordered deleted-to-live transition on that same UID in the two states and its
F07 §10.1 `undeleted` rendering. A matching changeset digest or a live row after
Revert alone does not establish that the saved operation was `Undelete`.

Match complete reply conflict and violation counts and stage presence. `reverted`
records branch, origin, outcome, the two counts, stage and the singleton affected
number. Marker rows record emitting commit role, kind, node, origin ref, origin
commit role, cause and optional outcome. `landing` records scope, destination,
source, outcome, the two counts and stage. It also requires a real merge commit
with the observed destination and source tips as first and second parent, the
actual single LCA in its reply, no sync, and only the destination tip advanced.

Compare the full set of `at` and `mentions` keys from the two tracked source Tasks
in each phase that supplies `edge` or `edge-count`. Edge rows contain the source
number, kind, destination number and property expectation. `captured-file` binds
the single captured file-anchor block and discriminator on x. `same-anchor-block`
requires the full observed anchor block, discriminator and edge properties to
survive the move. `empty` requires an absent discriminator and no anchor, pin or
flagged property. Compare edges directly from State, including old-destination
absence.

- **UD-007.** Delete the registered derived artifact on `main` with the given
  reason and absent replacement. Inspect the Delete's typed operation and live-to-deleted
  sides, its tombstone and its deleted marker. Revert that actual Delete with no
  intervening write. Require the Delete as the Revert's sole parent and origin,
  the explicit stored Undelete with the saved reason, replacement and restored
  image, and its own ordered existence sides. Match the reply's clearing marker to
  the original Delete. Compare the restored single live artifact to the pinned
  original UID, number, status and paths. Observe that the simulated file still
  contains the original bytes and that graph Delete and Revert create no file
  intent. The case name describes Revert of a derived file's graph Delete.
- **XB-007 engine deletes.** Run A (y into x) and B (x into y) in separate Stores with
  the same complete setup. Prove the original artifacts absent at LCA, present
  with the same identities on both branches before the deletes, and engine-deleted
  on y at merge time. Compare both real landings against the same `landed`
  inventory, rows and directed edge sets. Both old numbers remain tombstones and
  each distinct successor records its own original as predecessor. The g successor
  precedes the f successor in ascending UID allocation. Require the anchor and
  mentions edge to move to their respective successors and neither old coordinate
  to survive. Both merges land cleanly.
- **XB-007 status removed.** Invoke the given confirmed non-trash FileRm on y.
  Compare its sole item result and observe actual tree absence immediately after
  it. Compare the saved status transition, the original's continued live
  existence with `removed` status and the absence of a tombstone. Verify y's
  first successor after writing the new bytes and adding F again. The merge
  skips that occupied UID, leaving the original removed and both successors
  present. Compare the second successor's predecessor with the first successor
  and require the mentions edge to end only at the second successor. Compare
  the complete two-element reply `PathClaim` set and the corresponding stored
  and materialized typed observation keys. Both present claimants hold a conflict
  and the removed original owns none. Compare the claimant paths and observation
  content with their respective y registration and x original before re-key.

Require the entire finite case family and all three merge scopes. Reject absent,
empty or malformed input, including a missing or duplicate case or direction,
bad optional-number spelling, and truncated or surplus records. A well-formed
changed expectation still has to match its actual observation. Check the original
UID and number, clearing origin, successor predecessor, moved destination and
exact claimant key from the parsed records.

## 23. I4 parent-depth boundary on a Work ref and at an ordinary merge

[`i4-parent-depth-v1.cases`](i4-parent-depth-v1.cases) is a standalone WP-21 semantic
fixture beside `cases/`. A WP-94 consumer reads it at test time. F08 §9.6 and F13 §3.2
set the core `parent` bound. F13 §5 V05, F12 §§7.9 and 9.2, and F19 §12.2 describe
the staged depth violation.

Read at most 769 bytes before decoding and require EOF within 768 bytes. Require exactly
12 nonempty LF-terminated printable ASCII records, up to 96 bytes before each LF. Use
one ASCII space between tokens. Reject CR, BOM, padding, blank lines, comments, unknown
roles and surplus input. The first records are `i4-parent-depth-v1` and
`roles D00 D01 D02 D03 D04 D05 D06 D07 D08 D09 D10 D11 P L`.

| Remaining records in order | Fields |
| --- | --- |
| `base parents`, `dst parents` | Exactly 14 parent entries in the declared role order. A literal `-` denotes a root. |
| `dst depth` | One role and its depth as an unsigned decimal. |
| `dst refusal` | Error code `E405`, exit status, one-based statement ordinal and `false` for `written`. |
| `src parents`, `src depth` | Parent entries, then one role and its unsigned decimal depth. |
| `stage parents`, `stage depth` | Parent entries, then one role and its unsigned decimal depth. |
| `stage result` | Outcome `staged`, exit status, conflict count and violation count. |
| `stage violation` | Class `DepthExceeded`, numeric code and a role key `<role>.parent`. |

Decimal tokens are `0` or a nonzero digit followed by digits. Depth is the number of
parent hops, with a root at zero. Resolve each role once to the actual live Task's UID
and local ID. Read each parent vector from the actual typed view. Retain the same 14
identities, check there are no other Tasks in the witness and require live in-group
parents. Check for cycles and independently walk the observed paths to the root.

At the common checkpoint create D00 as a root, attach D01 through D11 to their
preceding D Tasks, and leave P and L as roots. Fork `lane/i4-depth-dst` and
`lane/i4-depth-src` from that observed checkpoint and check the initial tips. On the
destination, move P under D11 in one ordinary commit, leaving L a root. Check the
actual new tip, its sole parent and P's twelve-hop path. A separate destination move
of L under P refuses. Alongside the refusal metadata and absence of a commit, require
the actual typed equivalent of F19 §12.4's `forest depth 12 (I4)` rule or the exact
rendered `statement 1: forest depth 12 (I4) would be violated` diagnostic. A generic
E405 does not satisfy this assertion. Confirm that the destination view, tip and the
two runtime counters `next_id` and `commit_seq` are unchanged. Observe the twelve-hop
path and the proposed move's extra hop without reading the refused candidate as a
committed view.

On the source, move L under P in one ordinary commit while P is a root. Check the
actual new tip, its sole parent and L's one-hop path. The destination and source each
remain within the limit and change different hierarchy keys from the shared checkpoint.
Merge the source into the destination with no base or policy override and ordinary
non-strict Work behavior. Match the actual outcome, common LCA and staged violation
using L's observed `#N.parent` key. Check that the actual staging ref is
`merge/lane/i4-depth-dst/from/lane/i4-depth-src` and that its merge commit has the
observed destination and source tips as parents in that order. Inspect the actual
staged parent vector and depth, with L as the only Task beyond twelve. Both input
refs and their actual live snapshots remain unchanged. The product checks in F13 §3.2
and the separate cycle witness retain their own scope.

## 24. I42′ ordinary delete notification at and above P23

[`i42-affected-notification-v1.cases`](i42-affected-notification-v1.cases) is a standalone WP-21 semantic
fixture beside `cases/`. A WP-94 consumer reads it at test time. Its authorities are F13 §§3.6 and
6.2–6.3, F17 §8.2, F08 §§9.1 and 9.6, and the delete-policy rows EG-031, EF-017, EG-035 and DS-009–010.

Read at most 769 bytes before decoding and require EOF within 768 bytes. Require exactly 18 nonempty
LF-terminated printable ASCII records, up to 64 bytes before each LF. Use exactly one space between
tokens. Reject CR, BOM, padding, blank lines, comments, unknown roles and surplus input. The first
records are `i42-affected-notification-v1` and `p23 4`. Read the eight records below first with the
`boundary` prefix, then with the `above` prefix.

| Record after the prefix | Fields |
| --- | --- |
| `setup` | Citer count, `4` for `boundary` and `5` for `above`. |
| `parent`, `landed` | T's `live` or `deleted` status, presence of `N depends_on T`, N's `suspect`, presence of every `Ci derived_from T`, and every Ci's `suspect`. Presence tokens are `present` and `absent`. |
| `suspect-changed`, `other-changed`, `notified` | The three distinct observations S(c), A(c) and N(c), as role sets. |
| `reply` | Result `ok`, landed kind `ordinary`, exit status and the `SuspectBudget` hint code or `-` if absent. |
| `history` | Stored `affected_complete` Boolean and the exact `affected` role set. |

Use `true` and `false` for Booleans and unpadded decimal in 0–255 for the exit status and hint code.
Role sets contain distinct roles in ascending ASCII order, or `-` alone for the empty set. The roles
are `T`, `N` and `C1` through the setup count. Fixture order is by role spelling. Compare History's
sequence in its original order with the expected roles mapped to actual numeric node IDs and sorted
by ascending ID, as required by F06 §4.4.13.

For each case start a fresh Store with P23 from the file and use its ordinary Work ref `main`.
Under an ordinary CLI orchestrator session role lease, create distinct unparented draft Docs T and N
and live unparented Notes C1 through the setup count, with distinct synthetic titles. Commit the
single ordinary `N depends_on T` edge and one unpinned `Ci derived_from T` edge per citer while
all endpoints are live. Bind roles to the created UIDs and local IDs. Confirm the full relevant
edge set, the actual setup tip and all live derived rows. N and the citers start with `suspect=false`.

Send one ordinary typed `Tx` with only `delete T`, default `restrict`, and no replacement or release.
Match the actual successful response and landed tip. Read typed State at its exact first parent, the
setup tip, and at its exact landed commit. T leaves the live derived-row set and is a tombstone in
content. N loses its dependency edge and its entire derived row equals its parent row. Each C
keeps its historical edge to T, including the edge properties, and changes only `suspect` in its
derived row. Observe all the actual live rows and edges on both revisions. In this witness only T
leaves the live row set, its parent `suspect` is false and no surviving node changes a predicate
other than `suspect`. The edges establish N as the notified endpoint independently of derived
changes. It is the only endpoint with the EG-031/EF-017 removal.

Read the landed ordinary commit in History for `main` after the setup seq. Match its ID, seq
and sole parent to the actual observations, then compare the stored fields to `history`. The reply
hint is a separate observation. Exactly four actual changes are within P23: T, N and all four
citers are stored, complete. Five actual changes exceed P23: the five changed `suspect` values
are still visible in State, and History stores T and N, incomplete. F13 §3.6 keeps the M2 GT6
recomputation and GT2 write-result checks and the M7 LQ past-view check separate.

## 25. E1 ordinary `Migrate` declaration admission

[`schema-migrate-v1.cases`](schema-migrate-v1.cases) is a standalone synthetic WP-21 semantic
fixture beside `cases/`. The independent WP-94 consumer reads this exact path at test time in
`schema_migrate_v1_ordinary_admission`. Its authorities are API §§9.2, 9.7–9.9 and 14–15,
F08 §§6.2, 8.1 and 8.6, and the standard `tx.add` in LQ/std §§7.1–7.2. Once consumed, this
fixture witnesses the ordinary logical declaration-admission clause of `60-pre` in
[Coverage](../../docs/spec/COVERAGE.md). The physical version and open clause has its own hex fixture.

Use the §2.1 case envelope with the literal lines `%% case schema-migrate-v1` and `%% end`.
The five records between them are specific to this file. Probe at most 513 bytes and require
EOF within 512. Require exactly seven nonempty LF-terminated printable ASCII lines, each with
at most 128 characters before its LF. Use exactly one space between tokens. Reject CR, BOM,
tabs, leading or trailing padding, blank lines, comments, unknown tokens, reordered, repeated
or missing records, and surplus input.

| Record in order | Typed observations in token order |
| --- | --- |
| `entry` | Held field key, range minimum and maximum, declaration state, stored integer, fresh-key presence. |
| `edit` | Result, sole `items` key, sole `migrated` role, observed range minimum and maximum, declaration state, stored value, actual added commit count. |
| `retire` | Same columns as `edit`. |
| `add-via-migrate` | Result, actual added commit count, fresh-key presence. Also compare State and History with this continuation's entry observations. |
| `add-via-schema` | Result, sole `items` key, new declaration's range minimum and maximum, declaration state, stored-value presence, actual added commit count. |

Use full canonical field keys for result and State comparisons. The permitted key tokens are
`schema:field:task.story_points` and `schema:field:task.review_points`. `T` denotes the actual
local ID of the created task. `active` and `retired` encode the observed retirement Boolean.
`absent` denotes missing declaration or stored-field presence according to its column. A stored
value is an integer or `absent`. Use unpadded decimal in 0–100 for bounds and stored integers,
and in 0–9 for actual added commit counts. `ok` and `refused` encode typed command outcomes.
Parse the record shape and types, then compare the tokens with actual observations. Use the fixed
command recipe below independently of the parsed expectations.

Start four equivalent independent fresh Stores with ordinary writable Work ref `main`. Follow
API example 02, commands `n = 1–3`, to run `EnvSlots`, `Init` and the session-role `Claim` in a
live top-level CLI session. Use `role: orchestrator` and `session: true` for `Claim`, and read the
granted lease from its typed result. Require success at each step. For each subsequent write,
keep that session context and present the granted lease and explicit `main`. Use live writes
with no explicit key and `no_dedupe: true`. `Claim` and `Mutation` use Family T on the wire.
`Init`, `Schema` and `Migrate` use Family W. The checks use typed replies, State and History.

1. Add `task.story_points` with typed `Schema`. Use `item: field`, `kind: task`, `name: story_points`,
   `type: int`, `elem: null`, `class: scalar`, `storage: field`, `optional: true`, `index: none`,
   `coerce: none`, `cflags: []`, `range_min: 0` and `range_max: 100`. Omit `default`. Require typed
   success with exactly the held field key in `items`. Join the reply sequence to the `main` State
   sequence and the unique History row for that sequence. The setup `Schema` lands the root commit
   with an empty parent list.
2. Create T with the typed `Mutation` named `tx.add` and `params`
   `{"kind":"task","title":"Migration sample","fields":["story_points=40"]}`. Leave other
   mutation parameters absent and require typed success. Identify T as the sole new live root
   Task with this title in State, join its portable UID to its local ID and match any returned
   typed create target. Use actual State and History to identify the entry commit sequence and
   canonical ID. Check the full visible active field definition, the stored integer `40`, and
   the absence of `schema:field:task.review_points` at every continuation's entry.
3. For `edit`, send `Migrate` with the held field key and the pair `range_min: 0`, `range_max: 13`.
   Supply one §9.2 `set` on T with `fields.story_points: 13`. Require fresh live success with exactly
   the held key in `items` and T's actual local ID in `migrated`. Observe the narrower range and
   stored integer `13`, with the rest of the definition unchanged. The entry value `40` fails the
   new range. The replacement fits both ranges, so the observation establishes final repair and
   atomic publication.
4. For `retire`, send `Migrate` with the held field key and `retire: true` as the only other item
   member beyond its discriminator and key. Supply one `set` on T with `fields.story_points: null`.
   Require the same shape of fresh success and exact result lists. Observe the retained visible
   declaration and original range with `retired` true. Inspect presence in T's stored `fields` and
   require the field entry to be missing.
5. For `add-via-migrate`, append the full fresh `task.review_points` item to the exact edit request,
   keeping the same statement, message and caller context and binding T in this independent Store.
   The fresh item has the entry definition with only its name changed. Require the native typed
   command refusal. Require the actual tip sequence and its History-derived canonical ID, the
   content and local snapshots, and the committed History and non-commit ref moves to equal the
   observed entry. The held range and stored `40` survive and the fresh key stays absent.
6. For `add-via-schema`, pass only the identical fresh item to typed `Schema`. Require fresh live
   success with exactly the new key in `items`. Observe the full active definition of the new field
   and its absence from T's stored `fields`. Preserve the held definition and stored `40`.

For every successful continuation, match the actual reply's landed sequence to the new `main`
State sequence and the unique History row for that sequence. Read the actual canonical entry and
landed IDs from their History rows. Count one new ordinary commit with the entry ID as its sole
parent. Preserve the entry History with no new non-commit ref moves and compare actual portable
content with the entry, allowing only the declared effects. The edit control establishes that the
unchanged edit and repair succeed. The matched Schema control establishes that the fresh declaration
itself is valid. Compare each parsed record to its typed reply, State or History observations.

## 26. R4C-12 matched writer and reader file removal

[`r4c12-removal-pair-v1.cases`](r4c12-removal-pair-v1.cases) is a standalone synthetic WP-21
semantic shard of two cases for ordinary typed Store calls through the CLI door. The later
R4C-12 status-door inventory includes these two cases once via this shard.

### 26.1 Fixture grammar

Read at most 2,049 bytes and require EOF within 2,048 bytes. Require exactly three nonempty
printable ASCII lines of at most 96 bytes each, each ending in LF. The first line is the
literal `r4c12-removal-pair-v1`. Each subsequent line has exactly 14 tokens separated by one
ASCII space. Reject a missing final LF, leading or trailing padding, CR, BOM, tabs, comments,
blank lines, extra records and values outside the following shapes.

| Column | Typed domain and spelling |
| --- | --- |
| 1. Case ID | `rm-confirm` for row 1 and `rm-reader` for row 2. |
| 2. Invocation tree | `W` or `R`, the exact canonical paths `/r4c12/w` and `/r4c12/r`. |
| 3. Outcome | `ok` or `refused`. |
| 4. Logical exit | The exact single digit `0` for `ok`, or `5` for `refused`. |
| 5. Error reason | `-` for `ok`, or the exact lowercase `not_writer_tree` for `refused`. |
| 6. Error `tree` | `-` for `ok`, or `W` or `R` for `refused`, using the column 2 aliases. |
| 7. Error `writer_tree` | `-` for `ok`, or `W` or `R` for `refused`, using the column 2 aliases. |
| 8. Error `ref` | `-` for `ok`, or the literal `main` for `refused`. |
| 9. Stored artifact status | `present` or `removed`. |
| 10. Stored removal reason | `-` for `present`. For `removed`, one lowercase ASCII word matching `[a-z]{1,32}`. |
| 11. W working map | `same` or `absent`. |
| 12. R working map | `same` or `absent`. |
| 13. Added ref commits | The exact single digit `0` or `1`. |
| 14. Runtime intent delta | `same` or `done`. |

Only columns 5–8 and 10 admit `-`, in the combinations listed. Signed and zero-padded
numbers are invalid. The outcome governs exit and refusal fields, and the stored status
governs the removal reason. Accept all other combinations of in-domain values for comparison
with observations. The two refusal diagnostic aliases may be equal, and the invocation
alias is independent of them. Both `retired` and `different` are valid reasons with
`removed`. Both `R W main` and `R R main` are valid diagnostic payload shapes with
`refused 5 not_writer_tree`. The case ID and fixed setup determine the actual request and
invocation tree. Compare the parsed expectations to the typed result and independent
readback, including the resolved invocation tree. Logical exit `0` denotes typed success.
The native success envelope omits `exit`.
[Store API §§2.3, 3.4 and 12.4](../../docs/spec/store-api.md),
[F19 §§7.3, 8.2, 8.6 and 10.2–10.3](../../docs/spec/format/19-errors-and-output.md).

For working maps, `same` means equality of the independently captured full maps. `absent`
means exactly the entry map with `old.txt` deleted. For Runtime, `same` means equality of the
complete observed intent sets. `done` means exactly one additional completed removal intent
for the exact source, joined to the reported intent ID, with every earlier intent preserved.

### 26.2 Matched setup and observations

1. Use independent fresh Stores for the W and R replays, with the same fixed seed and
   boot, clock and slot values. In each, create repository-free simulated trees W and R on
   the same volume with the same supported directory-flush capabilities. In each tree put
   bytes `retire me\n` in `old.txt` and `keep me\n` in `keep.txt`, with one trailing LF
   per file and the same input order and bytes in both replays. Use `Init(tree=W)` to
   designate W as the no-git writer for the ordinary `main` Work ref. Verify the effective
   binding and that W is the sole qualifying writer. R has no designation for `main`
   and is eligible as an explicitly named exact tree. Check both distinct canonical roots.
2. In each Store, use ordinary CLI-door WM-005 `Claim(role="orchestrator", session=true)`
   for the same synthetic main Claude session, with session-role mint enabled and an
   `EnvSlots`-held slot. Supply no subagent, dispatched-worker or narrowing inputs.
   Match the returned lease ID, fencing token and holder to the live `Runtime.leases`
   row for that session role. Keep the lease live and present it explicitly on setup and
   action calls. From W, use ordinary leased `FileAdd` on `main` to register only
   `project:old.txt`. Identify A from its actual State identity and file observation.
   Keep the deletion-inference default. A is live and `present` in a live `project`
   root area and has no referrers, anchors, replacement or associated glob.
3. Before either action, independently match the full entry State across the replays,
   including the root row and A's UID, local ID, observation and metadata. Match the
   actual `main` ref identity, tip, sequence and History, binding and live lease facts.
   Match both full working maps, each with exactly two entries and their bytes, and the
   relevant volume and capability facts. File identity is stable across corresponding
   replay trees and distinct between W and R in each replay. Require empty entry intent
   sets. In each replay invoke fresh typed `FileRm(paths=["old.txt"], reason="retired",
   yes=true, trash=false, recursive=false)`, with no `replaced_by`, `ctx.door=cli`,
   `ctx.branch=main` and the held lease. Use no explicit idempotency key and use
   `no_dedupe` where applicable. Keep cwd and all other inputs fixed and change only
   `ctx.tree` between the requests. Independently check exact invocation-tree resolution.
   A precondition, lease, role, scope or tree-resolution failure fails the case.

**`rm-confirm` (`r4c12_rm_confirm`).** From W, require fresh typed success with exactly one
completed `project:old.txt` item, no destination and a reported intent ID. Read the full
maps independently. W contains just the original `keep.txt` with its exact bytes and R
retains both original entries and bytes. Use the actual `main` ref and History to establish
one new commit whose sole parent is the entry tip. Join the action receipt to that actual
landing through the typed result fields. Independently observe one additional completed
`rm` intent for the source, with the reported intent ID and no pending or aborted addition.

In both tests, independently read all three State parts for the writer control at the landed
`main` tip. Match the view's ref and commit to the independently observed actual ref and History.
Construct the exact expected State from the independently read entry State, the `rm-confirm`
observations and the actual joined sequence. In `content`, set only A's `status` to `removed` and
add A's `fields.reason` with the expected reason. A remains live with its UID and observation.
Its replacement and tombstone remain absent. In `local`, set only A's `rev` and `updated` to
the joined sequence. Preserve its `created`, UID, local ID, creator and anchors and every other
local row. Preserve `derived` in full. Compare the independently read stored reason to the
fixture reason first, then compare the full expected parts, including the root row, all fields,
edges, schema and conflicts. The State digests summarize the compared parts.

**`rm-reader` (`r4c12_rm_reader`).** Repeat the successful W control in its own Store, using
the same recipe and assertions. Compare its entry observations with the independent R replay's
entry observations. From R, require the typed `not_writer_tree` refusal, exit `5` and exact
structured values `tree=/r4c12/r`, `writer_tree=/r4c12/w` and `ref=main`. Independently read
both complete file maps, all committed State parts, actual ref/tip/sequence, History and the
complete Runtime intent set after the refusal. Require exact pre/post equality for each.

The observations cover the typed writer-tree comparison for DR-009, TR-050 and logical removal
intent. Product Store and driver evidence is due at M6, process CLI evidence at M8 and actual
write-enabled MCP evidence at M10.
[Store API §§4.1–4.3, 6.3, 6.5, 7, 8.1, 10.1, 12.2–12.4 and 15](../../docs/spec/store-api.md),
[WM-005 and WV-029/031](../../docs/spec/rules/role-write-policy.md),
[TR-050, DR-009 and DE-025](../../docs/spec/rules/status-machines.md),
[F08 §9.3](../../docs/spec/format/08-data-model.md),
[F13 §6.2](../../docs/spec/format/13-invariants.md),
[F18 §§3.4–3.6](../../docs/spec/format/18-file-links.md),
[F19 §§7 and 10](../../docs/spec/format/19-errors-and-output.md),
[design 40 §§3.5, 5.1 and 5.3](../../docs/research/design/40-file-links-design.md).
