//! E3 ([PLAN §7]; [PLAN §3.2] WP-21, WP-91): the model's encoder reproduces every case of `fixtures/canonical/`.
//! The harness reads the case format of `fixtures/canonical/INDEX.md` §2–§4, builds model states from the state
//! notation (§3), projects them with [`canonical_state`] and compares the item-10 bytes, `changeset_digest`, the
//! commit-id input C and `commit_id` byte for byte; the merge-family cases also run the model's typed merge
//! ([`crate::merge`]) on their `base-state`, `p-state` and `theirs-state` (E5).

use super::*;
use crate::schema::{Elem, EnumItem, Shape, Ty};
use crate::state::{EdgeKey, Tomb};
use std::path::PathBuf;

/// One case: its id, line directives (repeatable, in order) and blocks.
#[derive(Debug, Default)]
pub struct Case {
    /// The id.
    pub id: String,
    /// Line directives.
    pub lines: BTreeMap<String, Vec<String>>,
    /// Block directives, every line of the block as written.
    pub blocks: BTreeMap<String, Vec<String>>,
}

impl Case {
    /// A line directive's single value.
    pub fn line(&self, name: &str) -> Option<&str> {
        self.lines
            .get(name)
            .and_then(|v| v.first())
            .map(String::as_str)
    }

    /// A block's lines (empty when absent).
    pub fn block(&self, name: &str) -> &[String] {
        self.blocks.get(name).map_or(&[], Vec::as_slice)
    }
}

/// The directory of the canonical fixtures.
pub fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/canonical/cases")
}

/// Parses a `.cases` file ([INDEX] §2.1).
pub fn parse_cases(text: &str) -> Vec<Case> {
    let mut out = Vec::new();
    let mut cur: Option<Case> = None;
    let mut block: Option<String> = None;
    for line in text.split('\n') {
        if let Some(id) = line.strip_prefix("%% case ") {
            cur = Some(Case {
                id: id.trim().to_string(),
                ..Case::default()
            });
            block = None;
            continue;
        }
        let Some(c) = cur.as_mut() else { continue };
        if line == "%% end" {
            out.push(cur.take().expect("a case"));
            block = None;
            continue;
        }
        if let Some(rest) = line.strip_prefix("%% ") {
            match rest.split_once(' ') {
                Some((name, value)) => {
                    c.lines
                        .entry(name.to_string())
                        .or_default()
                        .push(value.to_string());
                    block = None;
                }
                None => {
                    c.blocks.entry(rest.to_string()).or_default();
                    block = Some(rest.to_string());
                }
            }
            continue;
        }
        if let Some(b) = &block {
            c.blocks
                .get_mut(b)
                .expect("the open block")
                .push(line.to_string());
        }
    }
    out
}

/// Every case of one file.
pub fn cases(file: &str) -> Vec<Case> {
    let p = dir().join(file);
    let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
    parse_cases(&text)
}

fn unhex(s: &str) -> Vec<u8> {
    let s: String = s.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(s.len().is_multiple_of(2), "odd hex {s}");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap_or_else(|_| panic!("bad hex {s}")))
        .collect()
}

/// A hex block ([INDEX] §2.3) as byte groups, one per comment line that starts a group, with the comment.
pub fn hex_groups(lines: &[String]) -> Vec<(String, Vec<u8>)> {
    let mut out: Vec<(String, Vec<u8>)> = Vec::new();
    for l in lines {
        let (data, comment) = match l.split_once(';') {
            Some((d, c)) => (d, Some(c.trim())),
            None => (l.as_str(), None),
        };
        if let Some(c) = comment
            && data.trim().is_empty()
        {
            out.push((c.to_string(), Vec::new()));
            continue;
        }
        if out.is_empty() {
            out.push((String::new(), Vec::new()));
        }
        let bytes = match data.split_once(" * ") {
            Some((h, n)) => unhex(h).repeat(n.trim().parse().expect("a count")),
            None => unhex(data),
        };
        out.last_mut().expect("a group").1.extend_from_slice(&bytes);
    }
    out
}

/// A hex block's bytes.
pub fn hex_bytes(lines: &[String]) -> Vec<u8> {
    hex_groups(lines).into_iter().flat_map(|g| g.1).collect()
}

/// Decodes a JSON string token (with its quotes).
pub fn json(tok: &str) -> String {
    let s = tok
        .strip_prefix('"')
        .and_then(|t| t.strip_suffix('"'))
        .unwrap_or_else(|| panic!("not a JSON string: {tok}"));
    let mut out = String::new();
    let mut it = s.chars().peekable();
    let hex4 = |it: &mut std::iter::Peekable<std::str::Chars<'_>>| -> u32 {
        let h: String = (0..4)
            .map(|_| it.next().expect("four hex digits"))
            .collect();
        u32::from_str_radix(&h, 16).expect("hex")
    };
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next().expect("an escape") {
            '"' => out.push('"'),
            '\\' => out.push('\\'),
            '/' => out.push('/'),
            'b' => out.push('\u{8}'),
            'f' => out.push('\u{c}'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'u' => {
                let hi = hex4(&mut it);
                let cp = if (0xD800..0xDC00).contains(&hi) {
                    assert_eq!(it.next(), Some('\\'));
                    assert_eq!(it.next(), Some('u'));
                    let lo = hex4(&mut it);
                    0x10000 + ((hi - 0xD800) << 10) + (lo - 0xDC00)
                } else {
                    hi
                };
                out.push(char::from_u32(cp).expect("a scalar value"));
            }
            e => panic!("unknown escape \\{e}"),
        }
    }
    out
}

/// Splits a line into its indentation and tokens ([INDEX] §3.1): a token holding a JSON string runs to its closing
/// quote.
pub fn tokens(line: &str) -> (usize, Vec<String>) {
    let indent = line.len() - line.trim_start_matches(' ').len();
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut in_str = false;
    let mut esc = false;
    for c in line[indent..].chars() {
        if in_str {
            cur.push(c);
            if esc {
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                in_str = false;
            }
            continue;
        }
        match c {
            ' ' => {
                if !cur.is_empty() {
                    out.push(std::mem::take(&mut cur));
                }
            }
            '"' => {
                in_str = true;
                cur.push(c);
            }
            _ => cur.push(c),
        }
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    (indent, out)
}

fn uid_hex(s: &str) -> Uid {
    let b = unhex(s);
    Uid(b
        .try_into()
        .unwrap_or_else(|_| panic!("a 16-byte uid: {s}")))
}

fn id32(s: &str) -> [u8; 32] {
    unhex(s).try_into().expect("a 32-byte id")
}

fn b16(s: &str) -> [u8; 16] {
    unhex(s).try_into().expect("16 bytes")
}

fn algo(s: &str) -> Algo {
    match s {
        "sha1" => Algo::Sha1,
        "sha256" => Algo::Sha256,
        o => panic!("unknown algorithm {o}"),
    }
}

fn oid_of(a: &str, h: &str) -> Oid {
    Oid {
        algo: algo(a),
        digest: unhex(h),
    }
}

fn colon_oid(s: &str) -> Option<Oid> {
    if s == "-" {
        return None;
    }
    let (a, h) = s.split_once(':').expect("algo:hex");
    Some(oid_of(a, h))
}

fn be_u64(s: &str) -> u64 {
    u64::from_str_radix(s, 16).expect("16 hex digits")
}

/// The uid ↔ `#N` table of one case: every uid a state names gets one `#N`.
#[derive(Default)]
pub struct Ids {
    nid: BTreeMap<Uid, Nid>,
    /// `#N` → uid.
    pub uid: BTreeMap<Nid, Uid>,
}

impl Ids {
    /// The `#N` of a uid, allocated on first sight.
    pub fn nid(&mut self, u: Uid) -> Nid {
        if let Some(n) = self.nid.get(&u) {
            return *n;
        }
        let n = Nid(self.nid.len() as u32 + 1);
        self.nid.insert(u, n);
        self.uid.insert(n, u);
        n
    }

    /// The uid of a `#N`.
    pub fn uid_of(&self, n: Nid) -> Uid {
        self.uid[&n]
    }
}

/// Parses one value from a token stream ([INDEX] §3.3): `None` for `absent`.
fn value(t: &mut std::slice::Iter<'_, String>, ids: &mut Ids) -> Option<Value> {
    let word = t.next().expect("a value").as_str();
    let mut next = || t.next().expect("a value token").clone();
    Some(match word {
        "absent" => return None,
        "bool" => Value::Bool(next() == "true"),
        "int" => Value::Int(next().parse().expect("an int")),
        "f64" => f64_value(f64::from_bits(be_u64(&next()))),
        "enum" => Value::Enum(next()),
        "text" => Value::Text(json(&next())),
        "ref" => Value::Ref(ids.nid(uid_hex(&next()))),
        "commit" => Value::Commit(id32(&next())),
        "path" => {
            let root = next();
            Value::Path(PathVal {
                root,
                text: json(&next()),
            })
        }
        "oid" => {
            let a = next();
            Value::Oid(oid_of(&a, &next()))
        }
        "pathmove" => pathmove(&mut next),
        "set" => {
            let elem = next();
            let n: usize = next().parse().expect("a count");
            let mut items = Vec::new();
            for _ in 0..n {
                items.push(match elem.as_str() {
                    "int" => Value::Int(next().parse().expect("an int")),
                    "enum" => Value::Enum(next()),
                    "text" => Value::Text(json(&next())),
                    "ref" => Value::Ref(ids.nid(uid_hex(&next()))),
                    "commit" => Value::Commit(id32(&next())),
                    "path" => {
                        let root = next();
                        Value::Path(PathVal {
                            root,
                            text: json(&next()),
                        })
                    }
                    "oid" => {
                        let a = next();
                        Value::Oid(oid_of(&a, &next()))
                    }
                    "pathmove" => pathmove(&mut next),
                    o => panic!("unknown set element {o}"),
                });
            }
            return Value::set(items);
        }
        o => panic!("unknown value word {o}"),
    })
}

fn pathmove(next: &mut dyn FnMut() -> String) -> Value {
    let hlc = be_u64(&next());
    let class = match next().as_str() {
        "explicit" => MoveClass::Explicit,
        "confirmed" => MoveClass::Confirmed,
        "committed" => MoveClass::Committed,
        "observed" => MoveClass::Observed,
        o => panic!("unknown pathmove class {o}"),
    };
    let fr = next();
    let from = PathVal {
        root: fr,
        text: json(&next()),
    };
    let tr = next();
    let to = PathVal {
        root: tr,
        text: json(&next()),
    };
    Value::PathMove(Box::new(PathMove {
        hlc,
        class,
        from,
        to,
        git: colon_oid(&next()),
    }))
}

/// base64url ([F14 §2.6]: [RFC 4648] §5 without padding, the unused low bits zero).
fn b64url(s: &str) -> Vec<u8> {
    assert!(s.len() % 4 != 1, "a base64url length of 1 mod 4: {s}");
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => panic!("not base64url: {s}"),
        };
        acc = (acc << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    assert_eq!(acc, 0, "non-zero unused bits: {s}");
    out
}

/// The BLAKE3-128 digest of an anchor text as a fixture writes it: a JSON string, or `%` and the base64url of its bytes
/// when they are not UTF-8 (`fixtures/moi/INDEX.md` §3; [F14 §5.7]).
fn atext_h(v: &str) -> [u8; 16] {
    match v.strip_prefix('%') {
        Some(b) => b3_128(&b64url(b)),
        None => b3_128(json(v).as_bytes()),
    }
}

/// An anchor from its `key=value` attributes ([INDEX] §3.4): texts enter as their BLAKE3-128 digests.
pub fn anchor(attrs: &[String]) -> Anchor {
    let mut a = Anchor::default();
    for t in attrs {
        let (k, v) = t
            .split_once('=')
            .unwrap_or_else(|| panic!("an attribute: {t}"));
        match k {
            "kind" => a.kind = v.into(),
            "mode" => a.mode = v.into(),
            "watch" => a.watch = v.into(),
            "resolver" => a.resolver = v.parse().expect("a version"),
            "captured" => a.captured = b16(v),
            "pred" => a.pred = Some(b16(v)),
            "scope" => a.scope = unhex(v),
            "quote" => a.quote_h = Some(atext_h(v)),
            "prefix" => a.prefix_h = Some(atext_h(v)),
            "suffix" => a.suffix_h = Some(atext_h(v)),
            "end" => a.end_h = Some(atext_h(v)),
            "quote_h" => a.quote_h = Some(b16(v)),
            "prefix_h" => a.prefix_h = Some(b16(v)),
            "suffix_h" => a.suffix_h = Some(b16(v)),
            "end_h" => a.end_h = Some(b16(v)),
            "occurrence" => a.occurrence = Some(v.parse().expect("an occurrence")),
            "hint" => {
                let (f, l) = v.split_once('-').expect("first-last");
                a.hint = Some((f.parse().expect("a line"), l.parse().expect("a line")));
            }
            "window" => a.window = unhex(v),
            "span_hash" => a.span_hash = Some(be_u64(v)),
            "blob" => a.blob = colon_oid(v),
            "git" => a.git = colon_oid(v),
            "marker" => a.marker = json(v),
            o => panic!("unknown anchor attribute {o}"),
        }
    }
    a
}

/// Edge properties from `[pin <hex64>] [flagged] [anchor <attrs>]`.
fn edge_props(t: &[String]) -> EdgeProps {
    let mut p = EdgeProps::default();
    let mut i = 0;
    while i < t.len() {
        match t[i].as_str() {
            "pin" => {
                p.pinned = Some(id32(&t[i + 1]));
                i += 2;
            }
            "flagged" => {
                p.flagged = true;
                i += 1;
            }
            "anchor" => {
                p.anchor = Some(Box::new(anchor(&t[i + 1..])));
                i = t.len();
            }
            o => panic!("unknown edge property {o}"),
        }
    }
    p
}

/// A `&'static str` for a schema name the model's schema rows hold statically.
fn stat(s: &str) -> &'static str {
    const NAMES: &[&str] = &[
        "none",
        "scalar",
        "owner",
        "authority",
        "status",
        "counter",
        "set",
        "text",
        "section-text",
        "hierarchy",
        "identity",
        "observation",
        "alias-set",
        "glob-set",
        "pathmove-set",
        "derived",
        "column",
        "bitmap",
        "priority",
        "revision-integer",
        "timestamp",
        "delete-wins",
        "resurrect",
        "restrict",
        "restrict-cascade-reparent",
        "restrict-reassign",
        "restrict-repoint",
        "drop",
        "drop-notify",
        "drop-src-suspect",
        "tombstone",
        "tombstone-src-suspect",
        "drop-rollups",
        "repoint-or-flag",
        "drop-reopen",
        "retain-warn",
        "retain",
        "recompute",
        "retain-anchors",
    ];
    NAMES
        .iter()
        .find(|n| **n == s)
        .copied()
        .unwrap_or_else(|| panic!("no static name {s}"))
}

fn ty_of(t: &str, elem: &str) -> Ty {
    match t {
        "bool" => Ty::Bool,
        "int" => Ty::Int,
        "counter" => Ty::Counter,
        "f64" => Ty::F64,
        "enum" => Ty::Enum,
        "text" => Ty::Text,
        "sym" => Ty::Sym,
        "ref" => Ty::Ref,
        "commitref" => Ty::Commit,
        "path" => Ty::Path,
        "oid" => Ty::Oid,
        "pathmove" => Ty::PathMove,
        "body" => Ty::Body,
        "set" => Ty::Set(match elem {
            "sym" => Elem::Sym,
            "path" => Elem::Path,
            "pathmove" => Elem::PathMove,
            "int" => Elem::Int,
            o => panic!("unknown set element type {o}"),
        }),
        o => panic!("unknown type {o}"),
    }
}

fn storage(s: &str) -> Storage {
    match s {
        "header" => Storage::Header,
        "flag" => Storage::Flag,
        "cold" => Storage::Cold,
        "field" => Storage::Field,
        "title" => Storage::Title,
        "body" => Storage::Body,
        o => panic!("unknown storage {o}"),
    }
}

fn kinds(s: &str) -> Ends {
    if s == "any" {
        Ends::Any
    } else {
        Ends::Kinds(s.split(',').map(str::to_string).collect())
    }
}

fn names(s: &str) -> Vec<String> {
    if s == "-" {
        Vec::new()
    } else {
        s.split(',').map(str::to_string).collect()
    }
}

/// A schema line ([INDEX] §3.6) as a model item.
pub fn schema_item(t: &[String], ids: &mut Ids) -> Item {
    let attr = |k: &str| -> String {
        t.iter()
            .find_map(|x| x.strip_prefix(&format!("{k}=")).map(str::to_string))
            .unwrap_or_else(|| panic!("no attribute {k} in {t:?}"))
    };
    let flag = |k: &str| attr(k) == "true";
    match t[1].as_str() {
        "field" => {
            let default = t.iter().position(|x| x == "default").map(|i| {
                let mut it = t[i + 1..].iter();
                value(&mut it, ids).expect("a default is never absent")
            });
            let range = t.iter().find_map(|x| x.strip_prefix("range=")).map(|r| {
                let (a, b) = r.split_once("..").expect("min..max");
                (a.parse().expect("min"), b.parse().expect("max"))
            });
            Item::Field(FieldItem {
                kind: (t[2] != "*").then(|| t[2].clone()),
                name: t[3].clone(),
                ty: ty_of(&attr("type"), &attr("elem")),
                class: stat(&attr("class")),
                storage: storage(&attr("storage")),
                decl: attr("decl").parse().expect("decl"),
                optional: flag("optional"),
                default,
                range,
                one_line: flag("one_line"),
                ascii: flag("ascii"),
                shape: Shape::Plain,
                index: stat(&attr("index")),
                coerce: stat(&attr("coerce")),
                retired: flag("retired"),
            })
        }
        "query" => Item::Query(QueryItem {
            name: t[2].clone(),
            lq_version: attr("lq").parse().expect("lq"),
            params: json(&attr("params")),
            shape: json(&attr("shape")),
            budget: json(&attr("budget")),
            text: json(&attr("text")),
        }),
        "kind" => Item::Kind(KindItem {
            name: t[2].clone(),
            id: 64,
            uid: match attr("uid_derivation").as_str() {
                "random" => UidDerivation::Random,
                "file-key" => UidDerivation::FileKey,
                o => panic!("unknown uid derivation {o}"),
            },
            root_variant: attr("root_variant") == "root-key",
            existence_policy: stat(&attr("existence_policy")),
            title_derived: flag("title_derived"),
            immutable_fields: flag("immutable_fields"),
            has_done: flag("has_done"),
            done_derived: flag("done_derived"),
            retired: flag("retired"),
        }),
        "enum" => Item::Enum(EnumItem {
            kind: (t[2] != "*").then(|| t[2].clone()),
            field: t[3].clone(),
            name: t[4].clone(),
            rank: attr("sort_rank").parse().expect("rank"),
            side: flag("side"),
            done: flag("done"),
            covers: names(&attr("covers")),
            retired: flag("retired"),
        }),
        "edge" => Item::Edge(EdgeItem {
            name: t[2].clone(),
            id: 64,
            class: match attr("eclass").as_str() {
                "structural" => EdgeClass::Structural,
                _ => EdgeClass::Historical,
            },
            on_dst: stat(&attr("on_dst")),
            on_src: stat(&attr("on_src")),
            acyclic: match attr("acyclic").as_str() {
                "none" => Acyclic::None,
                "forest" => Acyclic::Forest,
                "precedence" => Acyclic::Precedence,
                "dag" => Acyclic::Dag,
                "by-construction" => Acyclic::ByConstruction,
                o => panic!("unknown acyclic {o}"),
            },
            card: match attr("card").as_str() {
                "many" => Card::Many,
                "max-1-per-src" => Card::Max1PerSrc,
                "max-1-active-per-dst" => Card::Max1ActivePerDst,
                "chain-1" => Card::Chain1,
                "typical-1" => Card::Typical1,
                "anchors-min-1" => Card::AnchorsMin1,
                o => panic!("unknown card {o}"),
            },
            max_depth: attr("max_depth").parse().expect("depth"),
            props: match attr("props").as_str() {
                "none" => Props::None,
                "pinned" => Props::Pinned,
                "flagged" => Props::Flagged,
                "anchor" => Props::Anchor,
                o => panic!("unknown props {o}"),
            },
            symmetric: flag("symmetric"),
            same_kind: flag("same_kind"),
            lq_name: attr("lq_name"),
            src: kinds(&attr("src_kinds")),
            dst: kinds(&attr("dst_kinds")),
            reverse: names(&attr("reverse_names")),
            reading: json(&attr("reading")),
            retired: flag("retired"),
        }),
        o => panic!("unknown schema item {o}"),
    }
}

/// The aspect a conflict key names, and the tokens after it ([INDEX] §3.5).
fn conflict_key<'a>(t: &'a [String], ids: &mut Ids) -> (Aspect, &'a [String]) {
    match t[0].as_str() {
        "existence" => (Aspect::Existence, &t[1..]),
        "status" => (Aspect::Status, &t[1..]),
        "hierarchy" => (Aspect::Hierarchy, &t[1..]),
        "observation" => (Aspect::Observation, &t[1..]),
        "body" => (Aspect::Body, &t[1..]),
        "field" => (Aspect::Field(t[1].clone()), &t[2..]),
        "counter" => (Aspect::Counter(t[1].clone()), &t[2..]),
        "edge" => {
            let dst = ids.nid(uid_hex(&t[2]));
            let disc = (t.len() > 4 && t[3].len() == 32).then(|| uid_hex(&t[3]));
            let rest = if disc.is_some() { &t[4..] } else { &t[3..] };
            (
                Aspect::Edge(EdgeKey {
                    kind: t[1].clone(),
                    dst,
                    disc,
                }),
                rest,
            )
        }
        o => panic!("unknown conflict key {o}"),
    }
}

/// One side of a conflict value ([INDEX] §3.5): its key value and, for a `live` existence side, its node image.
fn side(
    a: &Aspect,
    t: &[String],
    image: &[Vec<String>],
    ids: &mut Ids,
    schema: &Schema,
) -> (Option<KVal>, Option<Image>) {
    if t.first().map(String::as_str) == Some("absent") {
        return (None, None);
    }
    let v = match a {
        Aspect::Existence => match t[0].as_str() {
            "live" => {
                let kind = t[1].clone();
                let mut n = Node::new(Uid([1; 16]), &kind, schema, Default::default());
                for l in image {
                    key_line(&mut n, l, ids, schema);
                }
                return (Some(KVal::Live(kind)), Some(node_image(schema, &n)));
            }
            "deleted" => KVal::Deleted {
                kind: t[1].clone(),
                reason: Some(json(&t[2])),
                replaced_by: (t[3] != "-").then(|| ids.nid(uid_hex(&t[3]))),
            },
            o => panic!("unknown existence side {o}"),
        },
        Aspect::Status => KVal::Status {
            status: t[0].clone(),
            resolution: t[1].clone(),
        },
        Aspect::Hierarchy => KVal::Hierarchy {
            parent: (t[0] != "-").then(|| ids.nid(uid_hex(&t[0]))),
            order: (t[1] != "-").then(|| json(&t[1])),
        },
        Aspect::Field(_) | Aspect::Counter(_) => {
            let mut it = t.iter();
            return (value(&mut it, ids).map(KVal::Value), None);
        }
        Aspect::Observation => {
            let mut vs = Vec::new();
            for part in t.split(|x| x == "|") {
                let mut it = part.iter();
                vs.push(value(&mut it, ids));
            }
            assert_eq!(vs.len(), 6, "six observation values");
            KVal::Observation(vs)
        }
        // A body side is a JSON text, or `hash <32 hex>`: a body known only by its hash ([INDEX] §3.5).
        Aspect::Body => KVal::Body(if t[0] == "hash" {
            Body::Hash(b16(&t[1]))
        } else {
            Body::Text(json(&t[0]))
        }),
        Aspect::Edge(_) => {
            assert_eq!(t[0], "present");
            KVal::Edge(edge_props(&t[1..]))
        }
    };
    (Some(v), None)
}

/// A key line of a node (or of a node image): status, parent, field, counter, body, body-hash, edge, at.
fn key_line(n: &mut Node, t: &[String], ids: &mut Ids, schema: &Schema) {
    match t[0].as_str() {
        "status" => {
            n.status = t[1].clone();
            n.resolution = t[2].clone();
        }
        "parent" => {
            n.parent = (t[1] != "-").then(|| ids.nid(uid_hex(&t[1])));
            n.order = (t[2] != "-").then(|| json(&t[2]));
        }
        "field" => {
            let mut it = t[2..].iter();
            let v = value(&mut it, ids);
            n.set_field(schema, &t[1], v);
        }
        "counter" => {
            let c: i64 = t[2].parse().expect("a total");
            if c != 0 {
                n.fields.insert(t[1].clone(), Value::Counter(c));
            }
        }
        "body" => {
            let b = json(&t[1]);
            n.body = (!b.is_empty()).then_some(Body::Text(b));
        }
        // A body known only by its hash: its key value is the stored hash, never recomputed ([F07 §6.3]).
        "body-hash" => n.body = Some(Body::Hash(b16(&t[1]))),
        "edge" => {
            let dst = ids.nid(uid_hex(&t[2]));
            n.out.insert(
                EdgeKey {
                    kind: t[1].clone(),
                    dst,
                    disc: None,
                },
                edge_props(&t[3..]),
            );
        }
        "at" => {
            let dst = ids.nid(uid_hex(&t[1]));
            n.out.insert(
                EdgeKey {
                    kind: "at".into(),
                    dst,
                    disc: Some(uid_hex(&t[2])),
                },
                EdgeProps {
                    anchor: Some(Box::new(anchor(&t[3..]))),
                    ..EdgeProps::default()
                },
            );
        }
        o => panic!("unknown key line {o}"),
    }
}

/// A state block ([INDEX] §3) as a model state: nodes by `#N` with the case's uid table, schema items first.
pub fn state(lines: &[String], ids: &mut Ids) -> State {
    let toks: Vec<(usize, Vec<String>)> = lines
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| tokens(l))
        .collect();
    let mut st = State::default();
    let mut i = 0;
    while i < toks.len() {
        let (ind, t) = &toks[i];
        i += 1;
        if *ind != 0 || t[0] != "schema" {
            continue;
        }
        // A conflicted named query (`fixtures/moi/INDEX.md` §3): `schema query <name> conflict <class>`, then its
        // sides, each `<side> absent` or the item's attributes.
        if t.len() >= 5 && t[1] == "query" && t[3] == "conflict" {
            let mut c = Conflict {
                class: t[4].clone(),
                base: None,
                ours: None,
                theirs: None,
                prov: None,
                images: [None, None, None],
            };
            while i < toks.len() && toks[i].0 >= 2 {
                let s = &toks[i].1;
                i += 1;
                let v = (s[1] != "absent").then(|| {
                    let mut line = vec!["schema".to_string(), "query".to_string(), t[2].clone()];
                    line.extend(s[1..].iter().cloned());
                    KVal::Item(schema_item(&line, ids))
                });
                match s[0].as_str() {
                    "base" => c.base = v,
                    "ours" => c.ours = v,
                    "theirs" => c.theirs = v,
                    o => panic!("unknown side {o}"),
                }
            }
            let key = ItemKey::Query(t[2].clone());
            if let Some(KVal::Item(it)) = crate::merge::flat(&KState::Conflict(Box::new(c.clone())))
            {
                st.schema.items.insert(key.clone(), it);
            }
            st.schema_conflicts.insert(key, c);
            continue;
        }
        let it = schema_item(t, ids);
        st.schema.items.insert(it.key(), it);
    }
    let mut i = 0;
    while i < toks.len() {
        let (ind, t) = &toks[i];
        i += 1;
        if *ind != 0 || t[0] != "node" {
            continue;
        }
        let u = uid_hex(&t[1]);
        let n = ids.nid(u);
        let mut node = Node::new(u, &t[2], &st.schema, Default::default());
        if t.get(3).map(String::as_str) == Some("deleted") {
            node.tomb = Some(Tomb {
                reason: Some(json(&t[4])),
                replaced_by: (t[5] != "-").then(|| ids.nid(uid_hex(&t[5]))),
            });
        }
        while i < toks.len() && toks[i].0 >= 2 {
            let t = &toks[i].1;
            i += 1;
            if t[0] != "conflict" {
                match t[0].as_str() {
                    _ if node.live() => key_line(&mut node, t, ids, &st.schema),
                    // A tombstone's title is kept as written ([F07 §6.4]), whatever the kind's default.
                    "field" if t[1] == "title" => {
                        let mut it = t[2..].iter();
                        if let Some(v) = value(&mut it, ids) {
                            node.fields.insert(t[1].clone(), v);
                        }
                    }
                    // Its retained out-edges: flagged and historical edges, and `at` edges with their anchors.
                    "edge" | "at" => key_line(&mut node, t, ids, &st.schema),
                    o => panic!(
                        "a tombstone has no {o} key ([F07 §6.4]): {} {t:?}",
                        crate::value::hex(&u.0)
                    ),
                }
                continue;
            }
            let (a, rest) = conflict_key(&t[1..], ids);
            let class = rest[0].clone();
            let prov = rest
                .iter()
                .position(|x| x == "prov")
                .map(|p| match rest[p + 1].as_str() {
                    "ours" => Side::Ours,
                    _ => Side::Theirs,
                });
            let mut c = Conflict {
                class,
                base: None,
                ours: None,
                theirs: None,
                prov,
                images: [None, None, None],
            };
            while i < toks.len() && toks[i].0 == 4 {
                let s = toks[i].1.clone();
                i += 1;
                let mut image = Vec::new();
                while i < toks.len() && toks[i].0 >= 6 {
                    image.push(toks[i].1.clone());
                    i += 1;
                }
                let (v, img) = side(&a, &s[1..], &image, ids, &st.schema);
                let k = match s[0].as_str() {
                    "base" => 0,
                    "ours" => 1,
                    "theirs" => 2,
                    o => panic!("unknown side {o}"),
                };
                match k {
                    0 => c.base = v,
                    1 => c.ours = v,
                    _ => c.theirs = v,
                }
                c.images[k] = img;
            }
            node.conflicts.insert(a, c);
        }
        st.nodes.insert(n, node);
    }
    st
}

/// The `commit` block ([INDEX] §4.2) as a header.
pub fn header(lines: &[String]) -> Header {
    let mut h = Header {
        kind: String::new(),
        parents: Vec::new(),
        hlc: 0,
        actor: String::new(),
        role: String::new(),
        session: String::new(),
        git: None,
        message: String::new(),
        schema_version: 0,
        origin: None,
        foreign: None,
    };
    let (mut head, mut base, mut branch, mut worktree) = (None, None, String::new(), String::new());
    for l in lines.iter().filter(|l| !l.trim().is_empty()) {
        let (_, t) = tokens(l);
        match t[0].as_str() {
            "kind" => h.kind = t[1].clone(),
            "parent" => h.parents.push(id32(&t[1])),
            "hlc" => h.hlc = be_u64(&t[1]),
            "actor" => h.actor = json(&t[1]),
            "role" => h.role = json(&t[1]),
            "session" => h.session = json(&t[1]),
            "git-head" => head = (t[1] != "-").then(|| oid_of(&t[1], &t[2])),
            "git-base" => base = (t[1] != "-").then(|| oid_of(&t[1], &t[2])),
            "git-branch" => branch = json(&t[1]),
            "git-worktree" => worktree = json(&t[1]),
            "message" => h.message = json(&t[1]),
            "schema-version" => h.schema_version = t[1].parse().expect("n"),
            "origin" => h.origin = (t[1] != "-").then(|| id32(&t[1])),
            "foreign" => h.foreign = (t[1] != "-").then(|| oid_of(&t[1], &t[2])),
            o => panic!("unknown commit line {o}"),
        }
    }
    if head.is_some() || base.is_some() || !branch.is_empty() || !worktree.is_empty() {
        let a = head
            .as_ref()
            .or(base.as_ref())
            .map_or(Algo::Sha1, |o| o.algo);
        h.git = Some(Git {
            algo: a,
            head: head.map(|o| o.digest),
            branch,
            worktree,
            base: base.map(|o| o.digest),
        });
    }
    h
}

/// The `git-commit` block ([INDEX] §4.3).
pub fn git_commit(lines: &[String]) -> GitCommit {
    let mut g = GitCommit {
        parents: Vec::new(),
        committer_secs: 0,
        author_email: Vec::new(),
        message: Vec::new(),
        schema_version: 0,
        oid: oid_of("sha1", ""),
    };
    let mut fmt = "sha1".to_string();
    let mut oid = String::new();
    for l in lines.iter().filter(|l| !l.trim().is_empty()) {
        let (_, t) = tokens(l);
        match t[0].as_str() {
            "object-format" => fmt = t[1].clone(),
            "oid" => oid = t[1].clone(),
            "parent" => g.parents.push((id32(&t[1]), be_u64(&t[3]))),
            "committer-time" => g.committer_secs = t[1].parse().expect("T"),
            "author-email-hex" => g.author_email = unhex(&t[1]),
            "message-hex" => g.message = unhex(t.get(1).map_or("", String::as_str)),
            "marker-schema-version" => g.schema_version = t[1].parse().expect("n"),
            o => panic!("unknown git-commit line {o}"),
        }
    }
    g.oid = oid_of(&fmt, &oid);
    g
}

/// The item-10 input of a case: `lp(domain) ‖ entries ‖ u64(n)`.
fn digest_input(es: &[Vec<u8>]) -> Vec<u8> {
    let mut v = Vec::new();
    lp(&mut v, b"klotho-changeset-v1");
    for e in es {
        v.extend_from_slice(e);
    }
    v.extend_from_slice(&(es.len() as u64).to_le_bytes());
    v
}

/// The canonical states P and Q of a commit case.
pub fn states(c: &Case) -> (Cs, Cs, Ids) {
    let mut ids = Ids::default();
    let p = state(c.block("p-state"), &mut ids);
    let q = state(c.block("q-state"), &mut ids);
    let (cp, cq) = {
        let uid = |n: Nid| ids.uid_of(n);
        (canonical_state(&p, &uid), canonical_state(&q, &uid))
    };
    (cp, cq, ids)
}

type CommitComputation = (Vec<Vec<u8>>, [u8; 32], Vec<u8>, [u8; 32]);

fn legacy_commit_computation(h: &Header, p: &Cs, q: &Cs) -> CommitComputation {
    let es = entries(p, q);
    let digest = digest_of(&es);
    let input = commit_input(h, &digest);
    let id = commit_id(h, &digest);
    (es, digest, input, id)
}

fn check_commit_goldens(
    c: &Case,
    computed: &CommitComputation,
    native: bool,
    observation: Option<(&mut Vec<(String, usize)>, usize)>,
) -> Vec<u8> {
    let (es, digest, input, id) = computed;
    let want = hex_groups(c.block("digest-input"));
    // want[0] is the domain; want[1..n+1] the entries; the last group the count.
    let want_entries: Vec<&(String, Vec<u8>)> =
        want.iter().filter(|g| g.0.starts_with("entry ")).collect();
    for (i, w) in want_entries.iter().enumerate() {
        let got = es.get(i).map(|e| crate::value::hex(e)).unwrap_or_default();
        assert_eq!(got, crate::value::hex(&w.1), "{}: {} differs", c.id, w.0);
    }
    assert_eq!(es.len(), want_entries.len(), "{}: the entry count", c.id);
    let digest_bytes = digest_input(es);
    assert_eq!(
        digest_bytes,
        hex_bytes(c.block("digest-input")),
        "{}: digest-input",
        c.id
    );
    assert_eq!(
        crate::value::hex(digest),
        c.line("changeset-digest").expect("a digest"),
        "{}: changeset-digest",
        c.id
    );
    assert_eq!(
        es.len().to_string(),
        c.line("entry-count").expect("a count"),
        "{}",
        c.id
    );
    let want_c = hex_bytes(c.block("c"));
    assert_eq!(
        crate::value::hex(input),
        crate::value::hex(&want_c),
        "{}: the commit input C",
        c.id
    );
    let id = crate::value::hex(id);
    assert_eq!(
        id,
        c.line("commit-id").expect("an id"),
        "{}: commit-id",
        c.id
    );
    if native {
        assert_eq!(
            id,
            c.line("trailer-commit").expect("a native trailer id"),
            "{}: a native commit verifies",
            c.id
        );
    }
    if let Some((observations, before)) = observation {
        observations.push((c.id.clone(), I38P_ENDPOINT_CALLS.get() - before));
    }
    want_c
}

/// Checks one commit case (INDEX §5.1 items 1, 2, 4): the entries, the digest, C and the id; the derived items of a
/// `git-commit` block; N of a `message-input-hex`. Returns the case's `c` bytes.
pub fn check_commit_case(c: &Case) -> Vec<u8> {
    let (p, q, _) = states(c);
    let h = header(c.block("commit"));
    let computed = legacy_commit_computation(&h, &p, &q);
    let want_c = check_commit_goldens(c, &computed, false, None);
    check_commit_header(c, &h);
    want_c
}

fn check_commit_header(c: &Case, h: &Header) {
    if !c.block("git-commit").is_empty() {
        let g = git_commit(c.block("git-commit"));
        let derived = if h.kind == "checkpoint" {
            checkpoint_header(&g)
        } else {
            foreign_header(&g)
        }
        .unwrap_or_else(|| panic!("{}: the git commit derives no header", c.id));
        assert_eq!(
            &derived, h,
            "{}: the items derived from the git commit",
            c.id
        );
    }
    if !c.block("message-input-hex").is_empty() {
        let m = normalise_message_bytes(&hex_bytes(c.block("message-input-hex")))
            .unwrap_or_else(|e| panic!("{}: N refused the message: {e:?}", c.id));
        assert_eq!(m, h.message, "{}: N of the input message", c.id);
    }
}

const COMMIT_FILES: [&str; 5] = [
    "commits.cases",
    "tombstones.cases",
    "anchors.cases",
    "foreign.cases",
    "checkpoint.cases",
];

/// E3: every commit case of `fixtures/canonical/` reproduces its item 10, `changeset_digest`, C and `commit_id`, and
/// the pairs that share an id by design give identical bytes (INDEX §5.1 item 5).
#[test]
fn every_commit_case_reproduces_its_id() {
    let mut by_id: BTreeMap<String, Vec<(String, Vec<u8>)>> = BTreeMap::new();
    let mut n = 0;
    let mut files: Vec<&str> = COMMIT_FILES.to_vec();
    files.push("normalisation.cases");
    for f in files {
        for c in cases(f).iter().filter(|c| c.blocks.contains_key("c")) {
            let bytes = check_commit_case(c);
            by_id
                .entry(c.line("commit-id").unwrap().to_string())
                .or_default()
                .push((c.id.clone(), bytes));
            n += 1;
        }
    }
    assert_eq!(n, 27, "INDEX §5 lists 27 commit cases");
    let pairs: Vec<_> = by_id.values().filter(|v| v.len() > 1).collect();
    assert_eq!(pairs.len(), 3, "three pairs share an id by design");
    for p in pairs {
        assert!(p.windows(2).all(|w| w[0].1 == w[1].1), "{p:?}");
    }
}

/// E3: the live Store lands both NC-9 commits and retains the history behind their independent canonical fixtures.
#[test]
fn nc9_create_then_revert_matches_the_store_history() {
    use crate::api::{Cmd, Ctx, Data, Outcome, Store};
    use crate::clock::{EnvClock, EnvSlots};
    use crate::dag::RefKind;
    use crate::lease::{AnchorKind, LeaseKind};
    use crate::registry::{Proc, Source};
    use crate::state::{Alloc, Key};
    use crate::suite::{orch, task};

    let fixtures = cases("tombstones.cases");
    let create = fixtures
        .iter()
        .find(|c| c.id == "nc9-create")
        .expect("no case nc9-create");
    let revert = fixtures
        .iter()
        .find(|c| c.id == "nc9-revert")
        .expect("no case nc9-revert");

    let run_ok = |store: &mut Store, n, cmd: &Cmd, ctx: &Ctx| {
        let reply = store.run(cmd, ctx);
        assert_eq!(
            reply.outcome,
            Outcome::Ok,
            "NC-9 command {n}: {:?}",
            reply.error
        );
        assert_eq!(store.n, n, "NC-9 command ordinal");
        reply
    };
    let mut store = Store::new();
    let default_ctx = Ctx::default();
    run_ok(
        &mut store,
        1,
        &Cmd::EnvSlots(EnvSlots {
            hold: vec!["claude:s1".into()],
            ..Default::default()
        }),
        &default_ctx,
    );
    let init = run_ok(
        &mut store,
        2,
        &Cmd::Init {
            seed: 42,
            params: vec![
                "store.log-extent-bytes=64KiB".into(),
                "store.hist-frame-commits=4".into(),
                "store.hist-frame-bytes=4KiB".into(),
                "store.commit.inline-max-bytes=4KiB".into(),
            ],
            default_branch: None,
            tree: None,
        },
        &default_ctx,
    );
    assert_eq!(
        (init.branch.as_deref(), init.rev, init.commit),
        (Some("main"), Some(0), None)
    );
    let Data::Init(store_id, fixed, tunable) = init.data else {
        panic!("NC-9 Init profile: expected Init data, got {:?}", init.data);
    };
    let expected_fixed = BTreeMap::from([
        ("store.log-extent-bytes".into(), 65_536),
        ("store.hist-frame-commits".into(), 4),
        ("store.hist-frame-bytes".into(), 4096),
    ]);
    let expected_fixed_text = BTreeMap::from([
        ("store.log-extent-bytes".into(), "64KiB".into()),
        ("store.hist-frame-commits".into(), "4".into()),
        ("store.hist-frame-bytes".into(), "4KiB".into()),
    ]);
    let expected_tunable =
        BTreeMap::from([("store.commit.inline-max-bytes".into(), "4KiB".into())]);
    assert_eq!(
        fixed, expected_fixed,
        "NC-9 Init profile: reply fixed values"
    );
    assert_eq!(
        tunable, expected_tunable,
        "NC-9 Init profile: reply tunables"
    );
    let expected_store_id = "0b05f9421eff53d4c5107e633bd2fd1f";
    assert_eq!(store_id, b16(expected_store_id), "NC-9 Init Store ID");
    let inited = store.inited.as_ref().expect("NC-9 retained Init");
    assert_eq!(
        inited.store_id,
        b16(expected_store_id),
        "NC-9 Init Store ID: retained"
    );
    assert_eq!(
        store.conf.store_id, expected_store_id,
        "NC-9 Init Store ID: config"
    );
    assert_eq!(inited.seed, 42);
    assert_eq!(inited.default_branch, "main");
    assert_eq!(
        inited.init, expected_fixed,
        "NC-9 Init profile: retained fixed values"
    );
    assert_eq!(
        inited.config, expected_tunable,
        "NC-9 Init profile: retained tunables"
    );
    assert_eq!(
        store.conf.init, expected_fixed_text,
        "NC-9 Init profile: fixed text"
    );
    assert_eq!(
        store.conf.store, expected_tunable,
        "NC-9 Init profile: tunable text"
    );
    assert!(
        store.conf.user.is_empty(),
        "NC-9 Init profile: user overrides"
    );

    // Resolve the small-stream model defaults directly, without consuming another command ordinal.
    for (key, text) in [
        ("lock.writer-wait-ms", "2000"),
        ("lock.flush-wait-ms", "2000"),
        ("lq.model-profile.default.claude", "claude-opus-5-5"),
        ("lq.model-profile.claude-opus-5-5", "gated"),
        ("query.safelist.model.gated", "off"),
        ("store.hist-codec", "zstd"),
    ] {
        let effective = store
            .conf
            .effective(key, Proc::Cli)
            .unwrap_or_else(|| panic!("NC-9 Init profile: missing {key}"));
        assert_eq!(
            effective,
            (text.into(), Source::Default),
            "NC-9 Init profile: {key}"
        );
    }

    let main = store.dag.live("main").expect("NC-9 initial main");
    assert_eq!((main.id, main.kind, main.tip), (0, RefKind::Work, None));
    let landed_empty = store.dag.state_at(main.tip, &store.alloc);
    assert_eq!(*landed_empty, State::default());
    assert!(store.dag.commits.is_empty());
    assert_eq!(store.next_id, 1);

    run_ok(
        &mut store,
        3,
        &Cmd::Claim {
            ids: vec![],
            next: false,
            scope: None,
            role: Some("orchestrator".into()),
            agent: None,
            ttl: None,
            start: false,
            run: None,
            session: true,
        },
        &Ctx {
            agent: Some("orch".into()),
            no_dedupe: true,
            env: BTreeMap::from([
                ("CLAUDECODE".into(), "1".into()),
                ("CLAUDE_CODE_SESSION_ID".into(), "s1".into()),
            ]),
            ..Default::default()
        },
    );
    assert_eq!(store.leases.len(), 1);
    let lease = &store.leases[&1];
    assert_eq!(lease.id, 1);
    assert_eq!(lease.holder, "orch");
    assert_eq!(lease.kind, LeaseKind::Role);
    assert_eq!(lease.role, "orchestrator");
    assert!(lease.session_role);
    assert_eq!(lease.anchor, AnchorKind::Session);
    assert_eq!(lease.session.as_deref(), Some("claude:s1"));
    assert!(store.dag.commits.is_empty());
    assert_eq!(
        store.hlc.seq, lease.claimed_hlc,
        "NC-9 Claim Lease is the final semantic record"
    );

    let advance = Cmd::EnvClock(EnvClock {
        advance_ms: Some(1000),
        ..Default::default()
    });
    let write_ctx = Ctx {
        no_dedupe: true,
        ..orch()
    };
    let nid = Nid(1);
    let title = "NC-9 synthetic task";
    let title_value = Value::Text(title.into());

    run_ok(&mut store, 4, &advance, &default_ctx);
    let c1 = run_ok(
        &mut store,
        5,
        &Cmd::Tx {
            stmts: vec![task("nc9", title)],
            message: "Create NC-9 synthetic task".into(),
        },
        &write_ctx,
    )
    .commit
    .expect("NC-9 Create commit");
    let main = store.dag.live("main").expect("NC-9 Create main");
    assert_eq!(main.tip, Some(c1));
    let create_commit = &store.dag.commits[&c1];
    assert_eq!(
        (
            c1,
            create_commit.seq,
            create_commit.ref_id,
            create_commit.ref_seq
        ),
        (1, 1, 0, 1)
    );
    assert_eq!(create_commit.kind, "ordinary");
    assert!(create_commit.parents.is_empty());
    assert_eq!(create_commit.origin, None);
    assert_eq!(create_commit.idem, None);
    assert_eq!(create_commit.schema_version, 1);
    assert_eq!(create_commit.hlc, 0x01a0_c450_6fe8_0000);
    let source = format!("c{}", crate::value::hex(&create_commit.id));
    let landed_create = store.dag.state_at(Some(c1), &store.alloc);
    assert_eq!(landed_create.nodes.len(), 1);
    let live = landed_create.live(nid).expect("NC-9 C1 live root");
    let (create_p, create_q, ids) = states(create);
    assert_eq!(ids.uid.len(), 1);
    assert_eq!(live.uid, ids.uid_of(nid));
    assert_eq!(live.kind, "task");
    assert_eq!(live.fields.get("title"), Some(&title_value));
    assert_eq!(
        (live.status.as_str(), live.resolution.as_str()),
        ("open", "none")
    );
    assert_eq!((live.parent, live.order.as_deref()), (None, None));
    assert!(live.out.is_empty());
    assert!(live.body.is_none());

    run_ok(&mut store, 6, &advance, &default_ctx);
    let reply = run_ok(
        &mut store,
        7,
        &Cmd::Revert {
            commit: source.clone(),
            onto: Some("main".into()),
            mainline: None,
            message: "Revert NC-9 synthetic task".into(),
        },
        &write_ctx,
    );
    let Data::Merge(merge) = reply.data else {
        panic!("NC-9 Revert: expected Merge data, got {:?}", reply.data);
    };
    assert_eq!(merge.outcome, "landed");
    assert_eq!(merge.src, source);
    assert_eq!(merge.into, "main");
    assert_eq!(merge.origin, Some(c1));
    assert!(merge.conflicts.is_empty());
    assert!(merge.violations.is_empty());
    assert!(merge.staging_ref.is_none());
    let c2 = reply.commit.expect("NC-9 Revert commit");
    let main = store.dag.live("main").expect("NC-9 Revert main");
    assert_eq!(main.tip, Some(c2));
    assert!(store.dag.live_refs().map(|r| r.name.as_str()).eq(["main"]));
    assert!(store.dag.commits.keys().copied().eq([c1, c2]));
    let create_commit = &store.dag.commits[&c1];
    let revert_commit = &store.dag.commits[&c2];
    assert_eq!(
        (
            c2,
            revert_commit.seq,
            revert_commit.ref_id,
            revert_commit.ref_seq
        ),
        (2, 2, 0, 2)
    );
    assert_eq!(revert_commit.kind, "revert");
    assert_eq!(revert_commit.parents, [c1]);
    assert_eq!(revert_commit.origin, Some(c1), "NC-9 C2 stored origin");
    assert_eq!(revert_commit.idem, None);
    assert_eq!(revert_commit.hlc, 0x01a0_c450_73d0_0000);
    let landed_revert = store.dag.state_at(Some(c2), &store.alloc);
    assert_eq!(landed_revert.nodes.len(), 1);
    let deleted = &landed_revert.nodes[&nid];
    let tomb = deleted.tomb.as_ref().expect("NC-9 C2 retained tombstone");
    assert_eq!(
        tomb.reason.as_deref(),
        Some(""),
        "NC-9 C2 retained tombstone reason"
    );
    assert_eq!(tomb.replaced_by, None);
    assert_eq!(deleted.uid, live.uid);
    assert_eq!(deleted.kind, "task");
    assert_eq!(deleted.fields.get("title"), Some(&title_value));

    // Fold the persisted model changesets without using the landed candidates in the DAG cache.
    let empty = store.dag.state_from_scratch(None, &store.alloc);
    let created = store.dag.state_from_scratch(Some(c1), &store.alloc);
    let reverted = store.dag.state_from_scratch(Some(c2), &store.alloc);
    assert_eq!(empty, *landed_empty);
    assert_eq!(
        created, *landed_create,
        "NC-9 C1 retained state differs from landed state"
    );
    assert_eq!(
        reverted, *landed_revert,
        "NC-9 C2 retained state differs from landed state"
    );
    let folded = &reverted.nodes[&nid];
    let folded_tomb = folded.tomb.as_ref().expect("NC-9 C2 folded tombstone");
    assert_eq!(folded_tomb.reason.as_deref(), Some(""));
    assert_eq!(folded_tomb.replaced_by, None);
    assert_eq!(folded.uid, live.uid);
    assert_eq!(folded.fields.get("title"), Some(&title_value));

    // A forward fold does not inspect the before values.
    let existence = Key::Node(nid, Aspect::Existence);
    let live_task = KState::Plain(Some(KVal::Live("task".into())));
    let deleted_task = KState::Plain(Some(KVal::Deleted {
        kind: "task".into(),
        reason: Some(String::new()),
        replaced_by: None,
    }));
    assert_eq!(
        create_commit.changeset,
        BTreeMap::from([
            (existence.clone(), (KState::ABSENT, live_task.clone())),
            (
                Key::Node(nid, Aspect::Field("title".into())),
                (
                    KState::ABSENT,
                    KState::Plain(Some(KVal::Value(title_value)))
                )
            ),
        ]),
        "NC-9 C1 stored net changeset"
    );
    assert_eq!(
        revert_commit.changeset,
        BTreeMap::from([(existence, (live_task, deleted_task))]),
        "NC-9 C2 stored net changeset"
    );

    let uid = |n| store.alloc.uid(n);
    let p0 = canonical_state(&empty, &uid);
    let p1 = canonical_state(&created, &uid);
    let p2 = canonical_state(&reverted, &uid);
    let (revert_p, revert_q, _) = states(revert);
    let pinned_c1 = id32(create.line("commit-id").expect("NC-9 C1 canonical ID pin"));
    let c2_header = store.dag.header(revert_commit);
    assert_eq!(c2_header.parents, [pinned_c1], "NC-9 C2 canonical parent");
    assert_eq!(
        c2_header.origin,
        Some(pinned_c1),
        "NC-9 C2 canonical origin"
    );
    for (case, commit, stored_header, p, q, want_p, want_q) in [
        (
            create,
            create_commit,
            store.dag.header(create_commit),
            &p0,
            &p1,
            create_p,
            create_q,
        ),
        (
            revert,
            revert_commit,
            c2_header,
            &p1,
            &p2,
            revert_p,
            revert_q,
        ),
    ] {
        assert_eq!(p, &want_p, "{}: Store canonical P", case.id);
        assert_eq!(q, &want_q, "{}: Store canonical Q", case.id);
        assert_eq!(
            stored_header,
            header(case.block("commit")),
            "{}: Store header",
            case.id
        );
        let es = entries(p, q);
        let digest = digest_of(&es);
        let input = commit_input(&stored_header, &digest);
        let id = b3_256(&input);
        assert_eq!(
            digest, commit.digest,
            "{}: stored changeset_digest",
            case.id
        );
        assert_eq!(id, commit.id, "{}: stored commit_id", case.id);
        check_commit_goldens(case, &(es, commit.digest, input, commit.id), false, None);
    }
}

/// The message cases of `normalisation.cases`: N and N_imp ([F07 §5]).
#[test]
fn every_message_case_normalises() {
    let mut n = 0;
    for c in cases("normalisation.cases") {
        let Some(f) = c.line("function") else {
            continue;
        };
        n += 1;
        let input = hex_bytes(c.block("input-hex"));
        match f {
            "N" => match (normalise_message_bytes(&input), c.line("refused")) {
                // The fixture names [F07 §15]'s three proposed cases; [F19 §10.3] has one case, `message`, whose
                // [F19 §10.2] text tells them apart (spec sync 2b S2B-F-16).
                (Err(e), Some(case)) => {
                    assert_eq!(e.get_str("case"), Some("message"), "{}", c.id);
                    let text = match case {
                        "message-utf8" => crate::canon::MESSAGE_UTF8,
                        "message-length" => crate::canon::MESSAGE_LENGTH,
                        "message-trailer" => crate::canon::MESSAGE_TRAILER,
                        other => panic!("{}: refused {other} is not a message case", c.id),
                    };
                    assert_eq!(e.detail, text, "{}", c.id);
                }
                (Ok(out), None) => {
                    assert_eq!(out.as_bytes(), hex_bytes(c.block("output-hex")), "{}", c.id);
                }
                (got, want) => panic!("{}: got {got:?}, want refusal {want:?}", c.id),
            },
            "N_imp" => {
                let out = normalise_imported(&input);
                assert_eq!(out.as_bytes(), hex_bytes(c.block("output-hex")), "{}", c.id);
            }
            o => panic!("unknown function {o}"),
        }
        if let Some(l) = c.line("output-length") {
            assert_eq!(
                hex_bytes(c.block("output-hex")).len().to_string(),
                l,
                "{}",
                c.id
            );
        }
    }
    assert_eq!(n, 25);
}

/// The unit encodings of `values.cases` ([INDEX] §4.4).
#[test]
fn every_value_case_encodes() {
    let mut n = 0;
    for c in cases("values.cases") {
        n += 1;
        let mut ids = Ids::default();
        let lines: Vec<(usize, Vec<String>)> = c
            .block("input")
            .iter()
            .filter(|l| !l.trim().is_empty())
            .map(|l| tokens(l))
            .collect();
        let t = &lines[0].1;
        let schema = Schema::default();
        let got: Vec<u8> = match c.line("encoding").expect("an encoding") {
            "cv" => {
                let mut it = t.iter();
                let v = value(&mut it, &mut ids);
                let uid = |n: Nid| ids.uid_of(n);
                cv(v.as_ref(), &uid)
            }
            "delta" => {
                let d: i128 = t[0].trim_start_matches('+').parse().expect("a delta");
                let mut b = vec![u8::from(d < 0)];
                b.extend_from_slice(&(d.unsigned_abs() as u64).to_le_bytes());
                b
            }
            "body" if t[0] == "hash" => {
                let mut b = vec![1u8];
                b.extend_from_slice(&b16(&t[1]));
                b
            }
            "selector" => selector_block(&anchor(&t[1..])),
            "schema-item" => {
                let it = schema_item(t, &mut ids);
                let uid = |n: Nid| ids.uid_of(n);
                item_value(&it, &uid)
            }
            "cstate" => {
                let (a, rest) = conflict_key(&t[1..], &mut ids);
                let prov = rest.iter().position(|x| x == "prov").map(|p| {
                    if rest[p + 1] == "ours" {
                        Side::Ours
                    } else {
                        Side::Theirs
                    }
                });
                let mut cf = Conflict {
                    class: rest[0].clone(),
                    base: None,
                    ours: None,
                    theirs: None,
                    prov,
                    images: [None, None, None],
                };
                let mut i = 1;
                while i < lines.len() {
                    let s = lines[i].1.clone();
                    i += 1;
                    let mut image = Vec::new();
                    while i < lines.len() && lines[i].0 > lines[1].0 {
                        image.push(lines[i].1.clone());
                        i += 1;
                    }
                    let (v, img) = side(&a, &s[1..], &image, &mut ids, &schema);
                    let k = ["base", "ours", "theirs"]
                        .iter()
                        .position(|x| *x == s[0])
                        .expect("a side");
                    match k {
                        0 => cf.base = v,
                        1 => cf.ours = v,
                        _ => cf.theirs = v,
                    }
                    cf.images[k] = img;
                }
                let uid = |n: Nid| ids.uid_of(n);
                cstate(Some(&conflict_cval(&a, &cf, &uid)))
            }
            class => {
                let a = match class {
                    "existence" => Aspect::Existence,
                    "status" => Aspect::Status,
                    "hierarchy" => Aspect::Hierarchy,
                    "observation" => Aspect::Observation,
                    "body" => Aspect::Body,
                    "edge" => Aspect::Edge(EdgeKey {
                        kind: "cites".into(),
                        dst: Nid(1),
                        disc: None,
                    }),
                    o => panic!("unknown encoding {o}"),
                };
                let image: Vec<Vec<String>> = lines[1..].iter().map(|l| l.1.clone()).collect();
                let (v, img) = side(&a, t, &image, &mut ids, &schema);
                // A plain `live` value carries no image (`snap` = 0); one written with image lines is a conflict
                // side's (`snap` = 1).
                let img = img.filter(|_| !image.is_empty());
                let uid = |n: Nid| ids.uid_of(n);
                kval_bytes(&a, v.as_ref(), img.as_ref(), &uid)
            }
        };
        let want = hex_bytes(c.block("hex"));
        assert_eq!(
            crate::value::hex(&got),
            crate::value::hex(&want),
            "{}",
            c.id
        );
        assert_eq!(
            c.line("length"),
            Some(want.len().to_string().as_str()),
            "{}",
            c.id
        );
    }
    assert_eq!(n, 60);
}

/// The synthetic node uid of the hash-only body tests below ([F07 §6.3], §7.2-§7.4, §10.2; [F14 §11.1], §12.2 row 8).
const HASH_TEST_UID: &str = "9a000000000000000000000000000001";
/// A synthetic body hash; not a palindrome, so its reversed bytes differ.
const HASH_TEST_H: [u8; 16] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];
/// A synthetic body text, whose hash twin the tests build.
const HASH_TEST_T: &str = "Synthetic body for the hash twin.";
/// A synthetic `theirs` body text.
const HASH_TEST_T2: &str = "Synthetic theirs body.";

/// The canonical state of a synthetic state text, with its own uid table.
fn hash_test_cs(text: &str) -> Cs {
    let lines: Vec<String> = text.lines().map(str::to_string).collect();
    let mut ids = Ids::default();
    let st = state(&lines, &mut ids);
    let uid = |n: Nid| ids.uid_of(n);
    canonical_state(&st, &uid)
}

/// BLAKE3-128 of a text, from the `blake3` crate ([F01 §7.1]), not from the encoder.
fn hash_test_b3(t: &str) -> [u8; 16] {
    blake3::hash(t.as_bytes()).as_bytes()[..16]
        .try_into()
        .expect("16 bytes")
}

/// `lp(x)`, written out ([F07 §2.1]): the length as a little-endian `u32`, then the bytes.
fn hash_test_lp(x: &[u8]) -> Vec<u8> {
    let mut v = (x.len() as u32).to_le_bytes().to_vec();
    v.extend_from_slice(x);
    v
}

/// The bytes of the synthetic node uid, written out.
fn hash_test_u() -> Vec<u8> {
    let mut u = vec![0u8; 16];
    u[0] = 0x9a;
    u[15] = 1;
    u
}

/// A `body-hash` key line holds a body known only by its hash ([F07 §6.3]; [F14 §11.1]): its key value is the stored
/// hash, never recomputed. The hash twin of a text body is canonically equal to it, and a hash-only body is a present
/// body key whose entry carries the stored hash ([F07 §10.2]: class 8, `cs` 0, `bf` 1, `b16`).
#[test]
fn a_body_hash_line_keeps_the_stored_hash() {
    let u = HASH_TEST_UID;
    let ht = hash_test_b3(HASH_TEST_T);
    // (a) The twin: the text body and its hash-only twin have equal canonical values.
    let cp = hash_test_cs(&format!("node {u} note\n  body \"{HASH_TEST_T}\"\n"));
    let cq = hash_test_cs(&format!(
        "node {u} note\n  body-hash {}\n",
        crate::value::hex(&ht)
    ));
    assert_eq!(
        entries(&cp, &cq),
        Vec::<Vec<u8>>::new(),
        "a text body and its hash twin"
    );
    let mut want = vec![1u8];
    want.extend_from_slice(&hash_test_u());
    want.extend_from_slice(&[8, 0, 1]);
    want.extend_from_slice(&ht);
    let all = entries(&Cs::new(), &cq);
    assert!(
        all.contains(&want),
        "the hash-only body's entry {} is among {:?}",
        crate::value::hex(&want),
        all.iter().map(|e| crate::value::hex(e)).collect::<Vec<_>>()
    );
    // (b) Absent to hash-only: one entry, the stored hash.
    let cp = hash_test_cs(&format!("node {u} note\n"));
    let cq = hash_test_cs(&format!(
        "node {u} note\n  body-hash {}\n",
        crate::value::hex(&HASH_TEST_H)
    ));
    let mut want = vec![1u8];
    want.extend_from_slice(&hash_test_u());
    want.extend_from_slice(&[8, 0, 1]);
    want.extend_from_slice(&HASH_TEST_H);
    assert_eq!(
        entries(&cp, &cq)
            .iter()
            .map(|e| crate::value::hex(e))
            .collect::<Vec<_>>(),
        vec![crate::value::hex(&want)]
    );
}

/// A `hash <32 hex>` body side of a conflict ([INDEX] §3.5) is a body known only by its hash: the side's value is the
/// stored hash ([F07 §7.3]: `cs` 1, the class, then base, ours and theirs; [F14 §12.2] row 8).
#[test]
fn a_hash_body_side_keeps_the_stored_hash() {
    let u = HASH_TEST_UID;
    let cp = hash_test_cs(&format!("node {u} note\n"));
    let cq = hash_test_cs(&format!(
        "node {u} note\n  conflict body TextHunk\n    base absent\n    ours hash {}\n    theirs \"{HASH_TEST_T2}\"\n",
        crate::value::hex(&HASH_TEST_H)
    ));
    let mut want = vec![1u8];
    want.extend_from_slice(&hash_test_u());
    want.extend_from_slice(&[8, 1]);
    want.extend_from_slice(&hash_test_lp(b"TextHunk"));
    want.extend_from_slice(&[0, 1]);
    want.extend_from_slice(&HASH_TEST_H);
    want.push(1);
    want.extend_from_slice(&hash_test_b3(HASH_TEST_T2));
    assert_eq!(
        entries(&cp, &cq)
            .iter()
            .map(|e| crate::value::hex(e))
            .collect::<Vec<_>>(),
        vec![crate::value::hex(&want)]
    );
}

/// A `body-hash` line of a `live` side's node image ([INDEX] §3.5) keeps the stored hash: the image entry is class 8
/// with `b16` ([F07 §7.4]), equal to the text body's, inside the existence conflict value ([F07 §7.2] class 1, §7.3).
#[test]
fn a_body_hash_image_line_keeps_the_stored_hash() {
    let u = HASH_TEST_UID;
    let ht = hash_test_b3(HASH_TEST_T);
    let with = |image: &str| {
        format!(
            "node {u} note\n  conflict existence DeleteVsModify prov ours\n    base absent\n    ours live note\n      {image}\n    theirs deleted note \"gone\" -\n"
        )
    };
    let a = hash_test_cs(&with(&format!("body \"{HASH_TEST_T}\"")));
    let b = hash_test_cs(&with(&format!("body-hash {}", crate::value::hex(&ht))));
    assert_eq!(a, b, "the image's text body and its hash twin");
    let mut want = vec![1u8];
    want.extend_from_slice(&hash_test_u());
    want.extend_from_slice(&[1, 1]);
    want.extend_from_slice(&hash_test_lp(b"DeleteVsModify"));
    want.push(0);
    want.push(1);
    want.extend_from_slice(&hash_test_lp(b"note"));
    want.push(1);
    want.extend_from_slice(&1u32.to_le_bytes());
    want.push(8);
    want.extend_from_slice(&ht);
    want.push(2);
    want.extend_from_slice(&hash_test_lp(b"note"));
    want.extend_from_slice(&hash_test_lp(b"gone"));
    want.extend_from_slice(&hash_test_lp(b""));
    want.extend_from_slice(&hash_test_lp(b"ours"));
    let all = entries(&Cs::new(), &b);
    assert!(
        all.contains(&want),
        "the existence conflict entry {} is among {:?}",
        crate::value::hex(&want),
        all.iter().map(|e| crate::value::hex(e)).collect::<Vec<_>>()
    );
}

/// E5 on the fixtures (INDEX §5.1 item 3): the typed three-way merge of `base-state`, `p-state` (o) and
/// `theirs-state` gives CS(`q-state`), and each key the three states disagree on is decided by the row, or a row of
/// the case, that `merge-rows` names.
#[test]
fn every_merge_case_merges() {
    use crate::merge::Op;
    let mut n = 0;
    for (file, id, op, dst_main) in [
        ("commits.cases", "merge", Op::Merge, true),
        ("commits.cases", "sync", Op::Sync, false),
        ("commits.cases", "revert", Op::Revert, true),
        ("commits.cases", "cherry-pick", Op::CherryPick, true),
        ("tombstones.cases", "undelete", Op::Revert, false),
        ("foreign.cases", "foreign-merge", Op::Merge, false),
    ] {
        let c = cases(file)
            .into_iter()
            .find(|c| c.id == id)
            .unwrap_or_else(|| panic!("no case {id}"));
        check_merge_case(&c, op, dst_main);
        n += 1;
    }
    assert_eq!(n, 6);
}

/// E5 on one case: the typed merge of its `base-state`, `p-state` (o) and `theirs-state` gives CS(`q-state`) with no
/// violation, and each key of its `merge-rows` block was decided by the row, or a row of the case, it names.
fn check_merge_case(c: &Case, op: crate::merge::Op, dst_main: bool) {
    use crate::merge::{Ctx, Fresh, NO_DROPPED, merge};
    let id = c.id.as_str();
    let mut ids = Ids::default();
    let b = state(c.block("base-state"), &mut ids);
    let o = state(c.block("p-state"), &mut ids);
    let t = state(c.block("theirs-state"), &mut ids);
    let q = state(c.block("q-state"), &mut ids);
    let empty = BTreeMap::new();
    let nids: BTreeMap<Uid, Nid> = ids.uid.iter().map(|(n, u)| (*u, *n)).collect();
    let uid = |n: Nid| ids.uid_of(n);
    let nid = |u: Uid| nids.get(&u).copied();
    // RS-007 with no history: every origin is (0, 0), so a two-sided key takes t's value (MR-040).
    let cx = Ctx {
        op,
        dst_main,
        dst_plan: false,
        policy: None,
        auto: &empty,
        uid: &uid,
        nid: &nid,
        origin: None,
        strict: false,
        dropped: &NO_DROPPED,
    };
    let m = merge(&b, &o, &t, &cx, &mut Fresh::default());
    let got = canonical_state(&m.st, &uid);
    let want = canonical_state(&q, &uid);
    let diff = entries(&want, &got);
    assert!(
        diff.is_empty(),
        "{id}: the merge differs from q-state in {} keys: {:?}\nconflicts {:?}\nviolations {:?}",
        diff.len(),
        got.iter()
            .filter(|(k, v)| want.get(k) != Some(v))
            .collect::<Vec<_>>(),
        m.conflicts,
        m.violations
    );
    assert!(m.violations.is_empty(), "{id}: {:?}", m.violations);
    // merge-rows: `<uid> <key…> : <row or case> …`.
    for line in c
        .block("merge-rows")
        .iter()
        .filter(|l| !l.trim().is_empty())
    {
        let (key, rest) = line.split_once(" : ").expect("key : row");
        let want_row = rest.split_whitespace().next().expect("a row");
        let (_, kt) = tokens(key);
        let u = uid_hex(&kt[0]);
        let nd = nids[&u];
        let a = match kt[1].as_str() {
            "existence" => Aspect::Existence,
            "status" => Aspect::Status,
            "hierarchy" => Aspect::Hierarchy,
            "observation" => Aspect::Observation,
            "body" => Aspect::Body,
            "field" => Aspect::Field(kt[2].clone()),
            "counter" => Aspect::Counter(kt[2].clone()),
            "edge" => Aspect::Edge(EdgeKey {
                kind: kt[2].clone(),
                dst: nids[&uid_hex(&kt[3])],
                disc: (kt[4] != "-").then(|| uid_hex(&kt[4])),
            }),
            o => panic!("unknown merge-rows key {o}"),
        };
        let k = crate::state::Key::Node(nd, a);
        let got_row = m
            .rows
            .get(&k)
            .unwrap_or_else(|| panic!("{id}: no decision recorded for {key}"));
        let got_id = got_row.split('+').next().unwrap_or("");
        let case = crate::rules::rules()
            .row(got_id)
            .map(|(_, r)| r.tok("case").to_string())
            .unwrap_or_default();
        assert!(
            got_id == want_row
                || case == want_row
                || ((got_id == "MR-040" || case == "any")
                    && ["ours-only", "theirs-only", "both"].contains(&want_row)),
            "{id}: {key} was decided by {got_row} (case {case}), the fixture says {want_row}"
        );
    }
}

// ---------------------------------------------------------------------------------------------------------------
// fixtures/carrier ([PLAN §3.2] WP-21 E3: WP-91 reproduces every `changeset-digest` and `commit-id`)
// ---------------------------------------------------------------------------------------------------------------

/// The directory of the carrier fixtures.
fn carrier_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/carrier")
}

/// One carrier case (`fixtures/carrier/INDEX.md` §2–§3): its `case.txt` and the bytes of its git commit object.
struct Carrier {
    case: Case,
    commit: Vec<u8>,
}

/// Every carrier case by name.
fn carrier_cases() -> BTreeMap<String, Carrier> {
    let mut out = BTreeMap::new();
    let dir = carrier_dir();
    for e in std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .flatten()
    {
        let p = e.path();
        if !p.is_dir() {
            continue;
        }
        let text = std::fs::read_to_string(p.join("case.txt"))
            .unwrap_or_else(|e| panic!("{}: {e}", p.display()));
        let mut cs = parse_cases(&text);
        assert_eq!(cs.len(), 1, "{}: one case", p.display());
        let case = cs.remove(0);
        let name = p
            .file_name()
            .expect("a directory name")
            .to_string_lossy()
            .into_owned();
        assert_eq!(case.id, name, "the case is named for its directory");
        let commit =
            std::fs::read(p.join("commit")).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
        out.insert(name, Carrier { case, commit });
    }
    out
}

/// The fields of a git commit object an importer reads for [F07 §12.3] and §12.4 ([git-objects]): its parents' object
/// ids, the bytes between `<` and `>` of the author line, the committer time and the message bytes.
struct GitObject {
    parents: Vec<String>,
    author_email: Vec<u8>,
    committer_secs: i64,
    message: Vec<u8>,
}

fn git_object(bytes: &[u8]) -> GitObject {
    let split = bytes
        .windows(2)
        .position(|w| w == b"\n\n")
        .expect("a commit object has a message");
    let mut g = GitObject {
        parents: Vec::new(),
        author_email: Vec::new(),
        committer_secs: 0,
        message: bytes[split + 2..].to_vec(),
    };
    for line in bytes[..split].split(|b| *b == b'\n') {
        let text = String::from_utf8_lossy(line);
        if let Some(p) = text.strip_prefix("parent ") {
            g.parents.push(p.to_string());
        } else if line.starts_with(b"author ") {
            let lt = line
                .iter()
                .position(|b| *b == b'<')
                .expect("an author email");
            let gt = lt + line[lt..].iter().position(|b| *b == b'>').expect("its end");
            g.author_email = line[lt + 1..gt].to_vec();
        } else if text.starts_with("committer ") {
            let words: Vec<&str> = text.split(' ').collect();
            g.committer_secs = words[words.len() - 2].parse().expect("a committer time");
        }
    }
    g
}

/// The message part of a git message before its trailer block ([F14 §10.3]): the lines, a final empty piece dropped,
/// before the empty line that precedes the final paragraph, joined by LF; empty when the message has no empty line.
fn message_part(m: &[u8]) -> Vec<u8> {
    let mut lines: Vec<&[u8]> = m.split(|b| *b == b'\n').collect();
    if lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    match lines.iter().rposition(|l| l.is_empty()) {
        Some(i) => lines[..i].join(&b'\n'),
        None => Vec::new(),
    }
}

/// The `Klotho-Parent` trailers of a git message: 1-based parent index → the stated id ([F14 §10.4]).
fn stated_parents(m: &[u8]) -> BTreeMap<usize, [u8; 32]> {
    String::from_utf8_lossy(m)
        .lines()
        .filter_map(|l| l.strip_prefix("Klotho-Parent: "))
        .map(|v| {
            let (i, id) = v.split_once(' ').expect("an index and an id");
            let id = id.strip_prefix('c').expect("a commit name");
            (i.parse().expect("an index"), id32(id))
        })
        .collect()
}

/// The `Klotho-Ops` trailer of a git message ([F14 §10.4]), if it has one.
fn klotho_ops(m: &[u8]) -> Option<String> {
    String::from_utf8_lossy(m)
        .lines()
        .find_map(|l| l.strip_prefix("Klotho-Ops: ").map(str::to_string))
}

/// The `schema-version:` of the `.klotho-image` marker in a case's tree ([F14 §4]): the case's own new marker file,
/// or, when its tree kept the marker unchanged, its first git parent's.
fn marker_schema_version(name: &str, all: &BTreeMap<String, Carrier>) -> u32 {
    let p = carrier_dir().join(name).join("new/.klotho-image");
    if let Ok(text) = std::fs::read_to_string(&p) {
        return text
            .lines()
            .find_map(|l| l.strip_prefix("schema-version: "))
            .expect("a schema version")
            .parse()
            .expect("a number");
    }
    let parent = all[name].case.lines["git-parent"][0]
        .split_whitespace()
        .nth(1)
        .expect("the parent's case")
        .to_string();
    marker_schema_version(&parent, all)
}

#[derive(Debug, PartialEq, Eq)]
enum ParentBindingError {
    Count,
    Position(usize),
    Declaration(usize),
}

fn check_parent_bindings<'a>(
    directives: &[(&str, &str)],
    parents: &[String],
    declared_oid: impl Fn(&str) -> &'a str,
) -> Result<(), ParentBindingError> {
    if directives.len() != parents.len() {
        return Err(ParentBindingError::Count);
    }
    for (i, ((oid, _), parent)) in directives.iter().zip(parents).enumerate() {
        if oid != parent {
            return Err(ParentBindingError::Position(i + 1));
        }
    }
    for (i, (oid, case)) in directives.iter().enumerate() {
        if *oid != declared_oid(case) {
            return Err(ParentBindingError::Declaration(i + 1));
        }
    }
    Ok(())
}

fn check_sync_parent_binding_controls<'a>(
    directives: &[(&str, &str)],
    parents: &[String],
    declared_oid: impl Fn(&str) -> &'a str,
) {
    let [lane, main] = directives else {
        panic!("sync: two git parents");
    };
    assert_eq!(
        (lane.1, main.1),
        ("lane-y-1", "main-c3"),
        "sync: parent cases"
    );
    assert_ne!(lane.0, main.0, "sync: distinct git parent ids");
    let swapped = [(main.0, lane.1), (lane.0, main.1)];
    let swapped_oids = check_parent_bindings(&swapped, parents, &declared_oid);
    let wrong_declaration = check_parent_bindings(directives, parents, |case| {
        declared_oid(if case == lane.1 { main.1 } else { case })
    });
    assert_eq!(
        [swapped_oids, wrong_declaration],
        [
            Err(ParentBindingError::Position(1)),
            Err(ParentBindingError::Declaration(1))
        ],
        "sync: parent-binding controls (swapped directive OIDs, wrong named declaration)"
    );
}

/// Checks one carrier case beyond [`check_commit_case`]'s entries, digest, C and id (`fixtures/carrier/INDEX.md` §4
/// items 4–6): its stated parents, the items 1–9 a foreign, checkpoint or demoted commit derives from its git commit,
/// the typed merge of `foreign-merge`, a demoted commit's failed native reconstruction, and `same-id`,
/// `same-changeset` and `canonical`.
fn check_carrier_case(
    name: &str,
    all: &BTreeMap<String, Carrier>,
    observations: Option<&mut Vec<(String, usize)>>,
) {
    let Carrier { case: c, commit } = &all[name];
    let class = c.line("class").expect("a class");
    let h = header(c.block("commit"));
    let (p, q, _) = states(c);
    let observation = observations.map(|records| (records, I38P_ENDPOINT_CALLS.get()));
    let computed = if class == "native" {
        i38p_gate0(&h, &p, &q)
    } else {
        legacy_commit_computation(&h, &p, &q)
    };
    check_commit_goldens(c, &computed, class == "native", observation);
    check_commit_header(c, &h);
    let digest = id32(c.line("changeset-digest").expect("a digest"));
    let id = c.line("commit-id").expect("an id");
    let g = git_object(commit);
    let parent_directives: Vec<_> = c
        .lines
        .get("git-parent")
        .into_iter()
        .flatten()
        .map(|line| line.split_once(' ').expect("an object id and a case"))
        .collect();
    let declared_oid = |case: &str| all[case].case.line("git-commit").expect("a git object id");
    check_parent_bindings(&parent_directives, &g.parents, declared_oid)
        .unwrap_or_else(|e| panic!("{name}: git parent binding {e:?}"));
    let parent_cases: Vec<_> = parent_directives.iter().map(|&(_, case)| case).collect();
    let own = |case: &str| id32(all[case].case.line("commit-id").expect("an id"));
    // Item 2: a native commit states its parents (its `Klotho-Parent` trailers, else each parent's `Klotho-Commit`);
    // a foreign or checkpoint commit, and a demoted one by its foreign derivation, names the ids this store holds.
    let stated = stated_parents(&g.message);
    let want: Vec<[u8; 32]> = parent_cases
        .iter()
        .enumerate()
        .map(|(i, p)| match (class, stated.get(&(i + 1))) {
            ("native", Some(s)) => *s,
            ("native", None) => all[*p]
                .case
                .line("trailer-commit")
                .map_or_else(|| own(p), id32),
            _ => own(p),
        })
        .collect();
    assert_eq!(h.parents, want, "{name}: item 2");
    match class {
        "native" => check_native_contrasts(c, all, &h, (&p, &q), &computed, &parent_cases, &stated),
        "foreign" | "checkpoint" | "demoted" => {
            let gc = GitCommit {
                parents: parent_cases
                    .iter()
                    .map(|p| (own(p), header(all[*p].case.block("commit")).hlc))
                    .collect(),
                committer_secs: g.committer_secs,
                author_email: g.author_email.clone(),
                message: if class == "checkpoint" {
                    message_part(&g.message)
                } else {
                    g.message.clone()
                },
                schema_version: marker_schema_version(name, all),
                oid: declared_git_oid(c),
            };
            let derived = if class == "checkpoint" {
                checkpoint_header(&gc)
            } else {
                foreign_header(&gc)
            }
            .unwrap_or_else(|| panic!("{name}: the git commit derives no header"));
            assert_eq!(derived, h, "{name}: items 1-9 from the git commit");
        }
        o => panic!("{name}: unknown class {o}"),
    }
    if class == "demoted" {
        // The native reconstruction over the same item 10 gives an id other than the trailer's, so the commit is
        // demoted ([F07 §12.5]); its id is the foreign one. A candidate whose `Klotho-Ops` is not its entry count is
        // demoted without hashing ([F14 §10.9], §12.1), so its rebuilt id may equal the trailer's.
        let native = crate::value::hex(&commit_id(&header(c.block("native-commit")), &digest));
        assert_eq!(
            Some(native.as_str()),
            c.line("native-commit-id"),
            "{name}: native-commit-id"
        );
        let ops = klotho_ops(&g.message);
        let count = c.line("entry-count").expect("an entry count");
        if ops.as_deref() == Some(count) {
            assert_ne!(
                Some(native.as_str()),
                c.line("trailer-commit"),
                "{name}: demoted"
            );
        }
    }
    if name == "foreign-merge" {
        check_merge_case(c, crate::merge::Op::Merge, false);
    }
    for other in c.lines.get("same-id").into_iter().flatten() {
        let o = other.split_whitespace().next().expect("a case");
        assert_eq!(
            all[o].case.line("commit-id"),
            Some(id),
            "{name}: same-id {o}"
        );
    }
    for other in c.lines.get("same-changeset").into_iter().flatten() {
        let o = other.split_whitespace().next().expect("a case");
        assert_eq!(
            all[o].case.line("changeset-digest"),
            c.line("changeset-digest"),
            "{name}: same-changeset {o}"
        );
    }
    if let Some(l) = c.line("canonical") {
        let w: Vec<&str> = l.split_whitespace().collect();
        let twin = cases(w[0])
            .into_iter()
            .find(|x| x.id == w[1])
            .unwrap_or_else(|| panic!("{name}: no canonical case {l}"));
        assert_eq!(twin.line(w[2]), c.line(w[2]), "{name}: canonical {l}");
    }
    if name == "sync" {
        check_sync_parent_binding_controls(&parent_directives, &g.parents, declared_oid);
    }
}

fn declared_git_oid(c: &Case) -> Oid {
    let algo = c
        .line("destination")
        .and_then(|dest| dest.split_whitespace().nth(1))
        .expect("the destination format");
    oid_of(algo, c.line("git-commit").expect("the commit's object id"))
}

fn check_native_contrasts(
    c: &Case,
    all: &BTreeMap<String, Carrier>,
    header: &Header,
    (p, q): (&Cs, &Cs),
    positive: &CommitComputation,
    parent_cases: &[&str],
    stated: &BTreeMap<usize, [u8; 32]>,
) {
    let name = &c.id;
    let mut alternate = header.clone();
    match name.as_str() {
        "merge" => {
            let [first, second] = header.parents.as_slice() else {
                panic!("{name}: two stated IDs");
            };
            assert_ne!(first, second, "{name}: distinct stated IDs");
            alternate.parents.swap(0, 1);
        }
        "sync" => {
            let (_, lane, _) = states(&all["lane-y-1"].case);
            let (_, main, _) = states(&all["main-c3"].case);
            assert!(lane == *p, "{name}: first parent's Q equals P");
            assert!(main != *p, "{name}: second parent's Q differs from P");
            let (entries, digest, input, id) = i38p_gate0(header, &main, q);
            assert_ne!(entries, positive.0, "{name}: main-to-sync entries");
            assert_ne!(digest, positive.1, "{name}: main-to-sync digest");
            assert_ne!(input, positive.2, "{name}: main-to-sync commit input C");
            assert_ne!(id, positive.3, "{name}: main-to-sync commit ID");
            return;
        }
        "demoted-child" => {
            assert_eq!(parent_cases, ["demoted"], "{name}: named git parent");
            let parent = &all["demoted"].case;
            let trailer = id32(parent.line("trailer-commit").expect("the declared trailer"));
            let held = id32(parent.line("commit-id").expect("the held ID"));
            assert!(!stated.contains_key(&1), "{name}: no index-1 override");
            assert_ne!(trailer, held, "{name}: distinct trailer and held IDs");
            assert_eq!(header.parents, [trailer], "{name}: the parent's trailer");
            alternate.parents[0] = held;
        }
        "b-demoted-child" => {
            assert_eq!(parent_cases, ["b-demoted"], "{name}: named git parent");
            let parent = &all["b-demoted"].case;
            let trailer = id32(parent.line("trailer-commit").expect("the declared trailer"));
            let held = id32(parent.line("commit-id").expect("the held ID"));
            let override_id = *stated.get(&1).expect("an explicit index-1 override");
            assert_eq!(
                trailer, held,
                "{name}: a common declared trailer and held ID"
            );
            assert_ne!(override_id, held, "{name}: a distinct override ID");
            assert_eq!(
                header.parents,
                [override_id],
                "{name}: the index-1 override"
            );
            alternate.parents[0] = held;
        }
        "b-checkpoint-first" | "b-foreign-root" => {
            let source = if name == "b-checkpoint-first" {
                "checkpoint-first"
            } else {
                "foreign-root"
            };
            check_foreign_oid_contrasts(c, &all[source].case, header, (p, q), positive);
            return;
        }
        "b-root" => {
            assert_eq!(header.foreign, None, "{name}: empty item 9");
            return;
        }
        _ => return,
    }
    check_header_only_contrast(name, positive, &i38p_gate0(&alternate, p, q));
}

fn check_header_only_contrast(
    context: &str,
    positive: &CommitComputation,
    alternate: &CommitComputation,
) {
    assert_eq!(alternate.0, positive.0, "{context}: unchanged entries");
    assert_eq!(alternate.1, positive.1, "{context}: unchanged digest");
    assert_ne!(
        alternate.2, positive.2,
        "{context}: distinct commit input C"
    );
    assert_ne!(alternate.3, positive.3, "{context}: distinct commit ID");
}

fn check_foreign_oid_contrasts(
    c: &Case,
    source: &Case,
    header: &Header,
    (p, q): (&Cs, &Cs),
    positive: &CommitComputation,
) {
    let name = &c.id;
    let source_oid = declared_git_oid(source);
    let destination_oid = declared_git_oid(c);
    assert_eq!((source_oid.algo, source_oid.digest.len()), (Algo::Sha1, 20));
    assert_eq!(
        (destination_oid.algo, destination_oid.digest.len()),
        (Algo::Sha256, 32)
    );
    assert_eq!(
        header.foreign.as_ref(),
        Some(&source_oid),
        "{name}: retained item 9"
    );
    assert_ne!(
        source_oid, destination_oid,
        "{name}: distinct typed object IDs"
    );

    let pinned_c = hex_bytes(c.block("c"));
    let pinned_digest = id32(c.line("changeset-digest").expect("a digest"));
    let (prefix, suffix) = pinned_c.split_at(pinned_c.len() - 64);
    let mut sha1_suffix = 4u32.to_le_bytes().to_vec();
    sha1_suffix.extend_from_slice(b"sha1");
    sha1_suffix.extend_from_slice(&20u32.to_le_bytes());
    sha1_suffix.extend_from_slice(&source_oid.digest);
    sha1_suffix.extend_from_slice(&pinned_digest);
    assert_eq!(
        suffix, sha1_suffix,
        "{name}: pinned SHA-1 item 9 and digest"
    );

    let mut cleared_c = prefix.to_vec();
    cleared_c.extend_from_slice(&0u32.to_le_bytes());
    cleared_c.extend_from_slice(&0u32.to_le_bytes());
    cleared_c.extend_from_slice(&pinned_digest);

    let mut sha256_c = prefix.to_vec();
    sha256_c.extend_from_slice(&6u32.to_le_bytes());
    sha256_c.extend_from_slice(b"sha256");
    sha256_c.extend_from_slice(&32u32.to_le_bytes());
    sha256_c.extend_from_slice(&destination_oid.digest);
    sha256_c.extend_from_slice(&pinned_digest);

    let mut alternate_header = header.clone();
    for (label, foreign, expected) in [
        ("empty item-9", None, cleared_c),
        ("SHA-256 item-9", Some(destination_oid), sha256_c),
    ] {
        alternate_header.foreign = foreign;
        let alternate = i38p_gate0(&alternate_header, p, q);
        let context = format!("{name}: {label}");
        assert_eq!(alternate.0, positive.0, "{context}: unchanged entries");
        assert_eq!(alternate.1, positive.1, "{context}: unchanged digest");
        assert_eq!(alternate.2, expected, "{context} commit input C");
        assert_eq!(
            alternate.3,
            *blake3::hash(&expected).as_bytes(),
            "{context} commit ID"
        );
        assert_ne!(
            alternate.2, positive.2,
            "{context}: distinct commit input C"
        );
        assert_ne!(alternate.3, positive.3, "{context}: distinct commit ID");
    }
}

/// The case names of a carrier INDEX's §5 table: the first cell of each row, without its backticks. §5 runs from the
/// line that starts `## 5.` to the next line that starts `## `; a first cell counts only when it is wrapped in
/// backticks, so the header and the separator row do not.
fn index_case_names(index: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut in5 = false;
    for l in index.lines() {
        if l.starts_with("## ") {
            in5 = l.starts_with("## 5.");
            continue;
        }
        let Some(row) = l.strip_prefix('|').filter(|_| in5) else {
            continue;
        };
        let cell = row.split('|').next().unwrap_or("").trim();
        if let Some(name) = cell
            .strip_prefix('`')
            .and_then(|c| c.strip_suffix('`'))
            .filter(|c| !c.is_empty())
        {
            out.insert(name.to_string());
        }
    }
    out
}

/// The case names of a carrier INDEX's §5 against the case directories: (the §5 names with no directory, the
/// directories with no §5 row), each sorted.
fn case_set_mismatch(index: &str, dirs: &BTreeSet<String>) -> (Vec<String>, Vec<String>) {
    let names = index_case_names(index);
    (
        names.difference(dirs).cloned().collect(),
        dirs.difference(&names).cloned().collect(),
    )
}

/// E3 on `fixtures/carrier/` (its INDEX's acceptance): the case names of its §5 table equal the case directories, and
/// every case reproduces its item 10, `changeset_digest`, C and `commit_id`; a native case verifies against its
/// `Klotho-Commit`; a foreign, checkpoint or demoted case's items 1–9 follow from its git commit and its parents' cases;
/// `foreign-merge`'s item 10 is the typed merge's; a demoted case's native reconstruction fails, or its `Klotho-Ops` is
/// not its entry count ([F14 §12.1]); twins share their ids and the cases `canonical` names agree.
#[test]
fn every_carrier_case_reproduces_its_id() {
    let index_path = carrier_dir().join("INDEX.md");
    let index = std::fs::read_to_string(&index_path)
        .unwrap_or_else(|e| panic!("{}: {e}", index_path.display()));
    let all = carrier_cases();
    assert!(
        !all.is_empty(),
        "{}: no case directory",
        carrier_dir().display()
    );
    let dirs: BTreeSet<String> = all.keys().cloned().collect();
    assert_eq!(
        case_set_mismatch(&index, &dirs),
        (Vec::new(), Vec::new()),
        "INDEX §5's case names against the case directories: (rows with no directory, directories with no row)"
    );
    for name in all.keys() {
        check_carrier_case(name, &all, None);
    }
}

#[test]
fn i38p_native_checkpoint_reaches_endpoint_comparator() {
    let name = "b-checkpoint-first";
    let mut reached = Vec::new();
    check_carrier_case(name, &carrier_cases(), Some(&mut reached));
    assert_eq!(reached.len(), 1, "{name}: single reached golden comparator");
    assert_eq!(reached[0].0, name, "{name}: reached comparator case");
    assert_eq!(reached[0].1, 1, "{name}: reached comparator endpoint calls");
}

/// base64url decodes the anchor texts of the image ([F14 §2.6]), and a text written that way hashes its bytes.
#[test]
fn base64url_texts_decode() {
    assert_eq!(b64url("Q2Fm6SBsb2NraW5n"), b"Caf\xe9 locking");
    assert_eq!(b64url(""), b"");
    assert_eq!(b64url("_-8"), [0xff, 0xef]);
    assert_eq!(atext_h("%Q2Fm6SBsb2NraW5n"), b3_128(b"Caf\xe9 locking"));
    assert_eq!(atext_h("\"x\""), b3_128(b"x"));
}

/// A synthetic carrier INDEX: §5's table holds the cases `a` and `b`, and the table of its `### 5.1` subsection the
/// case `d`, which §5 still holds because a `### ` line does not end it; the tables of §4 and §6 hold other names.
const CASE_CHECK_INDEX: &str = "# Synthetic INDEX

## 4. Other

| Case | X |
|---|---|
| `not-a-case` | x |

## 5. The cases

| Case | Dest |
|---|---|
| `a` | A |
| `b` | A |

### 5.1 A subsection

| Case | Dest |
|---|---|
| `d` | A |

## 6. Coverage

| Case | X |
|---|---|
| `also-not-a-case` | x |
";

/// The set of carrier case directories named.
fn case_dirs(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|n| n.to_string()).collect()
}

/// The case check finds a §5 row with no case directory, a row under a `### ` subsection of §5 included, and takes no
/// name from outside §5.
#[test]
fn the_case_check_finds_an_index_row_with_no_directory() {
    assert_eq!(
        case_set_mismatch(CASE_CHECK_INDEX, &case_dirs(&["a"])),
        (vec!["b".to_string(), "d".to_string()], Vec::new())
    );
    assert_eq!(
        case_set_mismatch(CASE_CHECK_INDEX, &case_dirs(&["a", "b", "d"])),
        (Vec::new(), Vec::new())
    );
}

/// The case check finds a case directory with no §5 row.
#[test]
fn the_case_check_finds_a_directory_with_no_index_row() {
    assert_eq!(
        case_set_mismatch(CASE_CHECK_INDEX, &case_dirs(&["a", "b", "c", "d"])),
        (Vec::new(), vec!["c".to_string()])
    );
}
