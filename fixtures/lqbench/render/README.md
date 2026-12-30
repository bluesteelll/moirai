# fixtures/lqbench/render - the WP-71a goldens of rung 1 and rung 2

Each case has one LF-ended golden. The harness at `crates/moirai-lqbench/tests/render_goldens.rs` loads serialized
cases from `cases.json` and constructs the R-16 Links and marker cases directly in typed tests. The inventory test
compares the full set of golden file stems against serialized case IDs and explicitly registered typed case IDs, with no
overlap.

The header part-limit test re-derives the parts of serialized cases from their goldens and checks them against F19 §4.2.
For `shape-links-r16-trash`, the typed test checks both raw outputs and replaces only the verified detail-40 text with
`<OS-DETAIL>` for comparison with the single shared golden.

The two marker cases supply a resolved file ID and principal detail 27 through the checked
`NormalizationCollisionMarker` type. The reference renderer emits a single bracketed marker fragment. The typed golden
tests append the fixture LF after rendering, so the LF is outside the 50-byte marker limit in F19 §4.6.

## Layout

| Path | Content |
|---|---|
| `cases.json` | `{ "<case-id>": { <input> }, ... }` - one object per serialized case, strict keys |
| `<case-id>.txt` | LF-ended output for a serialized or registered typed case, with the documented detail-40 substitution for `shape-links-r16-trash` |
| `README.md` | the layout, the case index and the chapter lines each case exercises |

## Case index

| Case id | Commit | What it exercises | Chapter lines |
|---|---|---|---|
| `header-base` | C1 | `branch: <ref> \| rev <seq> \| 1 row`; the singular `row` | `docs/spec/lq/envelope.md:58-63` |
| `header-composite` | C2 | two parts joined by a set operator, one part with a `<revspec> = ` prefix, no `<c8>` | `docs/spec/lq/envelope.md:84` |
| `header-across` | C2 | `across <ref> <c8>, <ref> <c8>` alone in its extras part | `docs/spec/lq/envelope.md:86`, `:99-104` |
| `header-diff` | C2 | `diff <range> (LCA rev <seq> <c8>)` alone in its extras part | `docs/spec/lq/envelope.md:87`, `:99-104` |
| `header-view-asof` | C2 | `as-of (USE <revspec>)` and the `recompute` extra alone in its part | `docs/spec/lq/envelope.md:85`, `:94`, `:99-104` |
| `header-extras` | C2 | the `schema` and `behind` extras in one extras part | `docs/spec/lq/envelope.md:95-96`, `:99-104` |
| `values-quoting` | C3 | a table holding every §5.2 type except `duration`, free-text quoting, the escapes and the 120-byte cut | `docs/spec/lq/envelope.md:198-215`, `:299-303` |
| `shape-node` | C4 | node lines of several kinds, kind keys, flags, a tombstone row with a replacement | `docs/spec/lq/envelope.md:217-231` |
| `shape-node-extras` | C4 | `name=value` before the flags, absent values omitted | `docs/spec/lq/envelope.md:240-241` |
| `echo-placement` | C5 | several echo lines, one repeated, printed once each in first-appearance order | `docs/spec/lq/envelope.md:123-128` |
| `footer-diagnostics` | C6 | W06 and N09 from the facts, a foreign warning that fires twice and carries a count and a foreign notice that fires twice and carries none, a `CFG` diagnostic, the footer order | `docs/spec/lq/envelope.md:329-330`; `docs/spec/lq/errors.md:203-210`, `:491`, `:504` |
| `shape-tree` | C7 | node lines indented two spaces per depth | `docs/spec/lq/envelope.md:260` |
| `shape-detail` | C8 | a node line, then `  <name>: <value>` field lines in the chapter's order: code 1, code 3, code 4, each group in ascending `decl` | `docs/spec/lq/envelope.md:248-255` |
| `shape-detail-body` | C9 | the fenced body with its `<id>`, byte count, actor and rev, and the closing fence | `docs/spec/lq/envelope.md:303-309` |
| `shape-detail-dropped` | C9 | `[body dropped: <reason>]` in place of the fence | `docs/spec/lq/envelope.md:310-311` |
| `footer-dropped-bodies` | C10 | `dropped: bodies (add --full)` after the warnings and notices | `docs/spec/lq/envelope.md:329-330`, `:332-333` |
| `detail-missing-ids` | C11 | the resolved rows and the N01, N06 and N12 notices of a detail result | `docs/spec/lq/envelope.md:257-258`; `docs/spec/lq/errors.md:496`, `:501`, `:507` |
| `r16-marker-qualified-at-limit` | R-16 | the qualified `ambiguous` marker for file `#99` fits at 50 bytes | F18 §4.7 rule 3, F19 §4.6 |
| `r16-marker-bare-above-limit` | R-16 | the qualified candidate for file `#100` needs 51 bytes, so the bare marker uses 25 bytes | F18 §4.7 rule 3, F19 §4.6 |

## The input of a case

The four parts mirror the layout of a text result. The loader refuses an unknown key and a missing or mistyped
required field, so every key below is required unless it says otherwise.

| Part | Keys |
|---|---|
| `header` | `branch` (string), `rev` (`{"kind":"seq","seq":<n>}` or `{"kind":"composite","parts":[...],"ops":[...]}`), `rows` (<n>), and the optional `view` (`{"kind":"as-of","revspec":"<revspec>"}`, `{"kind":"staged"}` or `{"kind":"live"}`), `descriptor` (`{"kind":"across","pairs":[{"ref":"<ref>","c8":"<c8>"}]}` or `{"kind":"diff","range":"<range>","lca":{"seq":<n>,"c8":"<c8>"}}`), `recompute` (`{"kind":"reverse-applied"\|"replayed","nodes":<n>,"ops":<n>}`), `schema` (<n>) and `behind` (<n>) |
| `reads` | the echo lines as strings without the `reads: ` prefix, in query order |
| `body` | `shape` (`node`, `node-with-extras`, `table`, `tree` or `detail`), `columns` (the `AS` names) and `rows` (each `{"node":{...}}`, `{"cells":[<value>]}` or `{"detail":{"node":{...},"fields":[<field>]}}`) |
| `footer` | `live_page` (bool), `duplicate_rows` (<n>), `diagnostics` (each `code`, `class` (`W`, `N` or `CFG`), `message`, `detail` and the optional `count`) and the optional `bodies_dropped` (bool; absent or `null` means `false`, a mistyped value is refused) |

A value is a tagged object: `{"type":"node","node":<n>,"deleted":<bool>}`,
`{"type":"edge","src":..,"kind":..,"dst":..,"flagged":<bool>}`,
`{"type":"at_edge","src":..,"anchor_id":..,"anchor_kind":..}`, `{"type":"int","int":<n>}` (or `counter`),
`{"type":"f64","f64":"<decimal text>"}`, `{"type":"bool","bool":<bool>}`, `{"type":"absent"}`,
`{"type":"enum","enum":"<name>"}`, `{"type":"priority","priority":<n>}`, `{"type":"revision","revision":<n>}`,
`{"type":"commit","commit":"<c8>"}`, `{"type":"timestamp","timestamp":"<YYYY-MM-DDTHH:MMZ>"}`,
`{"type":"text","text":"<text>","free":<bool>}` (or `sym`, `path`), `{"type":"list","list":[<value>]}` (or `set`)
and `{"type":"map","map":[{"key":"<k>","value":<value>}]}`. An `f64` is written as its decimal text and parsed
with `str::parse::<f64>()`; a non-finite one is refused. A node row carries `id`, `kind`, `status`, `title`,
`depth`, `keys` (`[{"name":..,"value":..}]`), `extras` (`[{"name":..,"value":<value>}]`), `flags` and the
optional `tombstone`, `priority`, `severity`, `f_kind`, `round`, `local_id`, `criticality` and
`authority`.

A detail row (`"shape": "detail"`) carries `node` (a node row, as above) and `fields`, each field
`{"name":"<name>","code":<n>,"decl":<n>,"value":<value>}`: `code` is the field's [F08 §8.4.2] storage code and
`decl` its declaration order, the two facts §5.6's order is computed from. A field whose code is 2 (flags), 5 (the
title) or 6 (the body) is refused, because §5.6 says they never print as a detail line; a code outside 1-6 is
refused as unknown; `uid` is refused because the chapter prints it only with `--uid`, which this rung does not
model, and `authority` because §5.6 says it never prints as a detail line (§5.3 item 5 prints it on the node line).
`owner_quote` is accepted in the one form §5.16's last sentence fixes: a free text of storage code 4, which prints
as a detail field line, always quoted, in the field-block group at its `decl`; any other storage code and any value
that is not a free text - an absent value included - is refused. The renderer prints the groups in the order code 1,
code 3, code 4, each group in ascending `decl`, ties by field name in ascending byte order; the input's own order is
not the printed order.

A detail row's optional `body` carries `{"id":"<id>","actor":"<actor>","rev":<n>,"text":"<bytes>","dropped":null}`
or `"text": null` with `"dropped": "secret"`, `"private"` or `"other"`: `id`, `actor` and `rev` in both
states, and exactly one of `text` and `dropped`. A body carrying both or neither is refused, as is an unknown
reason, a text that does not end with LF and a text over 65,536 bytes (`BODY_LIMIT`,
`docs/spec/format/08-data-model.md:477`). The renderer prints the opening fence, the body bytes and the closing
fence, growing the closing fence by one `-` on each side while a body line equals it, or the one line
`[body dropped: <reason>]` in place of the fence.

A footer that states `bodies_dropped: true` prints `dropped: bodies (add --full)` after the whole diagnostics
block. A case that prints a fenced body together with a positive `bodies_dropped` is refused: §5.16 fences a
body only with `--full`, and §6.2's line states that a projected body was replaced by its length.

## Authoring rules

- A golden is authored from the chapter text, never copied from an example of [50 §2.9] or from the chapters' own
  example lines; its values are fresh, synthetic data.
- No golden pins a candidate of `HOLE(LQ-display-spelling)`, and no golden contains `NaN` or `Infinity`.
- A header part stays within its F19 §4.2 limit: base <= 60 B (80 B for a staging view), files <= 80 B, extras
  <= 60 B for all the extras of the line together, continuation <= 30 B.
- `header-base` states the page's row count (`rows: 1`) as a fact of the input and carries an empty body: rung 1
  renders no body row in this case, and each case that exercises a shape has a golden of its own.
- The `CFG` diagnostic of `footer-diagnostics` names `CFG01` and carries the text `docs/spec/config.md` freezes for
  that code (`config: <file> is malformed (<reason>); its <scope> keys use their defaults`) with fresh substitutions,
  and no `detail` line, so the golden shows the single `CFG01: config: ...` line and no continuation line: no chapter gives `CFG01` a continuation text. The seven-space continuation of a `CFG`
  diagnostic is exercised by `footer::tests::a_configuration_diagnostic_prints_its_prefix_and_seven_space_continuations`.

Rung 2 adds:

- The renderer authors the text of no code but W06 and N09 (R-232 item 8); N01, N06 and N12 are foreign
  diagnostics whose text the input supplies.
- Every case states each detail field's [F08 §8.4.2] storage code and its `decl`, and no case or test carries two
  fields of one group with equal `decl` (R-332 items 2 and 3).
- No case's `fields` holds a field whose storage code is 2, 5 or 6, and none holds `uid`, `authority` or
  `owner_quote`.
- No case and no test carries a `priority`, list, set or map field line: §5.2 names its node-line spellings for
  node lines and node-line keys, and a detail field line is neither. The field lines of `shape-detail` use an
  enum, a timestamp, an int and a free-text value.
- Every body of a case and of a test is under 1000 bytes, so no golden or test pins whether the fence's `<n>` is
  grouped; and no case's body holds a line equal to the closing fence, so the growth is exercised by a unit test
  alone.
- No case combines the `dropped:` line with a `CFG` diagnostic.
- A case's body `id` is its row's `#N`.
