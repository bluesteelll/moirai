# fixtures/r4: derived identities, predecessor order, path rules and `fold_v1`

| | |
|---|---|
| Title | The golden fixtures of R4's pure functions: the uid derivations of file nodes, root nodes and anchors with their hashed bytes, predecessor order and the dead-uid and anchor predecessor loops, the path rules P1–P12 as functions over data, and `fold_v1` |
| Work package | WP-21, first part: `r4/` (R-FIX; [PLAN §3.2] item 1). `canonical/` is the other half of this part. The scanner-construct fixtures of [F20] Appendix A.9, also for `r4/`, are a later part (§4 G-6) |
| Acceptance | E3 (derivations, used by WP-91's ids); WP-61 and WP-62 ("the `r4/` fixtures pass"; for WP-61, except `paths.cases` `p3-01` … `p3-06`, which are the port phase's, §3.2); the model's `r4::` functions (WP-92) |
| Separation | S1 ([PLAN §3.1]): written from the specification text only. The author read no line of `moirai-format-oracle`, `moirai-model`, `moirai-toylog` or any product crate (`moirai-files` included), and ran no project code. Hashes come from throw-away scripts that implement only what the chapters say (BLAKE3 checked against the BLAKE3 reference implementation over the standard test-vector inputs; SHA-1 and SHA-256 from the platform's library) |
| Sources | [F08 §2.2], §5.4.1, §10.3.1, §11 (derivations, root names, the scope value); [F20 §3] (`fold_v1`, `ceq`); [OS/path] §2–§8 (P1–P12, the CLI boundary, representability and portability); [F12 §2] (ref names, P11 (b)); [F18 §2.8] (I-F8); [F01 §6.3] (`lp()`), §7 (hashes) |
| Status | Written against the specification after review pass 1 (owner answers of 2026-09-28); spec sync 3 (`docs/spec/reviews/spec-sync-3.md` S3-X-1): §3.2 marks P3's six cases port phase, `p3-06` provisional, with no case byte changed |

`fold.cases` was computed from `fixtures/ucd/17.0.0/UnicodeData.txt` and `CaseFolding.txt` (their SHA-256 pins checked
first) by an implementation of [F20 §3.1] that reproduces the NFD column of every line of `NormalizationTest.txt` and
NFD(X) = X for every other scalar value. Every value is synthetic: no owner data, no real paths, users or hosts.

## 1. Files

| Path | Cases | What it asserts |
|---|---|---|
| `cases/derivations.cases` | 21 | `uid_file` (with and without a predecessor, named and `abs` roots, NFC, NFD and case spellings), `uid_root`, `captured` (every anchor kind, empty context, occurrence, window, scope) and `uid_anchor`, each with its hashed bytes |
| `cases/predecessor.cases` | 15 | Registration of a file node over a stated view ([F08 §11.2] steps 1–5): existing nodes, candidates, the greatest-uid order, tombstones, the dead-uid loop, roots and exact bytes. Capture of an anchor ([F08 §11.4] steps 1–4): reuse, a repinned collision, the predecessor chain |
| `cases/paths.cases` | 137 | P1–P12 of [OS/path §3] over data: `RelPath` and `AbsPath` grammars with their `PathError`, P12's lexical form, the CLI boundary, P3's stored spelling, P7, P5's portability issues, `representable` per OS, P8's symlink `oid`, P9's keys and lookup order, P11 (a) query file names and P11 (b) ref-name rules |
| `cases/fold.cases` | 37 | `fold_v1` over the examples of [F20 §3.1] and the Unicode edge cases (folding that changes a combining class, canonical ordering, singletons, Hangul, supplementary planes, unassigned code points); `ceq` |
| [`cases/r4c25-ordinary-anchor-window-cap-v1.cases`](cases/r4c25-ordinary-anchor-window-cap-v1.cases) | 4 | Ordinary live resolution of tied exact quotes with a stored window, over and at `files.max-line-hashes`, with and without a stored occurrence |
| [`cases/r4c25-pure-v1.cases`](cases/r4c25-pure-v1.cases) | 5 | Four finite typed projections and one grammar-only case for R-12/I-F10. The case records carry declarative source recipes. |

`.gitattributes` gives `fixtures/** -text`: every byte of these files is kept as written.

## 2. The case format

### 2.1 Framing

As `fixtures/lq/INDEX.md` §2.1: UTF-8 text with LF line ends, cases `%% case <id>` … `%% end`, line directives
`%% <name> <value>` and block directives `%% <name>` followed by their lines; lines outside a case are comments. Values
are written as JSON strings (RFC 8259, `\u` escapes, so every argument and expectation is ASCII); only `source` and `note`
lines hold bytes outside ASCII.

### 2.2 Directives common to the files

| Directive | Kind | Meaning |
|---|---|---|
| `source`, `note` | line, repeatable | The specification sections the case rests on; commentary |
| `function` | line | The function under test (§2.3–§2.6) |
| `rule` | line | `paths.cases`: the rule of [OS/path §3] (`P1` … `P12`, or `CLI` for [OS/path §7]) |
| `arg` | line, repeatable | `arg <name> <value>`: one argument, in the function's order |
| `expect` | line | The expected result (per function below) |

### 2.3 `derivations.cases`

| Directive | Kind | Meaning |
|---|---|---|
| `input-hex` | block | The exact bytes hashed: each `lp()`-framed argument ([F01 §6.3]) after a comment line naming it; `;` starts a comment |
| `input-length` | line | Their length in bytes |
| `output` | line | BLAKE3-128 of the bytes ([F01 §7.1]): the uid or the `captured` digest, 32 hex digits |

| `function` | `arg`s ([F08 §11.1]) |
|---|---|
| `uid_file` ([F08 §11.2]) | `root <json>`, `path <json>` (the path text without its root), `pred <uid>` or `-` |
| `uid_root` ([F08 §11.3]) | `root <json>` |
| `captured` ([F08 §11.4]) | `file_uid <uid>`, `kind <name>`, `scope <hex>` or `-`, `quote`, `prefix`, `suffix`, `end` (each `<json>` or `-`), `occurrence <n>` or `-`, `window <hex>` or `-` |
| `uid_anchor` ([F08 §11.4]) | `src <uid>`, `captured <32 hex>`, `pred <uid>` or `-` |

An argument written `-` is absent and enters as `lp("")`; a `-` quote, prefix, suffix or end of a kind that has none, and
a window of a kind other than `lines`, enter as `lp("")` whatever the argument says ([F08 §11.1], §11.4).

### 2.4 `predecessor.cases`

| Directive | Kind | Meaning |
|---|---|---|
| `operation` | line | `register` ([F08 §11.2]) or `capture` ([F08 §11.4]) |
| `view` | block | The view's nodes or anchors, one per line (below) |
| `steps` | block | Informative: the steps of the section as they run on the view, with each value derived |
| `result` | line | `existing <uid>` (step 1 found the file node), `new <uid> pred <uid|->` (the node is created with that uid and `origin_pred`), `reuse <uid>` (capture step 1), or `new <uid> captured <32 hex> pred <uid|->` (a new anchor) |

`register` views and arguments:

```
file <uid> root=<name> path=<json> status=<present|planned|removed> [aliases=<json>,<json>...]    a live artifact
tombstone <uid> kind=<kind> [root=<name> path=<json>]                                             a deleted node
node <uid> kind=<kind>                                                                              any other live node
arg root <json>
arg path <json>
```

`capture` views list the anchors of the view with their **current** selectors (a repinned anchor's current selectors
differ from the inputs its `captured` was derived from); the arguments are the referrer, the file node and the new
capture's selectors:

```
anchor <uid> src=<uid> dst=<uid> captured=<32 hex> pred=<uid|-> kind=<k> quote=<json> prefix=<json> suffix=<json> [end=<json>] [occurrence=<n>] [window=<hex>]
arg src <uid>
arg dst <uid>
arg selectors kind=<k> quote=<json> prefix=<json> suffix=<json> [occurrence=<n>]
```

### 2.5 `paths.cases`

| `function` | `arg`s | `expect` |
|---|---|---|
| `relpath` ([OS/path §2.1], P1, P4) | `hex <bytes>` (omitted for the empty input), and `text <json>` when the bytes are UTF-8 | `ok` or `error <PathError>` ([OS/path §11]) |
| `abspath` ([OS/path §2.2], P12) | `text <json>` | `ok` or `error <PathError>` |
| `canonical_abs_lexical` ([OS/path §5] step 2) | `os windows|unix`, `cwd <json>` (Unix, a relative argument), `text <json>` | the `AbsPath` as `<json>` |
| `cli_path` ([OS/path §7]) | `os`, `tree <json>` (the tree's canonical text), `cwd <json>` (the canonical current directory), `text <json>` (the argument) | the `RelPath` as `<json>`, or `error <PathError>` |
| `stored_untracked_name` (P3) | `text <json>`, `norm_insensitive_always`, `git`, `precompose_unicode` (each `true`/`false`) | the stored spelling as `<json>`; `expect-cps` lists its code points |
| `origin_path` (P7) | `tracked`, `git_spelling <json>` (tracked only), `enumerated <json>`, `norm_insensitive_always` | the spelling as `<json>` |
| `portable_issues` ([OS/path §8.2], P5) | `segment <json>`, `sibling <json>` (repeatable: the siblings after the operation) | `none`, or the issues in the table order of §8.2, separated by ` , `: `device-name`, `trailing-dot-or-space`, `reserved-char <json>` (the first such character), `too-long`, `fold-sibling <json>` (the smallest such sibling in byte order) |
| `representable` ([OS/path §8.1]) | `os windows|linux|macos`; a `rows` block, one `<json segment> true|false` per line | per row |
| `symlink_oid` (P8, [F20 §2.3]) | `target <json>`, `algo sha1|sha256` | the digest in hex |
| `trees_key` ([OS/path §4.5], P9) | `text <json>` | BLAKE3-128 of the canonical text, 32 hex digits |
| `lookup_tree` ([OS/path §4.4], P9) | a `view` block of rows `row <name> text=<json> root_id=<token> os=<os>`; `text`, `root_id`, `os` of the canonical root looked up | the row's name, or `new` |
| `query_file_name` (P11 (a)) | `name <json>` | the file's path as `<json>` |
| `ref_name_check` ([F12 §2.4]–§2.5, P11 (b)) | `verb branch|tag`, `name <json>` (a complete name), `live <json>` (repeatable: the live refs) | `ok` or `refused RN-<n>` (the first rule that fails, in [F12 §2.4]'s order) |

Root ids in `lookup_tree` are opaque tokens: equal tokens are the same object ([OS/project §3.2]); `0` is an id of kind 0
(no trusted id).

### 2.6 `fold.cases`

| `function` | Directives |
|---|---|
| `fold_v1` ([F20 §3.1]) | `input-text <json>`, `input-cps` (code points), `input-utf8 <hex>`; the result as `output-cps` and `output-utf8 <hex>` |
| `ceq` ([F20 §3.4]) | `input-text <json>`, `input2-text <json>`; `output true|false` |

### 2.7 I-F8 ordinary stored paths and moves

`if8-stored-path-moves-v1.cases` uses UTF-8 with LF and starts with `if8-stored-path-moves-v1`.
Each case has `%% case <id>`, `%% root <name>`, `%% path <text>`, `%% origin-path <text>`,
zero or more `%% alias <text>` lines, zero or more `%% move <from-root> <from-text> <to-root> <to-text>` lines,
`%% expect valid|invalid`, and `%% end`, in that order. Root names are bare F08 root-name tokens.
Texts are quoted, unescaped ASCII strings with payload characters from `[a-z0-9_./-]`, including the empty payload.
Strip only the quotes and keep the directive order and payload bytes.

The fixture exercises the ordinary I-F8 predicate for stored `path`, `origin_path`, aliases, and
move prefixes. The specimen root is shared by the artifact and its separate root-node move list.
Each move supplies both endpoint roots, and the `abs` control has an empty move list.

## 3. Coverage

### 3.1 The WP-21 `r4/` row

| Item ([PLAN §3.2] WP-21) | Where |
|---|---|
| derivations | `derivations.cases`; derived uids in use: `fixtures/canonical/cases/anchors.cases`, `checkpoint.cases` |
| predecessor order | `predecessor.cases` `reg-*` (file nodes, greatest uid, dead-uid loop) and `cap-*` (anchor predecessor term) |
| P1–P12 | `paths.cases` (§3.2); P6 is `fold.cases` |
| `fold_v1` | `fold.cases`; its use in P5 is `paths.cases` `p5-18` … `p5-21` |

### 3.2 The rules P1–P12 ([OS/path §3])

| Rule | Cases |
|---|---|
| P1 (root-relative, no empty, `.` or `..` segment) | `relpath-01` … `relpath-13` |
| P2 (tracked: git's spelling) | through P7: `p7-01` |
| P3 (NFC for untracked names on normalization-insensitive volumes) | `p3-01` … `p3-06`, **port phase** (owner decision OQ-A-5 (a), 2026-10-06; [OS/path §1] and open point 14): no M0–M11 crate runs them, the macOS port does ([PLAN §3.2] WP-61's acceptance). `p3-06` is **provisional**: its expected value (U+212B → U+00C5, as Unicode 17.0.0 NFC gives) waits for the port's test against git on APFS, because P3's function is git's precomposition, which may leave the singleton unchanged ([OS/path] open point 2); `p3-01` … `p3-05` stand under either reading. No byte of the six cases changed (spec sync 3) |
| P4 (`\`, C0 controls, not UTF-8) | `relpath-14` … `relpath-19`; `cli-15` |
| P5 (portability) | `p5-01` … `p5-22`; `representable-windows`, `representable-linux`, `representable-macos` |
| P6 (`fold_v1`) | `fold.cases` |
| P7 (`origin_path`) | `p7-01` … `p7-03`; `derivations.cases` `file-nfc-spelling`, `file-nfd-spelling`, `file-case-spelling` |
| P8 (symlinks) | `p8-01` … `p8-03` |
| P9 (canonical root; by id first) | `p9-key-01` … `p9-key-03`, `p9-lookup-01` … `p9-lookup-05` |
| P10 (relative walks) | none: an OS behaviour with no data function; `moirai-os` tests it (WP-33) |
| P11 (a) query file names, (b) ref names | `p11a-01` … `p11a-03`; `p11b-01` … `p11b-27`. P11 (c), store file names, is [F02]'s and has no case here |
| P12 (`abs`) | `abspath-01` … `abspath-19`, `lexical-01` … `lexical-07`; `derivations.cases` `file-abs-root` |
| the CLI boundary ([OS/path §7]) | `cli-01` … `cli-17` |

### 3.3 Specification sections

| Section | Cases |
|---|---|
| [F08 §11.1]–§11.2 (inputs, file uids, registration) | `derivations.cases` `file-*`; `predecessor.cases` `reg-*` |
| [F08 §11.3] (root nodes) | `derivations.cases` `root-*` |
| [F08 §11.4] (`captured`, anchor uids, capture) | `derivations.cases` `captured-*`, `anchor-*`; `predecessor.cases` `cap-*` |
| [F08 §10.3.1] (the scope value's bytes) | `derivations.cases` `captured-scope` |
| [F18 §2.8] I-F8 (exact bytes, root equality) | `predecessor.cases` `reg-exact-bytes`, `reg-other-root-ignored`; `paths.cases` `relpath-*` |
| [F20 §3.1], §3.3–§3.4 | `fold.cases` |
| [OS/path §2]–§8, [F12 §2.4]–§2.5 | `paths.cases` |

### 3.4 Rows of `docs/spec/COVERAGE.md`

The fixture column of these rows can cite (R-SPEC fills the column):

| Row | Fixture |
|---|---|
| R-3 | `fixtures/r4/cases/derivations.cases`, `fixtures/r4/cases/predecessor.cases` |
| R-4 | `fixtures/r4/cases/derivations.cases` (`captured-*`, `anchor-*`) |
| R-5 | `fixtures/r4/cases/derivations.cases` (`root-*`) |
| X-F7 | `fixtures/r4/cases/paths.cases`, `fixtures/r4/cases/fold.cases` |
| X-F9 | `fixtures/r4/cases/paths.cases` (`p11a-*`, `p11b-*`) |
| R-12 (I-F2, I-F8) | `fixtures/r4/cases/predecessor.cases`, `fixtures/r4/cases/paths.cases` (`relpath-*`). The R4C-21 expected results for I-F8 are in `fixtures/r4/cases/paths.cases` (`abspath-01` … `abspath-19`, `lexical-01` … `lexical-07`, `cli-01` … `cli-17`, `p7-01` … `p7-03`, `p5-01` … `p5-22`, `representable-windows`, `representable-linux`, `representable-macos`) and `fixtures/r4/cases/fold.cases` (all 32 `fold_v1` cases and five `ceq` cases). |
| R-12 (I-F8, R4C-23 ordinary stored paths and moves) | [`fixtures/r4/if8-stored-path-moves-v1.cases`](if8-stored-path-moves-v1.cases) (11 typed cases, F18 §2.8 and F08 §§5.4.1–5.4.2) |
| R-12 (I-F9, R4C-24 ordinary anchor capture) | [Case corpus](#case-corpus) in `fixtures/r4/INDEX.md` (16 typed cases, F18 §2.9). Strict whole-child coverage awaits acceptance of the required observations and reader evidence. |
| R-12 (I-F10, R4C-25 ordinary anchor window cap) | [Ordinary anchor window cap](#ordinary-anchor-window-cap-r4c-25) and [`fixtures/r4/cases/r4c25-ordinary-anchor-window-cap-v1.cases`](cases/r4c25-ordinary-anchor-window-cap-v1.cases) (four typed cases, F20 §6.2 and F18 §§4.3–4.4, 4.6). |
| R-12 (I-F10, R4C-25 finite pure assertions) | [Finite pure assertions](#r4c-25-finite-pure-assertions) and [`fixtures/r4/cases/r4c25-pure-v1.cases`](cases/r4c25-pure-v1.cases) (four finite typed projections and one grammar-only case). |

## 4. Findings and gaps

Found while authoring; to be filed with the review. The cases follow the reading stated here until it is resolved.

| # | Where | Finding or gap | Cases |
|---|---|---|---|
| F-1 | [OS/path §7] step 5 | The tree prefix is compared as bytes after lexical normalisation, so on Windows (a case-insensitive volume) an argument that spells the tree root with another case (`C:/Work/repo/x.rs` for the tree `C:/work/repo`) is outside the tree. Proposed: state it as intended (the user's spelling is kept) or compare the prefix through the canonical root of step 4's directory | `cli-07` asserts the text as written |
| G-1 | [OS/path §3] P11 (a) | "The query name's UTF-8 bytes as stored on the name line": for a name that needs back-quotes ([F12 §6.6] `` `Foo bar` ``), the cases hash the name without its back-quotes | `p11a-03` |
| G-2 | [F12 §2.4]–§2.5 IN-3 | The cases check complete names; IN-3's completion (`branch NAME` → `lane/NAME`) is not applied, which is how [F12 §2.4]'s informative list refuses `feature-x` | `p11b-07` |
| G-3 | [OS/path §5] step 2 | A relative Windows argument is made absolute by `GetFullPathNameW`, whose own rewriting (trailing dots and spaces) is not specified here; the lexical cases use absolute Windows arguments only | `lexical-*` |
| G-4 | [F08 §11.2] step 2 | Two candidates rarely share a view with arbitrary uids; `reg-greatest-uid` states its candidates' uids (foreign nodes, whose uids need not equal their derivation, [F08 §11.2]) to make the bytewise order visible | `reg-greatest-uid` |
| G-5 | [F08 §10.3.1] interim rule | No writer records a scope until [F20] Appendix A is complete; `captured-scope` exercises the function over a scope value as an imported anchor keeps it | `captured-scope` |
| G-6 | [F20] Appendix A.9 | The appendix asks R-FIX for one fixture per scanner construct in `fixtures/r4/`; they are not part of this first part of WP-21 and follow separately | — |

## 5. R14 present-path reuse

`r14-path-reuse-v1.cases` contains six synthetic WP-21 expectations for the present-path reuse check
([F20 §5.3–§5.4.3], [F18 §4.2, §4.6 and §4.10]). WP-92 runs each case through a bound writer settle
and a subsequent typed read. The fields after each case ID give the state, detail, tracked path and
sole detail path (or `-`) for settle, then the same fields for the read. The path fields are relative
to the bound root. The OID-only and size-plus-mtime cases keep the original file at a different path.
The controls cover an edit under the original ID, one matching stat attribute at a time, and matching
bytes and time on a decoy with a different ID.

## E3d exact admission

`cases/r14-e3d.cases` contains six standalone, specification-authored
WP-21 cases for F20 §5.7. Each case follows a moved parent by its recorded
full identity. Four cases independently admit exact evidence through
child identity, size and equivalent mtime, the versioned OID, or the
last-observed OID. Size alone and equivalent mtime alone each yield a
manual proposal. The expected writer-mode and later reader-mode outcomes,
and the installed observation's recorded state and observation source, are
checked by the paired WP-92 witness in an ordinary bound no-Git tree.

| Row | Fixture |
|---|---|
| 60-AU-R14-E3d | `fixtures/r4/cases/r14-e3d.cases` |

## R14 twin rule

`cases/r14-twins.cases` contains 32 synthetic, specification-authored WP-21 cases
for the twin rule of [F20 §3.5] ([80 §2.11.4] rule 2). The file has the header
line `r14-twins-v1` and the case directives `%% case`, `%% content-algorithm`,
`%% git-algorithm`, `%% git`, `%% git-entry`, `%% node`, `%% disk`, `%% expect`
and `%% end`; its schema is the model-facing grammar the paired WP-92 witness
uses. Each case states the view's file nodes, the disk spellings and whole
`OsFileId` tokens, the git tree's blob and link paths, the symbolic oid equality
classes with the case's content and git algorithms, and the expected twin-rule
outcome for every live node path. The paired WP-92 witness reads the file's bytes
and drives the real resolver.

| Row | Fixture |
|---|---|
| 60-AU-R14-twin | `fixtures/r4/cases/r14-twins.cases` |

## R14 copy rule

`cases/r14-copy.cases` contains 28 synthetic, specification-authored WP-21 cases
for E4 and the copy rule of [F20 §5.9] ([80 §2.11.4] rule 1). The file has the header
line `r14-copy-v1` and the case directives `%% case`, `%% os`, `%% btime`,
`%% granularity-ns`, `%% node`, `%% alias`, `%% obs`, `%% dir`, `%% disk`,
`%% path-move`, `%% fsintent`, `%% git`, `%% git-commit`, `%% git-entry`,
`%% git-head`, `%% observed-git`, `%% lane`, `%% epoch`, `%% command`,
`%% settle-last`, `%% expect` and `%% end` (`%% source` and `%% note` are defined
comments the file does not use); its schema is the model-facing grammar the
paired WP-92 witness uses. Each case states the tree's volume class and timestamp
granularity, the file nodes and aliases, the `FILEOBS` rows, the existing
directories and regular files with their creation and change times, the
`path_moves` entries, the git history where present, the `TREES` settle epochs and
lane globs, and the expected file-level outcome for F (`moved-auto`,
`moved-needs-confirm (identical copy)`, or `missing`). No case asserts an outcome
that depends on an unfilled hole or a draft value; the clauses whose outcome the
chapter leaves open are [F20 §5.9] line 2's positive `exact` outcome and its
uniqueness, clone and ChangeTime conditions, which wait for the fills of
HOLE(F20-btime-ntfs), HOLE(F20-ctime-rename) and HOLE(F20-clock-skew) (the Holes
rows of `docs/spec/format/20-r4-resolver-constants.md` and open point 15 there),
and the line-3 branch "not possibly before V". The paired WP-92 witness reads the
file's bytes and drives the real resolver.

| Row | Fixture |
|---|---|
| 60-AU-R14-copy | `fixtures/r4/cases/r14-copy.cases` |

## Ordinary anchor capture (R4C-24)

The [Case corpus](#case-corpus) contains 16 synthetic WP-21 cases for
[F18 §2.9], [F20 §§2.5, 2.7.2–2.7.3, 2.8, 6.1], [F21 §§2.4,
2.6, 6.2, 6.4–6.5], [F07 §8.2] and [F19 §§10.2–10.3]. Each capture
starts with file bytes and a typed request. A paired WP-64 test reads
those bytes, exercises pure capture, and compares the same capture's
selectors and F07 projection with the indexed expectations.

| Cases, each with a `live-` and `pinned-` ID | Expected observation |
|---|---|
| `quote` | `span` skips the trivial boundaries, retains the doubled interior space after CRLF normalization and trimming, and yields a held quote and its digest, hint 3–3 and window (1, 2). |
| `range` | A long ASCII span yields hint 2–2, window (1, 1), two nonempty, equal-width, distinct, disjoint ordered endpoints matching the source boundaries at their observed widths, and the digest of each corresponding held endpoint in the actual F07 projection. Both modes yield the same endpoint bytes and digests for the same source and span. |
| `symbol` | Under lifted pure capture, the Rust request selects the named nested item, yields the normalized multiline header and its digest, the item scope and hint 3–7, and window (2, 2) around header lines 3–5. |
| `heading` | Under lifted pure capture, the Markdown request uses the heading's unnumbered name, yields the full numbered header and its digest, the item scope and hint 3–6, and window (2, 5) around header line 3. |
| `lines` | A wholly trivial span yields no quote or quote digest, hint 3–4 and window (2, 1). |
| `lines-before-only`, `lines-after-only` | The same selected lines keep only one eligible side. The respective windows are (2, 0) and (0, 1), and both yield `lines` without a quote or quote digest. |
| `no-window` | The same selected lines, with exclusively trivial neighbors, yield typed `anchor_spec`, exit 2, case `no-window`. |

`%% capture-profile lifted` names the component path exercised here.
F21 §1.4 and open point 1 and F20 §6.1 leave release-wide lifting to
explicit F21 pass-2 acceptance. While the interim rule holds,
`symbol` and `heading` authoring return `anchor_spec`, exit 2, case
`no-scanner` ([F19 §§10.2–10.3]). Acceptance of these component
fixtures supplies scoped lifted results. The release-wide pass-2
disposition has its own acceptance. `pinned` chooses the pure
component mode for the supplied bytes. The typed requests here are
fixture input, with CLI spelling outside their scope.

### Fixture grammar

The fenced payload is ASCII (a UTF-8 subset), without a BOM, using LF and one final
LF. Exact header lines are `r4c24-ordinary-anchor-capture-v1` and
`%% capture-profile lifted`. A single blank line precedes each case
and no blank line follows the last case. The order is `live-` then
`pinned-`, with the eight suffixes in table order per mode. Each case
contains these directives in order.

| Directive | Value |
|---|---|
| `%% case` | Unique case ID. |
| `%% path` | A single ASCII relative filename, including its extension. |
| `%% bytes` | One JSON string whose decoded ASCII bytes are the input file, including encoded CR/LF, tabs and final line terminator. |
| `%% request` | `<mode> span <first> <last>`, `<mode> symbol <name-path>` or `<mode> heading <name-path>`. Mode is `live` or `pinned`; both span indices are 1-based inclusive. |
| `%% success` | `<mode> <kind> <hint-first> <hint-last> <n-before> <n-after>`; the last two fields are the counts, in that order, to read from the actual window. |
| `%% quote`, `%% quote_h`, `%% end_quote`, `%% end_h` | Non-range success. Held text is one JSON string and a digest is 32 lowercase hex digits. A bare `-` means absent, distinct from an empty JSON string. |
| `%% endpoints`, `%% digests` | Range success. Exact values `ordered-disjoint-ascii-prefix-suffix` and `blake3-128-of-held-endpoints`. These replace the literal quote, end and digest fields. |
| `%% scope` | All successes. Scope uses the [F14 §5.6] spelling or `-` for absent. |
| `%% refused` | Replaces the complete success group. Literal `anchor_spec 2 no-window`, the code, exit and typed case. |
| `%% end` | Case terminator, with no value. |

Directive names, separators and numeric fields use single ASCII spaces.
Numbers are canonical decimal without leading zeroes, except for zero itself.
The JSON strings use printable ASCII and only the JSON escapes for backslash,
quote, tab, CR and LF. There are no trailing spaces on physical fixture lines.
Readers reject unknown directives and malformed, missing, repeated or extra
cases. Output mode comes from capture and is compared independently of request
mode.

### Range relations

From the fixture's input, obtain the normalized span `S` under F20 §§2.5
and 6.1. In both range cases it is the entire single ASCII line 2. Let
`a` and `z` be the bytes held by the captured start `quote.exact` and
`end.exact`, respectively. Require both texts to be available, nonempty
and distinct, with equal byte lengths and `len(a) + len(z) <= len(S)`.
Require `a = S[0..len(a)]` and `z = S[len(S)-len(z)..len(S)]`, each
occurring exactly once in the normalized source. From these same two
observed byte strings independently calculate the first sixteen bytes
of default unkeyed BLAKE3 output, and compare them separately with the
actual `quote_h` and `end_h` of the same capture's F07 selector
projection. The two modes must agree on both held endpoints and both
digest values for these inputs.

The exact `range` kind, hint, window, text availability, endpoint and
digest relations are invariant over the published F20 candidates.
F01 §2.5 admits the width-dependent endpoint bytes and literal digest
pins after the measured fill. The F17 test profile excludes R-14
resolver constants. WP-76 measures the range cut width, WP-81a
records the filled value, WP-20b pins the exact both-mode endpoints
and digests, and WP-95b performs the E3 re-run. WP-94's tagged
I-F9 predicate tests independently exercise selector validation in
both modes.

### Case corpus

<!-- r4c24-ordinary-anchor-capture-v1:begin -->

```text
r4c24-ordinary-anchor-capture-v1
%% capture-profile lifted

%% case live-quote
%% path harbor.txt
%% bytes "north shore\r\n {\r\n\t  quiet  harbor \t\r\n ]);\r\nsouth shore\r\nlanterns lit\r\n"
%% request live span 2 4
%% success live quote 3 3 1 2
%% quote "quiet  harbor"
%% quote_h 2b13861989d1a8dab072eb2e10277f71
%% end_quote -
%% end_h -
%% scope -
%% end

%% case live-range
%% path reach.txt
%% bytes "Range before\n^open range: ABCDEFGHIJKLMNOPQRSTUVWXYZ abcdefghijklmnopqrstuvwxyz 0123456789 first interior segment: a1b2c3d4e5f6g7h8i9j0 k1l2m3n4o5p6q7r8s9t0 second interior segment: x1y2z3 x4y5z6 left-to-right span with source words ZYXWVUTSRQPONMLKJIHGFEDCBA 9876543210 qwertyuiopasdfghjkl close range$\nRange after\n"
%% request live span 2 2
%% success live range 2 2 1 1
%% endpoints ordered-disjoint-ascii-prefix-suffix
%% digests blake3-128-of-held-endpoints
%% scope -
%% end

%% case live-symbol
%% path witness.rs
%% bytes "// synthetic prelude\nmod witness {\n    pub fn frost(\n        tag: u8,\n    ) -> u8 {\n        tag\n    }\n}\n// synthetic tail\n"
%% request live symbol witness/frost
%% success live symbol 3 7 2 2
%% quote "pub fn frost(\ntag: u8,\n) -> u8"
%% quote_h c2c643e9b8131f2d09dd5bd5aaa14f59
%% end_quote -
%% end_h -
%% scope rust:mod witness/fn frost
%% end

%% case live-heading
%% path notebook.md
%% bytes "# Notebook\nOpening note.\n## 2. Capture\nIndex the row.\n### Detail\nKeep the source.\n## 3. Other\nLater note.\n"
%% request live heading Notebook/Capture
%% success live heading 3 6 2 5
%% quote "## 2. Capture"
%% quote_h 79f3bce2fb6d82588461b0b5132527d1
%% end_quote -
%% end_h -
%% scope markdown:h1 Notebook/h2 Capture[2.]
%% end

%% case live-lines
%% path braces.txt
%% bytes "left context\nolder context\n \t\n()[];,{}\nright context\n"
%% request live span 3 4
%% success live lines 3 4 2 1
%% quote -
%% quote_h -
%% end_quote -
%% end_h -
%% scope -
%% end

%% case live-lines-before-only
%% path braces.txt
%% bytes "left context\nolder context\n \t\n()[];,{}\n]}\n"
%% request live span 3 4
%% success live lines 3 4 2 0
%% quote -
%% quote_h -
%% end_quote -
%% end_h -
%% scope -
%% end

%% case live-lines-after-only
%% path braces.txt
%% bytes "{[\n;\n \t\n()[];,{}\nright context\n"
%% request live span 3 4
%% success live lines 3 4 0 1
%% quote -
%% quote_h -
%% end_quote -
%% end_h -
%% scope -
%% end

%% case live-no-window
%% path braces.txt
%% bytes "{[\n;\n \t\n()[];,{}\n]}\n"
%% request live span 3 4
%% refused anchor_spec 2 no-window
%% end

%% case pinned-quote
%% path harbor.txt
%% bytes "north shore\r\n {\r\n\t  quiet  harbor \t\r\n ]);\r\nsouth shore\r\nlanterns lit\r\n"
%% request pinned span 2 4
%% success pinned quote 3 3 1 2
%% quote "quiet  harbor"
%% quote_h 2b13861989d1a8dab072eb2e10277f71
%% end_quote -
%% end_h -
%% scope -
%% end

%% case pinned-range
%% path reach.txt
%% bytes "Range before\n^open range: ABCDEFGHIJKLMNOPQRSTUVWXYZ abcdefghijklmnopqrstuvwxyz 0123456789 first interior segment: a1b2c3d4e5f6g7h8i9j0 k1l2m3n4o5p6q7r8s9t0 second interior segment: x1y2z3 x4y5z6 left-to-right span with source words ZYXWVUTSRQPONMLKJIHGFEDCBA 9876543210 qwertyuiopasdfghjkl close range$\nRange after\n"
%% request pinned span 2 2
%% success pinned range 2 2 1 1
%% endpoints ordered-disjoint-ascii-prefix-suffix
%% digests blake3-128-of-held-endpoints
%% scope -
%% end

%% case pinned-symbol
%% path witness.rs
%% bytes "// synthetic prelude\nmod witness {\n    pub fn frost(\n        tag: u8,\n    ) -> u8 {\n        tag\n    }\n}\n// synthetic tail\n"
%% request pinned symbol witness/frost
%% success pinned symbol 3 7 2 2
%% quote "pub fn frost(\ntag: u8,\n) -> u8"
%% quote_h c2c643e9b8131f2d09dd5bd5aaa14f59
%% end_quote -
%% end_h -
%% scope rust:mod witness/fn frost
%% end

%% case pinned-heading
%% path notebook.md
%% bytes "# Notebook\nOpening note.\n## 2. Capture\nIndex the row.\n### Detail\nKeep the source.\n## 3. Other\nLater note.\n"
%% request pinned heading Notebook/Capture
%% success pinned heading 3 6 2 5
%% quote "## 2. Capture"
%% quote_h 79f3bce2fb6d82588461b0b5132527d1
%% end_quote -
%% end_h -
%% scope markdown:h1 Notebook/h2 Capture[2.]
%% end

%% case pinned-lines
%% path braces.txt
%% bytes "left context\nolder context\n \t\n()[];,{}\nright context\n"
%% request pinned span 3 4
%% success pinned lines 3 4 2 1
%% quote -
%% quote_h -
%% end_quote -
%% end_h -
%% scope -
%% end

%% case pinned-lines-before-only
%% path braces.txt
%% bytes "left context\nolder context\n \t\n()[];,{}\n]}\n"
%% request pinned span 3 4
%% success pinned lines 3 4 2 0
%% quote -
%% quote_h -
%% end_quote -
%% end_h -
%% scope -
%% end

%% case pinned-lines-after-only
%% path braces.txt
%% bytes "{[\n;\n \t\n()[];,{}\nright context\n"
%% request pinned span 3 4
%% success pinned lines 3 4 0 1
%% quote -
%% quote_h -
%% end_quote -
%% end_h -
%% scope -
%% end

%% case pinned-no-window
%% path braces.txt
%% bytes "{[\n;\n \t\n()[];,{}\n]}\n"
%% request pinned span 3 4
%% refused anchor_spec 2 no-window
%% end
```

<!-- r4c24-ordinary-anchor-capture-v1:end -->

## Ordinary anchor window cap (R4C-25)

The [standalone fixture](cases/r4c25-ordinary-anchor-window-cap-v1.cases) covers
the ordinary live exact-quote window-cap step of R-12/I-F10 (F20 §6.2 and F18
§§4.3–4.4, 4.6). The input is one eligible, bound simulated project tree
with no Git and one present, readable regular file at `project:window.txt`.
Capture a `live`, `span`-watched `quote` anchor with held text and no end,
marker or scope. Replace the captured bytes in place under the same file ID
and read with resolver version 1, sufficient read budgets and no result
cached for the current bytes (Store API §§5.4, 6.5, 12.1 and 12.3). The file
cascade reaches `ok` under F20 §5.4. The current text has 4,100 bytes, below
`files.max-read-bytes = 128KiB`.

### Window-cap fixture grammar

The fixture is ASCII without a BOM, using LF and one final LF. Its first line
is `r4c25-ordinary-anchor-window-cap-v1`. One blank line precedes each case.
Each directive appears once, in the order below, with single ASCII spaces.
Numeric fields use positive canonical decimal.

| Directive | Value |
|---|---|
| `%% case` | One of the four case IDs in the table below. Each ID occurs exactly once. |
| `%% captured-lines` | Recipe for the captured file bytes. |
| `%% capture-span` | 1-based inclusive first and last capture line. |
| `%% stored-occurrence` | Expected stored 1-based exact-hit occurrence, or `-` for absence. |
| `%% current-lines` | Recipe for the current file bytes. |
| `%% max-line-hashes` | Exact numeric value of `files.max-line-hashes` for the case. |
| `%% expect` | Anchor state, link state, principal anchor detail token and code, and selected 1-based inclusive first and last line, in that order. Each `-` marks an absent field. |
| `%% end` | Case terminator with no value. |

A recipe is a space-separated list of `count*line` tokens. Expand each token
in order to `count` copies of the ASCII literal `pad` or `pin`, each followed
by byte `0A`. Each recipe admits at most 1,025 lines. Readers reject malformed
records and account for all four named rows exactly once.

### Pre-fill profile and derivation

The selector provenance and ties use the published F20 §6 pre-fill draft
profile. The quote limits are 4 non-trivial lines and 128 bytes. Initial
context is 32 bytes per side and widened context is 64 bytes per side. The
window uses 16 non-trivial lines per side. The context margin is 1/10 and
the window margin is 15/100. F20 §2.7.3 gives the independent decoder bound
of 16 tokens per side.

The 33-line capture has a single three-byte `pin` hit at line 17 and
requires no stored occurrence. The 50-line capture has hits at lines 17 and
34. Each matches 64 adjacent bytes of context and 16 adjacent non-trivial
`pad` lines on each side. The context and window scores tie at 1, so capture
of line 34 records occurrence 2. Both captures yield a non-empty window.

In the current text, the original hint lines 17 and 34 contain `pad` and
miss the `pin` span hash. The only exact hits are at lines 18 and 35. Both
match the stored context in full. At the cap, both evaluated windows match
the stored window in full, so the tie continues to occurrence. The same
reasoning covers the listed F20 §6 alternatives. The one-line, three-byte
quote fits all listed quote limits. The initial context candidates of 16
and 32 bytes and widened candidates of 48 and 64 bytes fit the matching
64 bytes on each side. The 8- and 16-line window candidates fit the 16
matching neighbors on each side. Equal scores give no unique best at any
listed margin.

`files.max-line-hashes` admits the tested values 1024 and 1025 (Config
§10.4). F20 §§2.4 and 6.2 cap the line-hash array only when the current line
count is strictly greater than the configured value. With 1,025 lines and
a cap of 1024, the required window is unavailable and ordinary live
resolution ends at `unverified` with reason `size` before occurrence.
With a cap of 1025, the evaluated tie lets occurrence 2 select line 35.
Without an occurrence the same tie returns `ambiguous`.

| Case | Cap | Stored occurrence | Anchor state | Link state | Principal anchor detail | Selected span |
|---|---:|---:|---|---|---|---|
| `over-cap-occurrence-present` | 1024 | 2 | `unverified` | `unverified` | `size` (58) | Absent |
| `over-cap-occurrence-absent` | 1024 | Absent | `unverified` | `unverified` | `size` (58) | Absent |
| `at-cap-occurrence-present` | 1025 | 2 | `moved` | `ok` | Absent | 35–35 |
| `at-cap-occurrence-absent` | 1025 | Absent | `ambiguous` | `stale-anchor` | `anchor-ambiguous` (64) | Absent |

The absent anchor detail in `at-cap-occurrence-present` leaves file-level
changed-content detail unconstrained.

Before carrying this evidence forward under the accepted measured profile,
revalidate legal capture, actual stored occurrence (including omission)
and non-empty window, hint miss, both exact hits, the context tie, the
evaluated window tie at the cap and all four typed outcomes. If any of
those checks fail, stop the carry-forward and return the evidence to R-FIX
for a new approved cut.

## R4C-25 finite pure assertions

[`cases/r4c25-pure-v1.cases`](cases/r4c25-pure-v1.cases) contains five synthetic cases for R-12/I-F10. Paired WP-92 evidence covers four finite typed observations and one grammar check. Source sizes, metadata, delivery plans and traces in the file are declarative recipes for a future read-boundary check.

### Fixture grammar

- ASCII without a BOM, LF only and one final LF. The header is `r4c25-pure-v1`. Exactly one blank line precedes each of the five `%% case` records in file order. Each directive occurs once with the order and arity given in the checked-in record. Each field boundary is one ASCII space. There is no padding, tab, comment, escape or trailing record. Reject unknown or duplicate cases or fields, noncanonical framing and trailing bytes. Bound the file to 4,096 bytes and each physical line to 128 bytes before parsing.
- All decimal fields are canonical unsigned decimal with up to six digits and no leading zero except `0`. Stat sizes, handle sizes, byte counts and expanded raw bodies are bounded by 131,073 bytes. Both configuration limits are fixed within these records, `131072 1024` in the order `files.max-read-bytes files.max-line-hashes`. Metadata times are seconds from the same clock, in `0..255`. A `*-meta` tuple supplies size and last-write time before pass 1 and size and last-write time after pass 2. A `stat-size` field declares a separate size input in the source recipe.
- `hex` takes up to ten bytes, each written as two uppercase hex digits. `repeat` takes one positive count and one hex byte. `lines` takes up to seven `count*token` components, each with a positive count at most 87, checked total at most 87. Expand `w` to 64 ASCII `w` bytes and `needle` to those six ASCII bytes, appending `0D 0A` to every line. The only `body-ref` is the backward reference from `two-unstable-attempts` to `stable-split-crlf-bom-final-sub`. The referencing row has its own metadata and plans. Check bounded counts, expanded lengths, stat agreement and plan length before allocating a body or creating a delivery schedule.
- `whole` declares one delivery of the body per pass. `split` declares the eight positive lengths in the records, each at most two, whose checked sum equals the body length. `byte` declares one byte per delivery in raw offset order. A `*-trace` or `trace` tuple declares attempts, passes per attempt, nonempty whole deliveries per pass and nonempty segmented deliveries per pass, bounded by `2 2 1 5684`. Its all-zero form declares no content attempt. The paired grammar checks interpret these fields as recipe data.
- `stats` lists CRLF, lone CR, NUL, printable and nonprintable counts in that order, each in `0..10`. `lines` used for an expectation lists total then non-trivial line counts, each in `0..10`. `capture-span` and a present selected span use 1-based inclusive endpoints in `1..87`. The only optional-field marker is `-`. `exact-hits` and `context-scores` each supply three values in hit-offset order. The context scores are the closed tuple `1 1 1`. File budget detail is decimal `53`. Kind, lookup, own-path, frontier, source, other-sources, window-outcome and expectation token forms are closed to the forms in the five records. The anchor expectation orders anchor state, link state, principal anchor detail token and code, and selected first and last line.

### Paired finite observations

| Case | Asserted observation |
| --- | --- |
| `stable-split-crlf-bom-final-sub` | Whole ten-byte input gives stats `2 0 0 5 0`, text classification, normalized bytes `EF BB BF 61 0A 62 0A 1A`, anchor text `61 0A 62 0A 1A`, and three total and three non-trivial lines. The split lengths are a checked recipe. |
| `two-unstable-attempts` | Grammar only. Check the ten-byte backward reference, both size and timestamp tuples, whole/split plans and declared trace `2 2 1 8`. `unavailable unstable` is the declared future source outcome. |
| `frontier-budget-propagation` | With the own path absent, an eligible Linux E3 lookup and no other deciding source, supply typed E3 `Unavailable(budget)` from the declared frontier. Assert the typed result `unverified`, principal detail `budget` (53), and absent candidate, target, rebind or proposal where represented. The completed/no-match control yields `missing` with applicable reasons `no-candidate` (37) and `nothing-written` (46). |
| `content-byte-limit-exceeded` | The resident 131,073-byte input at limit 131,072 yields typed `size` (58). A relaxed cap admits the same resident input and returns the exact full `78` byte sequence. The independent stat and all-zero trace are recipe fields. |
| `available-window-wins-no-occurrence` | Use selectors from canonical capture of the ordinary live span-watched quote at line 71. Resolve the whole current file with its original identity and without Git. Assert anchor `moved`, span 36–36, absent score and principal anchor detail, link `ok`, file detail `changed` (1) and exactly one outward row for the captured task/file with states `ok,moved,ok`. |

Capture uses 5,684 raw bytes across 87 lines and one exact quote at line 71, with a nonempty stored window and absent occurrence. Current uses 4,446 raw bytes across 70 lines, so its original hint misses. Exact hits 2, 36 and 69 tie at context score 1. Their before/after LCS lengths are `(1, WIN)`, `(WIN, WIN)` and `(WIN, 1)`. The middle score is 1 and the margin over the runner-up is 7/16 at `WIN=8` or 15/32 at `WIN=16`. Both clear 1/5. Carry-forward requires the owning revalidation of capture, stored selectors, context tie, caps and winner under the accepted WP-76/WP-81a profile. The existing [over-cap absent-occurrence case](#ordinary-anchor-window-cap-r4c-25) uses distinct bodies and observes `unverified`, `size` (58) and an absent span when 1,025 current lines exceed the cap of 1,024.

The remaining evidence covers actual segmented delivery and stable metadata, retry and source-side instability, independent admission before opening or reading content, production of the typed E3 exhaustion and separately identified generated totality. F20 §1.5 and F18 §§4.3–4.4 and 4.6 state the normative anchor reason mappings. The two content-boundary recipes supply no observation of those mappings. The full I-F10 join remains open.

## R4C-11 ordinary settle revision guard

`cases/if6-settle-revision.cases` provides two synthetic WP-21 expectations for
baseline ordinary EP-ST. In `if6-stale-a-keeps-b`, one resume lands one commit
directly after the intervening edit, rebinds B only, and preserves A's full
pre-resume state. In `if6-both-revisions-unchanged`, one resume lands one commit
with both original rebinds.

| Row | Fixture | Cases |
|---|---|---|
| R4C-11 · R-12/I-F6 · EP-ST | [`fixtures/r4/cases/if6-settle-revision.cases`](cases/if6-settle-revision.cases) | `if6-stale-a-keeps-b`, `if6-both-revisions-unchanged` |
