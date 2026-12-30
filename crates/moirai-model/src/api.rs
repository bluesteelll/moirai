//! The logical `Store` API on the reference model ([API]): one executor runs a stream of commands in order
//! ([API §2.1]); each command is resolved against its caller context ([API §4]), checked for idempotency ([API §7]) and
//! run on a candidate ([`crate::tx`]); results are typed values that `moirai-testkit` converts into the `--json v1`
//! data of [API §3] (the model has no JSON code, [PLAN §3.2] item 9).
//!
//! The commands of this module are groups E (`EnvClock`, `EnvSlots`, `EnvCrash`), S (`Init`, `ConfigSet`,
//! `ConfigUnset` in [`crate::confcmd`], `Quiet`, `Maintain`, `Gc` in [`crate::gc`], `BodyDrop` in [`crate::bodydrop`]), G (`Tx` in its data-level form,
//! `Mutation`, `Schema`, `Apply` in [`crate::apply`]), C (`Claim`, `Heartbeat`, `Release`, `Reclaim`, `Complete`,
//! `RunOpen`, `RunClose`), the ref commands `BranchCreate`, `BranchDelete`, `Checkout`, `WorktreeBind` and
//! `WorktreeUnbind` ([`crate::heads`]), and O (`State`, `Runtime`, `History`). Every commit and ref move feeds the
//! marker cache ([`crate::markers`]) and the change feed ([`crate::feed`]). The merge family and history verbs are
//! WP-91's (on [`crate::refmove`] and the marker events); the file-link group F (`FileAdd`, `LinkFile`, `UnlinkFile`,
//! `FileMv`, `FileRm`, `FileRevert`, `FileRelink`, `LinksFix`, `LinksSync`, `Check`) and the environment commands
//! `EnvTree` and `EnvGit` ([API §12], §6.5, §6.6) are WP-92's, in [`crate::links`] over [`crate::r4`]; `Tx` in its
//! `lq`/`ir` forms and `Query` are WP-93b's.
//!
//! Every keyed command looks its key up right after the resolution of its caller context ([API §4.3], §7.4; [AR §4.5]
//! step 2), before any precondition of the command, so a retry of a command that succeeded replays its result.

use crate::clock::{Env, EnvClock, EnvSlots, Hlc, SlotsResult};
use crate::confcmd::{ConfigData, FileScope};
use crate::config;
use crate::context;
use crate::coord::{self, Oracle};
use crate::dag::{self, Commit, Dag, MoveReason, Ref, RefKind, RefMove};
use crate::derived::{self, Row};
use crate::err::{Kv, Refusal, Res};
use crate::feed::Feed;
use crate::heads::{self, BindData, CheckoutData, Head, HeadKind, Heads};
use crate::idem::{self, Cj, Entry, Lookup, Recorded, ResultItem, Windows};
use crate::lease::{self, Lease, Live};
use crate::lq::ctx::{Caller as LqCaller, Params, Profile, Value as P};
use crate::lqh;
use crate::markers::{self, Group, Markers};
use crate::mutation;
use crate::policy::{self, PolicyData, Presented, Rights, Surface};
use crate::registry::{self, Conf};
use crate::schema::{Item, ItemEdit, ItemKey, Schema, item_cj};
use crate::state::{Alloc, Changeset, Creator, KState, KVal, Key, State, diff};
use crate::tx::{self, Cand, KernelCfg, LeaseEvent, MigrationStmt, Stmt, Target, Yield};
use crate::value::{Nid, Uid, blake3_128};
use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// A named mutation run through [`Store::run`]'s write path: its name, its expansion and its own parameters.
type Named<'a> = (&'a str, &'a mutation::Expansion, &'a [(String, P)]);

/// Whether a `tx.add`, `tx.remember` or `tx.set` call writes `authority=owner` with a non-empty `owner_quote` in its
/// `$fields`: WT-012's owner attestation in its CLI form (`--authority owner` with `--owner-quote-file`) and its MCP
/// form (`authority=owner` with an owner quote) ([RULES/role-write-policy] WT-012).
// rule: WT-012
fn owner_quoted(ps: &[(String, P)]) -> bool {
    let Some((_, P::List(items))) = ps.iter().find(|(k, _)| k == "fields") else {
        return false;
    };
    let field = |name: &str| {
        items.iter().find_map(|x| match x {
            P::Text(s) => s
                .split_once('=')
                .filter(|(k, _)| *k == name)
                .map(|(_, v)| v.to_string()),
            _ => None,
        })
    };
    field("authority").as_deref() == Some("owner")
        && field("owner_quote").is_some_and(|q| !q.trim().is_empty())
}

/// The door of a command ([API §1.4]).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Door {
    /// A CLI verb or `moirai tx`.
    #[default]
    Cli,
    /// An MCP tool call.
    Mcp,
    /// A hook.
    Hook,
    /// An entry of a batch.
    Apply,
}

/// Codex `_meta` of an MCP call ([API §4.1] `meta`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Meta {
    /// `threadId`.
    pub thread_id: Option<String>,
    /// `sessionId`.
    pub session_id: Option<String>,
    /// `sandboxCwd`.
    pub sandbox_cwd: Option<String>,
}

/// The Claude Code stamp ([API §4.1] `stamp`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StampCtx {
    /// `session_id`.
    pub session_id: Option<String>,
    /// `agent_id`.
    pub agent_id: Option<String>,
    /// `agent_type`.
    pub agent_type: Option<String>,
    /// `cwd`.
    pub cwd: Option<String>,
}

/// The caller context of a command, the raw inputs of [90 §4.1]'s resolver ([API §4.1]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ctx {
    /// `door`.
    pub door: Door,
    /// `branch`.
    pub branch: Option<String>,
    /// `lease`: `L-<n>`.
    pub lease: Option<String>,
    /// `agent`.
    pub agent: Option<String>,
    /// `client`.
    pub client: Option<String>,
    /// `tree`.
    pub tree: Option<String>,
    /// `model`.
    pub model: Option<String>,
    /// `cwd`.
    pub cwd: Option<String>,
    /// `env`: only the names [API §4.1] lists are read.
    pub env: BTreeMap<String, String>,
    /// `meta`.
    pub meta: Option<Meta>,
    /// `stamp`.
    pub stamp: Option<StampCtx>,
    /// `marker`.
    pub marker: Option<String>,
    /// `client_info`.
    pub client_info: Option<String>,
    /// `hook_label`.
    pub hook_label: Option<String>,
    /// `hook_model`.
    pub hook_model: Option<String>,
    /// `key`.
    pub key: Option<String>,
    /// `no_dedupe`.
    pub no_dedupe: bool,
    /// `dry`.
    pub dry: bool,
    /// `if_tip`: the commit the block expects the branch's tip to be, by its seq (the model's commit identity until
    /// WP-91's commit ids).
    pub if_tip: Option<u64>,
}

/// The resolved caller ([API §4.2] CX-1 to CX-9).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Caller {
    /// CX-1: the presented lease.
    pub lease: Option<u64>,
    /// Whether the lease came from the environment (CX-9).
    pub env_lease: bool,
    /// CX-2: the branch; empty when the view is a detached client head.
    pub branch: String,
    /// CX-2: the detached commit a client head names, when it names one.
    pub detached: Option<u64>,
    /// CX-5: the tree.
    pub tree: Option<String>,
    /// CX-6: the declared model, when some source declares one.
    pub model: Option<String>,
    /// The model profile ([90 §8.2]).
    pub profile: crate::lq::ctx::Profile,
    /// CX-3: the actor.
    pub actor: String,
    /// CX-3: `actor_src`.
    pub actor_src: &'static str,
    /// CX-4: the session identity.
    pub session: Option<String>,
    /// CX-7: the client profile.
    pub client: &'static str,
    /// CX-8: the effective role.
    pub role: String,
    /// CX-8: the narrowing label.
    pub label: Option<String>,
    /// The attested thread (`codex:` + thread id), for CX-9 and the session role lease's `bound`.
    pub thread: Option<String>,
    /// Warnings the resolution raised (`two_harnesses`, `hook_label_narrowed`).
    pub warnings: Vec<String>,
    /// The first of §4.3 rows 1–4 the call breaks, which a keyed command raises only after its idempotency lookup
    /// found no entry ([API §4.3] "The idempotency pre-check comes first"; [`Store::keyed`]); `None` when it breaks none.
    pub pending: Option<Refusal>,
    /// The presented lease when it has ended: the lookup binds the block's `H` with its role, as the original call
    /// did, since `H` does not depend on who presents it ([LQ/canonical-ast §7.2]).
    pub ended_lease: Option<u64>,
}

/// What a `Query` evaluates ([API §14.1]): LQ text, a JSON IR document as the converter's tree, or a named query.
#[derive(Clone, Debug, PartialEq)]
pub enum QueryInput {
    /// `lq`.
    Lq(String),
    /// `ir`, converted to the S-AST ([LQ/json-ir]).
    Ir(Box<crate::lq::ast::Read>),
    /// `name`.
    Named(String),
}

/// A command of the model's stream ([API §2.2]).
#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    /// `EnvClock` ([API §6.2]).
    EnvClock(EnvClock),
    /// `EnvSlots` ([API §6.3]).
    EnvSlots(EnvSlots),
    /// `EnvCrash` ([API §6.7]): `true` for `in-next`, `false` for `between`.
    EnvCrash {
        /// `at = "in-next"`.
        in_next: bool,
    },
    /// `EnvTree` ([API §6.5]).
    EnvTree {
        /// `tree`: the root.
        tree: String,
        /// `volume`, on first use.
        volume: Option<String>,
        /// `caps` by member name, on first use; the NTFS row when `None`.
        caps: Option<crate::r4::tree::VolumeCaps>,
        /// `ops`, in order (`text` is given as its UTF-8 bytes).
        ops: Vec<crate::r4::tree::TreeOp>,
    },
    /// `EnvGit` ([API §6.6]).
    EnvGit {
        /// `repo`.
        repo: String,
        /// `algo`, on first use.
        algo: Option<crate::value::Algo>,
        /// `commits`.
        commits: Vec<crate::links::EnvGitCommit>,
        /// `refs`: `refs/heads/<name>` to a git id, or `None` to delete.
        refs: Vec<(String, Option<String>)>,
        /// `heads`: tree root to HEAD.
        heads: Vec<(String, crate::links::EnvHead)>,
    },
    /// `Init` ([API §8.1]).
    Init {
        /// `seed`.
        seed: u64,
        /// `params`: `key=value`.
        params: Vec<String>,
        /// `default_branch`.
        default_branch: Option<String>,
        /// `tree`: the absolute path where `Init` runs.
        tree: Option<String>,
    },
    /// `ConfigSet` ([API §8.2]).
    ConfigSet {
        /// `key`: a key instance, or a store-qualified user entry.
        key: String,
        /// `value`, in [CFG]'s syntax.
        value: String,
        /// `scope`.
        scope: FileScope,
    },
    /// `ConfigUnset` ([API §8.2]).
    ConfigUnset {
        /// `key`.
        key: String,
        /// `scope`.
        scope: FileScope,
    },
    /// `Quiet` ([API §8.3]).
    Quiet {
        /// `on`.
        on: bool,
    },
    /// `Maintain` ([API §8.4]).
    Maintain {
        /// `op`.
        op: String,
        /// `ref`, with `op` = `promote`.
        ref_: Option<String>,
    },
    /// `Mutation` ([API §9.7]): a named mutation of [LQ/std §7] by name.
    Mutation {
        /// `name`: `tx.add`, `tx.set`, … or a procedure.
        name: String,
        /// `params` by name.
        params: Vec<(String, P)>,
        /// `message`.
        message: String,
        /// `move_lease`: `--move-lease <ref>` for `tx.set` and `tx.complete` ([AR §5a.4]).
        move_lease: Option<String>,
    },
    /// `Tx` with data-level `stmts` ([API §9.1]).
    Tx {
        /// `stmts`.
        stmts: Vec<Stmt>,
        /// `message`.
        message: String,
    },
    /// `Tx` with `lq` ([API §9.1]): a `TX { … }` block in LQ text, its `params`, `message` and `if_targets`.
    TxLq {
        /// `lq`.
        lq: String,
        /// `params`.
        params: Params,
        /// `message`.
        message: String,
        /// `if_targets`.
        if_targets: Option<String>,
    },
    /// `Tx` with `ir` ([API §9.1]): a `tx` JSON IR document as the converter gives it, its S-AST ([LQ/json-ir]).
    TxIr {
        /// The block.
        tree: Box<crate::lq::ast::Tx>,
        /// `params`.
        params: Params,
        /// `message`.
        message: String,
        /// `if_targets`.
        if_targets: Option<String>,
    },
    /// `Query` ([API §14.1]).
    Query {
        /// `lq` (LQ text) or `name` (a named query).
        input: QueryInput,
        /// `params`.
        params: Params,
        /// `use` (`--at`).
        at: Option<String>,
        /// `mode`.
        mode: crate::lq::eval::Mode,
        /// The strict-GQL spelling mode.
        strict_gql: bool,
        /// The ablation switches of LQ-Bench ([50 §7.4] item 7).
        ablations: crate::lq::eval::Ablations,
    },
    /// `Apply` ([API §9.4]).
    Apply {
        /// `run`.
        run: Option<String>,
        /// `results`.
        results: Vec<crate::apply::ResultV1>,
        /// `stmts`.
        stmts: Vec<Stmt>,
        /// `message`.
        message: String,
    },
    /// `Schema` ([API §9.8]).
    Schema {
        /// `items`: the store-allocated members (`decl`, kind and edge ids) of an item are the store's.
        items: Vec<Item>,
        /// `message`.
        message: String,
    },
    /// `Migrate` ([API §9.9]).
    Migrate {
        /// Ordered edits to existing project declarations.
        items: Vec<ItemEdit>,
        /// The data statements run on the edited candidate.
        stmts: Vec<MigrationStmt>,
        /// The commit message.
        message: String,
    },
    /// `Claim` ([API §10.1]).
    Claim {
        /// `ids`.
        ids: Vec<Target>,
        /// `next`.
        next: bool,
        /// `scope`.
        scope: Option<Target>,
        /// `role`.
        role: Option<String>,
        /// `agent`.
        agent: Option<String>,
        /// `ttl`: integer milliseconds, an LQ duration text, or the text `run`.
        ttl: Option<P>,
        /// `start`.
        start: bool,
        /// `run`.
        run: Option<String>,
        /// `session`.
        session: bool,
    },
    /// `Heartbeat` ([API §10.2]).
    Heartbeat {
        /// `lease`.
        lease: String,
    },
    /// `Release` ([API §10.3]).
    Release {
        /// `lease`.
        lease: String,
    },
    /// `Reclaim` ([API §10.4]).
    Reclaim {
        /// `older_than` in ms.
        older_than_ms: Option<u64>,
        /// `run`.
        run: Option<String>,
    },
    /// `Complete` ([API §10.5]). Its `pack_digest` (the staleness notice of [RULES/pack-classes] NR-001 to NR-010)
    /// is WP-93b's; without it `changed_since_pack` is null.
    Complete {
        /// `id`.
        id: Target,
        /// `outcome`.
        outcome: String,
        /// `summary`.
        summary: String,
        /// `evidence`.
        evidence: Vec<String>,
        /// `move_lease` ([AR §5a.4]).
        move_lease: Option<String>,
    },
    /// `RunOpen` ([API §10.7]).
    RunOpen {
        /// `name`.
        name: String,
        /// Further fields: `lane`, `harness`, `model`, `wf_id`, … as (field, value).
        fields: Vec<(String, P)>,
    },
    /// `RunClose` ([API §10.7]).
    RunClose {
        /// `name`.
        name: String,
        /// `outcome`: `green`, `red`, `stopped`, `died`.
        outcome: String,
    },
    /// `BranchCreate` ([API §11.1]).
    BranchCreate {
        /// `name`.
        name: String,
        /// `from`: a ref name.
        from: Option<String>,
        /// `kind`.
        kind: Option<RefKind>,
    },
    /// `BranchDelete` ([API §11.2]).
    BranchDelete {
        /// `name`.
        name: String,
        /// `force`.
        force: bool,
    },
    /// `Checkout` ([API §11.3]).
    Checkout {
        /// `target`: a ref name, or a commit as `s<seq>`.
        target: String,
        /// `branch_new`.
        branch_new: Option<String>,
    },
    /// `WorktreeBind` ([API §11.4]).
    WorktreeBind {
        /// `dir`.
        dir: String,
        /// `ref`.
        ref_: String,
        /// `replace`.
        replace: bool,
    },
    /// `WorktreeUnbind` ([API §11.4]).
    WorktreeUnbind {
        /// `dir`.
        dir: String,
    },
    /// `LaneOpen` ([API §11.5]).
    LaneOpen {
        /// `name`: the lane's name, its ref `lane/<name>`.
        name: String,
        /// `worktree`: an absolute path, a tree ([F18 §3.5]).
        worktree: String,
        /// `git_branch`.
        git_branch: Option<String>,
        /// `base`: a git commit prefix.
        base: Option<String>,
    },
    /// `LaneClose` ([API §11.5]).
    LaneClose {
        /// `name`.
        name: String,
        /// `mode`: `close` (the default) or `freeze`.
        mode: Option<String>,
    },
    /// `Merge` ([API §11.7]).
    Merge {
        /// `src`: the source ref.
        src: String,
        /// `into`: the destination; the resolved branch when `None`.
        into: Option<String>,
        /// `policy`: `delete-wins` or `resurrect`.
        policy: Option<String>,
        /// `strict`: `merge.strict` when `None`.
        strict: Option<bool>,
        /// `base`: a revision that overrides the LCA.
        base: Option<String>,
        /// `message`.
        message: String,
    },
    /// `MergeContinue` ([API §11.8]).
    MergeContinue {
        /// `src`.
        src: Option<String>,
        /// `into`.
        into: Option<String>,
    },
    /// `MergeAbort` ([API §11.8]).
    MergeAbort {
        /// `src`.
        src: Option<String>,
        /// `into`.
        into: Option<String>,
    },
    /// `Sync` ([API §11.9]).
    Sync {
        /// `lane`: the resolved branch when `None`.
        lane: Option<String>,
        /// `check`: preview only.
        check: bool,
    },
    /// `Revert` ([API §11.10]).
    Revert {
        /// `commit`: a revision.
        commit: String,
        /// `onto`: the resolved branch when `None`.
        onto: Option<String>,
        /// `mainline`: 1 only.
        mainline: Option<u32>,
        /// `message`.
        message: String,
    },
    /// `CherryPick` ([API §11.10]).
    CherryPick {
        /// `commit`: a revision.
        commit: String,
        /// `onto`: the resolved branch when `None`.
        onto: Option<String>,
        /// `message`.
        message: String,
    },
    /// `Undo` ([API §11.11]).
    Undo {
        /// `ref`: the resolved branch when `None`.
        ref_: Option<String>,
        /// `n`: 1 when `None`.
        n: Option<u32>,
        /// `expect`: a revision the tip must be.
        expect: Option<String>,
    },
    /// `OpRestore` ([API §11.11]).
    OpRestore {
        /// `seq`.
        seq: u64,
    },
    /// `Gc` ([API §8.5]); `rollup` and `prune` are class I and change nothing the model shows.
    Gc {
        /// `reflog_expire` in ms.
        reflog_expire_ms: Option<u64>,
        /// `cruft_delay` in ms.
        cruft_delay_ms: Option<u64>,
        /// `force`.
        force: bool,
    },
    /// `BodyDrop` ([API §8.7]; [`crate::bodydrop`]).
    BodyDrop {
        /// `hashes`: the BLAKE3-128 hashes of the bodies to drop, as given (32 lower-case hexadecimal digits each).
        hashes: Vec<String>,
        /// `reason`: `secret`, `private` or `other`.
        reason: String,
        /// `note`: 0 to 200 bytes.
        note: String,
        /// The owner attestation: `--by owner` of the CLI verb ([RULES/role-write-policy] WT-012); absent is not
        /// attested.
        by: Option<String>,
    },
    /// `FileAdd` ([API §12.2]).
    FileAdd {
        /// `paths`.
        paths: Vec<String>,
        /// `kind`: a file kind of `artifact_kind`.
        kind: Option<String>,
        /// `root`.
        root: Option<String>,
    },
    /// `LinkFile` ([API §12.3]; `tx.link_file`).
    LinkFile {
        /// `node`.
        node: Target,
        /// `specs`: anchor specs.
        specs: Vec<String>,
        /// `watch`: `header` or `span`.
        watch: Option<String>,
        /// `planned`.
        planned: bool,
        /// `quote`: a quoted text for the spec's path ([LQ/std §7.4] `$quote`).
        quote: Option<String>,
        /// `end`: the end text of a quoted range ([LQ/std §7.4] `$end`).
        end: Option<String>,
    },
    /// `UnlinkFile` ([API §12.3]; `tx.unlink_file`).
    UnlinkFile {
        /// `node`.
        node: Target,
        /// `anchor`: `aN`.
        anchor: Option<String>,
        /// `path`.
        path: Option<String>,
    },
    /// `FileMv` ([API §12.4]).
    FileMv {
        /// `srcs`.
        srcs: Vec<String>,
        /// `dst`.
        dst: String,
        /// `git`.
        git: bool,
        /// `retry_ms`.
        retry_ms: Option<u64>,
    },
    /// `FileRm` ([API §12.4]).
    FileRm {
        /// `paths`.
        paths: Vec<String>,
        /// `reason`.
        reason: Option<String>,
        /// `replaced_by`: a path or a node.
        replaced_by: Option<String>,
        /// `trash`.
        trash: bool,
        /// `recursive`.
        recursive: bool,
        /// `yes`: without it the command is a dry run of the impact.
        yes: bool,
    },
    /// `FileRevert` ([API §12.4]).
    FileRevert {
        /// `commit`: a revision whose group carried an `FsIntentDone`.
        commit: String,
    },
    /// `FileRelink` ([API §12.5]; `tx.record_move`).
    FileRelink {
        /// `from`: a path or a node.
        from: String,
        /// `to`.
        to: String,
    },
    /// `LinksFix` ([API §12.5]; `tx.links_fix`).
    LinksFix {
        /// `target`: a node or `aN`.
        target: String,
        /// `action`.
        action: String,
        /// `expect`.
        expect: Option<String>,
        /// `to`.
        to: Option<String>,
        /// `at`.
        at: Option<String>,
        /// `same_as`.
        same_as: Option<Target>,
        /// `reason`.
        reason: Option<String>,
        /// `replaced_by`.
        replaced_by: Option<String>,
        /// `from` (the `prefix` action's source directory).
        from: Option<String>,
    },
    /// `LinksSync` ([API §12.6]; `tx.links_sync`).
    LinksSync {
        /// `scope`.
        scope: Option<Target>,
        /// `budget_ms`.
        budget_ms: Option<u64>,
        /// `since`.
        since: Option<String>,
        /// `deep`.
        deep: bool,
        /// `all`.
        all: bool,
        /// `force`.
        force: bool,
    },
    /// `Check` ([API §12.7]).
    Check {
        /// `id`.
        id: Target,
    },
    /// `State` ([API §14.2]).
    State {
        /// `ref`.
        ref_: Option<String>,
        /// `at`: a commit by its seq (revision texts are WP-91's).
        at: Option<u64>,
        /// `parts`: `content`, `local`, `derived`; all when `None`.
        parts: Option<Vec<String>>,
    },
    /// `Runtime` ([API §14.3]).
    Runtime,
    /// `History` ([API §14.4]).
    History {
        /// `ref`.
        ref_: Option<String>,
        /// `since_seq`.
        since_seq: u64,
    },
}

/// A command's outcome ([API §2.3]).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outcome {
    /// `ok`.
    Ok,
    /// `replayed`.
    Replayed,
    /// `dry`.
    Dry,
    /// `staged` ([API §2.3]): the commit landed on a staging ref; exit 6 with the success keys and `errors`.
    Staged,
    /// `refused`.
    Refused,
}

/// One LQ statement of a family-T result ([API §3.3] `statements`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StmtResult {
    /// The 1-based index.
    pub index: usize,
    /// The statement text (excluded from the comparison).
    pub text: String,
    /// The nodes matched, created or changed, ascending.
    pub targets: Vec<Nid>,
}

/// A node of the `content` snapshot ([API §15.3]), with its `local` and `derived` members ([API §15.4], §15.5).
#[derive(Clone, Debug, PartialEq)]
pub struct SnapNode {
    /// `#N`.
    pub id: Nid,
    /// The node.
    pub node: crate::state::Node,
    /// `rev`, `created`, `updated`.
    pub local: (u64, u64, u64),
    /// The derived row of a live node.
    pub derived: Option<Row>,
}

/// The data of `State` ([API §15.2]).
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    /// The view's ref; `None` for a commit view.
    pub ref_: Option<String>,
    /// The view's commit.
    pub commit: Option<u64>,
    /// The parts `State.parts` asked for: `content`, `local`, `derived` ([API §15.2]: a part not asked for is null,
    /// and the digests are computed over all three).
    pub parts: [bool; 3],
    /// The schema items, by key.
    pub schema: Vec<(ItemKey, Item)>,
    /// Every node the view holds, by uid.
    pub nodes: Vec<SnapNode>,
}

/// A lease of the runtime snapshot ([API §15.7] `leases`).
#[derive(Clone, Debug, PartialEq)]
pub struct LeaseSnap {
    /// The row.
    pub lease: Lease,
    /// `live`.
    pub live: Live,
}

/// One entry of a result's `markers` ([API §10.8]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkerOut {
    /// `kind`.
    pub kind: markers::MKind,
    /// `id`.
    pub id: Nid,
    /// `ref`: the origin ref's name.
    pub ref_: String,
    /// `commit`: the origin commit.
    pub commit: u64,
    /// `outcome`.
    pub outcome: Option<String>,
    /// `cause`.
    pub cause: markers::Cause,
}

/// The `data` of `LaneOpen` ([API §11.5]): `{"lane","ref","ref_id","fork","binding"}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaneOpenData {
    /// `lane`: the lane node.
    pub lane: Nid,
    /// `ref`: `lane/<name>`.
    pub ref_: String,
    /// `ref_id`.
    pub ref_id: u32,
    /// `fork`: the lane node's commit, which the ref forks from.
    pub fork: u64,
    /// `binding`: the `WorktreeBind` data.
    pub binding: BindData,
}

/// One row of the runtime snapshot's `markers` ([API §15.7]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MarkerSnap {
    /// The row.
    pub marker: markers::Marker,
    /// The origin ref's name.
    pub ref_: String,
    /// `holders` by name, bytewise.
    pub holders: Vec<String>,
    /// `active_on`: the live refs that have not absorbed the marker while it is active, bytewise.
    pub active_on: Vec<String>,
}

/// The data of `Runtime` ([API §15.7]); heads are the client heads' and bindings' ([`crate::heads`]), intents the
/// `FSINTENT` rows of the intent protocol ([API §12.4]; [`crate::links::intent`]).
#[derive(Clone, Debug, PartialEq)]
pub struct RuntimeSnap {
    /// `commit_seq`, `next_id`, `next_anchor`, `fence`, `next_ref_id`.
    pub counters: (u64, u32, u64, u64, u32),
    /// Every ref by id.
    pub refs: Vec<Ref>,
    /// The ref moves no commit carries, with their ref names, in the order they happened.
    pub moves: Vec<(String, RefMove)>,
    /// Every lease that has not ended, by (`#N`, id).
    pub leases: Vec<LeaseSnap>,
    /// Every pair (live ref, task) with `excluded`, by (ref name, `#N`), with the refs that hold it.
    pub exclusions: Vec<(String, Nid, Vec<String>)>,
    /// `refs[].absorbed`: each ref's absorbed vector as the cache keeps it (VR rows), by ref id.
    pub absorbed: BTreeMap<u32, BTreeMap<u32, u64>>,
    /// `markers`, by (`#N`, origin ref name, commit, kind).
    pub markers: Vec<MarkerSnap>,
    /// `heads`, by (kind, key text).
    pub heads: Vec<crate::heads::Head>,
    /// Every idempotency entry within its window, by key.
    pub idem: Vec<([u8; 16], Entry)>,
    /// Every allocated `#N` bound to a uid: (id, uid, ref name, create seq).
    pub alloc: Vec<(Nid, Uid, String, u64)>,
    /// `intents`: every intent of the last `gc.trash-expire` window, open ones always, in the order opened.
    pub intents: Vec<crate::links::IntentRow>,
    /// `dropped`: every dropped body with its reason, by hash ([F06 §8.1]).
    pub dropped: Vec<([u8; 16], crate::bodydrop::DropReason)>,
    /// The quiet flag.
    pub quiet: bool,
}

/// A command's result data by command ([API §6]–§14).
#[derive(Clone, Debug, PartialEq)]
pub enum Data {
    /// No data (family T keeps its members in the envelope).
    None,
    /// `EnvClock`: `wall_ms`, known boot, boot number, `boot_hash`, `boot_ns`.
    Clock(i64, bool, u64, u64, u64),
    /// `EnvSlots`.
    Slots(SlotsResult),
    /// `EnvCrash`.
    Crash(bool),
    /// `EnvTree`.
    Tree(crate::links::TreeData),
    /// `EnvGit`: the repository and its commit count.
    Git(String, usize),
    /// `FileAdd`: each path with its file node and whether the command created it.
    FileAdd(Vec<(crate::value::PathVal, Nid, bool)>),
    /// `FileMv`, `FileRm`, `FileRevert`.
    Intent(Box<crate::links::intent::IntentData>),
    /// `Check`.
    Check(Box<crate::links::verbs::CheckData>),
    /// `Init`: store id, the three init-fixed values, the configuration the command set (canonical forms).
    Init([u8; 16], BTreeMap<String, u64>, BTreeMap<String, String>),
    /// `ConfigSet`, `ConfigUnset`.
    Config(Box<ConfigData>),
    /// `Quiet`.
    Quiet(bool),
    /// `Maintain`: op, ran.
    Maintain(String, bool),
    /// `Schema`: the key texts, bytewise ([API §5.5]).
    Schema(Vec<String>),
    /// `Migrate` ([API §9.9]).
    Migrate {
        /// Changed project declaration keys in bytewise text order.
        items: Vec<String>,
        /// Canonical data owners in numeric order.
        migrated: Vec<Nid>,
    },
    /// `RunOpen`: run, name.
    RunOpen(Nid, String),
    /// `RunClose`: run, status, released leases.
    RunClose(Nid, String, Vec<u64>),
    /// `BranchCreate`: ref, ref id, kind, fork.
    BranchCreate(String, u32, RefKind, Option<u64>),
    /// `BranchDelete`: ref, ref id, `dropped` (commits, completions, deletions; `None` on a replay, which does not
    /// rebuild it, [API §11.2]), released leases.
    BranchDelete(String, u32, Option<(u64, u64, u64)>, Vec<u64>),
    /// `Checkout`.
    Checkout(Box<CheckoutData>),
    /// `WorktreeBind`, `WorktreeUnbind`.
    Bind(Box<BindData>),
    /// `LaneOpen` ([API §11.5]).
    LaneOpen(Box<LaneOpenData>),
    /// `LaneClose` ([API §11.5]): the lane node, its status, the unbound directory.
    LaneClose(Nid, String, Option<String>),
    /// `Gc`: reachable commits, commits that stopped resolving.
    Gc(u64, u64),
    /// `BodyDrop`.
    BodyDrop(Box<crate::bodydrop::BodyDropData>),
    /// `Apply`.
    Apply(Box<crate::apply::ApplyData>),
    /// `State`.
    State(Box<Snapshot>),
    /// `Runtime`.
    Runtime(Box<RuntimeSnap>),
    /// `Query`: the read's result (family R, [LQ/envelope §7]).
    Query(Box<crate::lq::eval::QueryOut>),
    /// `History`: the commits by seq, and the ref moves no commit carries, in the order they happened.
    /// `History` ([API §15.8]): the commits after `since_seq`, then the ref moves no commit carries that lie after it,
    /// each with its ref and `after_seq`.
    History(Vec<Commit>, Vec<(String, RefMove, u64)>),
    /// `Merge`, `MergeContinue`, `Sync`, `Revert`, `CherryPick`.
    Merge(Box<crate::history::MergeData>),
    /// `MergeAbort`: the staging ref deleted.
    MergeAbort(String),
    /// `Undo`.
    Undo(Box<crate::history::UndoData>),
    /// `OpRestore`.
    OpRestore(Box<crate::history::RestoreData>),
}

/// A command's result: the envelope members of families T, W and X ([API §3]) as typed values.
#[derive(Clone, Debug, PartialEq)]
pub struct Reply {
    /// The outcome.
    pub outcome: Outcome,
    /// The exit code.
    pub exit: u8,
    /// `branch`.
    pub branch: Option<String>,
    /// `rev`: the tip seq before the command.
    pub rev: Option<u64>,
    /// `commit`: the created commit, or the tip read.
    pub commit: Option<u64>,
    /// `rev_new`.
    pub rev_new: Option<u64>,
    /// `key`: the explicit key.
    pub key: Option<String>,
    /// `lease`: the presented lease.
    pub lease: Option<String>,
    /// `statements`.
    pub statements: Vec<StmtResult>,
    /// `affected.ready`: the newly ready ids (§5.8).
    pub ready: Vec<Nid>,
    /// `affected.other`.
    pub other: Vec<Nid>,
    /// The created commit's net changeset (the `diff` rows of §5.7).
    pub diff: Changeset,
    /// `yields`.
    pub yields: Vec<Yield>,
    /// `warnings` (codes).
    pub warnings: Vec<String>,
    /// `markers` ([API §10.8]): the `settled`, `deleted` and `cleared` entries the command's commits and ref moves
    /// wrote, by (`#N`, origin ref name, commit, kind); family W carries them in `data.markers`.
    pub markers: Vec<MarkerOut>,
    /// The command's data.
    pub data: Data,
    /// `hints` ([F19 §8.2] row 9, §12.3): (class, text), present when non-empty; family T carries them after
    /// `yields` ([API §3.3]).
    pub hints: Vec<(String, String)>,
    /// The refusal of a `refused` outcome.
    pub error: Option<Refusal>,
    /// The target-set digest of an LQ block's `MATCH … EXPECT` statements ([LQ/envelope §9.4]; `targets:` of a `DRY`).
    pub targets: Option<[u8; 16]>,
}

impl Reply {
    /// A successful reply with its data and every other member empty.
    pub(crate) fn ok(data: Data) -> Reply {
        Reply {
            outcome: Outcome::Ok,
            exit: 0,
            branch: None,
            rev: None,
            commit: None,
            rev_new: None,
            key: None,
            lease: None,
            statements: Vec::new(),
            ready: Vec::new(),
            other: Vec::new(),
            diff: Changeset::new(),
            yields: Vec::new(),
            warnings: Vec::new(),
            markers: Vec::new(),
            data,
            hints: Vec::new(),
            error: None,
            targets: None,
        }
    }

    /// A refused reply.
    pub fn refused(e: Refusal) -> Reply {
        let mut r = Reply::ok(Data::None);
        r.outcome = Outcome::Refused;
        r.exit = e.exit;
        r.error = Some(e);
        r
    }
}

/// The store-wide allocation: `#N` ↔ uid with the node's `CREATOR`, the ref it was created on and the creating seq
/// ([F11 §9]; I1, I35′).
#[derive(Clone, Debug, Default)]
pub struct AllocTable {
    /// `#N` → (uid, creator, ref name, create seq).
    pub rows: BTreeMap<Nid, (Uid, Creator, String, u64)>,
    /// uid → `#N`.
    pub uidx: BTreeMap<Uid, Nid>,
    /// `#N` → uid, for the binder.
    pub uids: BTreeMap<Nid, Uid>,
}

impl Alloc for AllocTable {
    fn uid(&self, n: Nid) -> Uid {
        self.rows
            .get(&n)
            .map(|r| r.0)
            .unwrap_or_else(|| panic!("{n} is not allocated"))
    }
    fn creator(&self, n: Nid) -> Creator {
        self.rows.get(&n).map(|r| r.1.clone()).unwrap_or_default()
    }
    fn nid(&self, u: Uid) -> Option<Nid> {
        self.uidx.get(&u).copied()
    }
}

/// The store after `Init` ([API §8.1]).
#[derive(Clone, Debug)]
pub struct Inited {
    /// The seed.
    pub seed: u64,
    /// The store id ([API §17.3]).
    pub store_id: [u8; 16],
    /// The three init-fixed values.
    pub init: BTreeMap<String, u64>,
    /// The store keys `Init` set, canonical values.
    pub config: BTreeMap<String, String>,
    /// `default-branch`.
    pub default_branch: String,
    /// `idempotency.retention` and `idempotency.default-window`.
    pub windows: Windows,
}

/// The reference model's store: every part of the logical store of [API §2.4].
#[derive(Clone, Debug)]
pub struct Store {
    /// The injected environment.
    pub env: Env,
    /// This store is the copy a `DRY` run commits its block on to report `affected` ([50 §3.10] item 9): the copy's
    /// run is the dry run's, so it keeps the dry run's permission under `dry-targets` (WQ-005).
    pub(crate) dry_copy: bool,
    /// Set by `Init`.
    pub inited: Option<Inited>,
    /// The kernel's configuration.
    pub cfg: KernelCfg,
    /// The simulated configuration files and the `init`-recorded values ([CFG §2.1]; [API §8.2]).
    pub conf: Conf,
    /// Commits and refs.
    pub dag: Dag,
    /// The allocation.
    pub alloc: AllocTable,
    /// `HEAD.next_id`.
    pub next_id: u32,
    /// `HEAD.next_anchor`.
    pub next_anchor: u64,
    /// `HEAD.fence`.
    pub fence: u64,
    /// `commit_seq`.
    pub commit_seq: u64,
    /// `next_ref_id`.
    pub next_ref_id: u32,
    /// `LEASES`.
    pub leases: BTreeMap<u64, Lease>,
    /// `MARKERS`, `MARKERS_OLD` and the absorbed vectors.
    pub markers: Markers,
    /// The change feed.
    pub feed: Feed,
    /// `HEADS`: client heads and bindings.
    pub heads: Heads,
    /// The commits a `Gc` dropped: they stop resolving ([API §8.5]).
    pub pruned: BTreeSet<u64>,
    /// The store's set of dropped bodies, by body hash ([F06 §8.1] DB-1), which every merge reads
    /// ([`crate::merge::Ctx::dropped`]) and every reader of a body consults (DB-6); `BodyDrop` fills it
    /// ([`crate::bodydrop`]).
    pub dropped: BTreeSet<[u8; 16]>,
    /// The reason of each hash of [`Store::dropped`] ([F06 §8.1] DB-2), with the same keys: `BodyDrop` writes both.
    pub drop_reasons: BTreeMap<[u8; 16], crate::bodydrop::DropReason>,
    /// The refs some of whose moves a `Gc` run no longer holds, with the newest move dropped ([F12 §3.5]; [API §11.11]
    /// `OpRestore`'s second E301).
    pub(crate) moves_dropped: BTreeMap<u32, crate::dag::RefMove>,
    /// `IDEM`.
    pub idem: idem::Table,
    /// The HLC sequence.
    pub hlc: Hlc,
    /// `HEAD.flags.quiet`.
    pub quiet: bool,
    /// The stream position of the running command.
    pub n: u64,
    /// `EnvCrash in-next` armed.
    pub crash_next: bool,
    /// The store without the interrupted command, kept for the harness to adopt ([API §6.7]).
    pub without: Option<Box<Store>>,
    /// For an interrupted bulk-class command, the third candidate: the store without the command but with its durable
    /// reservation, so `next_id` and `next_anchor` stand where the applied candidate leaves them ([API §6.7], §9.10).
    pub reserved: Option<Box<Store>>,
    /// The from-scratch derived rows of the live refs' tips, by commit, so a write computes its parent's rows once.
    pub(crate) rows: BTreeMap<u64, Rc<BTreeMap<Nid, Row>>>,
    /// The result data of every merge-family commit, by its seq, that a replay rebuilds ([API §7.5]).
    pub(crate) vcs_results: BTreeMap<u64, crate::history::MergeData>,
    /// `moves_back` of every `undo` `RefUpdate`, by (ref id, the move's HLC) ([API §11.11]).
    pub(crate) moves_back: BTreeMap<(u32, u64), u32>,
    /// R4's environment and runtime rows: the simulated trees and git histories, `FILEOBS`, `PENDING`, `TREES`,
    /// `FPRINT`, `PREFIXEV`, `DIRMAP`, `FSINTENT` and the anchors' `aN` ([`crate::links`]).
    pub files: crate::links::Files,
    /// Of every `op restore` `RefUpdate`, by (ref id, the move's HLC): its `restore_seq` ([F05 §9.2] field 10) and
    /// whether it deleted the ref, which a later `op restore` replays ([API §11.11]).
    pub(crate) restores: BTreeMap<(u32, u64), (u64, bool)>,
}

impl Default for Store {
    fn default() -> Store {
        Store::new()
    }
}

/// A block of the write path: data-level statements ([API §9.2]) or an LQ block ([API §9.1] `lq`).
#[derive(Clone, Copy)]
pub(crate) enum Block<'b> {
    /// Data-level statements.
    Data(&'b [Stmt]),
    /// A migration's already-admitted catalog and ordered data block.
    Migration(&'b Schema, &'b [MigrationStmt]),
    /// An LQ block.
    Lq(&'b crate::lq::eval::txrun::LqBlock),
}

/// How a write through [`Store::tx`] is keyed.
#[derive(Clone)]
pub(crate) enum Keying {
    /// By the block: the payload is `H` of its LQ form, looked up inside the write path ([API §7.3]).
    Block,
    /// By a family-W command that looked its key up already: its key, its payload `payload(c)`, the command's name
    /// and its `stmt_sym` ([API §10.7]: `stmt_origin` `verb`, no `stmt_hash`).
    Given {
        key: Option<([u8; 16], bool)>,
        payload: [u8; 16],
        cmd: &'static str,
        sym: &'static str,
    },
}

/// What a write's group does after its statements, besides them.
#[derive(Clone)]
pub(crate) enum After {
    /// Nothing.
    Nothing,
    /// `RunClose`: every lease scoped to the run is released (reason 7, LE-004).
    RunClose(Nid),
    /// `--move-lease <ref>` ([AR §5a.4]; [API §4.3] row 3): the presented task lease moves to the explicit branch, a
    /// `Lease` record of event 3 with mask bit 1 ([F05 §9.4]) in the command's group, with the warning `lease_moved`.
    MoveLease(String),
    /// `Apply` ([API §9.4]): the verb row that admits the batch (`apply-from` with results, else `apply-batch`), and
    /// step 4's run-scoped leases to release (reason 6, LE-003); the commit's `stmt_origin` is `tx` and its
    /// `stmt_sym` `apply`.
    Apply {
        /// The `role-verbs` row.
        verb: &'static str,
        /// The run-scoped leases the batch names.
        release: Vec<u64>,
    },
}

/// The payload of a non-`TX` keyed command, over `args′` ([API §7.3]).
fn cmd_payload(name: &str, args: BTreeMap<String, Cj>) -> [u8; 16] {
    idem::payload(name, &args)
}

/// A parameter value as canonical JSON ([API §5.6]).
fn p_cj(v: &P) -> Cj {
    match v {
        P::Null => Cj::Null,
        P::Bool(b) => Cj::Bool(*b),
        P::Int(i) => Cj::Int(*i),
        P::Float(x) => Cj::F64(*x),
        P::Text(s) => Cj::Str(s.clone()),
        P::List(v) => Cj::Arr(v.iter().map(p_cj).collect()),
    }
}

type ProjectCommit<'a> = dyn Fn(&str, &str, &str) -> Res<[u8; 32]> + 'a;

struct MigrationProjection<'a> {
    base: &'a State,
    schema: &'a Schema,
    visible: BTreeMap<Nid, Uid>,
    by_uid: BTreeMap<Uid, Nid>,
    locals: BTreeMap<Nid, String>,
    names: BTreeMap<String, Nid>,
    next_id: u32,
    random: u32,
    seed: u64,
    command: u64,
    original_creates: Option<std::vec::IntoIter<(Nid, Uid)>>,
    commit: &'a ProjectCommit<'a>,
}

impl MigrationProjection<'_> {
    fn uid_text(&self, n: Nid) -> String {
        self.visible
            .get(&n)
            .map_or_else(|| n.to_string(), |u| format!("#u:{}", u.hex()))
    }

    fn target(&self, t: &Target) -> Cj {
        Cj::Str(match t {
            Target::Id(n) => self.uid_text(*n),
            _ => target_text(t),
        })
    }

    fn kind(&self, t: &Target) -> Option<&str> {
        let n = match t {
            Target::Id(n) => *n,
            Target::Uid(u) => *self.by_uid.get(u)?,
            Target::Var(v) => *self.names.get(v)?,
        };
        self.locals
            .get(&n)
            .map(String::as_str)
            .or_else(|| self.base.nodes.get(&n).map(|x| x.kind.as_str()))
    }

    fn create(&mut self, kind: &str, name: Option<&str>) {
        let allocated = match &mut self.original_creates {
            Some(original) => original.next(),
            None if self.next_id != u32::MAX => {
                let uid = tx::draft_uid(self.seed, self.command, self.random, |u| {
                    self.by_uid.contains_key(&u)
                });
                self.random += 1;
                Some((Nid(self.next_id), uid))
            }
            None => None,
        };
        if let Some((n, uid)) = allocated {
            self.next_id = self.next_id.max(n.0.saturating_add(1));
            self.visible.insert(n, uid);
            self.by_uid.insert(uid, n);
            self.locals.insert(n, kind.to_owned());
            if let Some(name) = name {
                self.names.insert(name.to_owned(), n);
            }
        }
    }

    fn commit_value(&self, field: &str, coordinate: &str, text: &str) -> Res<Cj> {
        (self.commit)(field, coordinate, text).map(|id| {
            crate::schema::value_cj(&crate::value::Value::Commit(id), &|n| self.uid_text(n))
        })
    }

    fn fields(
        &self,
        kind: Option<&str>,
        fields: &[(String, P)],
        index: usize,
        removing: bool,
    ) -> Res<Cj> {
        use crate::schema::{Ty, value_cj};
        let mut ordered: Vec<_> = fields.iter().collect();
        ordered.sort_by(|(a, _), (b, _)| a.cmp(b));
        let mut projected = BTreeMap::new();
        for (field, value) in ordered {
            let transition = tx::transition_input(field, value)?;
            let declaration = kind.and_then(|kind| {
                if removing && *value == P::Null {
                    tx::migration_removal_field(self.schema, &self.base.schema, kind, field, true)
                } else {
                    self.schema.field(kind, field)
                }
            });
            let canonical = match declaration {
                Some(decl) if *value != P::Null && transition.is_none() => match decl.ty {
                    Ty::Commit => {
                        let text = tx::commit_field_text(field, value)?;
                        let name = Cj::Str(field.clone()).text();
                        self.commit_value(field, &format!("stmts[{index}].fields[{name}]"), &text)?
                    }
                    Ty::Ref => {
                        let bound = tx::node_ref_value(value, field, &self.by_uid, self.next_id)?;
                        value_cj(&bound, &|n| self.uid_text(n))
                    }
                    Ty::Counter => p_cj(value),
                    _ => {
                        tx::check_field_input(decl, value)?;
                        p_cj(value)
                    }
                },
                _ => p_cj(value),
            };
            projected.insert(field.clone(), canonical);
        }
        Ok(Cj::Map(projected))
    }

    fn position(&self, pos: &tx::Position) -> Cj {
        match pos {
            tx::Position::First => Cj::Str("first".into()),
            tx::Position::Last => Cj::Str("last".into()),
            tx::Position::Before(t) => Cj::Obj(vec![("before".into(), self.target(t))]),
            tx::Position::After(t) => Cj::Obj(vec![("after".into(), self.target(t))]),
        }
    }

    fn procedure_arg(&self, proc: &str, arg: &str, value: &P) -> Cj {
        let node = |v: &P| {
            let target = match v {
                P::Text(s) => tx::parse_node(s),
                P::Int(i) => u32::try_from(*i)
                    .ok()
                    .filter(|n| *n != 0)
                    .map(|n| Target::Id(Nid(n))),
                _ => None,
            };
            target.as_ref().map_or_else(|| p_cj(v), |t| self.target(t))
        };
        match (proc, arg, value) {
            ("tx.claim", "ids", P::List(ids)) => Cj::Arr(ids.iter().map(node).collect()),
            ("tx.claim", "scope", _) | ("tx.complete", "id", _) => node(value),
            _ => p_cj(value),
        }
    }

    fn resolution(&self, key: &str, take: &tx::Take, index: usize) -> Res<Vec<(String, Cj)>> {
        use crate::schema::{Ty, value_cj};

        let typed_field =
            match tx::parse_resolution_key(self.schema, key, |n| self.kind(&Target::Id(n))) {
                Some(Key::Node(n, crate::state::Aspect::Field(field)))
                    if self
                        .kind(&Target::Id(n))
                        .and_then(|kind| self.schema.field(kind, &field))
                        .is_some_and(|decl| decl.ty == Ty::Commit) =>
                {
                    Some(field)
                }
                _ => None,
            };
        let parse = |s: &str| s.strip_prefix('#').unwrap_or(s).parse().ok().map(Nid);
        let uid = |s: &str| {
            parse(s)
                .and_then(|n| self.visible.get(&n))
                .map_or_else(|| s.to_owned(), |u| format!("#u:{}", u.hex()))
        };
        let mut ty = None;
        let key = if let Some(rest) = key.strip_prefix("edge:") {
            match rest.split(':').collect::<Vec<_>>().as_slice() {
                [src, kind, dst] => format!("edge:{}:{kind}:{}", uid(src), uid(dst)),
                _ => key.to_owned(),
            }
        } else if let Some((id, field)) = key.split_once('.') {
            ty = parse(id)
                .and_then(|n| self.kind(&Target::Id(n)))
                .and_then(|k| self.schema.field(k, field))
                .map(|f| f.ty);
            format!("{}.{field}", uid(id))
        } else {
            key.to_owned()
        };
        let (member, value) = match take {
            tx::Take::Ours => ("take", Cj::Str("ours".into())),
            tx::Take::Theirs => ("take", Cj::Str("theirs".into())),
            tx::Take::Base => ("take", Cj::Str("base".into())),
            tx::Take::Value(v) => {
                let value = match typed_field {
                    Some(field) if *v != P::Null => {
                        let text = tx::commit_field_text(&field, v)?;
                        self.commit_value(&field, &format!("stmts[{index}].value"), &text)?
                    }
                    _ if ty == Some(Ty::Ref) => {
                        tx::node_ref_value(v, "reference", &self.by_uid, self.next_id)
                            .map_or_else(|_| p_cj(v), |v| value_cj(&v, &|n| self.uid_text(n)))
                    }
                    _ => p_cj(v),
                };
                ("value", value)
            }
            tx::Take::Repoint(t) => ("repoint", self.target(t)),
            tx::Take::Drop => ("drop", Cj::Bool(true)),
        };
        Ok(vec![("key".into(), Cj::Str(key)), (member.into(), value)])
    }

    fn stmt(&mut self, stmt: &MigrationStmt, index: usize) -> Res<Cj> {
        let mut out = Vec::new();
        let mut emit = |name: &str, v| out.push((name.to_owned(), v));
        let s = |t: &str| Cj::Str(t.into());
        let op = match stmt {
            MigrationStmt::DefineQuery(text) => {
                emit("text", s(text));
                "define_query"
            }
            MigrationStmt::DropQuery(name) => {
                emit("name", s(name));
                "drop_query"
            }
            MigrationStmt::Graph(stmt) => match stmt {
                Stmt::Create {
                    name,
                    kind,
                    fields,
                    body,
                    under,
                    position,
                    edges_out,
                    edges_in,
                } => {
                    self.create(kind, name.as_deref());
                    if let Some(n) = name {
                        emit("as", s(n));
                    }
                    emit("kind", s(kind));
                    if !fields.is_empty() {
                        emit("fields", self.fields(Some(kind), fields, index, false)?);
                    }
                    if let Some(body) = body {
                        emit("body", s(body));
                    }
                    if let Some(t) = under {
                        emit("under", self.target(t));
                    }
                    if let Some(p) = position {
                        emit("position", self.position(p));
                    }
                    for (member, end, rows) in [
                        ("edges_out", "dst", edges_out),
                        ("edges_in", "src", edges_in),
                    ] {
                        if !rows.is_empty() {
                            emit(
                                member,
                                Cj::Arr(
                                    rows.iter()
                                        .map(|(k, t)| {
                                            Cj::Obj(vec![
                                                ("kind".into(), s(k)),
                                                (end.into(), self.target(t)),
                                            ])
                                        })
                                        .collect(),
                                ),
                            );
                        }
                    }
                    "create"
                }
                Stmt::Set {
                    target,
                    fields,
                    incr,
                    body,
                    guard,
                } => {
                    emit("target", self.target(target));
                    if !fields.is_empty() {
                        emit(
                            "fields",
                            self.fields(self.kind(target), fields, index, true)?,
                        );
                    }
                    if !incr.is_empty() {
                        emit(
                            "incr",
                            Cj::Map(incr.iter().map(|(k, d)| (k.clone(), Cj::Int(*d))).collect()),
                        );
                    }
                    if let Some(body) = body {
                        emit("body", body.as_deref().map_or(Cj::Null, s));
                    }
                    if let Some(guard) = guard {
                        let mut members = Vec::new();
                        if let Some(r) = guard.if_rev {
                            members.push(("if_rev".into(), Cj::Int(r as i64)));
                        }
                        if let Some(t) = &guard.if_status {
                            members.push(("if_status".into(), s(t)));
                        }
                        if let Some(h) = &guard.if_holder {
                            members.push(("if_holder".into(), s(h)));
                        }
                        emit("guard", Cj::Obj(members));
                    }
                    "set"
                }
                Stmt::Patch {
                    target,
                    remove,
                    add,
                } => {
                    emit("target", self.target(target));
                    emit("remove", s(remove));
                    emit("add", s(add));
                    "patch"
                }
                Stmt::Link { src, kind, dst, .. } | Stmt::Unlink { src, kind, dst } => {
                    emit("src", self.target(src));
                    emit("kind", s(kind));
                    emit("dst", self.target(dst));
                    match stmt {
                        Stmt::Link { pinned, .. } => {
                            if let Some(pin) = pinned {
                                let value = match tx::link_edge(self.schema, kind)? {
                                    Some(edge) => {
                                        tx::link_pin(edge, Some(pin))?;
                                        self.commit_value(
                                            "pinned",
                                            &format!("stmts[{index}].pinned"),
                                            pin,
                                        )?
                                    }
                                    None => Cj::Str(pin.clone()),
                                };
                                emit("pinned", value);
                            }
                            "link"
                        }
                        _ => "unlink",
                    }
                }
                Stmt::Move {
                    target,
                    under,
                    position,
                } => {
                    emit("target", self.target(target));
                    emit("under", under.as_ref().map_or(Cj::Null, |t| self.target(t)));
                    if let Some(p) = position {
                        emit("position", self.position(p));
                    }
                    "move"
                }
                Stmt::Reopen { target, reason } => {
                    emit("target", self.target(target));
                    emit("reason", s(reason));
                    "reopen"
                }
                Stmt::Delete {
                    target,
                    policy,
                    replaced_by,
                    release,
                    reason,
                } => {
                    emit("target", self.target(target));
                    if let Some(p) = policy {
                        emit("policy", s(p));
                    }
                    if let Some(t) = replaced_by {
                        emit("replaced_by", self.target(t));
                    }
                    emit("release", Cj::Bool(*release));
                    if let Some(r) = reason {
                        emit("reason", s(r));
                    }
                    "delete"
                }
                Stmt::Resolve { key, take } => {
                    out = self.resolution(key, take, index)?;
                    "resolve"
                }
                Stmt::Call { proc, args } => {
                    emit("proc", s(proc));
                    emit(
                        "args",
                        Cj::Map(
                            args.iter()
                                .map(|(k, v)| (k.clone(), self.procedure_arg(proc, k, v)))
                                .collect(),
                        ),
                    );
                    "call"
                }
            },
        };
        out.insert(0, ("op".into(), s(op)));
        Ok(Cj::Obj(out))
    }
}

/// N(m) of [F07 §5.1] with the refusals of §5.2 (`bad_value`, exit 2): U+0000; CR LF and every remaining CR become
/// LF; the bytes HT, VT, FF and SP are stripped from the end of every line; every trailing LF is removed; the result is
/// at most 65,535 bytes and its last paragraph does not begin with `Klotho-`. The empty result is the absent message.
// spec: [F07 §5.1]
// spec: [F07 §5.2]
pub fn normalize_message(m: &str) -> Res<String> {
    crate::canon::normalise_message(m)
}

pub(crate) type MergeContinueObserver<'a> = &'a mut dyn FnMut(&[crate::merge::Violation]);

impl Store {
    /// A stream at its start: the initial environment and no store.
    pub fn new() -> Store {
        Store {
            env: Env::default(),
            dry_copy: false,
            inited: None,
            cfg: KernelCfg::default(),
            conf: Conf::default(),
            dag: Dag::default(),
            alloc: AllocTable::default(),
            next_id: 1,
            next_anchor: 1,
            fence: 0,
            commit_seq: 0,
            next_ref_id: 0,
            leases: BTreeMap::new(),
            markers: Markers::default(),
            feed: Feed::default(),
            heads: Heads::default(),
            pruned: BTreeSet::new(),
            dropped: BTreeSet::new(),
            drop_reasons: BTreeMap::new(),
            moves_dropped: BTreeMap::new(),
            idem: idem::Table::default(),
            hlc: Hlc::default(),
            quiet: false,
            n: 0,
            crash_next: false,
            without: None,
            reserved: None,
            rows: BTreeMap::new(),
            vcs_results: BTreeMap::new(),
            moves_back: BTreeMap::new(),
            restores: BTreeMap::new(),
            files: crate::links::Files::default(),
        }
    }

    /// Runs one command of the stream ([API §2.1]) and returns its result.
    pub fn run(&mut self, cmd: &Cmd, ctx: &Ctx) -> Reply {
        self.run_with_merge_continue_observer(cmd, ctx, None)
    }

    /// Runs one command and lends the original ordered violations of a fresh continuation of a staged merge.
    ///
    /// The callback runs synchronously once if that continuation reaches projection, including dry runs and empty
    /// results. Keep the callback non-panicking and associate any saved observations with the returned reply.
    /// Landing can still fail after the callback.
    pub fn run_with_merge_continue_violations(
        &mut self,
        cmd: &Cmd,
        ctx: &Ctx,
        observe: &mut dyn FnMut(&[crate::merge::Violation]),
    ) -> Reply {
        self.run_with_merge_continue_observer(cmd, ctx, Some(observe))
    }

    fn run_with_merge_continue_observer(
        &mut self,
        cmd: &Cmd,
        ctx: &Ctx,
        observe: Option<MergeContinueObserver<'_>>,
    ) -> Reply {
        self.n += 1;
        let write = !matches!(
            cmd,
            Cmd::EnvClock(_)
                | Cmd::EnvSlots(_)
                | Cmd::EnvCrash { .. }
                | Cmd::EnvTree { .. }
                | Cmd::EnvGit { .. }
                | Cmd::State { .. }
                | Cmd::Runtime
                | Cmd::History { .. }
                | Cmd::Query { .. }
                | Cmd::Sync { check: true, .. }
        );
        if write && self.crash_next {
            // EnvCrash in-next: the next write command is applied, its result is `outcome_unknown`, and the store
            // without it is kept for the harness to adopt ([API §6.7]).
            self.crash_next = false;
            let mut before = self.clone();
            before.without = None;
            before.reserved = None;
            let bulk = bulk_class(cmd, ctx) || self.moves_a_directory(cmd, ctx);
            let _ = self.dispatch(cmd, ctx, None);
            self.reserved = bulk.then(|| {
                let mut r = before.clone();
                r.next_id = self.next_id;
                r.next_anchor = self.next_anchor;
                Box::new(r)
            });
            self.without = Some(Box::new(before));
            return Reply::refused(
                Refusal::new(
                    "outcome_unknown",
                    7,
                    "outcome unknown: re-run with the same key or check moirai changes",
                )
                .key("key", ctx.key.clone()),
            );
        }
        match self.dispatch(cmd, ctx, observe) {
            Ok(r) => r,
            Err(e) => Reply::refused(e),
        }
    }

    /// Adopts the candidate without the command an `EnvCrash in-next` interrupted ([API §6.7]).
    pub fn adopt_without(&mut self) {
        if let Some(w) = self.without.take() {
            let n = self.n;
            *self = *w;
            self.n = n;
        }
    }

    /// Adopts the candidate of an interrupted bulk-class command whose durable reservation survived without its commit
    /// ([API §6.7]): the reserved `#N`s and `aN`s are skipped for good ([F11 §9.1]); nothing else of the command
    /// applies. Without such a candidate this is [`Store::adopt_without`].
    pub fn adopt_reserved(&mut self) {
        match self.reserved.take() {
            Some(r) => {
                let n = self.n;
                *self = *r;
                self.n = n;
            }
            None => self.adopt_without(),
        }
    }

    fn dispatch(
        &mut self,
        cmd: &Cmd,
        ctx: &Ctx,
        observe: Option<MergeContinueObserver<'_>>,
    ) -> Res<Reply> {
        match cmd {
            Cmd::EnvClock(a) => {
                self.env.clock(a);
                Ok(Reply::ok(Data::Clock(
                    self.env.wall_ms,
                    !self.env.unknown,
                    self.env.boot_no,
                    self.env.boot_hash(),
                    self.env.boot_ns,
                )))
            }
            Cmd::EnvSlots(a) => Ok(Reply::ok(Data::Slots(self.env.slots(a)))),
            Cmd::EnvTree {
                tree,
                volume,
                caps,
                ops,
            } => self.env_tree(tree, volume.as_deref(), *caps, ops),
            Cmd::EnvGit {
                repo,
                algo,
                commits,
                refs,
                heads,
            } => self.env_git(repo, *algo, commits, refs, heads),
            Cmd::EnvCrash { in_next } => {
                if *in_next {
                    self.crash_next = true;
                } else {
                    self.env.crash();
                }
                Ok(Reply::ok(Data::Crash(*in_next)))
            }
            Cmd::Init {
                seed,
                params,
                default_branch,
                tree,
            } => self.init(*seed, params, default_branch.as_deref(), tree.as_deref()),
            _ if self.inited.is_none() => Err(Refusal::usage("the first store command is Init")),
            Cmd::ConfigSet { key, value, scope } => self.config_set(key, value, *scope),
            Cmd::ConfigUnset { key, scope } => self.config_unset(key, *scope),
            Cmd::Quiet { on } => {
                let caller = self.resolve(ctx, false)?;
                self.rights(&caller, ctx).verb("store-admin")?;
                self.quiet = *on;
                let mut r = Reply::ok(Data::Quiet(*on));
                r.warnings = caller.warnings;
                Ok(r)
            }
            Cmd::Maintain { op, ref_ } => {
                if !["checkpoint", "runtime-fold", "fold", "rollup", "promote"]
                    .contains(&op.as_str())
                {
                    return Err(Refusal::usage_arg(
                        "op",
                        format!("unknown maintenance op {op}"),
                    ));
                }
                match (op.as_str(), ref_) {
                    ("promote", None) => {
                        return Err(Refusal::usage_arg("ref", "promote needs a ref"));
                    }
                    ("promote", Some(r)) if self.dag.live(r).is_none() => {
                        return Err(Refusal::lq("E301", format!("no ref {r}")));
                    }
                    ("promote", Some(_)) => {}
                    (_, Some(_)) => {
                        return Err(Refusal::usage_arg("ref", "ref goes with promote only"));
                    }
                    _ => {}
                }
                // Class I: the model executes nothing ([API §8.4]).
                Ok(Reply::ok(Data::Maintain(op.clone(), false)))
            }
            Cmd::BodyDrop {
                hashes,
                reason,
                note,
                by,
            } => self.body_drop(hashes, reason, note, by.as_deref(), ctx),
            Cmd::Mutation {
                name,
                params,
                message,
                move_lease,
            } => self.mutation(name, params, message, move_lease.as_deref(), ctx),
            Cmd::Tx { stmts, message } => self.tx(
                stmts,
                message,
                ctx,
                None,
                None,
                Keying::Block,
                After::Nothing,
            ),
            Cmd::TxLq { .. } | Cmd::TxIr { .. } => {
                let (lq, params, message, if_targets) = match cmd {
                    Cmd::TxLq {
                        lq,
                        params,
                        message,
                        if_targets,
                    } => (lq.clone(), params, message, if_targets),
                    Cmd::TxIr {
                        tree,
                        params,
                        message,
                        if_targets,
                    } => (
                        // The IR's tree as LQ text: the printer's `parse(print(ast)) == ast` makes it the same block.
                        crate::lq::printer::print_tx(tree, crate::lq::printer::Spelling::Cypher),
                        params,
                        message,
                        if_targets,
                    ),
                    _ => unreachable!("matched above"),
                };
                let (blk, c2, msg) = crate::lq::eval::txrun::prepare(
                    self,
                    &lq,
                    params.clone(),
                    message,
                    if_targets.as_deref(),
                    ctx,
                )?;
                self.tx_block(
                    Block::Lq(&blk),
                    &msg,
                    &c2,
                    None,
                    None,
                    Keying::Block,
                    After::Nothing,
                )
            }
            Cmd::Query {
                input,
                params,
                at,
                mode,
                strict_gql,
                ablations,
            } => {
                let req = crate::lq::eval::QueryReq {
                    input: match input {
                        QueryInput::Lq(t) => crate::lq::eval::Input::Lq(t),
                        QueryInput::Ir(t) => crate::lq::eval::Input::Ast(t),
                        QueryInput::Named(n) => crate::lq::eval::Input::Named(n),
                    },
                    params: params.clone(),
                    at: at.clone(),
                    mode: *mode,
                    strict_gql: *strict_gql,
                    ablations: *ablations,
                };
                let out = self.query(&req, ctx)?;
                let mut r = Reply::ok(Data::None);
                r.exit = out.exit;
                r.branch = out.views.first().and_then(|v| v.branch.clone());
                r.rev = out.views.first().and_then(|v| v.commit);
                r.commit = r.rev;
                r.data = Data::Query(Box::new(out));
                Ok(r)
            }
            Cmd::Schema { items, message } => self.schema(items, message, ctx),
            Cmd::Migrate {
                items,
                stmts,
                message,
            } => self.migrate(items, stmts, message, ctx),
            Cmd::Apply {
                run,
                results,
                stmts,
                message,
            } => self.apply(run.as_deref(), results, stmts, message, ctx),
            Cmd::Claim {
                ids,
                next,
                scope,
                role,
                agent,
                ttl,
                start,
                run,
                session,
            } => {
                let mut args = Vec::new();
                if !ids.is_empty() {
                    args.push((
                        "ids".to_string(),
                        P::List(ids.iter().map(|t| P::Text(target_text(t))).collect()),
                    ));
                }
                if *next {
                    args.push(("next".into(), P::Bool(true)));
                }
                if let Some(s) = scope {
                    args.push(("scope".into(), P::Text(target_text(s))));
                }
                for (k, v) in [("role", role), ("agent", agent)] {
                    if let Some(v) = v {
                        args.push((k.into(), P::Text(v.clone())));
                    }
                }
                if let Some(t) = ttl {
                    args.push(("ttl".into(), t.clone()));
                }
                if *start {
                    args.push(("start".into(), P::Bool(true)));
                }
                if let Some(r) = run {
                    args.push(("run".into(), P::Text(r.clone())));
                }
                if *session {
                    args.push(("session".into(), P::Bool(true)));
                }
                self.procedure("tx.claim", args, ctx)
            }
            Cmd::Heartbeat { lease } => self.procedure(
                "tx.heartbeat",
                vec![("lease".into(), P::Text(lease.clone()))],
                ctx,
            ),
            Cmd::Release { lease } => self.procedure(
                "tx.release",
                vec![("lease".into(), P::Text(lease.clone()))],
                ctx,
            ),
            Cmd::Reclaim { older_than_ms, run } => {
                let mut args = Vec::new();
                if let Some(o) = older_than_ms {
                    args.push(("older_than".into(), P::Int(*o as i64)));
                }
                if let Some(r) = run {
                    args.push(("run".into(), P::Text(r.clone())));
                }
                self.procedure("tx.reclaim", args, ctx)
            }
            Cmd::Complete {
                id,
                outcome,
                summary,
                evidence,
                move_lease,
            } => {
                let mut args = vec![
                    ("id".to_string(), P::Text(target_text(id))),
                    ("outcome".into(), P::Text(outcome.clone())),
                    ("summary".into(), P::Text(summary.clone())),
                ];
                if !evidence.is_empty() {
                    args.push((
                        "evidence".into(),
                        P::List(evidence.iter().map(|e| P::Text(e.clone())).collect()),
                    ));
                }
                self.procedure_moving("tx.complete", args, move_lease.as_deref(), ctx)
            }
            Cmd::RunOpen { name, fields } => self.run_open(name, fields, ctx),
            Cmd::RunClose { name, outcome } => self.run_close(name, outcome, ctx),
            Cmd::BranchCreate { name, from, kind } => {
                self.branch_create(name, from.as_deref(), *kind, ctx)
            }
            Cmd::BranchDelete { name, force } => self.branch_delete(name, *force, ctx),
            Cmd::Checkout { target, branch_new } => {
                self.checkout(target, branch_new.as_deref(), ctx)
            }
            Cmd::WorktreeBind { dir, ref_, replace } => {
                self.worktree_bind(dir, ref_, *replace, ctx)
            }
            Cmd::WorktreeUnbind { dir } => self.worktree_unbind(dir, ctx),
            Cmd::LaneOpen {
                name,
                worktree,
                git_branch,
                base,
            } => self.lane_open(name, worktree, git_branch.as_deref(), base.as_deref(), ctx),
            Cmd::LaneClose { name, mode } => self.lane_close(name, mode.as_deref(), ctx),
            Cmd::Merge {
                src,
                into,
                policy,
                strict,
                base,
                message,
            } => self.merge_cmd(
                src,
                into.as_deref(),
                policy.as_deref(),
                *strict,
                base.as_deref(),
                message,
                ctx,
            ),
            Cmd::MergeContinue { src, into } => {
                self.merge_continue(src.as_deref(), into.as_deref(), ctx, observe)
            }
            Cmd::MergeAbort { src, into } => self.merge_abort(src.as_deref(), into.as_deref(), ctx),
            Cmd::Sync { lane, check } => self.sync_cmd(lane.as_deref(), *check, ctx),
            Cmd::Revert {
                commit,
                onto,
                mainline,
                message,
            } => self.pick_cmd(commit, onto.as_deref(), *mainline, message, true, ctx),
            Cmd::CherryPick {
                commit,
                onto,
                message,
            } => self.pick_cmd(commit, onto.as_deref(), None, message, false, ctx),
            Cmd::Undo { ref_, n, expect } => {
                self.undo_cmd(ref_.as_deref(), n.unwrap_or(1), expect.as_deref(), ctx)
            }
            Cmd::OpRestore { seq } => self.op_restore_cmd(*seq, ctx),
            Cmd::FileAdd { paths, kind, root } => {
                self.file_add(paths, kind.as_deref(), root.as_deref(), ctx)
            }
            Cmd::LinkFile {
                node,
                specs,
                watch,
                planned,
                quote,
                end,
            } => self.link_file(
                node,
                specs,
                watch.as_deref(),
                *planned,
                (quote.as_deref(), end.as_deref()),
                ctx,
            ),
            Cmd::UnlinkFile { node, anchor, path } => {
                self.unlink_file(node, anchor.as_deref(), path.as_deref(), ctx)
            }
            Cmd::FileMv {
                srcs,
                dst,
                git,
                retry_ms,
            } => self.file_mv(srcs, dst, *git, *retry_ms, ctx),
            Cmd::FileRm {
                paths,
                reason,
                replaced_by,
                trash,
                recursive,
                yes,
            } => self.file_rm(
                paths,
                reason.as_deref(),
                replaced_by.as_deref(),
                (*trash, *recursive, *yes),
                ctx,
            ),
            Cmd::FileRevert { commit } => self.file_revert(commit, ctx),
            Cmd::FileRelink { from, to } => self.file_relink(from, to, ctx),
            Cmd::LinksFix {
                target,
                action,
                expect,
                to,
                at,
                same_as,
                reason,
                replaced_by,
                from,
            } => self.links_fix(
                &crate::links::fix::FixArgs {
                    target: target.clone(),
                    action: action.clone(),
                    expect: expect.clone(),
                    to: to.clone(),
                    at: at.clone(),
                    same_as: same_as.clone(),
                    reason: reason.clone(),
                    replaced_by: replaced_by.clone(),
                    from: from.clone(),
                },
                ctx,
            ),
            Cmd::LinksSync {
                scope,
                budget_ms,
                since,
                deep,
                all,
                force,
            } => self.links_sync(
                scope.as_ref(),
                *budget_ms,
                since.as_deref(),
                (*deep, *all, *force),
                ctx,
            ),
            Cmd::Check { id } => self.check(id, ctx),
            Cmd::Gc {
                reflog_expire_ms,
                cruft_delay_ms,
                force,
            } => self.gc(*reflog_expire_ms, *cruft_delay_ms, *force),
            Cmd::State { ref_, at, parts } => {
                let caller = self.resolve(ctx, false)?;
                let mut flags = [parts.is_none(); 3];
                for p in parts.iter().flatten() {
                    let i = ["content", "local", "derived"]
                        .iter()
                        .position(|x| x == p)
                        .ok_or_else(|| Refusal::usage_arg("parts", format!("{p} is not a part")))?;
                    flags[i] = true;
                }
                let (name, commit) = match (ref_, at) {
                    (Some(_), Some(_)) => {
                        return Err(Refusal::usage("State takes ref or at, not both"));
                    }
                    (_, Some(c)) => {
                        if !self.dag.commits.contains_key(c) || self.pruned.contains(c) {
                            return Err(Refusal::lq("E301", format!("no commit s{c}")));
                        }
                        (None, Some(*c))
                    }
                    (r, None) => {
                        let name = r.clone().unwrap_or(caller.branch);
                        let tip = self
                            .dag
                            .live(&name)
                            .ok_or_else(|| Refusal::lq("E301", format!("no ref {name}")))?
                            .tip;
                        (Some(name), tip)
                    }
                };
                let mut snap = self.snapshot(name.as_deref().unwrap_or(""), commit);
                snap.ref_ = name.clone();
                snap.parts = flags;
                let mut reply = Reply::ok(Data::State(Box::new(snap)));
                reply.rev = Some(commit.unwrap_or(0));
                reply.branch = name;
                Ok(reply)
            }
            Cmd::Runtime => Ok(Reply::ok(Data::Runtime(Box::new(self.runtime())))),
            Cmd::History { ref_, since_seq } => {
                let reach: BTreeSet<u64> = match ref_ {
                    Some(r) => {
                        let x = self
                            .dag
                            .live(r)
                            .ok_or_else(|| Refusal::lq("E301", format!("no ref {r}")))?;
                        self.dag.ancestors(x.tip)
                    }
                    None => self.dag.commits.keys().copied().collect(),
                };
                let commits = self
                    .dag
                    .commits
                    .range(since_seq + 1..)
                    .filter(|(s, _)| reach.contains(s) && !self.pruned.contains(s))
                    .map(|(_, c)| c.clone())
                    .collect();
                // [API §15.8]: the moves that lie after commit `since_seq` ([F05 §9.2]), each with `after_seq`, the seq
                // of the newest commit appended before it.
                let after = |m: &RefMove| {
                    self.dag
                        .commits
                        .values()
                        .filter(|c| c.append_hlc < m.hlc)
                        .map(|c| c.seq)
                        .max()
                        .unwrap_or(0)
                };
                let moves = self
                    .dag
                    .moves()
                    .into_iter()
                    .filter(|(n, _)| ref_.as_ref().is_none_or(|r| r == n))
                    .map(|(n, m)| {
                        let a = after(&m);
                        (n, m, a)
                    })
                    .filter(|(_, _, a)| *a >= *since_seq)
                    .collect();
                Ok(Reply::ok(Data::History(commits, moves)))
            }
        }
    }

    /// `Init` ([API §8.1]): the store id of §17.3, the init-fixed values, the validated configuration ([CFG §7.6];
    /// [`config`]), `main` with no commit, and its binding when given an exact registered non-Git tree.
    // spec: [API §8.1]; [F18 §3.5]
    // spec: [API §17.3]
    fn init(
        &mut self,
        seed: u64,
        params: &[String],
        default_branch: Option<&str>,
        tree: Option<&str>,
    ) -> Res<Reply> {
        if self.inited.is_some() {
            return Err(Refusal::usage("a stream holds one Init"));
        }
        let vals = config::parse_init(params, default_branch)?;
        let root = tree
            .filter(|tree| {
                tree.starts_with('/')
                    || tree.starts_with(r"\\")
                    || matches!(tree.as_bytes(), [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic())
            })
            .map(crate::links::canon_abs)
            .filter(|root| {
                crate::r4::path::abspath(root).is_ok()
                    && self.files.fs.trees.contains_key(root)
                    && self.files.git.of_tree(root).is_none()
            });
        let mut t: u32 = 0;
        let store_id = loop {
            let id = blake3_128(&[
                b"klotho-api-store-id-v1",
                &seed.to_le_bytes(),
                &t.to_le_bytes(),
            ]);
            if id != [0; 16] {
                break id;
            }
            t += 1;
        };
        let init: BTreeMap<String, u64> = registry::DEFS
            .iter()
            .filter(|d| config::is_init(d.key))
            .map(|d| (d.key.to_string(), config::number(&vals, d.key)))
            .collect();
        let config: BTreeMap<String, String> = vals
            .iter()
            .filter(|(k, _)| !config::is_init(k))
            .map(|(k, p)| (k.clone(), p.canonical.clone()))
            .collect();
        self.conf = Conf {
            store: config.clone(),
            user: BTreeMap::new(),
            init: registry::DEFS
                .iter()
                .filter(|d| config::is_init(d.key))
                .map(|d| {
                    let v = vals.get(d.key).map_or_else(
                        || registry::default_text(d.key, registry::Proc::Cli).unwrap_or_default(),
                        |p| p.canonical.clone(),
                    );
                    (d.key.to_string(), v)
                })
                .collect(),
            store_id: crate::value::hex(&store_id),
        };
        self.inited = Some(Inited {
            seed,
            store_id,
            init: init.clone(),
            config: config.clone(),
            default_branch: "main".into(),
            windows: Windows::default(),
        });
        self.refresh_cfg();
        self.dag.refs.insert(
            0,
            Ref {
                id: 0,
                name: "main".into(),
                kind: RefKind::Work,
                tip: None,
                ref_seq_next: 1,
                fork: None,
                deleted: false,
                message: None,
                pinned: false,
                moves: Vec::new(),
            },
        );
        self.next_ref_id = 1;
        if let Some(root) = root {
            self.heads.rows.insert(
                (HeadKind::Directory, root.clone()),
                Head {
                    kind: HeadKind::Directory,
                    key: root,
                    target: heads::Target::Ref("main".into()),
                    designated: true,
                    expected_ref: None,
                    base: None,
                    hlc: self.hlc.record(self.env.wall_ms),
                },
            );
        }
        let mut r = Reply::ok(Data::Init(store_id, init, config));
        r.branch = Some("main".into());
        r.rev = Some(0);
        Ok(r)
    }

    /// The env variable of a name, empty counted as unset ([CFG §5.1] rule 2).
    fn env_var<'a>(ctx: &'a Ctx, k: &str) -> Option<&'a str> {
        ctx.env.get(k).map(String::as_str).filter(|v| !v.is_empty())
    }

    /// The caller context resolution of [API §4.2] (CX-1 to CX-9, CX-2 in its order of record through the heads and
    /// bindings, [`crate::context`]) with the refusals of §4.3 rows 1–4; row 6 (a detached head) is the write path's
    /// (`writable`), row 8 (quiet mode) `Gc`'s, row 5 (`tree_mismatch`) the tree-derived writes' of group F
    /// ([`Store::tree_mismatch`]). CX-2's git-worktree hint reads the simulated trees and git histories of `EnvTree`
    /// and `EnvGit` ([API §6.5], §6.6).
    // spec: [API §4.2]
    // spec: [API §4.3]
    // rule: WR-002, WR-003, WR-004, WR-005
    pub fn resolve(&self, ctx: &Ctx, claim: bool) -> Res<Caller> {
        self.resolve_moving(ctx, claim, None)
    }

    /// [`Store::resolve`] for a command with `move_lease` ([API §4.3] row 3): an explicit branch that differs from the
    /// presented task lease's is allowed when `move_lease` names it, with the warning `lease_moved`.
    pub fn resolve_moving(&self, ctx: &Ctx, claim: bool, move_lease: Option<&str>) -> Res<Caller> {
        let mut c = self.resolve_keyed(ctx, claim, move_lease)?;
        match c.pending.take() {
            Some(e) => Err(e),
            None => Ok(c),
        }
    }

    /// The caller of a keyed command: [`Store::resolve_moving`] with §4.3 rows 1–4 held in `pending`, so that the
    /// idempotency lookup runs first ([API §4.3] "The idempotency pre-check comes first", §7.4); for that lookup the
    /// branch (CX-2) takes an ended lease's recorded branch. [`Store::keyed`] raises `pending` when the lookup finds no
    /// entry.
    // spec: [API §4.3]
    pub(crate) fn resolve_keyed(
        &self,
        ctx: &Ctx,
        claim: bool,
        move_lease: Option<&str>,
    ) -> Res<Caller> {
        let mut pending: Option<Refusal> = None;
        let mut warnings = Vec::new();
        // CX-7: the client profile: `ctx.client`, then `MOIRAI_CLIENT`, then `client.profile` when it is not `auto`
        // ([CFG §10.9], class V), then `client_info`; the harness detection decides only without all four, and only
        // then do two harnesses' variables give no session identity.
        let claude_env = Self::env_var(ctx, "CLAUDECODE").is_some()
            || Self::env_var(ctx, "CLAUDE_CODE_SESSION_ID").is_some()
            || Self::env_var(ctx, "AI_AGENT").is_some_and(|v| v.starts_with("claude-code"));
        let codex_env = Self::env_var(ctx, "CODEX_THREAD_ID").is_some();
        let other_env = ["GEMINI_CLI", "CURSOR_AGENT", "AGENT"]
            .iter()
            .any(|k| Self::env_var(ctx, k).is_some());
        let harnesses = [claude_env, codex_env, other_env]
            .iter()
            .filter(|x| **x)
            .count();
        let mut two = false;
        let configured = self.conf.text("client.profile");
        let client: &'static str = match ctx
            .client
            .as_deref()
            .or(Self::env_var(ctx, "MOIRAI_CLIENT"))
            .or(Some(configured.as_str()).filter(|p| !p.is_empty() && *p != "auto"))
        {
            Some("claude") => "claude",
            Some("codex") => "codex",
            Some(_) => "generic",
            None => match ctx.client_info.as_deref() {
                Some("codex-mcp-client") => "codex",
                Some(c) if c.to_ascii_lowercase().contains("claude") => "claude",
                Some(_) => "generic",
                None if harnesses > 1 => {
                    two = true;
                    warnings.push("two_harnesses".to_string());
                    "generic"
                }
                None if claude_env => "claude",
                None if codex_env => "codex",
                None => "generic",
            },
        };
        // CX-4: the session identity; never a MOIRAI_* variable; none when the detection met two harnesses.
        let session = if two {
            None
        } else if let Some(t) = ctx.meta.as_ref().and_then(|m| m.thread_id.clone()) {
            Some(format!("codex:{t}"))
        } else if let Some(s) = ctx.stamp.as_ref().and_then(|s| s.session_id.clone()) {
            Some(format!(
                "{}:{s}",
                if client == "codex" { "codex" } else { "claude" }
            ))
        } else if let Some(t) = Self::env_var(ctx, "CODEX_THREAD_ID") {
            Some(format!("codex:{t}"))
        } else {
            Self::env_var(ctx, "CLAUDE_CODE_SESSION_ID").map(|s| format!("claude:{s}"))
        };
        // The attested thread of CX-9.
        let thread = ctx
            .meta
            .as_ref()
            .and_then(|m| m.thread_id.clone())
            .or_else(|| Self::env_var(ctx, "CODEX_THREAD_ID").map(str::to_string))
            .map(|t| format!("codex:{t}"));
        // CX-1: the presented lease.
        let (lease_text, env_lease) = match (&ctx.lease, Self::env_var(ctx, "MOIRAI_LEASE")) {
            (Some(l), _) => (Some(l.clone()), false),
            (None, Some(l)) => (Some(l.to_string()), true),
            _ => (None, false),
        };
        // §4.3 rows 1 and 2 are held for the lookup; a lease that has ended still names its branch for it.
        let mut ended_branch: Option<String> = None;
        let mut ended_lease: Option<u64> = None;
        let lease = match lease_text {
            None => None,
            Some(t) => match tx::parse_lease(&t) {
                None => {
                    pending = Some(Refusal::e407(
                        Some(t.clone()),
                        None,
                        format!("{t} is not a lease"),
                    ));
                    None
                }
                Some(id) => {
                    let row = self.leases.get(&id);
                    match row.filter(|l| lease::is_live(l, &self.env).is_live()) {
                        None => {
                            pending = Some(Refusal::e407(
                                Some(t.clone()),
                                row.map(|l| l.holder.clone()),
                                format!("lease {t} is lost"),
                            ));
                            ended_branch =
                                row.filter(|l| !l.session_role).map(|l| l.branch.clone());
                            ended_lease = row.map(|l| l.id);
                            None
                        }
                        // §4.3 row 2: an environment lease bound to another thread.
                        Some(l)
                            if env_lease
                                && matches!((l.bound, &thread), (Some(b), Some(th)) if b != blake3_128(&[th.as_bytes()])) =>
                        {
                            pending = Some(Refusal::e407(
                                Some(t.clone()),
                                Some(l.holder.clone()),
                                format!("{t} is bound to another thread; pass your own lease"),
                            ));
                            None
                        }
                        Some(l) => Some(l.clone()),
                    }
                }
            },
        };
        // CX-2: the branch, in the order of record ([`crate::context::CX2`]).
        let lease_branch = lease
            .as_ref()
            .filter(|l| !l.session_role)
            .map(|l| l.branch.clone())
            .or(ended_branch);
        let marker_branch = ctx.marker.as_deref().and_then(|m| {
            m.strip_prefix("moirai:")?
                .split(' ')
                .find_map(|f| f.strip_prefix("branch="))
                .map(str::to_string)
        });
        let default = self
            .inited
            .as_ref()
            .map_or("main".to_string(), |i| i.default_branch.clone());
        let sandbox = ctx
            .meta
            .as_ref()
            .and_then(|m| m.sandbox_cwd.clone())
            .or_else(|| ctx.stamp.as_ref().and_then(|x| x.cwd.clone()));
        let inputs = context::BranchInputs {
            explicit: ctx.branch.clone(),
            lease: lease_branch.clone(),
            sandbox_cwd: sandbox,
            env: Self::env_var(ctx, "MOIRAI_BRANCH").map(str::to_string),
            marker: marker_branch,
            client: ctx
                .client
                .clone()
                .or_else(|| Self::env_var(ctx, "MOIRAI_CLIENT").map(str::to_string)),
            cwd: ctx.cwd.clone(),
            git_top: ctx.cwd.as_deref().and_then(|c| {
                let root = self.files.tree_of(&crate::links::canon_abs(c))?;
                self.files.git.of_tree(&root).map(|_| root)
            }),
            session_key: session
                .as_ref()
                .filter(|_| ctx.door == Door::Mcp)
                .map(|s| format!("session:{s}")),
            default_branch: default,
        };
        let (branch, detached) = match context::resolve_branch(&self.heads, &inputs) {
            crate::heads::Target::Ref(r) => (r, None),
            crate::heads::Target::Detached(c) => (String::new(), Some(c)),
        };
        // §4.3 row 3: a task lease or run-scoped role lease fixes the branch, unless `move_lease` names the explicit
        // branch, which moves the lease there with a warning.
        if let (Some(lb), Some(b), Some(l)) = (&lease_branch, &ctx.branch, &lease)
            && lb != b
        {
            if move_lease == Some(b.as_str()) {
                warnings.push("lease_moved".to_string());
            } else if pending.is_none() {
                pending = Some(Refusal::e407(
                    Some(format!("L-{}", l.id)),
                    Some(l.holder.clone()),
                    format!("--branch {b} differs from lease L-{}'s branch {lb}", l.id),
                ));
            }
        }
        // CX-3: the actor and actor_src.
        let (actor, actor_src) = if let Some(l) = &lease {
            (l.holder.clone(), "lease")
        } else if let Some(t) = ctx.meta.as_ref().and_then(|m| m.thread_id.clone()) {
            (format!("codex:{t}"), "meta")
        } else if let Some(a) = ctx.stamp.as_ref().and_then(|s| s.agent_id.clone()) {
            (format!("claude:{a}"), "stamp")
        } else if let Some(a) = &ctx.agent {
            (a.clone(), "declared")
        } else if let Some(a) = Self::env_var(ctx, "MOIRAI_AGENT") {
            (a.to_string(), "env")
        } else if let Some(t) = Self::env_var(ctx, "CODEX_THREAD_ID") {
            (format!("codex:{t}"), "env")
        } else if let Some(s) = Self::env_var(ctx, "CLAUDE_CODE_SESSION_ID") {
            (format!("session:claude:{s}"), "env")
        } else if let Some(c) = &ctx.client_info {
            (format!("client:{c}"), "client")
        } else if let Some(s) = &session {
            (format!("session:{s}"), "none")
        } else {
            (String::new(), "none")
        };
        // §4.3 row 4: outside Claim, a declared agent that differs from the lease's holder.
        if !claim
            && pending.is_none()
            && let (Some(l), Some(a)) = (&lease, &ctx.agent)
            && *a != l.holder
        {
            pending = Some(Refusal::e407(
                Some(format!("L-{}", l.id)),
                Some(l.holder.clone()),
                format!(
                    "declared agent {a} differs from lease L-{}'s holder {}",
                    l.id, l.holder
                ),
            ));
        }
        // CX-8: the effective role and the narrowing label.
        let presented = lease.as_ref().map(|l| Presented {
            id: l.id,
            task: l.task,
            run: l.run,
            role: l.role.clone(),
            holder: l.holder.clone(),
            session_role: l.session_role,
        });
        let role = policy::effective_role(presented.as_ref(), false);
        let label = policy::narrowing_label(&role, lease.is_some(), ctx.hook_label.as_deref());
        if label.is_some() {
            warnings.push("hook_label_narrowed".to_string());
        }
        // CX-5 and CX-6 read the lane nodes of `main` and the run nodes of the view.
        let main_tip = self.dag.live("main").and_then(|r| r.tip);
        let view_tip = if branch.is_empty() {
            detached
        } else {
            self.dag.live(&branch).and_then(|r| r.tip)
        };
        let lane_tree = lease_branch.as_deref().and_then(|b| {
            let main = self.dag.state_at(main_tip, &self.alloc);
            main.nodes
                .values()
                .find(|x| x.live() && x.kind == "lane" && x.text("store_branch") == Some(b))
                .and_then(|x| match x.fields.get("worktree_path") {
                    // A `path` value under root `abs` ([F08 §9.3] `lane`).
                    Some(crate::value::Value::Path(p)) => Some(p.text.clone()),
                    _ => None,
                })
        });
        let tree = context::resolve_tree(
            ctx.tree.as_deref(),
            ctx.meta.as_ref().and_then(|m| m.sandbox_cwd.as_deref()),
            ctx.stamp.as_ref().and_then(|x| x.cwd.as_deref()),
            lane_tree.as_deref(),
            ctx.cwd.as_deref(),
        );
        let run_model = {
            let view = self.dag.state_at(view_tip, &self.alloc);
            lease
                .as_ref()
                .and_then(|l| l.run)
                .and_then(|r| view.nodes.get(&r).cloned())
                .or_else(|| {
                    let name = Self::env_var(ctx, "MOIRAI_RUN")?;
                    view.nodes
                        .values()
                        .find(|x| x.live() && x.kind == "run" && x.text("title") == Some(name))
                        .cloned()
                })
                .and_then(|x| x.text("model").map(str::to_string))
        };
        let model = context::resolve_model(
            run_model.as_deref(),
            ctx.marker.as_deref(),
            ctx.model.as_deref().or(Self::env_var(ctx, "MOIRAI_MODEL")),
            None,
            ctx.hook_model.as_deref(),
        );
        let profile = crate::profile::model_profile(&self.conf, model.as_deref(), client);
        Ok(Caller {
            lease: lease.map(|l| l.id),
            env_lease,
            branch,
            detached,
            tree,
            model,
            profile,
            actor,
            actor_src,
            session,
            client,
            role,
            label,
            thread,
            warnings,
            pending,
            ended_lease,
        })
    }

    pub(crate) fn rights(&self, c: &Caller, ctx: &Ctx) -> Rights {
        let presented = c
            .lease
            .and_then(|id| self.leases.get(&id))
            .map(|l| Presented {
                id: l.id,
                task: l.task,
                run: l.run,
                role: l.role.clone(),
                holder: l.holder.clone(),
                session_role: l.session_role,
            });
        Rights {
            role: c.role.clone(),
            label: c.label.clone(),
            surface: if ctx.door == Door::Mcp {
                Surface::Mcp
            } else {
                Surface::Cli
            },
            lease: presented,
            actor: Some(c.actor.clone()).filter(|a| !a.is_empty()),
            owner_attested: false,
            acceptor: None,
            // The policy data of the caller's view: its `policy` items over the defaults ([CFG §10.13]).
            data: PolicyData::of(
                &self
                    .dag
                    .state_at(self.dag.live(&c.branch).and_then(|r| r.tip), &self.alloc)
                    .schema,
            ),
            confirm_roles: crate::links::confirm_rights(&self.conf),
            knowledge_strict: self.cfg.knowledge_strict,
        }
    }

    /// §4.3 row 7: the ref the command writes must be writable — not a tag, an `import/*` or `orphans/*` ref, and a
    /// staging `merge/*` ref only for `RESOLVE` ([50 §3.9] item 6; [RULES/status-machines] BM-003).
    pub(crate) fn writable(&self, branch: &str, resolve_only: bool) -> Res<RefKind> {
        if branch.is_empty() {
            // §4.3 row 6: a detached client head is read-only; a write needs `branch_new`.
            return Err(Refusal::lq(
                "E305",
                "the view is a detached client head: read-only; check out a branch or use branch_new",
            ));
        }
        let r = self
            .dag
            .live(branch)
            .ok_or_else(|| Refusal::lq("E301", format!("no ref {branch}")))?;
        match r.kind {
            RefKind::Tag | RefKind::Import | RefKind::Orphans => {
                Err(Refusal::lq("E305", format!("{branch} is a read-only view")))
            }
            RefKind::Merge if !resolve_only => Err(Refusal::lq(
                "E305",
                format!("{branch} is a staging ref: read-only except RESOLVE"),
            )),
            k => Ok(k),
        }
    }

    pub(crate) fn windows(&self) -> Windows {
        self.inited.as_ref().map(|i| i.windows).unwrap_or_default()
    }

    /// The key of a command that takes an explicit key only ([API §7.1]: `LinksSync`, `Sync`, `Merge`, `MergeContinue`
    /// and `Undo`, whose effect depends on tips their arguments do not name).
    // spec: [API §7.1]
    pub(crate) fn explicit_key(ctx: &Ctx) -> Option<([u8; 16], bool)> {
        ctx.key.as_ref().map(|k| (idem::explicit_key(k), false))
    }

    /// The idempotency key of a keyed command ([API §7.1], §7.2): the explicit key, else the default key unless
    /// `no_dedupe`. The default key hashes s (the session), a (`codex:` + `ctx.meta.threadId`, else `claude:` +
    /// `ctx.stamp.agent_id`, else the resolved actor, CX-3), b (`branch`, the command's branch, §7.4) and the payload.
    // spec: [API §7.2]
    pub(crate) fn key_of(
        &self,
        ctx: &Ctx,
        c: &Caller,
        branch: &str,
        payload: &[u8; 16],
    ) -> Option<([u8; 16], bool)> {
        if let Some(k) = &ctx.key {
            return Some((idem::explicit_key(k), false));
        }
        if ctx.no_dedupe {
            return None;
        }
        let a = ctx
            .meta
            .as_ref()
            .and_then(|m| m.thread_id.as_ref())
            .map(|t| format!("codex:{t}"))
            .or_else(|| {
                ctx.stamp
                    .as_ref()
                    .and_then(|s| s.agent_id.as_ref())
                    .map(|a| format!("claude:{a}"))
            })
            .unwrap_or_else(|| c.actor.clone());
        Some((
            idem::default_key(c.session.as_deref().unwrap_or(""), &a, branch, payload),
            true,
        ))
    }

    /// The ref of a branch name for the lookup: the live ref, else the newest deleted ref of that name (a retry of a
    /// `BranchDelete`), with its tip.
    pub(crate) fn branch_ref(&self, name: &str) -> Option<&Ref> {
        self.dag.live(name).or_else(|| {
            self.dag
                .refs
                .values()
                .rev()
                .find(|r| r.deleted && r.name == name)
        })
    }

    fn idempotency_entry(&self, key: &[u8; 16]) -> Option<&idem::Entry> {
        self.idem
            .in_window(key, self.env.wall_ms, &self.hlc, self.windows())
    }

    /// The comparison of [API §7.4] against the branch the command writes. Row 3's absorbed vector is computed
    /// only when it is needed.
    fn compare_entry(&self, entry: &idem::Entry, payload: &[u8; 16], branch: &str) -> Lookup {
        let r = self.branch_ref(branch);
        let (ref_id, tip) = (r.map(|r| r.id), r.and_then(|r| r.tip));
        idem::Table::compare(entry, payload, ref_id, &|rid, rs| {
            self.dag.absorbed(tip).get(&rid).is_some_and(|v| *v >= rs)
        })
    }

    fn lookup(&self, key: &[u8; 16], payload: &[u8; 16], branch: &str) -> Lookup {
        self.idempotency_entry(key)
            .map_or(Lookup::Execute, |entry| {
                self.compare_entry(entry, payload, branch)
            })
    }

    /// Looks up a keyed command: `Ok(None)` to execute, `Ok(Some(reply))` for a replay, or E408.
    pub(crate) fn keyed(
        &self,
        key: &Option<([u8; 16], bool)>,
        payload: &[u8; 16],
        branch: &str,
        ctx: &Ctx,
        caller: &Caller,
    ) -> Res<Option<Reply>> {
        // [API §4.3]: the lookup first; §4.3 rows 1–4 only when it found no entry.
        let lookup = match key {
            Some((k, _)) => self.lookup(k, payload, branch),
            None => Lookup::Execute,
        };
        self.keyed_result(lookup, branch, ctx, caller)
    }

    fn keyed_result(
        &self,
        lookup: Lookup,
        branch: &str,
        ctx: &Ctx,
        caller: &Caller,
    ) -> Res<Option<Reply>> {
        match lookup {
            Lookup::Execute => match &caller.pending {
                Some(e) => Err(e.clone()),
                None => Ok(None),
            },
            Lookup::Replay(e) => Ok(Some(self.replay(&e, branch, ctx, caller))),
            Lookup::Mismatch(e) => Err(*e),
        }
    }

    /// The result of a replay ([API §7.5]), rebuilt from the original commit, its group's records and the
    /// `IdemResult` items (§17.1).
    // spec: [API §7.5]
    fn replay(&self, e: &Entry, branch: &str, ctx: &Ctx, caller: &Caller) -> Reply {
        let mut r = Reply::ok(Data::None);
        r.outcome = Outcome::Replayed;
        r.branch = Some(branch.to_string());
        let current = self.branch_ref(branch);
        r.rev = Some(current.and_then(|x| x.tip).unwrap_or(0));
        r.commit = e.commit.map(|c| c.0);
        r.rev_new = e.commit.map(|c| c.0);
        r.key = ctx.key.clone();
        r.lease = ctx.lease.clone();
        r.warnings = caller.warnings.clone();
        let commit = e.commit.map(|(seq, _)| &self.dag.commits[&seq]);
        let ended = |reason: u8| -> Vec<u64> {
            e.result
                .items
                .iter()
                .filter_map(|i| match i {
                    ResultItem::LeaseEnd { lease, reason: r } if *r == reason => Some(*lease),
                    _ => None,
                })
                .collect()
        };
        let moved = e.result.items.iter().find_map(|i| match i {
            ResultItem::RefMove {
                ref_id,
                reason,
                old,
                new,
            } => Some((*ref_id, *reason, *old, *new)),
            _ => None,
        });
        match e.result.cmd.as_str() {
            "Migrate" => {
                if let Some(c) = commit {
                    let parent = self.dag.state_at(c.parents.first().copied(), &self.alloc);
                    let after = self.dag.state_at(Some(c.seq), &self.alloc);
                    r.data = Self::migration_result(
                        &parent,
                        &after,
                        &c.changeset,
                        &|n| self.alloc.uid(n),
                        &|u| self.alloc.nid(u),
                    );
                }
            }
            "Schema" => {
                let mut keys: Vec<String> = commit
                    .map(|c| {
                        c.changeset
                            .keys()
                            .filter_map(|k| match k {
                                Key::Schema(i) => Some(i.text()),
                                Key::Node(..) => None,
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                keys.sort();
                r.data = Data::Schema(keys);
            }
            "RunOpen" => {
                if let Some(c) = commit {
                    let run = created_of_kind(&c.changeset, "run");
                    let st = self.dag.state_at(Some(c.seq), &self.alloc);
                    let name = run
                        .and_then(|n| st.nodes.get(&n))
                        .and_then(|x| x.text("title"))
                        .unwrap_or("")
                        .to_string();
                    r.data = Data::RunOpen(run.unwrap_or(Nid(0)), name);
                }
            }
            "RunClose" => {
                if let Some(c) = commit {
                    let (run, status) = c
                        .changeset
                        .iter()
                        .find_map(|(k, (_, after))| match (k, after) {
                            (
                                Key::Node(n, crate::state::Aspect::Status),
                                KState::Plain(Some(KVal::Status { status, .. })),
                            ) => Some((*n, status.clone())),
                            _ => None,
                        })
                        .unwrap_or((Nid(0), String::new()));
                    r.data = Data::RunClose(run, status, ended(lease::EndReason::RunClose.code()));
                }
            }
            "LaneOpen" => {
                // The lane node of the commit, the ref it names and the binding of its tree ([API §11.5]).
                if let Some(c) = commit
                    && let Some(lane) = created_of_kind(&c.changeset, "lane")
                {
                    let st = self.dag.state_at(Some(c.seq), &self.alloc);
                    let x = &st.nodes[&lane];
                    let full = x.text("store_branch").unwrap_or("").to_string();
                    let dir = match x.fields.get("worktree_path") {
                        Some(crate::value::Value::Path(p)) => p.text.clone(),
                        _ => String::new(),
                    };
                    let ref_id = self
                        .dag
                        .refs
                        .values()
                        .filter(|r| r.name == full)
                        .map(|r| r.id)
                        .max()
                        .unwrap_or(0);
                    let row = self.heads.get(crate::heads::HeadKind::Directory, &dir);
                    r.data = Data::LaneOpen(Box::new(LaneOpenData {
                        lane,
                        ref_: full.clone(),
                        ref_id,
                        fork: c.seq,
                        binding: BindData {
                            dir: dir.clone(),
                            ref_: Some(full),
                            designated: row.is_some_and(|h| h.designated),
                            expected_ref: row.and_then(|h| h.expected_ref.clone()),
                            base: row.and_then(|h| h.base.clone()),
                            replaced: Vec::new(),
                            removed: false,
                        },
                    }));
                }
            }
            "LaneClose" => {
                if let Some(c) = commit {
                    let (lane, status) = c
                        .changeset
                        .iter()
                        .find_map(|(k, (_, after))| match (k, after) {
                            (
                                Key::Node(n, crate::state::Aspect::Status),
                                KState::Plain(Some(KVal::Status { status, .. })),
                            ) => Some((*n, status.clone())),
                            _ => None,
                        })
                        .unwrap_or((Nid(0), String::new()));
                    let st = self.dag.state_at(Some(c.seq), &self.alloc);
                    let dir =
                        st.nodes
                            .get(&lane)
                            .and_then(|x| match x.fields.get("worktree_path") {
                                Some(crate::value::Value::Path(p)) => Some(p.text.clone()),
                                _ => None,
                            });
                    r.data = Data::LaneClose(lane, status, dir);
                }
            }
            "BranchCreate" => {
                if let Some((ref_id, _, _, new)) = moved
                    && let Some(x) = self.dag.refs.get(&ref_id)
                {
                    r.branch = Some(x.name.clone());
                    r.rev = Some(x.tip.unwrap_or(0));
                    r.data = Data::BranchCreate(x.name.clone(), ref_id, x.kind, new);
                }
            }
            "BranchDelete" => {
                if let Some((ref_id, _, old, _)) = moved
                    && let Some(x) = self.dag.refs.get(&ref_id)
                {
                    r.rev = Some(old.unwrap_or(0));
                    // `dropped` is not replayed: a replay gives null ([API §11.2]).
                    let _ = old;
                    r.data = Data::BranchDelete(
                        x.name.clone(),
                        ref_id,
                        None,
                        ended(lease::EndReason::BranchDeleted.code()),
                    );
                }
            }
            "Merge" | "Sync" | "MergeContinue" | "Revert" | "CherryPick" => {
                // Family W: the data rebuilt from the original commit and its group ([API §7.5]); a replayed staged
                // outcome keeps its `errors` and exit 6.
                if let Some(d) = self.replay_merge(e.commit.map(|c| c.0)) {
                    if let Some(g) = &d.staging_ref {
                        r.outcome = Outcome::Staged;
                        r.exit = 6;
                        r.error = Some(
                            Refusal::new("staged", 6, format!("staged on {g}"))
                                .key("staging_ref", g.clone())
                                .key("conflicts", d.conflicts.len() as i64),
                        );
                    }
                    r.markers = d.markers.clone();
                    r.data = Data::Merge(Box::new(d));
                }
            }
            "FileAdd" => {
                // The data the original result listed, kept in its recorded rows ([API §7.5]).
                r.data = Data::FileAdd(
                    e.result
                        .yields
                        .iter()
                        .flat_map(|y| &y.rows)
                        .filter_map(|row| {
                            let get =
                                |k: &str| row.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str());
                            let (root, text) = get("path")?.split_once(':')?;
                            let id = get("id")?.strip_prefix('#')?.parse::<u32>().ok()?;
                            Some((
                                crate::value::PathVal {
                                    root: root.to_string(),
                                    text: text.to_string(),
                                },
                                Nid(id),
                                get("created") == Some("true"),
                            ))
                        })
                        .collect(),
                );
            }
            "FileMv" | "FileRm" | "FileRevert" => {
                // The intent the recorded result names, and the data its records hold.
                let id = e
                    .result
                    .yields
                    .iter()
                    .flat_map(|y| &y.rows)
                    .flat_map(|row| row.iter())
                    .find(|(k, _)| k == "intent")
                    .and_then(|(_, v)| v.strip_prefix("i-")?.parse::<u64>().ok());
                if let Some(d) = id.and_then(|i| self.files.results.get(&i)) {
                    r.data = d.clone();
                }
                r.yields.clear();
            }
            "MergeAbort" => {
                if let Some((ref_id, ..)) = moved
                    && let Some(x) = self.dag.refs.get(&ref_id)
                {
                    r.data = Data::MergeAbort(x.name.clone());
                }
            }
            "Undo" => {
                if let Some((ref_id, _, old, new)) = moved
                    && let Some(x) = self.dag.refs.get(&ref_id)
                {
                    let back = x
                        .moves
                        .iter()
                        .rev()
                        .find(|m| m.reason == MoveReason::Undo && m.old == old && m.new == new)
                        .and_then(|m| self.moves_back.get(&(ref_id, m.hlc)).copied())
                        .unwrap_or(1);
                    r.data = Data::Undo(Box::new(crate::history::UndoData {
                        ref_: x.name.clone(),
                        old,
                        new,
                        moved_back: back,
                        markers: Vec::new(),
                        triage: Vec::new(),
                    }));
                }
            }
            "OpRestore" => {
                let moved: Vec<(String, Option<u64>, Option<u64>)> = e
                    .result
                    .items
                    .iter()
                    .filter_map(|i| match i {
                        ResultItem::RefMove {
                            ref_id, old, new, ..
                        } => self
                            .dag
                            .refs
                            .get(ref_id)
                            .map(|x| (x.name.clone(), *old, *new)),
                        _ => None,
                    })
                    .collect();
                r.branch = None;
                r.rev = None;
                r.data = Data::OpRestore(Box::new(crate::history::RestoreData {
                    seq: 0,
                    moved,
                    markers: Vec::new(),
                    triage: Vec::new(),
                }));
            }
            _ => {
                // Family T: the commit's diff rows and affected set, the yields its group's records give.
                if let Some(c) = commit {
                    r.diff = c.changeset.clone();
                    r.other = c.affected.clone();
                }
                r.yields = e.result.yields.clone();
            }
        }
        // `markers`: the entries of the original group's Marker record ([API §7.5]).
        let group = match (e.commit, moved) {
            (Some((seq, _)), _) => Some(Group::Commit(seq)),
            (None, Some((ref_id, reason, old, new))) => self.dag.refs.get(&ref_id).and_then(|x| {
                x.moves
                    .iter()
                    .find(|m| m.reason.code() == reason && m.old == old && m.new == new)
                    .map(|m| Group::Move(m.hlc))
            }),
            _ => None,
        };
        if let Some(g) = group {
            r.markers = self.listed(self.markers.group(g));
        }
        r
    }

    /// The LQ binder's caller ([LQ/canonical-ast §5.9]): the effective role and surface; for a free-form `TX` the
    /// session's model profile under its write rule (WR-012, [`crate::profile::binder_profile`]), otherwise
    /// `compatible` (a named mutation's expansion is not free-form); the read safelist of the role (WQ-003).
    // rule: WR-012
    pub(crate) fn lq_caller(
        &self,
        c: &Caller,
        ctx: &Ctx,
        rights: &Rights,
        free_form: bool,
    ) -> LqCaller {
        let (profile, dry_targets) = if free_form {
            crate::profile::binder_profile(
                c.profile,
                crate::profile::model_write_rule(&self.conf, c.profile),
            )
        } else {
            (Profile::Compatible, false)
        };
        LqCaller {
            role: rights.role.clone(),
            surface: if ctx.door == Door::Mcp {
                crate::lq::ctx::Surface::Mcp
            } else {
                crate::lq::ctx::Surface::Cli
            },
            profile,
            branch: c.branch.clone(),
            named_only: crate::profile::read_safelist(&self.conf, &rights.role),
            unknown_dry_targets: dry_targets,
            write_profile: c.profile,
            ..LqCaller::default()
        }
    }

    /// The from-scratch derived rows of a commit's state, cached for the live refs' tips.
    pub(crate) fn rows_at(&mut self, seq: Option<u64>) -> Rc<BTreeMap<Nid, Row>> {
        let Some(s) = seq else {
            return Rc::new(BTreeMap::new());
        };
        if let Some(r) = self.rows.get(&s) {
            return r.clone();
        }
        let st = self.dag.state_at(Some(s), &self.alloc);
        let rows = Rc::new(derived::recompute_all(&st));
        self.rows.insert(s, rows.clone());
        self.prune_rows();
        rows
    }

    pub(crate) fn prune_rows(&mut self) {
        let tips: BTreeSet<u64> = self.dag.live_refs().filter_map(|r| r.tip).collect();
        self.rows.retain(|s, _| tips.contains(s));
    }

    /// A `TX` block, data-level ([API §9.1]), or one procedure call (the group-C commands, [API §10]), or the kernel
    /// statements of a family-W verb (`Keying::Given`). The order: the caller context (§4.3), the static phase (the
    /// LQ form bound by LQ-3; the cap `tx.max-statements`), the idempotency lookup (§7.4), the verb's role row, IF TIP,
    /// the message, the statements, the role-create checks, the deferred validators, then the commit and its group.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn tx(
        &mut self,
        stmts: &[Stmt],
        message: &str,
        ctx: &Ctx,
        proc: Option<&str>,
        exp: Option<Named<'_>>,
        keying: Keying,
        after: After,
    ) -> Res<Reply> {
        self.tx_block(Block::Data(stmts), message, ctx, proc, exp, keying, after)
    }

    fn migration_lq_statement(
        &self,
        cand: &mut Cand<'_>,
        caller: &Caller,
        ctx: &Ctx,
        index: usize,
        stmt: &MigrationStmt,
    ) -> Res<()> {
        use crate::lq::cast::CStmt;
        use crate::lq::eval::txrun::{define_query, drop_query};
        cand.stmt = index;
        cand.sub = 0;
        let (text, params) = match stmt {
            MigrationStmt::DefineQuery(text) => (format!("TX {{ {text} }}"), Params::default()),
            MigrationStmt::DropQuery(name) => {
                (format!("TX {{ DROP QUERY {name} }}"), Params::default())
            }
            MigrationStmt::Graph(call) => {
                let eq = tx::equivalent(&cand.st.schema, std::slice::from_ref(call));
                (eq.text, Params(eq.params.into_iter().collect()))
            }
        };
        let commits = lqh::commit_table(&self.dag);
        let mut uids = self.alloc.uids.clone();
        let mut uidx = self.alloc.uidx.clone();
        for (n, (uid, _)) in &cand.new_alloc {
            uids.insert(*n, *uid);
            uidx.insert(*uid, *n);
        }
        let ids = lqh::ViewIds {
            uids: &uids,
            uidx: &uidx,
            st: &cand.st,
            next_id: cand.next_id,
            commits: &commits,
        };
        let bound = lqh::bind_tx(
            &text,
            &params,
            &lqh::lq_schema(&cand.st.schema),
            &ids,
            &self.lq_caller(caller, ctx, &cand.cx.rights, false),
        )
        .map_err(|(e, _)| e.finish(Some(index)))?;
        let result = match (stmt, bound.ast.stmts.as_slice()) {
            (MigrationStmt::DefineQuery(_), [CStmt::Define(def)]) => {
                define_query(cand, index, def, &bound.portable)
            }
            (MigrationStmt::DropQuery(name), [CStmt::Drop(bound)]) if name == bound => {
                drop_query(cand, bound)
            }
            (MigrationStmt::Graph(call), [_]) => cand.run(index, call, &self.hlc),
            _ => Err(Refusal::bad_value(
                "shape",
                "stmts: expected one procedure or named-query operation",
            )),
        };
        result.map_err(|e| e.finish(Some(index)))
    }

    /// [`Store::tx`] for a block in data-level or LQ form ([API §9.1]): the LQ form binds its own text for `H`, runs its
    /// statements through [`crate::lq::eval::txrun`] and carries the target-set digest of its `MATCH … EXPECT`
    /// statements ([LQ/envelope §9.4]).
    #[allow(clippy::too_many_arguments)]
    // spec: [F13 §3.3] I10
    pub(crate) fn tx_block(
        &mut self,
        block: Block<'_>,
        message: &str,
        ctx: &Ctx,
        proc: Option<&str>,
        exp: Option<Named<'_>>,
        keying: Keying,
        after: After,
    ) -> Res<Reply> {
        let stmts: &[Stmt] = match block {
            Block::Data(s) => s,
            Block::Lq(..) | Block::Migration(..) => &[],
        };
        let lq = match block {
            Block::Lq(b) => Some(b),
            Block::Data(_) | Block::Migration(..) => None,
        };
        let migration = match block {
            Block::Migration(schema, stmts) => Some((schema, stmts)),
            _ => None,
        };
        // A `DRY` reports the would-be `affected` of the same block committed on a copy ([50 §3.10] item 9).
        let dry_sim = (ctx.dry && migration.is_none()).then(|| (keying.clone(), after.clone()));
        let claim = proc == Some("tx.claim");
        let moving = match &after {
            After::MoveLease(b) => Some(b.as_str()),
            _ => None,
        };
        // §4.3 rows 1–4 wait for the lookup ([API §4.3] "The idempotency pre-check comes first"): a family-W command
        // that keyed its lookup already raises them itself.
        let caller = self.resolve_keyed(ctx, claim, moving)?;
        if matches!(keying, Keying::Given { .. })
            && let Some(e) = &caller.pending
        {
            return Err(e.clone());
        }
        let resolve_only = match exp {
            Some((n, _, _)) => n == "tx.resolve",
            None => match lq {
                Some(b) => b.resolve_only,
                None => {
                    !stmts.is_empty() && stmts.iter().all(|s| matches!(s, Stmt::Resolve { .. }))
                }
            },
        };
        // Row 7, after the lookup too.
        let view_ok = self.writable(&caller.branch, resolve_only);
        let mut rights = self.rights(&caller, ctx);
        // The rights `H` is bound with for the lookup: an ended presented lease's role, as the original call had.
        let bind_rights = match caller.ended_lease.and_then(|id| self.leases.get(&id)) {
            Some(l) => {
                let mut r = rights.clone();
                r.role = policy::effective_role(
                    Some(&Presented {
                        id: l.id,
                        task: l.task,
                        run: l.run,
                        role: l.role.clone(),
                        holder: l.holder.clone(),
                        session_role: l.session_role,
                    }),
                    false,
                );
                r
            }
            None => rights.clone(),
        };
        // WT-012: presented with the orchestrator's session role lease, `answer --by owner` is owner-attested, and so is
        // a `tx.add`, `tx.remember` or `tx.set` that writes `authority=owner` with an owner quote in `$fields` (the
        // CLI's `--authority owner` with `--owner-quote-file`, MCP's `authority=owner` with an owner quote); under
        // `knowledge.owner-authority = strict` such a `tx.set` is the owner's confirmation (WR-015).
        let attested = exp.is_some_and(|(n, _, ps)| match n {
            "tx.answer" => ps
                .iter()
                .find(|(k, _)| k == "by")
                .is_none_or(|(_, v)| *v == P::Text("owner".into())),
            "tx.add" | "tx.remember" | "tx.set" => owner_quoted(ps),
            _ => false,
        }) && rights.lease.as_ref().is_some_and(|l| l.session_role);
        if attested {
            rights.owner_attested = true;
            rights.role = "owner".into();
        }
        let tip = self.dag.live(&caller.branch).and_then(|r| r.tip);
        let base = self.dag.state_at(tip, &self.alloc);
        // Static phase: the LQ equivalent, bound by LQ-3 ([API §9.3]; WR-010).
        let eq = match (migration, exp) {
            (Some((schema, statements)), _) => {
                let graph: Vec<_> = statements
                    .iter()
                    .filter_map(|s| match s {
                        MigrationStmt::Graph(s) => Some(s.clone()),
                        _ => None,
                    })
                    .collect();
                tx::equivalent(schema, &graph)
            }
            (_, Some((_, e, _))) => tx::Equivalent {
                text: e.text.clone(),
                stmts: e.lq_stmts.clone(),
                params: e.params.clone(),
            },
            (_, None) => match lq {
                Some(b) => tx::Equivalent {
                    text: b.text.clone(),
                    stmts: b
                        .stmts
                        .iter()
                        .enumerate()
                        .map(|(i, t)| (i + 1, t.clone()))
                        .collect(),
                    params: b
                        .params
                        .0
                        .iter()
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect(),
                },
                None => tx::equivalent(&base.schema, stmts),
            },
        };
        // `tx.max-statements` ([CFG §10.5]), at binding.
        crate::budget::check_caps(
            self.cfg.max_statements,
            self.cfg.max_ops,
            (eq.stmts.len()
                + migration.map_or(0, |(_, ss)| {
                    ss.iter()
                        .filter(|s| !matches!(s, MigrationStmt::Graph(_)))
                        .count()
                })) as u64,
            0,
        )?;
        // Idempotency ([API §7]): the block's `H`, then the lookup; Heartbeat is never keyed.
        let mut e411: Option<Refusal> = None;
        let (key, h, cmd_name) = match keying {
            Keying::Block => {
                let params = Params(eq.params.iter().cloned().collect());
                let lq_schema = lqh::lq_schema(&base.schema);
                let commit_table = lqh::commit_table(&self.dag);
                let ids = lqh::ViewIds {
                    uids: &self.alloc.uids,
                    uidx: &self.alloc.uidx,
                    st: &base,
                    next_id: self.next_id,
                    commits: &commit_table,
                };
                // The statement of a binder refusal: the LQ statement its span starts in.
                let static_stmt = |at: Option<usize>| -> Option<usize> {
                    let at = at?;
                    if let Some(b) = lq {
                        return b
                            .spans
                            .iter()
                            .position(|(s, e)| *s <= at && at < *e)
                            .map(|i| i + 1);
                    }
                    let mut pos = "TX { ".len();
                    for (i, (_, t)) in eq.stmts.iter().enumerate() {
                        let end = pos + t.len();
                        if at < end {
                            return Some(i + 1);
                        }
                        pos = end + "; ".len();
                    }
                    None
                };
                let h = if proc == Some("tx.heartbeat") {
                    [0; 16]
                } else if let Some((name, _, orig)) = exp.filter(|_| ctx.door == Door::Mcp) {
                    // R4: an MCP `write` with `name` is `TX { CALL tx.<name>(…) }` ([LQ/canonical-ast §5.9]).
                    let p4 = Params(orig.iter().cloned().collect());
                    lqh::h_of_mutation(
                        name,
                        &p4,
                        normalize_message(message)
                            .ok()
                            .as_deref()
                            .filter(|m| !m.is_empty()),
                        &lq_schema,
                        &ids,
                        &self.lq_caller(&caller, ctx, &bind_rights, false),
                    )
                    // The call is the block's one statement: a located refusal names it; an unlocated one refuses
                    // the call as a whole (E406's MCP case) unless it names its statement itself ([LQ/errors §5.5]).
                    .map_err(|(e, at)| e.finish(at.map(|_| 1)))?
                } else {
                    let free_form =
                        proc.is_none() && exp.is_none() && matches!(after, After::Nothing);
                    // A non-empty `message` is the block's `MESSAGE` option, inside `H` ([API §7.3], §9.3).
                    let text = match normalize_message(message)
                        .ok()
                        .filter(|m| !m.is_empty() && lq.is_none())
                    {
                        Some(m) => {
                            let lit = crate::lq::printer::string_lit(&m);
                            match eq.text.strip_prefix("TX {") {
                                Some(rest) => format!("TX MESSAGE {lit} {{{rest}"),
                                None => eq.text.clone(),
                            }
                        }
                        None => eq.text.clone(),
                    };
                    let bound = |free: bool| {
                        lqh::h_of_tx(
                            &text,
                            &params,
                            &lq_schema,
                            &ids,
                            &self.lq_caller(&caller, ctx, &bind_rights, free),
                        )
                        .map_err(|(e, at)| {
                            let s = static_stmt(at);
                            e.finish(s)
                        })
                    };
                    match bound(free_form) {
                        // E411 is the block's policy refusal after E406 in code order ([LQ/errors §3.1]): the static
                        // role rows run first (WR-008), then E411 ([RULES/role-write-policy] WR-012). `H` does not
                        // depend on the profile, so the lookup reads it from the bind without the write rule. Under
                        // `dry-targets` a `DRY` run is allowed (WQ-005): `ctx.dry` is the block's `DRY`, which the
                        // block's LQ equivalent does not carry.
                        // WR-012's scope ([API §9.1] E411 row; spec sync 2b): a caller with a session identity (CX-4) or
                        // `door` = `mcp`; a CLI block with neither is the owner's and is not refused.
                        Err(e) if e.code == "E411" => {
                            let dry_ok = (ctx.dry || self.dry_copy)
                                && crate::profile::model_write_rule(&self.conf, caller.profile)
                                    == crate::profile::WriteRule::DryTargets;
                            let scoped = caller.session.is_some() || ctx.door == Door::Mcp;
                            if !dry_ok && scoped {
                                e411 = Some(e);
                            }
                            bound(false)?
                        }
                        other => other?,
                    }
                };
                let key = if proc != Some("tx.heartbeat") {
                    self.key_of(ctx, &caller, &caller.branch, &h)
                } else {
                    None
                };
                if let Some(r) = self.keyed(&key, &h, &caller.branch, ctx, &caller)? {
                    return Ok(r);
                }
                let name = proc.or(exp.map(|e| e.0)).unwrap_or("Tx").to_string();
                (key, Some(h), name)
            }
            Keying::Given { key, cmd, .. } => (key, None, cmd.to_string()),
        };
        let view = view_ok?;
        // WR-008: the verb's surface row ([RULES/role-write-policy] `role-verbs`), after the lookup ([AR §4.5]).
        let mcp = ctx.door == Door::Mcp;
        let verb = match (proc, exp.map(|e| e.0), &keying) {
            _ if matches!(after, After::Apply { .. }) => match &after {
                After::Apply { verb, .. } => Some(*verb),
                _ => None,
            },
            (_, _, Keying::Given { .. }) => None,
            (Some("tx.claim"), _, _) => Some(if mcp { "mcp-claim" } else { "claim" }),
            (Some("tx.complete"), _, _) => Some(if mcp { "mcp-complete" } else { "complete" }),
            (Some("tx.reclaim"), _, _) => Some("reclaim"),
            (Some(_), _, _) => None,
            (None, Some("tx.remember"), _) => {
                Some(if mcp { "mcp-remember" } else { "write-verbs" })
            }
            (None, Some(_), _) if mcp => Some("mcp-write"),
            (None, Some("tx.rm"), _) => Some("rm"),
            (None, Some("tx.resolve"), _) => Some("resolve"),
            (None, Some("tx.answer"), _) => Some("answer"),
            (None, Some(_), _) => Some("write-verbs"),
            (None, None, _) => Some(if mcp { "mcp-write" } else { "tx" }),
        };
        if let Some(v) = verb {
            rights.verb(v).map_err(|e| e.finish(None))?;
        }
        // IF TIP ([API §9.1]; [LQ/errors §5.5] E402, §5.7).
        if let Some(t) = ctx.if_tip
            && tip != Some(t)
        {
            let c8 = |s: Option<u64>| {
                s.and_then(|s| self.dag.commits.get(&s)).map_or_else(
                    || "-".to_string(),
                    |c| crate::value::hex(&c.id)[..8].to_string(),
                )
            };
            return Err(Refusal::lq(
                "E402",
                format!(
                    "{} moved: IF TIP {}, the tip is {} (rev {})",
                    caller.branch,
                    c8(Some(t)),
                    c8(tip),
                    tip.unwrap_or(0)
                ),
            )
            .key("statement", Kv::Null)
            .key("tip", tip.map_or(Kv::Null, Kv::Commit))
            .key("expected_tip", Kv::Commit(t))
            .key("targets", Kv::Null)
            .key("written", false));
        }
        // The message argument ([API §9.1]; [F07 §5.2]).
        normalize_message(message)?;
        let seed = self.inited.as_ref().map_or(0, |i| i.seed);
        let codex_root = ctx
            .meta
            .as_ref()
            .and_then(|m| m.session_id.as_ref())
            .map(|s| blake3_128(&[format!("codex:{s}").as_bytes()]));
        let cx = tx::Ctx {
            dag: &self.dag,
            alloc: &self.alloc,
            uidx: &self.alloc.uidx,
            env: &self.env,
            branch: caller.branch.clone(),
            view,
            rights,
            actor: caller.actor.clone(),
            session: caller.session.clone(),
            seed,
            n: self.n,
            next_id: self.next_id,
            fence: self.fence,
            cfg: &self.cfg,
            thread_hash: caller.thread.as_ref().map(|t| blake3_128(&[t.as_bytes()])),
            root_session: codex_root,
            subagent_or_worker: ctx.stamp.as_ref().is_some_and(|s| s.agent_id.is_some())
                || ctx
                    .meta
                    .as_ref()
                    .is_some_and(|m| m.thread_id.is_some() && m.thread_id != m.session_id)
                || Self::env_var(ctx, "MOIRAI_LEASE").is_some()
                || Self::env_var(ctx, "MOIRAI_RUN").is_some(),
            dropped: &self.dropped,
            drop_reasons: &self.drop_reasons,
        };
        let mut cand = Cand::new(cx, base.clone(), self.leases.clone());
        cand.artifact_readback = Some(crate::links::ArtifactReadback::new(self, &caller, ctx));
        cand.door = exp.and_then(|(_, e, _)| e.door);
        let kernel_of: Vec<usize> = eq.stmts.iter().map(|(d, _)| *d).collect();
        cand.set_lq_map(&kernel_of);
        if let Some((schema, _)) = migration {
            cand.begin_migration(schema, &self.alloc.uids);
        }
        if !claim && proc != Some("tx.heartbeat") && proc != Some("tx.release") {
            cand.presented().map_err(|e| e.finish(None))?;
        }
        // E406 precedes a pending E411 in code order ([LQ/errors §3.1]); any other refusal of the block yields to it.
        let policy_first = |e: Refusal, e411: &Option<Refusal>| match e411 {
            Some(x) if e.code != "E406" => x.clone(),
            _ => e,
        };
        let mut targets_digest = None;
        if let Some(b) = lq {
            // The LQ form: its bound statements on the candidate ([API §9.1]; [50 §3.10]).
            let store: &Store = &*self;
            let lq_schema = lqh::lq_schema(&base.schema);
            let commit_table = lqh::commit_table(&store.dag);
            let ids = lqh::ViewIds {
                uids: &store.alloc.uids,
                uidx: &store.alloc.uidx,
                st: &base,
                next_id: store.next_id,
                commits: &commit_table,
            };
            let params = Params(b.params.0.clone());
            let lq_caller = store.lq_caller(&caller, ctx, &bind_rights, false);
            let bound = lqh::bind_tx(&b.text, &params, &lq_schema, &ids, &lq_caller).map_err(
                |(e, at)| {
                    e.finish(
                        at.and_then(|a| b.spans.iter().position(|(s, x)| *s <= a && a < *x))
                            .map(|i| i + 1),
                    )
                },
            )?;
            targets_digest = Some(
                crate::lq::eval::txrun::run(
                    store,
                    &mut cand,
                    b,
                    &bound.ast,
                    &bound.portable,
                    &caller,
                    ctx,
                    &store.hlc,
                )
                .map_err(|e| policy_first(e, &e411))?,
            );
        }
        for (i, s) in stmts.iter().enumerate() {
            cand.run(i + 1, s, &self.hlc)
                .map_err(|e| policy_first(e, &e411))?;
        }
        if let Some((_, statements)) = migration {
            for (i, stmt) in statements.iter().enumerate() {
                match stmt {
                    MigrationStmt::Graph(s) if !matches!(s, Stmt::Call { .. }) => {
                        cand.run(i + 1, s, &self.hlc)?
                    }
                    _ => self.migration_lq_statement(&mut cand, &caller, ctx, i + 1, stmt)?,
                }
            }
        }
        match &after {
            After::Nothing => {}
            After::RunClose(run) => {
                // RunClose: every lease scoped to the run is released in the group (reason 7).
                let ids: Vec<u64> = cand
                    .leases
                    .values()
                    .filter(|l| l.run == Some(*run) && l.ended.is_none())
                    .map(|l| l.id)
                    .collect();
                for id in ids {
                    cand.end_lease(id, lease::EndReason::RunClose);
                }
            }
            After::MoveLease(b) => {
                // The presented lease moves to the explicit branch (event 3, mask bit 1).
                if let Some(id) = caller.lease
                    && let Some(l) = cand.leases.get_mut(&id)
                {
                    l.branch = b.clone();
                    cand.events.push(LeaseEvent::Moved { id });
                }
            }
            After::Apply { release, .. } => {
                // [API §9.4] step 4: every run-scoped lease the batch names that is still live (reason 6, LE-003).
                for id in release {
                    let live = cand.leases.get(id).is_some_and(|l| {
                        l.ended.is_none() && lease::is_live(l, &self.env).is_live()
                    });
                    if live {
                        cand.end_lease(*id, lease::EndReason::Apply);
                    }
                }
            }
        }
        cand.refresh_mentions();
        cand.check_creates().map_err(|e| policy_first(e, &e411))?;
        // WR-012: the model profile's write rule, after the role policy.
        if let Some(e) = e411 {
            return Err(e);
        }
        cand.deferred()?;
        cand.renew_by_use();
        let cs = if migration.is_some() {
            crate::state::migration_diff(&base, &cand.st)
        } else {
            diff(&base, &cand.st)
        };
        // [F12 §9.3]: on a staging ref, `Resolve` ops and their companions only.
        cand.staging_ops(&cs)
            .map_err(|e| e.finish(Some(cand.last_lq_stmt())))?;
        if migration.is_some() {
            use crate::{state::Aspect, value::Value};

            let total = |row: &KState| match row {
                KState::Plain(Some(KVal::Value(Value::Counter(total)))) => Some(i128::from(*total)),
                KState::Plain(None) => Some(0),
                _ => None,
            };
            for (key, (before, after)) in &cs {
                let Key::Node(n, Aspect::Counter(field)) = key else {
                    continue;
                };
                if base.live(*n).is_some()
                    && cand.st.live(*n).is_some()
                    && !cs.contains_key(&Key::Node(*n, Aspect::Existence))
                    && let (Some(before), Some(after)) = (total(before), total(after))
                    && i64::try_from(after - before).is_err()
                {
                    return Err(Refusal::bad_value(
                        "shape",
                        format!("{field} expects a counter delta in i64; got an overflow"),
                    ));
                }
            }
        }
        // `tx.max-ops` ([CFG §10.5]): one op per changed key of the net changeset.
        crate::budget::check_caps(
            self.cfg.max_statements,
            self.cfg.max_ops,
            0,
            cs.len() as u64,
        )?;
        let statements = if migration.is_some() {
            Vec::new()
        } else {
            self.statement_results(&eq, &cand)
        };
        let data = if migration.is_some() {
            let uid = |n| {
                cand.new_alloc
                    .get(&n)
                    .map_or_else(|| self.alloc.uid(n), |(u, _)| *u)
            };
            let draft_ids: BTreeMap<_, _> =
                cand.new_alloc.iter().map(|(n, (u, _))| (*u, *n)).collect();
            let nid = |u| draft_ids.get(&u).copied().or_else(|| self.alloc.nid(u));
            Self::migration_result(&base, &cand.st, &cs, &uid, &nid)
        } else {
            Data::None
        };
        let yields = cand.yields.clone();
        let events = cand.events.clone();
        let cand_message = cand.message.clone();
        let new_alloc = cand.new_alloc.clone();
        let resolves: Vec<(Key, u8)> = cand.resolves.iter().map(|(k, c)| (k.clone(), *c)).collect();
        let (next_id, fence, mut leases_after, notified) = (
            cand.next_id,
            cand.fence,
            cand.leases.clone(),
            cand.notified.clone(),
        );
        let st_after = std::mem::take(&mut cand.st).into_rc();
        drop(cand);
        let mut reply = Reply::ok(data);
        reply.branch = Some(caller.branch.clone());
        reply.rev = Some(tip.unwrap_or(0));
        reply.commit = if migration.is_some() { None } else { tip };
        reply.key = ctx.key.clone();
        reply.lease = ctx.lease.clone();
        reply.statements = statements;
        reply.yields = yields;
        reply.warnings = caller.warnings.clone();
        // The commit's message: the block's, or the one a `complete` writes ([API §10.5] step 3), or, for the `reopen`
        // verb with no message, its `REASON` ([API §9.2] `reopen`), by [F07 §5].
        let reopen_reason = match exp {
            Some(("tx.reopen", _, ps)) if message.is_empty() => ps
                .iter()
                .find(|(k, _)| k == "reason")
                .and_then(|(_, v)| match v {
                    P::Text(t) => Some(t.clone()),
                    _ => None,
                }),
            _ => None,
        };
        let msg = normalize_message(
            &cand_message
                .or(reopen_reason)
                .unwrap_or_else(|| message.to_string()),
        )?;
        // DRY runs every check and writes nothing ([API §9.1]); a delete's dry run shows its impact as the diff.
        // rule: DS-011
        reply.targets = targets_digest;
        if ctx.dry {
            reply.outcome = Outcome::Dry;
            reply.diff = cs;
            if migration.is_some() {
                reply.yields.clear();
            }
            if let Some((k2, a2)) = dry_sim {
                let mut sim = self.clone();
                sim.dry_copy = true;
                let mut c2 = ctx.clone();
                c2.dry = false;
                c2.key = None;
                c2.no_dedupe = true;
                // The same block committed on a copy passes every check the dry run passed; a refusal there is the
                // model's own inconsistency and is reported, not hidden.
                let r = sim.tx_block(block, message, &c2, proc, exp, k2, a2)?;
                reply.ready = r.ready;
                reply.other = r.other;
                reply.markers = r.markers;
            }
            return Ok(reply);
        }
        // A `Resolve` that left its key's value as it was still writes its commit: `merge --continue` overlays the key
        // it names ([F12 §9.4] step 2).
        if cs.is_empty() && events.is_empty() && resolves.is_empty() {
            return Ok(reply);
        }
        let parent_rows = self.rows_at(tip);
        let ready_before = coord::ready_set(
            &self.dag,
            &self.alloc,
            &caller.branch,
            &self.leases,
            &self.env,
            Some(&caller.actor),
            Some(&parent_rows),
        );
        // Allocation (EP-W8): the new `#N`s are bound for good.
        for (n, (u, cr)) in &new_alloc {
            self.alloc.rows.insert(
                *n,
                (*u, cr.clone(), caller.branch.clone(), self.commit_seq + 1),
            );
            self.alloc.uidx.insert(*u, *n);
            self.alloc.uids.insert(*n, *u);
        }
        self.next_id = next_id;
        self.fence = fence;
        let mut commit_seq = None;
        if !cs.is_empty() || !resolves.is_empty() {
            let child_rows = Rc::new(derived::recompute_all(&st_after));
            let (affected, complete) =
                derived::affected_rows(&parent_rows, &child_rows, self.cfg.suspect_budget);
            // DS-010: beyond the budget the command prints the hint `SuspectBudget` and keeps its exit code
            // ([F19 §12.3] class 131).
            if !complete {
                reply.hints.push((
                    "SuspectBudget".into(),
                    format!(
                        "suspect changed on {} nodes, above store.suspect-budget ({}); affected is incomplete and past views recompute derived state",
                        derived::suspect_changes(&parent_rows, &child_rows),
                        self.cfg.suspect_budget
                    ),
                ));
            }
            let mut affected: BTreeSet<Nid> = affected.into_iter().collect();
            affected.extend(notified);
            let (stmt_origin, sym, stmt_hash) = match &keying {
                Keying::Given { sym, .. } => ("verb", Some(sym.to_string()), None),
                Keying::Block if matches!(after, After::Apply { .. }) => {
                    ("tx", Some("apply".to_string()), h)
                }
                Keying::Block => {
                    let origin = match (proc.or(exp.map(|e| e.0)), ctx.door) {
                        (Some(_), Door::Mcp) => "named-mutation",
                        (Some(_), _) => "verb",
                        (None, _) if stmts.len() == 1 && matches!(stmts[0], Stmt::Call { .. }) => {
                            "named-mutation"
                        }
                        (None, _) if lq.is_some_and(|b| b.one_call.is_some()) => "named-mutation",
                        (None, Door::Mcp) => "mcp-write",
                        (None, _) => "tx",
                    };
                    let sym = match (proc.or(exp.map(|e| e.0)), &stmts.first()) {
                        (Some(p), _) => Some(p.to_string()),
                        (None, Some(Stmt::Call { proc, .. })) if stmts.len() == 1 => {
                            Some(proc.clone())
                        }
                        (None, None) => lq.and_then(|b| b.one_call.clone()),
                        _ => None,
                    };
                    (origin, sym, h)
                }
            };
            let payload = match &keying {
                Keying::Given { payload, .. } => *payload,
                Keying::Block => h.expect("a block has H"),
            };
            let seq = self.append_commit(
                &caller,
                st_after.clone(),
                cs.clone(),
                msg,
                stmt_origin,
                sym,
                stmt_hash,
                key.map(|(k, _)| (k, payload)),
                affected.into_iter().collect(),
                complete,
                resolves,
            );
            self.rows.insert(seq, child_rows);
            self.prune_rows();
            commit_seq = Some(seq);
            reply.commit = Some(seq);
            reply.rev_new = Some(seq);
        }
        // The group's Lease records draw from the HLC sequence in append order, after the commit (CK-4); a grant's
        // record is its `claimed_hlc` ([F11 §6] field 36).
        let mut items = Vec::new();
        for e in &events {
            match e {
                LeaseEvent::Grant { id, reused: false } => {
                    let h = self.hlc.record(self.env.wall_ms);
                    if let Some(l) = leases_after.get_mut(id) {
                        l.claimed_hlc = h;
                    }
                }
                LeaseEvent::End { id, reason } => {
                    self.hlc.record(self.env.wall_ms);
                    items.push(ResultItem::LeaseEnd {
                        lease: *id,
                        reason: reason.code(),
                    });
                }
                LeaseEvent::Renew { durable: true, .. } | LeaseEvent::Moved { .. } => {
                    self.hlc.record(self.env.wall_ms);
                }
                _ => {}
            }
        }
        self.leases = leases_after;
        self.bind_env_lease(&caller);
        for e in &events {
            let (id, op) = match e {
                LeaseEvent::Grant { id, reused: false } => (*id, "grant"),
                LeaseEvent::Grant { reused: true, .. } => continue,
                LeaseEvent::End { id, .. } => (*id, "end"),
                LeaseEvent::Moved { id } => (*id, "move"),
                LeaseEvent::Renew { id, .. } => (*id, "renew"),
            };
            if let Some(l) = self.leases.get(&id) {
                let (branch, task, holder) = (l.branch.clone(), l.task, l.holder.clone());
                // [LQ/std §2.15]: the group's commit (none for a renewal), the holder as actor.
                let commit = commit_seq.filter(|_| op != "renew");
                self.feed.event(
                    self.commit_seq,
                    &branch,
                    commit,
                    task,
                    op,
                    "lease",
                    format!("L-{id}"),
                    &holder,
                    commit_seq,
                );
            }
        }
        // The group's Marker record follows its Lease records ([F05 §4.7] commit group).
        if let Some(s) = commit_seq {
            let completes = completions(&events, &self.leases, &reply.yields);
            let entries = self.markers.commit_lands(
                &self.dag,
                s,
                tip,
                &completes,
                &mut self.hlc,
                self.env.wall_ms,
            );
            reply.markers = self.listed(&entries);
            self.feed_markers(&entries, Some(s));
        }
        let payload = match &keying {
            Keying::Given { payload, .. } => *payload,
            Keying::Block => h.unwrap_or([0; 16]),
        };
        self.record_idem(
            key,
            payload,
            &caller.branch,
            commit_seq,
            ctx,
            Recorded {
                cmd: cmd_name,
                items,
                yields: reply.yields.clone(),
            },
        );
        let child_rows = self.rows_at(self.dag.live(&caller.branch).and_then(|r| r.tip));
        let ready_after = coord::ready_set(
            &self.dag,
            &self.alloc,
            &caller.branch,
            &self.leases,
            &self.env,
            Some(&caller.actor),
            Some(&child_rows),
        );
        reply.ready = ready_after
            .iter()
            .filter(|n| !ready_before.contains(n))
            .copied()
            .collect();
        if let Some(s) = commit_seq {
            let c = &self.dag.commits[&s];
            reply.other = c
                .affected
                .iter()
                .filter(|n| !reply.ready.contains(n))
                .copied()
                .collect();
        }
        if let Some(y) = reply.yields.iter_mut().find(|y| y.proc == "tx.complete") {
            for row in &mut y.rows {
                if let Some(slot) = row.iter_mut().find(|(k, _)| k == "ready") {
                    slot.1 = reply
                        .ready
                        .iter()
                        .map(|n| n.to_string())
                        .collect::<Vec<_>>()
                        .join(",");
                }
            }
        }
        reply.diff = cs;
        // [API §10.5] step 4: the completed tasks' link settle, a separate commit of the same command.
        self.complete_settle(&caller, &mut reply, ctx)?;
        if migration.is_some() {
            reply.yields.clear();
        }
        Ok(reply)
    }

    /// CX-9: an environment lease binds, at its first use, to the attested thread that uses it (`LEASES.bound`, a
    /// `Lease` record of event 3 with mask bit 2 in the command's group).
    // spec: [API §4.2] CX-9
    fn bind_env_lease(&mut self, caller: &Caller) {
        let (Some(id), Some(th)) = (caller.lease, &caller.thread) else {
            return;
        };
        if !caller.env_lease {
            return;
        }
        if let Some(l) = self.leases.get_mut(&id)
            && l.bound.is_none()
        {
            l.bound = Some(blake3_128(&[th.as_bytes()]));
            self.hlc.record(self.env.wall_ms);
        }
    }

    /// Appends a local commit on the caller's branch ([F06 §4.3]; CK-4) and returns its seq.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn append_commit(
        &mut self,
        caller: &Caller,
        st: Rc<State>,
        cs: Changeset,
        message: String,
        stmt_origin: &'static str,
        stmt_sym: Option<String>,
        stmt_hash: Option<[u8; 16]>,
        idem: Option<([u8; 16], [u8; 16])>,
        affected: Vec<Nid>,
        affected_complete: bool,
        resolves: Vec<(Key, u8)>,
    ) -> u64 {
        let parents: Vec<u64> = self
            .dag
            .live(&caller.branch)
            .expect("the written ref is live")
            .tip
            .into_iter()
            .collect();
        let mut c = Commit::new(0, 0, 0, "ordinary", parents, 0, cs);
        c.message = message;
        c.stmt_origin = stmt_origin;
        c.stmt_sym = stmt_sym;
        c.stmt_hash = stmt_hash;
        c.idem = idem;
        c.affected = affected;
        c.affected_complete = affected_complete;
        // Exact Resolve provenance is available during operation classification. The F07 form records only values.
        c.resolves = resolves;
        self.append_on(caller, &caller.branch.clone(), c, st)
    }

    /// Appends a commit on the live ref `on` ([F06 §4.3]; CK-4): its seq, `ref_seq` and `hlc`, the caller's actor,
    /// role and session, its id from the state at its first parent and its own state ([F07 §12.1]), the ref move, the
    /// marker facts and the change feed. `c` carries its kind, parents, changeset and the other header fields. Returns
    /// its seq.
    // spec: [F13 §3.3] I10
    pub(crate) fn append_on(
        &mut self,
        caller: &Caller,
        on: &str,
        mut c: Commit,
        st: Rc<State>,
    ) -> u64 {
        let seq = self.commit_seq + 1;
        let hlc = self.hlc.commit(self.env.wall_ms);
        let r = self.dag.live(on).expect("the written ref is live");
        // [F12 §2.2]: a tag never moves after its creation and an orphans ref moves only by parking; no commit lands on
        // either.
        assert!(
            !matches!(r.kind, RefKind::Tag | RefKind::Orphans),
            "internal error: a commit appended to {on}, a ref of kind {} that takes no commit",
            r.kind.token()
        );
        let ref_seq = r.ref_seq_next;
        let ref_id = r.id;
        let lease_role = caller
            .lease
            .and_then(|l| self.leases.get(&l))
            .map(|l| l.role.clone())
            .unwrap_or_default();
        c.seq = seq;
        c.ref_id = ref_id;
        c.ref_seq = ref_seq;
        c.hlc = hlc;
        c.append_hlc = hlc;
        c.actor = caller.actor.clone();
        c.actor_src = caller.actor_src.to_string();
        c.role = lease_role;
        c.session = caller.session.clone().unwrap_or_default();
        if c.git.is_none() {
            c.git = self.git_group(caller);
        }
        let parent = c.parents.first().copied();
        let before = self.dag.state_at(parent, &self.alloc);
        self.dag
            .identify(&mut c, &before, &st, &|n: Nid| self.alloc.uid(n));
        let ops = crate::history::retained_local_operations(&c, &before, &st);
        self.publish_with_retained(c, st, ref_seq + 1, ops);
        seq
    }

    /// Publishes an identified commit and its implied ref move. The caller sets both clocks and
    /// prepares the landing ref's next sequence before this shared append.
    pub(crate) fn publish_commit(&mut self, c: Commit, st: Rc<State>, next_ref_seq: u64) {
        self.publish_with_retained(c, st, next_ref_seq, Vec::new());
    }

    fn publish_with_retained(
        &mut self,
        c: Commit,
        st: Rc<State>,
        next_ref_seq: u64,
        ops: Vec<crate::dag::RetainedOp>,
    ) {
        let seq = c.seq;
        self.commit_seq = seq;
        let r = self
            .dag
            .refs
            .get_mut(&c.ref_id)
            .expect("the landing ref exists");
        let old = r.tip.replace(seq);
        r.ref_seq_next = next_ref_seq;
        r.moves.push(RefMove {
            old,
            new: Some(seq),
            reason: MoveReason::Commit,
            actor: c.actor.clone(),
            hlc: c.append_hlc,
        });
        self.dag.insert_with_retained(c, ops);
        self.markers.record_commit(&self.dag, &st, seq);
        self.feed.commit(&self.dag, &st, seq);
        self.dag.remember(seq, st);
    }

    fn statement_results(&self, eq: &tx::Equivalent, cand: &Cand<'_>) -> Vec<StmtResult> {
        let mut seen = BTreeSet::new();
        eq.stmts
            .iter()
            .enumerate()
            .map(|(i, (d, text))| {
                let targets = if seen.insert(*d) {
                    cand.targets
                        .get(d)
                        .map(|t| t.iter().copied().collect())
                        .unwrap_or_default()
                } else {
                    Vec::new()
                };
                StmtResult {
                    index: i + 1,
                    text: text.clone(),
                    targets,
                }
            })
            .collect()
    }

    /// A group-C command as one procedure call ([API §10]: "each equals `Mutation` with the procedure's name").
    fn procedure(&mut self, name: &str, args: Vec<(String, P)>, ctx: &Ctx) -> Res<Reply> {
        self.procedure_moving(name, args, None, ctx)
    }

    /// A procedure call with `--move-lease` ([AR §5a.4]).
    fn procedure_moving(
        &mut self,
        name: &str,
        args: Vec<(String, P)>,
        move_lease: Option<&str>,
        ctx: &Ctx,
    ) -> Res<Reply> {
        let stmts = vec![Stmt::Call {
            proc: name.to_string(),
            args,
        }];
        let after = move_lease.map_or(After::Nothing, |b| After::MoveLease(b.to_string()));
        self.tx(&stmts, "", ctx, Some(name), None, Keying::Block, after)
    }

    /// `Mutation` ([API §9.7]): a named mutation by name; the procedures are the group-C commands.
    // spec: [API §9.7]
    fn mutation(
        &mut self,
        name: &str,
        params: &[(String, P)],
        message: &str,
        move_lease: Option<&str>,
        ctx: &Ctx,
    ) -> Res<Reply> {
        if move_lease.is_some() && name != "tx.set" && name != "tx.complete" {
            return Err(Refusal::usage_arg(
                "move_lease",
                "--move-lease goes with tx.set and tx.complete",
            ));
        }
        if [
            "tx.claim",
            "tx.complete",
            "tx.heartbeat",
            "tx.release",
            "tx.reclaim",
        ]
        .contains(&name)
        {
            return self.procedure_moving(name, params.to_vec(), move_lease, ctx);
        }
        if let Some(cmd) = file_mutation(name, params)? {
            return self.dispatch(&cmd, ctx, None);
        }
        let caller = self.resolve_keyed(ctx, false, move_lease)?;
        let tip = self.dag.live(&caller.branch).and_then(|r| r.tip);
        let base = self.dag.state_at(tip, &self.alloc);
        let uidx = &self.alloc.uidx;
        let kind_of = |t: &Target| -> Option<String> {
            let n = match t {
                Target::Id(n) => *n,
                Target::Uid(u) => *uidx.get(u)?,
                Target::Var(_) => return None,
            };
            base.nodes.get(&n).map(|x| x.kind.clone())
        };
        let e = mutation::expand(&base.schema, name, params, &kind_of)?;
        drop(base);
        let stmts = e.stmts.clone();
        self.tx(
            &stmts,
            message,
            ctx,
            None,
            Some((name, &e, params)),
            Keying::Block,
            move_lease.map_or(After::Nothing, |b| After::MoveLease(b.to_string())),
        )
    }

    /// `Schema` ([API §9.8]): weakening items, and policy rows set, changed or removed. After the caller context and the
    /// lookup: the role row, then per item [F08 §8.2]'s names and §8.5's rules ([`Schema::check_item`]), an item of
    /// classes 1–4 whose key the view holds or that is a core key (E405 `schema weakening`); a project field takes the
    /// view's largest `decl` + 1 ([F08 §8.5.2]). A policy item's value is written in its canonical form, and a `null`
    /// value or the row's default removes the item ([F08 §8.5.6]: absence is the default's one form).
    // spec: [API §9.8]
    fn schema(&mut self, items: &[Item], message: &str, ctx: &Ctx) -> Res<Reply> {
        let caller = self.resolve_keyed(ctx, false, None)?;
        self.writable(&caller.branch, false)?;
        let mut args = BTreeMap::new();
        let uid = |n: Nid| {
            self.alloc
                .uids
                .get(&n)
                .map_or_else(|| n.to_string(), |u| format!("#u:{}", u.hex()))
        };
        args.insert(
            "items".to_string(),
            Cj::Arr(items.iter().map(|i| item_cj(i, &uid)).collect()),
        );
        if !message.is_empty() {
            args.insert("message".to_string(), Cj::Str(message.to_string()));
        }
        let payload = cmd_payload("Schema", args);
        let key = self.key_of(ctx, &caller, &caller.branch, &payload);
        if let Some(r) = self.keyed(&key, &payload, &caller.branch, ctx, &caller)? {
            return Ok(r);
        }
        let rights = self.rights(&caller, ctx);
        rights
            .statement(1, "schema-change")
            .map_err(|e| e.finish(Some(1)))?;
        let tip = self.dag.live(&caller.branch).and_then(|r| r.tip);
        let base = self.dag.state_at(tip, &self.alloc);
        let mut st = (*base).clone();
        let mut keys = Vec::new();
        for (i, it) in items.iter().enumerate() {
            let at = Some(i + 1);
            let k = it.key();
            if let Item::Policy(p) = it {
                st.schema.check_item(it).map_err(|e| e.finish(at))?;
                let default = policy::default_policy(&p.name).expect("a checked policy row");
                let value = p
                    .value
                    .as_deref()
                    .and_then(|v| policy::canonical_policy(&p.name, v))
                    .filter(|v| *v != default);
                match value {
                    Some(v) => {
                        st.schema.items.insert(
                            k.clone(),
                            Item::Policy(crate::schema::PolicyItem {
                                name: p.name.clone(),
                                value: Some(v),
                            }),
                        );
                    }
                    None => {
                        st.schema.items.remove(&k);
                    }
                }
                keys.push(k.text());
                continue;
            }
            if Schema::is_core(&k) || st.schema.items.contains_key(&k) {
                return Err(Refusal::lq(
                    "E405",
                    format!("schema weakening: {} is held already", k.text()),
                )
                .finish(at));
            }
            st.schema.check_item(it).map_err(|e| e.finish(at))?;
            let mut it = it.clone();
            if let Item::Field(f) = &mut it {
                let most = crate::schema::core()
                    .fields
                    .iter()
                    .map(|x| x.decl)
                    .chain(st.schema.items.values().filter_map(|x| match x {
                        Item::Field(x) => Some(x.decl),
                        _ => None,
                    }))
                    .max()
                    .unwrap_or(0);
                f.decl = most + 1;
            }
            keys.push(k.text());
            st.schema.items.insert(k, it);
        }
        // A project kind declares at least one status ([F08 §8.5.1]).
        for it in items {
            if let Item::Kind(k) = it
                && st.schema.values(&k.name, "status").is_empty()
            {
                return Err(Refusal::lq(
                    "E405",
                    format!(
                        "schema weakening: project kind {} declares no status",
                        k.name
                    ),
                )
                .finish(Some(items.len())));
            }
        }
        for item in items {
            if let Item::Edge(edge) = item {
                edge.check_requested_forest()?;
            }
        }
        let msg = normalize_message(message)?;
        crate::inv::project_forest_conformance(&st).map_err(|_| {
            Refusal::lq("E405", "Schema: schema conformance (I11) would be violated")
                .line("nothing was written")
                .finish(None)
        })?;
        keys.sort();
        let cs = diff(&base, &st);
        let mut reply = Reply::ok(Data::Schema(keys));
        reply.branch = Some(caller.branch.clone());
        reply.rev = Some(tip.unwrap_or(0));
        reply.key = ctx.key.clone();
        reply.warnings = caller.warnings.clone();
        if ctx.dry {
            reply.outcome = Outcome::Dry;
            return Ok(reply);
        }
        let seq = self.append_commit(
            &caller,
            Rc::new(st),
            cs,
            msg,
            "verb",
            Some("schema".into()),
            None,
            key.map(|(k, _)| (k, payload)),
            Vec::new(),
            true,
            Vec::new(),
        );
        let entries =
            self.markers
                .commit_lands(&self.dag, seq, tip, &[], &mut self.hlc, self.env.wall_ms);
        reply.markers = self.listed(&entries);
        self.feed_markers(&entries, Some(seq));
        self.prune_rows();
        self.record_idem(
            key,
            payload,
            &caller.branch,
            Some(seq),
            ctx,
            Recorded {
                cmd: "Schema".into(),
                ..Recorded::default()
            },
        );
        reply.commit = Some(seq);
        reply.rev_new = Some(seq);
        Ok(reply)
    }

    /// A single strengthening candidate and its ordered data operations ([API §9.9]).
    // spec: [API §9.9]
    fn migrate(
        &mut self,
        items: &[ItemEdit],
        stmts: &[MigrationStmt],
        message: &str,
        ctx: &Ctx,
    ) -> Res<Reply> {
        let caller = self.resolve_keyed(ctx, false, None)?;
        let request = (items, stmts, message);
        let live_state = OnceCell::new();
        let base = || {
            live_state.get_or_init(|| {
                let tip = self.dag.live(&caller.branch).and_then(|r| r.tip);
                self.dag.state_at(tip, &self.alloc)
            })
        };
        let project_fresh = || {
            let base = base();
            let shape = base.schema.migration_shape(items);
            self.migration_payload(request, base, &shape, &caller.branch, None)
        };

        let (key, prospective) = if let Some(key) = Self::explicit_key(ctx) {
            (Some(key), None)
        } else if ctx.no_dedupe {
            // The payload is unused without a key. The execution binder handles these arguments.
            (None, Some(Ok([0; 16])))
        } else {
            let payload = project_fresh();
            let key = payload
                .as_ref()
                .ok()
                .and_then(|payload| self.key_of(ctx, &caller, &caller.branch, payload));
            (key, Some(payload))
        };
        let entry = key
            .as_ref()
            .and_then(|(key, _)| self.idempotency_entry(key));
        let original = entry
            .filter(|entry| entry.result.cmd == "Migrate")
            .and_then(|entry| {
                entry
                    .commit
                    .map(|(seq, _)| (entry, &self.dag.commits[&seq]))
            });
        let payload = if let Some((entry, commit)) = original {
            let parent = self
                .dag
                .state_at(commit.parents.first().copied(), &self.alloc);
            let landed = self.dag.state_at(Some(commit.seq), &self.alloc);
            self.migration_payload(
                request,
                &parent,
                &landed.schema,
                &entry.branch,
                Some(commit),
            )
        } else {
            prospective.unwrap_or_else(project_fresh)
        };
        let lookup = match (entry, &payload) {
            (Some(entry), Ok(payload)) => self.compare_entry(entry, payload, &caller.branch),
            _ => Lookup::Execute,
        };
        if let Some(replay) = self.keyed_result(lookup, &caller.branch, ctx, &caller)? {
            return Ok(replay);
        }
        self.writable(&caller.branch, false)?;
        let payload = payload?;
        let base = base();
        self.rights(&caller, ctx)
            .statement(1, "schema-change")
            .map_err(|e| e.finish(Some(1)))?;
        let edited = base.schema.migration(items)?;
        let requested_forest =
            items
                .iter()
                .try_for_each(|edit| match edited.items.get(&edit.key()) {
                    Some(Item::Edge(edge)) => edge.check_requested_forest(),
                    _ => Ok(()),
                });
        let no_edit = || {
            Refusal::bad_value(
                "shape",
                "items: at least one effective schema edit is required",
            )
        };
        // Preserve the raw no-op path ahead of the held default scan.
        if edited == base.schema {
            requested_forest?;
            return Err(no_edit());
        }
        for item in edited.items.values() {
            if let Item::Field(f) = item
                && let Some(crate::value::Value::Ref(n)) = &f.default
                && !self.alloc.uids.contains_key(n)
            {
                return Err(Refusal::lq(
                    "E111",
                    format!("the default of {} names an unallocated node {n}", f.name),
                ));
            }
        }
        requested_forest?;
        let mut a = crate::canon::Cs::new();
        let mut b = crate::canon::Cs::new();
        let edited_state = State {
            schema: edited.clone(),
            schema_conflicts: base.schema_conflicts.clone(),
            ..State::default()
        };
        let uid = |n| self.alloc.uid(n);
        crate::canon::schema_keys(base, &uid, &mut a);
        crate::canon::schema_keys(&edited_state, &uid, &mut b);
        if crate::canon::changed_keys(&a, &b).next().is_none() {
            return Err(no_edit());
        }
        let run = |store: &mut Self| {
            store.tx_block(
                Block::Migration(&edited, stmts),
                message,
                ctx,
                None,
                None,
                Keying::Given {
                    key,
                    payload,
                    cmd: "Migrate",
                    sym: "migrate",
                },
                After::Nothing,
            )
        };
        if !ctx.dry
            && stmts.iter().any(|s| {
                matches!(s,
            MigrationStmt::Graph(Stmt::Call { proc, .. }) if proc == "tx.complete")
            })
        {
            // Complete's conditional post-commit settlement can fail. A Migrate refusal
            // leaves both versioned and runtime state unchanged.
            let mut candidate = self.clone();
            let reply = run(&mut candidate)?;
            *self = candidate;
            Ok(reply)
        } else {
            run(self)
        }
    }

    fn migration_payload(
        &self,
        (items, stmts, message): (&[ItemEdit], &[MigrationStmt], &str),
        base: &State,
        schema: &Schema,
        branch: &str,
        original: Option<&Commit>,
    ) -> Res<[u8; 16]> {
        let historical = OnceCell::new();
        let resolve_commit = |field: &str, coordinate: &str, text: &str| {
            let dag = match original {
                Some(commit) => historical.get_or_init(|| self.migration_history(commit)),
                None => &self.dag,
            };
            tx::bind_commit_ref(
                dag,
                branch,
                &self.env,
                self.cfg.reflog_expire_ms,
                field,
                text,
                Some(coordinate),
            )
        };
        let visible: BTreeMap<_, _> = self
            .alloc
            .rows
            .iter()
            .filter(|(_, (_, _, _, seq))| original.is_none_or(|c| *seq < c.seq))
            .map(|(n, (uid, ..))| (*n, *uid))
            .collect();
        let by_uid = visible.iter().map(|(n, u)| (*u, *n)).collect();
        let (next_id, original_creates) = original.map_or((self.next_id, None), |c| {
            let prior = visible
                .keys()
                .next_back()
                .map_or(1, |n| n.0.saturating_add(1));
            let created: Vec<_> = self
                .alloc
                .rows
                .iter()
                .filter(|(_, (_, _, _, seq))| *seq == c.seq)
                .map(|(n, (uid, ..))| (*n, *uid))
                .collect();
            (
                created.first().map_or(prior, |(n, _)| n.0),
                Some(created.into_iter()),
            )
        });
        let mut projection = MigrationProjection {
            base,
            schema,
            visible,
            by_uid,
            next_id,
            original_creates,
            locals: BTreeMap::new(),
            names: BTreeMap::new(),
            random: 0,
            seed: self.inited.as_ref().map_or(0, |i| i.seed),
            command: self.n,
            commit: &resolve_commit,
        };
        let mut args = BTreeMap::from([(
            "items".into(),
            Cj::Arr(
                items
                    .iter()
                    .map(|i| i.cj(&|n| projection.uid_text(n)))
                    .collect(),
            ),
        )]);
        if !stmts.is_empty() {
            args.insert(
                "stmts".into(),
                Cj::Arr(
                    stmts
                        .iter()
                        .enumerate()
                        .map(|(i, s)| projection.stmt(s, i + 1))
                        .collect::<Res<_>>()?,
                ),
            );
        }
        if !message.is_empty() {
            args.insert("message".into(), Cj::Str(message.into()));
        }
        Ok(cmd_payload("Migrate", args))
    }

    // Rev bindings use the commits and ref moves visible to the original attempt.
    fn migration_history(&self, original: &Commit) -> Dag {
        let mut history = Dag::default();
        history.commits = self
            .dag
            .commits
            .range(..original.seq)
            .map(|(s, c)| (*s, c.clone()))
            .collect();
        for r in self.dag.refs.values() {
            let mut at = r.clone();
            at.moves.retain(|m| m.hlc < original.append_hlc);
            if r.id == original.ref_id {
                at.tip = original.parents.first().copied();
                at.deleted = false;
            } else if let Some(m) = at.moves.last() {
                at.tip = m.new;
                at.deleted = m.reason == MoveReason::Delete;
            } else if r.id != 0 {
                continue;
            } else {
                at.tip = None;
                at.deleted = false;
            }
            history.refs.insert(at.id, at);
        }
        history
    }

    fn migration_result(
        base: &State,
        after: &State,
        cs: &Changeset,
        uid: &dyn Fn(Nid) -> Uid,
        nid: &dyn Fn(Uid) -> Option<Nid>,
    ) -> Data {
        use crate::canon::{CKey, canonical_state, changed_keys};
        let p = canonical_state(base, uid);
        let q = canonical_state(after, uid);
        let item_text: BTreeMap<_, _> = cs
            .keys()
            .filter_map(|k| match k {
                Key::Schema(
                    i @ (ItemKey::Kind(_)
                    | ItemKey::Field(..)
                    | ItemKey::Enum(..)
                    | ItemKey::Edge(_)),
                ) => Some((crate::canon::schema_ckey(i), i.text())),
                _ => None,
            })
            .collect();
        let mut items = Vec::new();
        let mut migrated = BTreeSet::new();
        for k in changed_keys(&p, &q) {
            match k {
                CKey::Node { uid, .. } => migrated.extend(nid(*uid)),
                CKey::Schema { .. } => items.extend(item_text.get(k).cloned()),
            }
        }
        items.sort();
        Data::Migrate {
            items,
            migrated: migrated.into_iter().collect(),
        }
    }

    /// Records the idempotency entry of an outcome that appended records ([API §7.4] "What is recorded"): in the
    /// header of the commit that carries the result, else as an `Idem` record whose HLC opens the window.
    pub(crate) fn record_idem(
        &mut self,
        key: Option<([u8; 16], bool)>,
        payload: [u8; 16],
        branch: &str,
        seq: Option<u64>,
        ctx: &Ctx,
        result: Recorded,
    ) {
        let Some((k, default_key)) = key else { return };
        let append_hlc = match seq {
            Some(s) => self.dag.commits[&s].append_hlc,
            None => self.hlc.record(self.env.wall_ms),
        };
        let r = self.branch_ref(branch);
        let ref_id = r.map_or(0, |r| r.id);
        let rs = seq.map(|s| self.dag.commits[&s].ref_seq);
        self.idem.record(
            k,
            Entry {
                payload,
                ref_id,
                branch: branch.to_string(),
                commit: seq.zip(rs),
                default_key,
                append_hlc,
                key_text: ctx.key.clone(),
                result,
            },
        );
    }

    /// The payload of `RunOpen` or `RunClose` over its arguments as given ([API §7.3]): an argument that is `null` is
    /// left out, as an omitted one is.
    fn verb_payload(name: &str, args: &[(&str, P)]) -> [u8; 16] {
        cmd_payload(
            name,
            args.iter()
                .filter(|(_, v)| *v != P::Null)
                .map(|(k, v)| (k.to_string(), p_cj(v)))
                .collect(),
        )
    }

    /// `RunOpen` ([API §10.7]): a `run` node titled `name`, status `running`, `started` = now, and a `runs_in` edge to
    /// the lane of `lane`; keyed by `payload(c)` and looked up before `name_taken`.
    // spec: [API §10.7]
    fn run_open(&mut self, name: &str, fields: &[(String, P)], ctx: &Ctx) -> Res<Reply> {
        let caller = self.resolve_keyed(ctx, false, None)?;
        self.writable(&caller.branch, false)?;
        let mut args: Vec<(&str, P)> = vec![("name", P::Text(name.to_string()))];
        args.extend(fields.iter().map(|(k, v)| (k.as_str(), v.clone())));
        let payload = Self::verb_payload("RunOpen", &args);
        let key = self.key_of(ctx, &caller, &caller.branch, &payload);
        if let Some(r) = self.keyed(&key, &payload, &caller.branch, ctx, &caller)? {
            return Ok(r);
        }
        self.rights(&caller, ctx)
            .verb("run")
            .map_err(|e| e.finish(None))?;
        let tip = self.dag.live(&caller.branch).and_then(|r| r.tip);
        let base = self.dag.state_at(tip, &self.alloc);
        if base
            .nodes
            .values()
            .any(|x| x.live() && x.kind == "run" && x.text("title") == Some(name))
        {
            return Err(Refusal::new(
                "name_taken",
                6,
                format!("run {name} already exists on {}", caller.branch),
            )
            .key("name", name));
        }
        let mut fs = vec![
            ("title".to_string(), P::Text(name.to_string())),
            ("started".into(), P::Int(self.env.now_s())),
        ];
        let mut lane = None;
        for (k, v) in fields {
            if k == "lane" {
                lane = Some(v.clone());
            } else {
                // `harness` and `model` are the run's fields (decl 29, 30; [F08 §9.3]), which CX-6 reads.
                fs.push((k.clone(), v.clone()));
            }
        }
        let edges_out = match lane {
            Some(P::Text(l)) => {
                let n = base
                    .nodes
                    .iter()
                    .find(|(_, x)| {
                        x.live() && x.kind == "lane" && x.text("title") == Some(l.as_str())
                    })
                    .map(|(n, _)| *n)
                    .ok_or_else(|| Refusal::not_found("lane", l.clone()))?;
                vec![("runs_in".to_string(), Target::Id(n))]
            }
            _ => Vec::new(),
        };
        drop(base);
        let stmts = vec![Stmt::Create {
            name: Some("r".into()),
            kind: "run".into(),
            fields: fs,
            body: None,
            under: None,
            position: None,
            edges_out,
            edges_in: Vec::new(),
        }];
        let before = self.next_id;
        let mut reply = self.tx(
            &stmts,
            "",
            ctx,
            None,
            None,
            Keying::Given {
                key,
                payload,
                cmd: "RunOpen",
                sym: "run open",
            },
            After::Nothing,
        )?;
        reply.statements.clear();
        reply.data = Data::RunOpen(Nid(before), name.to_string());
        Ok(reply)
    }

    /// `RunClose` ([API §10.7]): the run's status `outcome`, `ended` = now, I14's guard for `green`, and every lease
    /// scoped to the run released in the same group (reason 7).
    // spec: [API §10.7]
    // rule: LE-004
    fn run_close(&mut self, name: &str, outcome: &str, ctx: &Ctx) -> Res<Reply> {
        let caller = self.resolve_keyed(ctx, false, None)?;
        self.writable(&caller.branch, false)?;
        let payload = Self::verb_payload(
            "RunClose",
            &[
                ("name", P::Text(name.to_string())),
                ("outcome", P::Text(outcome.to_string())),
            ],
        );
        let key = self.key_of(ctx, &caller, &caller.branch, &payload);
        if let Some(r) = self.keyed(&key, &payload, &caller.branch, ctx, &caller)? {
            return Ok(r);
        }
        self.rights(&caller, ctx)
            .verb("run")
            .map_err(|e| e.finish(None))?;
        if !["green", "red", "stopped", "died"].contains(&outcome) {
            return Err(Refusal::usage_arg(
                "outcome",
                format!("run close takes green, red, stopped or died, not {outcome}"),
            ));
        }
        let tip = self.dag.live(&caller.branch).and_then(|r| r.tip);
        let base = self.dag.state_at(tip, &self.alloc);
        let run = base
            .nodes
            .iter()
            .find(|(_, x)| x.live() && x.kind == "run" && x.text("title") == Some(name))
            .map(|(n, _)| *n)
            .ok_or_else(|| Refusal::not_found("run", name))?;
        drop(base);
        let stmts = vec![Stmt::Set {
            target: Target::Id(run),
            fields: vec![
                ("ended".into(), P::Int(self.env.now_s())),
                ("status".into(), P::Text(outcome.to_string())),
            ],
            incr: Vec::new(),
            body: None,
            guard: None,
        }];
        let before: BTreeSet<u64> = self
            .leases
            .values()
            .filter(|l| l.ended.is_none())
            .map(|l| l.id)
            .collect();
        let mut reply = self.tx(
            &stmts,
            "",
            ctx,
            None,
            None,
            Keying::Given {
                key,
                payload,
                cmd: "RunClose",
                sym: "run close",
            },
            After::RunClose(run),
        )?;
        reply.statements.clear();
        let released: Vec<u64> = if reply.outcome == Outcome::Ok {
            self.leases
                .values()
                .filter(|l| before.contains(&l.id) && l.ended == Some(lease::EndReason::RunClose))
                .map(|l| l.id)
                .collect()
        } else {
            Vec::new()
        };
        reply.data = Data::RunClose(run, outcome.to_string(), released);
        Ok(reply)
    }

    /// `BranchCreate` ([API §11.1]): after the lookup, RN-1 to RN-8, a `RefUpdate` (create) with the fork commit as
    /// the tip.
    // spec: [API §11.1]
    fn branch_create(
        &mut self,
        name: &str,
        from: Option<&str>,
        kind: Option<RefKind>,
        ctx: &Ctx,
    ) -> Res<Reply> {
        let caller = self.resolve_keyed(ctx, false, None)?;
        let mut args = BTreeMap::new();
        args.insert("name".to_string(), Cj::Str(name.to_string()));
        if let Some(f) = from {
            args.insert("from".to_string(), Cj::Str(f.to_string()));
        }
        if let Some(k) = kind {
            args.insert("kind".to_string(), Cj::Str(k.token().to_string()));
        }
        let payload = cmd_payload("BranchCreate", args);
        // The branch of the command is the ref it creates.
        let lookup_name = dag::complete_name(name, false, kind)
            .map(|(n, _)| n)
            .unwrap_or_else(|_| name.to_string());
        let key = self.key_of(ctx, &caller, &lookup_name, &payload);
        if let Some(r) = self.keyed(&key, &payload, &lookup_name, ctx, &caller)? {
            return Ok(r);
        }
        self.rights(&caller, ctx)
            .verb("branch")
            .map_err(|e| e.finish(None))?;
        let (full, _) = dag::check_new_name(name, false, kind)?;
        dag::check_unique(&self.dag, &full)?;
        let src = from.unwrap_or(&caller.branch).to_string();
        self.fork_commit(&src)?;
        let mut reply = Reply::ok(Data::None);
        reply.warnings = caller.warnings.clone();
        reply.branch = Some(full.clone());
        if ctx.dry {
            reply.rev = self.fork_commit(&src).ok();
            reply.outcome = Outcome::Dry;
            return Ok(reply);
        }
        let (full, id, k, fork, markers) = self.create_ref(name, &src, kind, &caller.actor)?;
        reply.rev = Some(fork);
        reply.markers = markers;
        self.record_idem(
            key,
            payload,
            &full,
            None,
            ctx,
            Recorded {
                cmd: "BranchCreate".into(),
                items: vec![ResultItem::RefMove {
                    ref_id: id,
                    reason: MoveReason::Create.code(),
                    old: None,
                    new: Some(fork),
                }],
                yields: Vec::new(),
            },
        );
        reply.data = Data::BranchCreate(full, id, k, Some(fork));
        Ok(reply)
    }

    /// `LaneOpen` ([API §11.5]): one group, in order — a commit on `main` creating the `lane` node (`title` = `name`,
    /// status `active`, `worktree_path` the path value of `worktree` under root `abs`, `git_branch`, `base_sha`,
    /// `store_branch` = `lane/<name>`), which carries the idempotency pair; then `BranchCreate(lane/<name>, from:
    /// main)`, which forks the lane from that commit, so the lane holds its own lane node; then `WorktreeBind(worktree,
    /// lane/<name>)` with the designation of [F18 §3.5]. Refusals: `BranchCreate`'s and `WorktreeBind`'s, checked
    /// before anything is written; a `worktree` that is not a tree is usage (exit 2); a `base` that names no commit of
    /// the tree's repository is E301.
    // spec: [API §11.5]
    // rule: WV-004
    fn lane_open(
        &mut self,
        name: &str,
        worktree: &str,
        git_branch: Option<&str>,
        base: Option<&str>,
        ctx: &Ctx,
    ) -> Res<Reply> {
        let caller = self.resolve_keyed(ctx, false, None)?;
        let dir = crate::links::canon_abs(worktree);
        let mut args = BTreeMap::new();
        args.insert("name".to_string(), Cj::Str(name.to_string()));
        args.insert("worktree".to_string(), Cj::Str(dir.clone()));
        if let Some(g) = git_branch {
            args.insert("git_branch".to_string(), Cj::Str(g.to_string()));
        }
        if let Some(b) = base {
            args.insert("base".to_string(), Cj::Str(b.to_string()));
        }
        let payload = cmd_payload("LaneOpen", args);
        let key = self.key_of(ctx, &caller, "main", &payload);
        if let Some(r) = self.keyed(&key, &payload, "main", ctx, &caller)? {
            return Ok(r);
        }
        self.rights(&caller, ctx)
            .verb("lane")
            .map_err(|e| e.finish(None))?;
        let (full, _) = dag::check_new_name(name, false, Some(RefKind::Work))?;
        dag::check_unique(&self.dag, &full)?;
        if !self.files.fs.trees.contains_key(&dir) {
            return Err(Refusal::usage_arg(
                "worktree",
                format!("{dir} is not a tree ([F18 §3.5])"),
            ));
        }
        let base_sha = match base {
            None => None,
            Some(b) => {
                let prefix = b.split_once(':').map_or(b, |(_, h)| h).to_ascii_lowercase();
                let (repo, _) = self
                    .files
                    .git
                    .of_tree(&dir)
                    .ok_or_else(|| Refusal::lq("E301", format!("{dir} has no git history")))?;
                let hits: Vec<&String> = repo
                    .commits
                    .keys()
                    .filter(|id| {
                        id.split_once(':')
                            .map_or(id.as_str(), |(_, h)| h)
                            .starts_with(&prefix)
                    })
                    .collect();
                match hits.as_slice() {
                    [id] => {
                        let hex = id.split_once(':').map_or(id.as_str(), |(_, h)| h);
                        Some(format!("{}:{hex}", repo.algo.name()))
                    }
                    [] => return Err(Refusal::lq("E301", format!("{b} names no commit"))),
                    _ => {
                        return Err(Refusal::usage_arg(
                            "base",
                            format!("{b} names several commits"),
                        ));
                    }
                }
            }
        };
        // `WorktreeBind`'s refusals first: the group writes nothing when the binding would be refused.
        let quiet = Ctx {
            key: None,
            no_dedupe: true,
            ..ctx.clone()
        };
        let main_ctx = Ctx {
            branch: Some("main".into()),
            ..ctx.clone()
        };
        let mut fields = vec![
            ("title".to_string(), P::Text(name.to_string())),
            ("worktree_path".into(), P::Text(format!("abs:{dir}"))),
            ("store_branch".into(), P::Text(full.clone())),
        ];
        if let Some(g) = git_branch {
            fields.push(("git_branch".into(), P::Text(g.to_string())));
        }
        if let Some(b) = base_sha {
            fields.push(("base_sha".into(), P::Text(b)));
        }
        let stmts = vec![Stmt::Create {
            name: Some("l".into()),
            kind: "lane".into(),
            fields,
            body: None,
            under: None,
            position: None,
            edges_out: Vec::new(),
            edges_in: Vec::new(),
        }];
        if ctx.dry {
            let mut reply = Reply::ok(Data::None);
            reply.branch = Some("main".into());
            reply.outcome = Outcome::Dry;
            return Ok(reply);
        }
        let lane = Nid(self.next_id);
        let mut reply = self.tx(
            &stmts,
            "",
            &main_ctx,
            None,
            None,
            Keying::Given {
                key,
                payload,
                cmd: "LaneOpen",
                sym: "lane open",
            },
            After::Nothing,
        )?;
        reply.statements.clear();
        let (full, ref_id, _, fork, markers) =
            self.create_ref(name, "main", Some(RefKind::Work), &caller.actor)?;
        reply.markers.extend(markers);
        let bind = self.worktree_bind(&dir, &full, false, &quiet)?;
        let binding = match bind.data {
            Data::Bind(b) => *b,
            other => panic!("WorktreeBind answers with its binding, not {other:?}"),
        };
        reply.warnings.extend(bind.warnings);
        reply.data = Data::LaneOpen(Box::new(LaneOpenData {
            lane,
            ref_: full,
            ref_id,
            fork,
            binding,
        }));
        Ok(reply)
    }

    /// `LaneClose` ([API §11.5]): one commit on `main` setting the lane node's status through the door `lane-close`
    /// ([RULES/status-machines] DR-013, TR-072 to TR-080) — `merged` when tip(`main`) contains the lane's tip, `abandoned`
    /// otherwise, `frozen` for `freeze` — and the removal of the lane's directory binding, in one group. The
    /// idempotency pair is on the commit.
    // spec: [API §11.5]
    // rule: DR-013, WV-004
    fn lane_close(&mut self, name: &str, mode: Option<&str>, ctx: &Ctx) -> Res<Reply> {
        let caller = self.resolve_keyed(ctx, false, None)?;
        let mut args = BTreeMap::new();
        args.insert("name".to_string(), Cj::Str(name.to_string()));
        if let Some(m) = mode.filter(|m| *m != "close") {
            args.insert("mode".to_string(), Cj::Str(m.to_string()));
        }
        let payload = cmd_payload("LaneClose", args);
        let key = self.key_of(ctx, &caller, "main", &payload);
        if let Some(r) = self.keyed(&key, &payload, "main", ctx, &caller)? {
            return Ok(r);
        }
        self.rights(&caller, ctx)
            .verb("lane")
            .map_err(|e| e.finish(None))?;
        let freeze = match mode.unwrap_or("close") {
            "close" => false,
            "freeze" => true,
            m => {
                return Err(Refusal::usage_arg(
                    "mode",
                    format!("lane close takes close or freeze, not {m}"),
                ));
            }
        };
        let full = dag::complete_name(name, false, Some(RefKind::Work))
            .map(|(n, _)| n)
            .unwrap_or_else(|_| format!("lane/{name}"));
        let main_tip = self.dag.live("main").and_then(|r| r.tip);
        let main_st = self.dag.state_at(main_tip, &self.alloc);
        let (lane, dir) = main_st
            .nodes
            .iter()
            .find(|(_, x)| x.live() && x.kind == "lane" && x.text("store_branch") == Some(&full))
            .map(|(n, x)| {
                let dir = match x.fields.get("worktree_path") {
                    Some(crate::value::Value::Path(p)) => Some(p.text.clone()),
                    _ => None,
                };
                (*n, dir)
            })
            .ok_or_else(|| Refusal::not_found("lane", name))?;
        drop(main_st);
        let lane_tip = self
            .dag
            .refs
            .values()
            .filter(|r| r.name == full)
            .max_by_key(|r| r.id)
            .and_then(|r| r.tip);
        let status = if freeze {
            "frozen"
        } else if lane_tip.is_none_or(|t| self.dag.ancestors(main_tip).contains(&t)) {
            "merged"
        } else {
            "abandoned"
        };
        let stmts = vec![Stmt::Set {
            target: Target::Id(lane),
            fields: vec![("status".into(), P::Text(status.to_string()))],
            incr: Vec::new(),
            body: None,
            guard: None,
        }];
        let expansion = mutation::Expansion {
            stmts: stmts.clone(),
            text: format!("TX {{ SET {lane}.status = '{status}' }}"),
            lq_stmts: vec![(1, format!("SET {lane}.status = '{status}'"))],
            params: Vec::new(),
            door: Some(crate::status::Door::LaneClose),
        };
        let main_ctx = Ctx {
            branch: Some("main".into()),
            ..ctx.clone()
        };
        if ctx.dry {
            let mut reply = Reply::ok(Data::LaneClose(lane, status.to_string(), dir));
            reply.branch = Some("main".into());
            reply.outcome = Outcome::Dry;
            return Ok(reply);
        }
        let mut reply = self.tx(
            &stmts,
            "",
            &main_ctx,
            None,
            Some(("tx.lane-close", &expansion, &[])),
            Keying::Given {
                key,
                payload,
                cmd: "LaneClose",
                sym: "lane close",
            },
            After::Nothing,
        )?;
        reply.statements.clear();
        let unbound = match &dir {
            Some(d)
                if self
                    .heads
                    .get(crate::heads::HeadKind::Directory, d)
                    .is_some() =>
            {
                self.heads
                    .rows
                    .remove(&(crate::heads::HeadKind::Directory, d.clone()));
                self.hlc.record(self.env.wall_ms);
                Some(d.clone())
            }
            _ => None,
        };
        reply.data = Data::LaneClose(lane, status.to_string(), unbound);
        Ok(reply)
    }

    /// The fork commit a revision names: a live ref's tip, or a commit by its seq `s<seq>` (E301 when it names nothing
    /// or a ref without a commit).
    fn fork_commit(&self, src: &str) -> Res<u64> {
        if let Some(n) = src.strip_prefix('s').and_then(|x| x.parse::<u64>().ok())
            && self.dag.commits.contains_key(&n)
            && !self.pruned.contains(&n)
        {
            return Ok(n);
        }
        self.dag
            .live(src)
            .ok_or_else(|| Refusal::lq("E301", format!("{src} names nothing")))?
            .tip
            .ok_or_else(|| Refusal::lq("E301", format!("{src} has no commit")))
    }

    /// Creates a ref at the commit `src` names ([API §11.1] "Effect"): RN-1 to RN-8, the `RefUpdate` (create) with the
    /// fork commit as the tip and `ref_id` = `next_ref_id`, then the ref group's `Marker` record (ME-007). Returns the
    /// full name, the ref id, the kind, the fork commit and the listed marker entries. `BranchCreate` and `Checkout`
    /// with `branch_new` compose from it.
    pub(crate) fn create_ref(
        &mut self,
        name: &str,
        src: &str,
        kind: Option<RefKind>,
        actor: &str,
    ) -> Res<(String, u32, RefKind, u64, Vec<MarkerOut>)> {
        let (full, k) = dag::check_new_name(name, false, kind)?;
        dag::check_unique(&self.dag, &full)?;
        let fork = self.fork_commit(src)?;
        let id = self.next_ref_id;
        self.next_ref_id += 1;
        let hlc = self.hlc.record(self.env.wall_ms);
        self.dag.refs.insert(
            id,
            Ref {
                id,
                name: full.clone(),
                kind: k,
                tip: Some(fork),
                ref_seq_next: 1,
                fork: Some(fork),
                deleted: false,
                message: None,
                pinned: false,
                moves: vec![RefMove {
                    old: None,
                    new: Some(fork),
                    reason: MoveReason::Create,
                    actor: actor.to_string(),
                    hlc,
                }],
            },
        );
        // ME-007: the fork joins the holders of every closed hold at its fork commit (the ref group's Marker record).
        let st = self.dag.state_at(Some(fork), &self.alloc);
        let y = self.dag.refs[&id].clone();
        let entries = self.markers.fork(
            &self.dag,
            &y,
            &st,
            Group::Move(hlc),
            &mut self.hlc,
            self.env.wall_ms,
        );
        let markers = self.listed(&entries);
        // [LQ/std §2.15]: a create's commit column is the new tip.
        self.feed.event(
            self.commit_seq,
            &full,
            Some(fork),
            None,
            "create",
            "ref",
            full.clone(),
            actor,
            None,
        );
        self.feed_markers(&entries, None);
        Ok((full, id, k, fork, markers))
    }

    /// `dropped` of a `BranchDelete` ([API §11.2]): the commits reachable from the ref's tip and from no other live
    /// ref, and the completions and deletions among them.
    fn dropped(&self, ref_id: u32, tip: Option<u64>) -> (u64, u64, u64) {
        let mine = self.dag.ancestors(tip);
        let others: BTreeSet<u64> = self
            .dag
            .live_refs()
            .filter(|x| x.id != ref_id)
            .flat_map(|x| self.dag.ancestors(x.tip))
            .collect();
        let dropped: Vec<u64> = mine.difference(&others).copied().collect();
        let (mut completions, mut deletions) = (0, 0);
        for c in &dropped {
            for (k, (_, after)) in &self.dag.commits[c].changeset {
                match (k, after) {
                    (
                        Key::Node(_, crate::state::Aspect::Status),
                        KState::Plain(Some(KVal::Status { status, .. })),
                    ) if status == "done" => completions += 1,
                    (
                        Key::Node(_, crate::state::Aspect::Existence),
                        KState::Plain(Some(KVal::Deleted { .. })),
                    ) => deletions += 1,
                    _ => {}
                }
            }
        }
        (dropped.len() as u64, completions, deletions)
    }

    /// The leases a deleted branch releases (LE-008): every task lease on the branch that has not ended, whatever its
    /// liveness (an expired one could otherwise be renewed on a deleted branch, LE-011); role leases hold no node of the
    /// branch and stay (the session role lease's branch "fixes nothing", [API §10.1]; a run role lease ends with its
    /// run). One `Lease` record each, after the Marker record ([F05 §4.7] ref group), each an `end` entry of the feed.
    /// `BranchDelete` and the deletions of `OpRestore` call it. Returns the released lease ids.
    // rule: LE-008
    pub(crate) fn release_branch_leases(&mut self, name: &str) -> Vec<u64> {
        let released: Vec<u64> = self
            .leases
            .values()
            .filter(|l| l.branch == name && l.kind == lease::LeaseKind::Task && l.ended.is_none())
            .map(|l| l.id)
            .collect();
        for id in &released {
            let l = self.leases.get_mut(id).expect("a lease");
            l.ended = Some(lease::EndReason::BranchDeleted);
            let (task, holder) = (l.task, l.holder.clone());
            self.hlc.record(self.env.wall_ms);
            self.feed.event(
                self.commit_seq,
                name,
                None,
                task,
                "end",
                "lease",
                format!("L-{id}"),
                &holder,
                None,
            );
        }
        released
    }

    /// `BranchDelete` ([API §11.2]): after the lookup, the ref marked deleted and the task leases on it released
    /// (LE-008).
    // spec: [API §11.2]
    // rule: LE-008
    fn branch_delete(&mut self, name: &str, force: bool, ctx: &Ctx) -> Res<Reply> {
        let caller = self.resolve_keyed(ctx, false, None)?;
        let mut args = BTreeMap::new();
        args.insert("name".to_string(), Cj::Str(name.to_string()));
        if force {
            args.insert("force".to_string(), Cj::Bool(true));
        }
        let payload = cmd_payload("BranchDelete", args);
        let key = self.key_of(ctx, &caller, name, &payload);
        if let Some(r) = self.keyed(&key, &payload, name, ctx, &caller)? {
            return Ok(r);
        }
        self.rights(&caller, ctx)
            .verb("branch")
            .map_err(|e| e.finish(None))?;
        let r = self
            .dag
            .live(name)
            .ok_or_else(|| Refusal::lq("E301", format!("no live ref {name}")))?
            .clone();
        if name == "main" || !matches!(r.kind, RefKind::Work | RefKind::Plan) {
            return Err(Refusal::usage_arg(
                "name",
                format!("{name} is not deleted with branch -d"),
            ));
        }
        let main_anc = self
            .dag
            .ancestors(self.dag.live("main").and_then(|m| m.tip));
        if !force && r.tip.is_some_and(|t| !main_anc.contains(&t)) {
            return Err(
                Refusal::new("not_merged", 6, format!("{name} is not merged into main"))
                    .key("ref", name),
            );
        }
        let dropped = self.dropped(r.id, r.tip);
        let mut reply = Reply::ok(Data::None);
        reply.warnings = caller.warnings.clone();
        reply.branch = Some(name.to_string());
        reply.rev = Some(r.tip.unwrap_or(0));
        if ctx.dry {
            reply.outcome = Outcome::Dry;
            return Ok(reply);
        }
        let hlc = self.hlc.record(self.env.wall_ms);
        // ME-005: the ref leaves every holder set (the ref group's Marker record precedes its Lease records).
        let entries = self.markers.ref_deleted(
            &self.dag,
            &r,
            Group::Move(hlc),
            &mut self.hlc,
            self.env.wall_ms,
        );
        reply.markers = self.listed(&entries);
        self.feed.event(
            self.commit_seq,
            name,
            None,
            None,
            "delete",
            "ref",
            name.to_string(),
            &caller.actor,
            None,
        );
        self.feed_markers(&entries, None);
        let released = self.release_branch_leases(name);
        let x = self.dag.live_mut(name).expect("live");
        x.deleted = true;
        x.moves.push(RefMove {
            old: r.tip,
            new: None,
            reason: MoveReason::Delete,
            actor: caller.actor.clone(),
            hlc,
        });
        let mut items = vec![ResultItem::RefMove {
            ref_id: r.id,
            reason: MoveReason::Delete.code(),
            old: r.tip,
            new: None,
        }];
        items.extend(released.iter().map(|id| ResultItem::LeaseEnd {
            lease: *id,
            reason: lease::EndReason::BranchDeleted.code(),
        }));
        self.record_idem(
            key,
            payload,
            name,
            None,
            ctx,
            Recorded {
                cmd: "BranchDelete".into(),
                items,
                yields: Vec::new(),
            },
        );
        self.prune_rows();
        reply.data = Data::BranchDelete(name.to_string(), r.id, Some(dropped), released);
        Ok(reply)
    }

    /// The listed entries of a `Marker` record as a result's `markers` ([API §10.8]): `settled`, `deleted` and
    /// `cleared`, by (`#N`, origin ref name, commit, kind).
    // spec: [API §10.8]
    pub fn listed(&self, entries: &[markers::Entry]) -> Vec<MarkerOut> {
        let mut v: Vec<MarkerOut> = entries
            .iter()
            .filter_map(|e| {
                Some(MarkerOut {
                    kind: e.listed()?,
                    id: e.key.0,
                    ref_: self.ref_name(e.key.1),
                    commit: e.key.2,
                    outcome: e.outcome.clone(),
                    cause: e.cause,
                })
            })
            .collect();
        v.sort_by(|a, b| (a.id, &a.ref_, a.commit, a.kind).cmp(&(b.id, &b.ref_, b.commit, b.kind)));
        v
    }

    /// The name of a ref by id; empty for a deleted ref whose row a `gc` run expired ([F11 §3.8]), which only a marker
    /// that a later fork re-emits at an origin on that ref can still name.
    pub(crate) fn ref_name(&self, id: u32) -> String {
        self.dag
            .refs
            .get(&id)
            .map(|r| r.name.clone())
            .unwrap_or_default()
    }

    /// Records the listed entries of a `Marker` record in the change feed ([LQ/std §2.15]): the origin ref and commit,
    /// the entry's actor (a completion's holder, MF-009), else the origin commit's. `group` is the commit whose group
    /// carries the record, `None` for a ref group.
    pub(crate) fn feed_markers(&mut self, entries: &[markers::Entry], group: Option<u64>) {
        for e in entries {
            if let Some(k) = e.listed() {
                let origin = self.ref_name(e.key.1);
                let actor = e.holder.clone().unwrap_or_else(|| {
                    self.dag
                        .commits
                        .get(&e.key.2)
                        .map(|c| c.actor.clone())
                        .unwrap_or_default()
                });
                self.feed.event(
                    self.commit_seq,
                    &origin,
                    Some(e.key.2),
                    Some(e.key.0),
                    k.name(),
                    "marker",
                    format!("s{}", e.key.2),
                    &actor,
                    group,
                );
            }
        }
    }

    /// The runtime snapshot's `markers` ([API §15.7]): every row of `MARKERS` and `MARKERS_OLD`, by (`#N`, origin ref
    /// name, commit, kind), with its holders and the live refs it is active on (MC-4).
    pub fn marker_rows(&self) -> Vec<MarkerSnap> {
        let name = |id: &u32| self.ref_name(*id);
        let mut anc = markers::Anc::default();
        let mut v: Vec<MarkerSnap> = self
            .markers
            .rows()
            .map(|m| {
                let mut holders: Vec<String> = m.holders.iter().map(name).collect();
                holders.sort();
                let mut active_on: Vec<String> = if m.active() {
                    self.dag
                        .live_refs()
                        .filter(|r| !self.markers.absorbed_in(&self.dag, r, m, &mut anc))
                        .map(|r| r.name.clone())
                        .collect()
                } else {
                    Vec::new()
                };
                active_on.sort();
                MarkerSnap {
                    marker: m.clone(),
                    ref_: name(&m.key.1),
                    holders,
                    active_on,
                }
            })
            .collect();
        v.sort_by(|a, b| {
            (a.marker.key.0, &a.ref_, a.marker.key.2, a.marker.kind).cmp(&(
                b.marker.key.0,
                &b.ref_,
                b.marker.key.2,
                b.marker.kind,
            ))
        });
        v
    }

    /// `state(V)` ([API §15]): content, local and derived at a view.
    // spec: [API §15.1]
    pub fn snapshot(&self, ref_: &str, commit: Option<u64>) -> Snapshot {
        let st = self.dag.state_at(commit, &self.alloc);
        let rows = derived::recompute_all(&st);
        let local = self.dag.local_seqs_all(commit);
        let mut nodes: Vec<SnapNode> = st
            .nodes
            .iter()
            .map(|(n, x)| {
                let mut node = x.clone();
                // [API §15.3]: a tombstone keeps its kind, title and retained edges; its status and resolution are the
                // kind's initial values and its header enumerations their defaults (TB-012; spec sync 2b), since the
                // canonical form carries none of them.
                if !node.live() {
                    node.fields.retain(|f, _| f == "title");
                    node.status = st.schema.initial_status(&node.kind).unwrap_or_default();
                    node.resolution = "none".into();
                }
                SnapNode {
                    id: *n,
                    node,
                    local: local.get(n).copied().unwrap_or((0, 0, 0)),
                    derived: rows.get(n).cloned(),
                }
            })
            .collect();
        nodes.sort_by_key(|x| x.node.uid);
        Snapshot {
            ref_: Some(ref_.to_string()),
            commit,
            parts: [true; 3],
            schema: st
                .schema
                .items
                .iter()
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect(),
            nodes,
        }
    }

    /// The runtime snapshot ([API §15.7]); `exclusions` from I26′'s definition (MC-7).
    // spec: [API §15.7]
    pub fn runtime(&self) -> RuntimeSnap {
        let mut leases: Vec<LeaseSnap> = self
            .leases
            .values()
            .filter(|l| l.ended.is_none())
            .map(|l| LeaseSnap {
                lease: l.clone(),
                live: lease::is_live(l, &self.env),
            })
            .collect();
        leases.sort_by_key(|x| (x.lease.task.map_or(0, |t| t.0), x.lease.id));
        let mut exclusions = Vec::new();
        let mut o = Oracle::new(&self.dag, &self.alloc);
        let mut refs: Vec<&Ref> = self.dag.live_refs().collect();
        refs.sort_by(|a, b| a.name.cmp(&b.name));
        // The kind of each allocated `#N`, fixed at its creation: the pairs listed are of tasks only ([API §15.7]), even
        // where the node is absent on R and only a holder's state has it.
        let kinds: BTreeMap<Nid, String> = self
            .alloc
            .rows
            .iter()
            .filter_map(
                |(n, (_, _, _, seq))| match self.dag.hold_keys_at(Some(*seq), *n).0 {
                    KState::Plain(Some(KVal::Live(k) | KVal::Deleted { kind: k, .. })) => {
                        Some((*n, k))
                    }
                    _ => None,
                },
            )
            .collect();
        for r in refs {
            for n in kinds.iter().filter(|(_, k)| *k == "task").map(|(n, _)| *n) {
                let held = o.holders_elsewhere(&r.name, n);
                if !held.is_empty() {
                    exclusions.push((r.name.clone(), n, held.into_iter().map(|h| h.0).collect()));
                }
            }
        }
        RuntimeSnap {
            counters: (
                self.commit_seq,
                self.next_id,
                self.next_anchor,
                self.fence,
                self.next_ref_id,
            ),
            refs: self.dag.refs.values().cloned().collect(),
            moves: self.dag.moves(),
            leases,
            exclusions,
            absorbed: self.markers.absorbed.clone(),
            markers: self.marker_rows(),
            heads: self
                .heads
                .listed(self.windows().retention_ms, &self.hlc, self.env.wall_ms)
                .into_iter()
                .cloned()
                .collect(),
            idem: self
                .idem
                .live(self.env.wall_ms, &self.hlc, self.windows())
                .into_iter()
                .map(|(k, e)| (k, e.clone()))
                .collect(),
            alloc: self
                .alloc
                .rows
                .iter()
                .map(|(n, (u, _, r, s))| (*n, *u, r.clone(), *s))
                .collect(),
            intents: self.listed_intents(),
            dropped: self.drop_reasons.iter().map(|(h, r)| (*h, *r)).collect(),
            quiet: self.quiet,
        }
    }
}

/// The node a changeset creates with a kind: its existence key goes from absent to live of that kind.
fn created_of_kind(cs: &Changeset, kind: &str) -> Option<Nid> {
    cs.iter().find_map(|(k, (before, after))| match (k, after) {
        (Key::Node(n, crate::state::Aspect::Existence), KState::Plain(Some(KVal::Live(x))))
            if x == kind && *before == KState::ABSENT =>
        {
            Some(*n)
        }
        _ => None,
    })
}

/// The completions a group's lease events carry (MF-009): for each lease ended into `settled`, its task, its holder
/// and the outcome of the `tx.complete` that ended it.
fn completions(
    events: &[LeaseEvent],
    leases: &BTreeMap<u64, Lease>,
    yields: &[Yield],
) -> Vec<markers::Completion> {
    events
        .iter()
        .filter_map(|e| match e {
            LeaseEvent::End {
                id,
                reason: lease::EndReason::Complete,
            } => {
                let l = leases.get(id)?;
                let task = l.task?;
                let outcome = yields
                    .iter()
                    .filter(|y| y.proc == "tx.complete")
                    .flat_map(|y| &y.rows)
                    .find(|row| {
                        row.iter()
                            .any(|(k, v)| k == "task" && *v == task.to_string())
                    })
                    .and_then(|row| row.iter().find(|(k, _)| k == "outcome"))
                    .map(|(_, v)| v.clone())
                    .unwrap_or_else(|| "done".into());
                Some((task, l.holder.clone(), outcome))
            }
            _ => None,
        })
        .collect()
}

/// Whether a command is of the bulk class ([API §9.10]) by its arguments alone: the merge family, and `Mutation`
/// `tx.rm` with `policy` = `cascade` through the CLI; a `FileMv` of a directory is by the tree
/// ([`Store::moves_a_directory`]); `Migrate` and `ImageImport` join with their packages.
pub fn bulk_class(cmd: &Cmd, ctx: &Ctx) -> bool {
    match cmd {
        Cmd::Merge { .. }
        | Cmd::MergeContinue { .. }
        | Cmd::Sync { check: false, .. }
        | Cmd::Revert { .. }
        | Cmd::CherryPick { .. }
        | Cmd::Migrate { .. } => true,
        Cmd::Mutation { name, params, .. } => {
            name == "tx.rm"
                && ctx.door == Door::Cli
                && params
                    .iter()
                    .any(|(k, v)| k == "policy" && *v == P::Text("cascade".into()))
        }
        _ => false,
    }
}

/// The command a file named mutation is ([API §9.7]: `tx.link_file`, `tx.unlink_file`, `tx.record_move`,
/// `tx.links_fix`, `tx.links_sync` are §12's commands), with its parameters of [LQ/std §7.4]; `None` for any other name.
fn file_mutation(name: &str, params: &[(String, P)]) -> Res<Option<Cmd>> {
    let get = |k: &str| params.iter().find(|(n, _)| n == k).map(|(_, v)| v);
    let text = |k: &str| -> Option<String> {
        match get(k) {
            Some(P::Text(s)) => Some(s.clone()),
            _ => None,
        }
    };
    let node = |k: &str| -> Res<Target> {
        match get(k) {
            Some(P::Text(s)) => tx::parse_node(s),
            Some(P::Int(i)) if *i > 0 => Some(Target::Id(Nid(*i as u32))),
            _ => None,
        }
        .ok_or_else(|| Refusal::usage_arg(k, format!("{name} needs {k}")))
    };
    let flag = |k: &str| matches!(get(k), Some(P::Bool(true)));
    Ok(Some(match name {
        "tx.link_file" => Cmd::LinkFile {
            node: node("node")?,
            specs: vec![
                text("spec")
                    .ok_or_else(|| Refusal::usage_arg("spec", "tx.link_file needs spec"))?,
            ],
            watch: text("watch"),
            planned: flag("planned"),
            quote: text("quote"),
            end: text("end"),
        },
        "tx.unlink_file" => Cmd::UnlinkFile {
            node: node("node")?,
            anchor: text("anchor"),
            path: text("path"),
        },
        "tx.record_move" => Cmd::FileRelink {
            from: text("from")
                .ok_or_else(|| Refusal::usage_arg("from", "tx.record_move needs from"))?,
            to: text("to").ok_or_else(|| Refusal::usage_arg("to", "tx.record_move needs to"))?,
        },
        "tx.links_fix" => Cmd::LinksFix {
            target: text("target")
                .ok_or_else(|| Refusal::usage_arg("target", "tx.links_fix needs target"))?,
            action: text("action")
                .ok_or_else(|| Refusal::usage_arg("action", "tx.links_fix needs action"))?,
            expect: text("expect"),
            to: text("to"),
            at: text("at"),
            same_as: get("same_as").map(|_| node("same_as")).transpose()?,
            reason: None,
            replaced_by: None,
            from: None,
        },
        "tx.links_sync" => Cmd::LinksSync {
            scope: get("scope").map(|_| node("scope")).transpose()?,
            budget_ms: match get("budget_ms") {
                Some(P::Int(i)) if *i >= 0 => Some(*i as u64),
                _ => None,
            },
            since: None,
            deep: false,
            all: false,
            force: false,
        },
        _ => return Ok(None),
    }))
}

fn target_text(t: &Target) -> String {
    match t {
        Target::Id(n) => n.to_string(),
        Target::Uid(u) => format!("#u:{}", u.hex()),
        Target::Var(v) => format!("${v}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn migration_cmd(items: Vec<ItemEdit>, stmts: Vec<Stmt>) -> Cmd {
        Cmd::Migrate {
            items,
            stmts: stmts.into_iter().map(MigrationStmt::Graph).collect(),
            message: String::new(),
        }
    }

    fn migration_edge() -> Item {
        Item::Edge(crate::schema::EdgeItem {
            name: "association".into(),
            id: 64,
            class: crate::schema::EdgeClass::Historical,
            on_src: "retain",
            on_dst: "tombstone",
            acyclic: crate::schema::Acyclic::None,
            card: crate::schema::Card::Many,
            max_depth: 0,
            props: crate::schema::Props::None,
            symmetric: false,
            same_kind: false,
            lq_name: "ASSOCIATION".into(),
            src: crate::schema::Ends::Any,
            dst: crate::schema::Ends::Any,
            reverse: vec![],
            reading: "{a} relates to {b}".into(),
            retired: false,
        })
    }

    fn migration_field(name: &str, ty: crate::schema::Ty) -> Item {
        Item::Field(crate::schema::FieldItem {
            kind: Some("note".into()),
            name: name.into(),
            ty,
            class: "scalar",
            storage: crate::schema::Storage::Field,
            decl: 0,
            optional: true,
            default: None,
            range: None,
            one_line: false,
            ascii: false,
            shape: crate::schema::Shape::Plain,
            index: "none",
            coerce: "none",
            retired: false,
        })
    }

    fn migration_schema(s: &mut crate::suite::S, items: Vec<Item>) {
        s.ok(
            Cmd::Schema {
                items,
                message: String::new(),
            },
            crate::suite::orch(),
        );
    }

    fn edge_edit(patch: crate::schema::EdgePatch) -> ItemEdit {
        ItemEdit::Edge("association".into(), crate::schema::Patch::Edit(patch))
    }

    fn edge_alias(alias: &str) -> ItemEdit {
        edge_edit(crate::schema::EdgePatch {
            lq_name: Some(alias.into()),
            ..Default::default()
        })
    }

    fn field_edit(name: &str, patch: crate::schema::FieldPatch) -> ItemEdit {
        ItemEdit::Field(
            "note".into(),
            name.into(),
            crate::schema::Patch::Edit(patch),
        )
    }

    fn migration_notes(s: &mut crate::suite::S, n: usize) -> Vec<Nid> {
        use crate::suite::{node, orch, t, tx};
        let stmts = (0..n).map(|i| {
            node(
                &format!("n{i}"),
                "note",
                &[("title", t(&format!("Note {i}")))],
            )
        });
        s.ok(tx(stmts.collect()), orch())
            .statements
            .iter()
            .map(|r| r.targets[0])
            .collect()
    }

    fn association_unlink(src: Nid, dst: Nid) -> Stmt {
        Stmt::Unlink {
            src: Target::Id(src),
            kind: "association".into(),
            dst: Target::Id(dst),
        }
    }

    fn migration_delete(n: Nid) -> Stmt {
        Stmt::Delete {
            target: Target::Id(n),
            policy: None,
            replaced_by: None,
            release: false,
            reason: None,
        }
    }

    fn migration_result(items: &[&str], migrated: &[Nid]) -> Data {
        Data::Migrate {
            items: items.iter().map(|s| s.to_string()).collect(),
            migrated: migrated.to_vec(),
        }
    }

    fn migration_refusal<'a>(
        before: &Store,
        after: &Store,
        reply: &'a Reply,
        code: &str,
        exit: u8,
    ) -> &'a Refusal {
        assert_eq!(reply.outcome, Outcome::Refused, "{reply:?}");
        assert_eq!(reply.exit, exit, "{reply:?}");
        let e = reply.error.as_ref().unwrap();
        assert_eq!(e.code, code, "{e:?}");
        assert_eq!(repoint_tip(before), repoint_tip(after));
        assert_eq!(*repoint_state(before), *repoint_state(after));
        assert_eq!(before.dag.commits, after.dag.commits);
        assert_eq!(before.alloc.rows, after.alloc.rows);
        assert_eq!(before.next_id, after.next_id);
        assert_eq!(before.fence, after.fence);
        assert_eq!(before.idem.entries, after.idem.entries);
        assert_eq!(before.runtime(), after.runtime());
        assert_eq!(before.feed.rows, after.feed.rows);
        e
    }

    fn forest_item(depth: u8, symmetric: bool, card: crate::schema::Card) -> Item {
        let Item::Edge(mut edge) = migration_edge() else {
            unreachable!()
        };
        edge.acyclic = crate::schema::Acyclic::Forest;
        edge.max_depth = depth;
        edge.symmetric = symmetric;
        edge.card = card;
        Item::Edge(edge)
    }

    fn forest_edit(depth: u8) -> ItemEdit {
        edge_edit(crate::schema::EdgePatch {
            acyclic: Some(crate::schema::Acyclic::Forest),
            max_depth: Some(depth),
            flags: Some(crate::schema::EdgeFlags {
                symmetric: false,
                same_kind: false,
            }),
            ..Default::default()
        })
    }

    fn held_forest(
        count: usize,
        item: Item,
        alter: impl FnOnce(&mut State, &[Nid]),
    ) -> (crate::suite::S, Vec<Nid>) {
        use crate::suite::S;

        let mut s = S::base();
        migration_schema(
            &mut s,
            vec![
                migration_edge(),
                migration_field("rank", crate::schema::Ty::Int),
            ],
        );
        let ids = if count == 0 {
            Vec::new()
        } else {
            migration_notes(&mut s, count)
        };
        let before = repoint_state(&s.st);
        let mut held = (*before).clone();
        held.schema.items.insert(item.key(), item);
        alter(&mut held, &ids);
        append_held_forest(&mut s, held);
        (s, ids)
    }

    fn append_held_forest(s: &mut crate::suite::S, held: State) {
        let before = repoint_state(&s.st);
        let caller =
            s.st.resolve_keyed(&crate::suite::orch(), false, None)
                .unwrap();
        let held = Rc::new(held);
        let seq = s.st.append_commit(
            &caller,
            held.clone(),
            diff(&before, &held),
            "synthetic held view".into(),
            "verb",
            None,
            None,
            None,
            vec![],
            true,
            Vec::new(),
        );
        assert_eq!(held, s.st.dag.state_at(Some(seq), &s.st.alloc));
        assert_eq!(*held, s.st.dag.state_from_scratch(Some(seq), &s.st.alloc));
    }

    fn forest_candidate(store: &Store, edit: ItemEdit) -> Cand<'_> {
        let ctx = crate::suite::orch();
        let caller = store.resolve_keyed(&ctx, false, None).unwrap();
        let cx = tx::Ctx {
            dag: &store.dag,
            alloc: &store.alloc,
            uidx: &store.alloc.uidx,
            env: &store.env,
            branch: caller.branch.clone(),
            view: RefKind::Work,
            rights: store.rights(&caller, &ctx),
            actor: caller.actor,
            session: caller.session,
            seed: 42,
            n: store.n,
            next_id: store.next_id,
            fence: store.fence,
            cfg: &store.cfg,
            thread_hash: None,
            root_session: None,
            subagent_or_worker: false,
            dropped: &store.dropped,
            drop_reasons: &store.drop_reasons,
        };
        let base = repoint_state(store);
        let schema = base.schema.migration(&[edit]).unwrap();
        let mut cand = Cand::new(cx, base, store.leases.clone());
        cand.begin_migration(&schema, &store.alloc.uids);
        cand
    }

    fn forest_key(dst: Nid) -> crate::state::EdgeKey {
        crate::state::EdgeKey {
            kind: "association".into(),
            dst,
            disc: None,
        }
    }

    fn forest_row(st: &mut State, src: Nid, dst: Nid) {
        st.nodes
            .get_mut(&src)
            .unwrap()
            .out
            .insert(forest_key(dst), Default::default());
    }

    fn forest_schema_cmd(item: Item) -> Cmd {
        Cmd::Schema {
            items: vec![item],
            message: String::new(),
        }
    }

    fn forest_title(n: Nid) -> Stmt {
        crate::suite::set(n.0, &[("title", crate::suite::t("Changed"))])
    }

    fn forest_rank_edit() -> ItemEdit {
        field_edit(
            "rank",
            crate::schema::FieldPatch {
                range_min: Some(Some(0)),
                range_max: Some(Some(50)),
                ..Default::default()
            },
        )
    }

    fn forest_i11(
        s: &mut crate::suite::S,
        items: Vec<ItemEdit>,
        stmts: Vec<Stmt>,
        witnesses: &[Nid],
    ) {
        let before = s.st.clone();
        let last = stmts.len();
        let r = s.run(migration_cmd(items, stmts), crate::suite::orch());
        let e = migration_refusal(&before, &s.st, &r, "E405", 6);
        assert_eq!(
            e.get("statement"),
            Some(&if last == 0 {
                Kv::Null
            } else {
                Kv::Int(last as i64)
            })
        );
        assert_eq!(e.get("written"), Some(&Kv::Bool(false)));
        let prefix = if last == 0 {
            "Migrate".into()
        } else {
            format!("statement {last}")
        };
        assert_eq!(
            e.detail,
            format!("{prefix}: schema conformance (I11) would be violated")
        );
        let lines: Vec<_> = witnesses
            .iter()
            .map(ToString::to_string)
            .chain(std::iter::once("nothing was written".into()))
            .collect();
        assert_eq!(e.lines(), lines);
        assert_migration_untouched(&before, &s.st);
    }

    fn assert_schema_forest_i11(error: &Refusal) {
        assert_eq!(error.code, "E405");
        assert_eq!(error.exit, 6);
        assert!(crate::err::LQ_CODES.contains(&("E405", "invariant", 6)));
        assert_eq!(
            error.detail,
            "Schema: schema conformance (I11) would be violated"
        );
        assert_eq!(error.lines(), ["nothing was written"]);
        assert_eq!(
            error.keys,
            [
                ("statement".into(), Kv::Null),
                ("written".into(), Kv::Bool(false)),
            ]
        );
        assert_eq!(error.help_text(), None);
    }

    fn assert_forest_shape(before: &Store, s: &crate::suite::S, r: &Reply) {
        let e = migration_refusal(before, &s.st, r, "bad_value", 2);
        assert_eq!(e.get("case"), Some(&Kv::Str("shape".into())));
        assert_eq!(e.get("statement"), None);
        assert_eq!(e.get("written"), None);
        assert!(e.detail.contains("forest"), "{e:?}");
    }

    #[test]
    fn schema_project_forest_qualifiers_follow_ordinary_item_errors() {
        use crate::schema::{Card, Ends};
        use crate::suite::{S, orch};
        for (depth, symmetric) in [(1, true), (0, false)] {
            let mut s = S::base();
            let before = s.st.clone();
            let item = forest_item(depth, symmetric, Card::Many);
            let mut unbound = item.clone();
            let Item::Edge(edge) = &mut unbound else {
                unreachable!()
            };
            edge.dst = Ends::Kinds(vec!["unknown_kind".into()]);
            let bad_target = s.run(forest_schema_cmd(unbound), orch());
            migration_refusal(&before, &s.st, &bad_target, "E105", 2);
            let Item::Edge(mut shadow) = item.clone() else {
                unreachable!()
            };
            shadow.name = "parent".into();
            let core = s.run(forest_schema_cmd(Item::Edge(shadow)), orch());
            assert_eq!(
                migration_refusal(&before, &s.st, &core, "E405", 6).get("statement"),
                Some(&Kv::Int(1))
            );
            let r = s.run(forest_schema_cmd(item.clone()), orch());
            assert_forest_shape(&before, &s, &r);
            migration_schema(&mut s, vec![migration_edge()]);
            let before = s.st.clone();
            let existing = s.run(forest_schema_cmd(item), orch());
            assert_eq!(
                migration_refusal(&before, &s.st, &existing, "E405", 6).get("statement"),
                Some(&Kv::Int(1))
            );
        }
        for depth in [1, 255] {
            migration_schema(&mut S::base(), vec![forest_item(depth, false, Card::Many)]);
        }
    }

    #[test]
    fn migrate_project_forest_checks_requested_qualifiers() {
        use crate::schema::{Card, EdgePatch};
        use crate::suite::orch;
        for (depth, symmetric) in [(1, true), (0, false)] {
            let (mut s, ids) = held_forest(1, forest_item(depth, symmetric, Card::Many), |_, _| {});
            let before = s.st.clone();
            let equal = edge_edit(EdgePatch::default());
            let duplicate = s.run(
                migration_cmd(vec![equal.clone(), equal.clone()], vec![]),
                orch(),
            );
            let error = migration_refusal(&before, &s.st, &duplicate, "bad_value", 2);
            assert!(error.detail.contains("more than once"));
            let core = ItemEdit::Edge(
                "parent".into(),
                crate::schema::Patch::Edit(EdgePatch::default()),
            );
            let denied = s.run(migration_cmd(vec![equal.clone(), core], vec![]), orch());
            assert_eq!(
                migration_refusal(&before, &s.st, &denied, "E405", 6).get("statement"),
                Some(&Kv::Int(2))
            );
            let r = s.run(
                migration_cmd(
                    vec![equal, forest_rank_edit()],
                    vec![migration_failing_guard(ids[0])],
                ),
                orch(),
            );
            assert_forest_shape(&before, &s, &r);
            forest_i11(&mut s, vec![forest_rank_edit()], vec![], &[]);
        }
    }

    #[test]
    fn migrate_project_forest_checks_direction_and_cards() {
        use crate::schema::{Card, EdgePatch};
        use crate::suite::orch;
        for card in [Card::Many, Card::Typical1] {
            let (mut s, ids) = held_forest(3, forest_item(2, false, card), |st, n| {
                forest_row(st, n[0], n[1]);
                forest_row(st, n[0], n[2]);
            });
            forest_i11(&mut s, vec![forest_rank_edit()], vec![], &ids[..1]);
        }
        let (mut s, ids) = held_forest(3, forest_item(2, false, Card::Many), |st, n| {
            forest_row(st, n[0], n[2]);
            forest_row(st, n[1], n[2]);
        });
        let incoming = edge_edit(EdgePatch {
            card: Some(Card::Max1ActivePerDst),
            ..Default::default()
        });
        forest_i11(&mut s, vec![incoming.clone()], vec![], &ids[2..]);
        s.ok(
            migration_cmd(vec![incoming], vec![migration_delete(ids[0])]),
            orch(),
        );
        let (mut chain, ids) = held_forest(3, forest_item(2, false, Card::Many), |st, n| {
            forest_row(st, n[0], n[1]);
            forest_row(st, n[1], n[2]);
            let Item::Edge(mut other) = forest_item(2, false, Card::Many) else {
                unreachable!()
            };
            other.name = "other_tree".into();
            other.lq_name = "OTHER_TREE".into();
            other.id = 65;
            let item = Item::Edge(other);
            st.schema.items.insert(item.key(), item);
            st.nodes.get_mut(&n[2]).unwrap().out.insert(
                crate::state::EdgeKey {
                    kind: "other_tree".into(),
                    ..forest_key(n[0])
                },
                Default::default(),
            );
        });
        s.ok(migration_cmd(vec![forest_rank_edit()], vec![]), orch());
        let chain_card = edge_edit(EdgePatch {
            card: Some(Card::Chain1),
            ..Default::default()
        });
        forest_i11(&mut chain, vec![chain_card], vec![], &ids[..1]);
        chain.ok(migration_cmd(vec![forest_rank_edit()], vec![]), orch());
    }

    #[test]
    fn migrate_project_forest_preserves_fresh_runtime_precedence() {
        use crate::schema::{Card, EdgePatch, FieldPatch, Ty};
        use crate::suite::orch;
        let (mut s, _) = held_forest(1, forest_item(2, true, Card::Many), |_, _| {});
        // Add the reference declaration in a historical fixture so the overlap reaches Migrate admission.
        let (mut ref_store, ids) = held_forest(1, forest_item(2, true, Card::Many), |st, _| {
            let item = migration_field("relation", Ty::Ref);
            st.schema.items.insert(item.key(), item);
        });
        let command = |items| Cmd::Migrate {
            items,
            stmts: vec![],
            message: "bad\0message".into(),
        };
        let stale = |s: &crate::suite::S| Ctx {
            if_tip: Some(repoint_tip(&s.st).unwrap() + 1),
            ..orch()
        };
        let before = ref_store.st.clone();
        let change_default = |n| {
            field_edit(
                "relation",
                FieldPatch {
                    default: Some(Some(crate::value::Value::Ref(n))),
                    optional: Some(false),
                    ..Default::default()
                },
            )
        };
        let equal = edge_edit(EdgePatch::default());
        let r = ref_store.run(
            command(vec![change_default(Nid(99)), equal.clone()]),
            stale(&ref_store),
        );
        migration_refusal(&before, &ref_store.st, &r, "E111", 2);
        let r = ref_store.run(
            command(vec![change_default(ids[0]), equal.clone()]),
            stale(&ref_store),
        );
        assert_forest_shape(&before, &ref_store, &r);
        let before = s.st.clone();
        let r = s.run(command(vec![equal]), stale(&s));
        assert_forest_shape(&before, &s, &r);
        let r = s.run(
            command(vec![field_edit("rank", FieldPatch::default())]),
            stale(&s),
        );
        let e = migration_refusal(&before, &s.st, &r, "bad_value", 2);
        assert!(e.detail.contains("effective schema edit"));
        let r = s.run(command(vec![forest_edit(2)]), stale(&s));
        let e = migration_refusal(&before, &s.st, &r, "E402", 4);
        let tip = repoint_tip(&s.st).unwrap();
        assert_eq!(
            e.keys,
            [
                ("statement".into(), Kv::Null),
                ("tip".into(), Kv::Commit(tip)),
                ("expected_tip".into(), Kv::Commit(tip + 1)),
                ("targets".into(), Kv::Null),
                ("written".into(), Kv::Bool(false)),
            ]
        );
        let actual = crate::value::hex(&s.st.dag.commits[&tip].id);
        assert_eq!(
            e.detail,
            format!(
                "main moved: IF TIP -, the tip is {} (rev {tip})",
                &actual[..8]
            )
        );
        let r = s.run(
            command(vec![forest_edit(2)]),
            Ctx {
                if_tip: repoint_tip(&s.st),
                ..orch()
            },
        );
        let e = migration_refusal(&before, &s.st, &r, "bad_value", 2);
        assert_eq!(e.get("case"), Some(&Kv::Str("message".into())));
        assert_eq!(e.get("statement"), None);
        assert_eq!(e.get("written"), None);
    }

    #[test]
    fn migrate_project_forest_reports_only_cycle_members() {
        use crate::schema::Card;
        use crate::suite::orch;
        for branching in [false, true] {
            let (mut s, ids) = held_forest(4, forest_item(2, false, Card::Many), |st, n| {
                forest_row(st, n[0], n[1]);
                forest_row(st, n[1], n[3]);
                forest_row(st, n[3], n[1]);
                if branching {
                    // Stored key order puts this acyclic parent ahead of the cyclic parent.
                    assert!(n[2] < n[3]);
                    forest_row(st, n[1], n[2]);
                }
            });
            forest_i11(&mut s, vec![forest_rank_edit()], vec![], &[ids[1], ids[3]]);
            let mut repair = vec![association_unlink(ids[3], ids[1])];
            if branching {
                repair.push(association_unlink(ids[1], ids[2]));
            }
            s.ok(migration_cmd(vec![forest_rank_edit()], repair), orch());
        }
    }

    #[test]
    fn migrate_project_forest_counts_retained_hops_in_final_view() {
        use crate::schema::Card;
        use crate::suite::orch;
        for (depth, count) in [(1, 3), (255, 257)] {
            let (mut s, ids) =
                held_forest(count, forest_item(depth, false, Card::Many), |st, n| {
                    for pair in n.windows(2) {
                        forest_row(st, pair[0], pair[1]);
                    }
                    st.nodes.get_mut(&n[1]).unwrap().tomb = Some(Default::default());
                });
            forest_i11(&mut s, vec![forest_rank_edit()], vec![], &ids[..1]);
            let mut repair = Vec::new();
            let mut edits = vec![forest_rank_edit()];
            if depth == 1 {
                edits.push(forest_edit(2));
            } else {
                // Remove the root end, where both supplied endpoints are live.
                repair.push(association_unlink(ids[count - 2], ids[count - 1]));
            }
            s.ok(migration_cmd(edits, repair), orch());
        }
        for depth in [1, 2] {
            let Item::Edge(mut edge) = forest_item(depth, false, Card::Many) else {
                unreachable!()
            };
            edge.retired = true;
            let (mut s, ids) = held_forest(3, Item::Edge(edge), |st, n| {
                forest_row(st, n[0], n[1]);
                forest_row(st, n[1], n[2]);
                st.nodes.get_mut(&n[0]).unwrap().tomb = Some(Default::default());
                st.nodes.get_mut(&n[1]).unwrap().tomb = Some(Default::default());
            });
            if depth == 1 {
                forest_i11(&mut s, vec![forest_rank_edit()], vec![], &ids[..1]);
            } else {
                s.ok(migration_cmd(vec![forest_rank_edit()], vec![]), orch());
            }
        }
    }

    fn carried_forest(
        symmetric_forest: bool,
        tomb_src: bool,
        tomb_dst: bool,
    ) -> (crate::suite::S, [Nid; 2]) {
        use crate::schema::Card;
        let mut item = forest_item(1, true, Card::Many);
        if !symmetric_forest {
            let Item::Edge(edge) = &mut item else {
                unreachable!()
            };
            edge.acyclic = crate::schema::Acyclic::None;
            edge.max_depth = 0;
        }
        let (s, mut ids) = held_forest(2, item, |st, n| {
            let (a, b) = if st.nodes[&n[0]].uid < st.nodes[&n[1]].uid {
                (n[0], n[1])
            } else {
                (n[1], n[0])
            };
            forest_row(st, a, b);
            if tomb_src {
                st.nodes.get_mut(&a).unwrap().tomb = Some(Default::default());
            }
            if tomb_dst {
                st.nodes.get_mut(&b).unwrap().tomb = Some(Default::default());
            }
        });
        let st = repoint_state(&s.st);
        ids.sort_by_key(|n| st.nodes[n].uid);
        (s, ids.try_into().unwrap())
    }

    #[test]
    fn migrate_project_forest_tracks_surviving_carried_rows() {
        use crate::suite::{S, link, orch};
        for legacy in [true, false] {
            let (mut s, [a, b]) = carried_forest(legacy, false, false);
            forest_i11(&mut s, vec![forest_edit(1)], vec![], &[a]);
            forest_i11(
                &mut s,
                vec![forest_edit(1)],
                vec![link(a.0, "association", b.0)],
                &[a],
            );
            let before = s.st.clone();
            let repeated = s.run(
                migration_cmd(
                    vec![forest_edit(1)],
                    vec![association_unlink(b, a), association_unlink(b, a)],
                ),
                orch(),
            );
            let e = migration_refusal(&before, &s.st, &repeated, "E401", 4);
            assert_eq!(e.get("statement"), Some(&Kv::Int(2)));
            assert!(e.detail.contains("matched 0"), "{e:?}");
            let clean = s.ok(
                migration_cmd(
                    vec![forest_edit(1)],
                    vec![association_unlink(b, a), link(a.0, "association", b.0)],
                ),
                orch(),
            );
            assert_eq!(
                clean.data,
                migration_result(&["schema:edge:association"], &[])
            );
            let mut only_remove = S { st: before };
            only_remove.ok(
                migration_cmd(vec![forest_edit(1)], vec![association_unlink(b, a)]),
                orch(),
            );
        }
    }

    #[test]
    fn migrate_project_forest_keeps_occupied_resolved_rows_carried() {
        use crate::schema::Card;
        use crate::state::{Aspect, Conflict, KState, KVal};
        use crate::suite::{S, orch};
        use crate::tx::Take;
        let (mut s, mut ids) = held_forest(2, forest_item(1, true, Card::Many), |st, ids| {
            let mut order = ids.to_vec();
            order.sort_by_key(|n| st.nodes[n].uid);
            let key = Key::Node(order[0], Aspect::Edge(forest_key(order[1])));
            let edge = KVal::Edge(Default::default());
            st.apply(
                &BTreeMap::from([(
                    key,
                    (
                        KState::ABSENT,
                        KState::Conflict(Box::new(Conflict {
                            class: "Edge".into(),
                            base: None,
                            ours: Some(edge),
                            theirs: None,
                            prov: None,
                            images: [None, None, None],
                        })),
                    ),
                )]),
                &AllocTable::default(),
            );
        });
        let before = repoint_state(&s.st);
        ids.sort_by_key(|n| before.nodes[n].uid);
        let a = ids[0];
        let b = ids[1];
        let aspect = Aspect::Edge(forest_key(b));
        let resolve = Stmt::Resolve {
            key: format!("edge:{a}:association:{b}"),
            take: Take::Ours,
        };
        assert!(before.nodes[&a].conflicts.contains_key(&aspect));
        let mut control = S { st: s.st.clone() };
        control.ok(
            migration_cmd(
                vec![edge_edit(crate::schema::EdgePatch {
                    acyclic: Some(crate::schema::Acyclic::None),
                    max_depth: Some(0),
                    ..Default::default()
                })],
                vec![resolve.clone()],
            ),
            orch(),
        );
        let after = repoint_state(&control.st);
        assert_eq!(before.nodes[&a].out, after.nodes[&a].out);
        assert!(!after.nodes[&a].conflicts.contains_key(&aspect));
        let mut cand = forest_candidate(&s.st, forest_edit(1));
        cand.run(1, &resolve, &s.st.hlc).unwrap();
        assert_eq!(cand.st.nodes[&a].out, before.nodes[&a].out);
        assert!(!cand.st.nodes[&a].conflicts.contains_key(&aspect));
        assert_eq!(cand.carried_forest_sources(), BTreeSet::from([a]));
        forest_i11(&mut s, vec![forest_edit(1)], vec![resolve], &[a]);

        for occupied in [false, true] {
            let (mut s, [a, b]) = carried_forest(true, false, false);
            let prior = repoint_state(&s.st);
            let mut held = (*prior).clone();
            let row = held.nodes.get_mut(&a).unwrap();
            let key = forest_key(b);
            if occupied {
                row.out.get_mut(&key).unwrap().flagged = true;
            } else {
                row.out.remove(&key);
            }
            row.conflicts.insert(
                Aspect::Existence,
                Conflict {
                    class: "DeleteVsModify".into(),
                    base: None,
                    ours: Some(KVal::Live("note".into())),
                    theirs: Some(KVal::Deleted {
                        kind: "note".into(),
                        reason: None,
                        replaced_by: None,
                    }),
                    prov: Some(crate::state::Side::Ours),
                    images: [None, None, None],
                },
            );
            append_held_forest(&mut s, held);
            let restore = Stmt::Resolve {
                key: format!("{a}.existence"),
                take: Take::Ours,
            };
            let mut cand = forest_candidate(&s.st, forest_edit(1));
            cand.run(1, &restore, &s.st.hlc).unwrap();
            assert_eq!(cand.st.nodes[&a].out[&key], prior.nodes[&a].out[&key]);
            assert!(!cand.st.nodes[&a].conflicts.contains_key(&Aspect::Existence));
            if occupied {
                assert_eq!(cand.carried_forest_sources(), BTreeSet::from([a]));
                forest_i11(&mut s, vec![forest_edit(1)], vec![restore], &[a]);
            } else {
                assert!(cand.carried_forest_sources().is_empty());
                s.ok(migration_cmd(vec![forest_edit(1)], vec![restore]), orch());
            }
        }
    }

    #[test]
    fn migrate_project_forest_keeps_tombstoned_carried_rows() {
        use crate::suite::orch;
        let (mut s, [a, b]) = carried_forest(true, false, false);
        let mut cand = forest_candidate(&s.st, forest_edit(1));
        cand.run(1, &migration_delete(a), &s.st.hlc).unwrap();
        assert!(!cand.st.nodes[&a].live());
        assert_eq!(cand.st.nodes[&a].out, cand.base.nodes[&a].out);
        assert_eq!(cand.carried_forest_sources(), BTreeSet::from([a]));
        let issues = crate::inv::project_forest_issues(&cand.st);
        assert!(!issues.has_forest_failure());
        assert!(issues.ordinary_issue().is_none());
        forest_i11(
            &mut s,
            vec![forest_edit(1)],
            vec![migration_delete(a)],
            &[a],
        );
        s.ok(
            migration_cmd(
                vec![forest_edit(1)],
                vec![association_unlink(b, a), migration_delete(a)],
            ),
            orch(),
        );
        let st = repoint_state(&s.st);
        assert!(!st.nodes[&a].live());
        assert!(!st.nodes[&a].out.contains_key(&forest_key(b)));
    }

    #[test]
    fn migrate_project_forest_keeps_ordinary_statement_precedence() {
        use crate::suite::orch;
        for tomb_src in [true, false] {
            let (mut s, [a, b]) = carried_forest(true, tomb_src, !tomb_src);
            let before = s.st.clone();
            let r = s.run(
                migration_cmd(vec![forest_edit(1)], vec![association_unlink(a, b)]),
                orch(),
            );
            let e = migration_refusal(&before, &s.st, &r, "not_found", 3);
            let tomb = if tomb_src { a } else { b };
            assert_eq!(
                e.keys,
                [
                    ("what".into(), Kv::Str("node".into())),
                    ("value".into(), Kv::Str(tomb.to_string()))
                ]
            );
            assert_eq!(e.detail, format!("node {tomb} is not live on main"));
        }
        let (mut s, [a, b]) = carried_forest(true, false, false);
        let before = s.st.clone();
        let r = s.run(
            migration_cmd(
                vec![forest_edit(1)],
                vec![forest_title(b), migration_failing_guard(b)],
            ),
            orch(),
        );
        let e = migration_refusal(&before, &s.st, &r, "E401", 4);
        assert_eq!(e.get("statement"), Some(&Kv::Int(2)));
        forest_i11(
            &mut s,
            vec![forest_edit(1)],
            vec![forest_title(a), forest_title(b)],
            &[a],
        );
    }

    #[test]
    fn migrate_project_forest_keeps_legacy_views_readable() {
        use crate::schema::{Acyclic, Card, EdgePatch, Patch};
        use crate::suite::orch;
        let (mut s, _) = held_forest(0, forest_item(0, false, Card::Many), |_, _| {});
        assert_eq!(
            repoint_state(&s.st)
                .schema
                .edge("association")
                .unwrap()
                .max_depth,
            0
        );
        forest_i11(&mut s, vec![forest_rank_edit()], vec![], &[]);
        s.ok(migration_cmd(vec![forest_edit(1)], vec![]), orch());

        let (mut s, [a, _]) = carried_forest(true, true, false);
        forest_i11(&mut s, vec![forest_rank_edit()], vec![], &[a]);
        let repair = edge_edit(EdgePatch {
            acyclic: Some(Acyclic::None),
            max_depth: Some(0),
            ..Default::default()
        });
        s.ok(migration_cmd(vec![repair], vec![]), orch());
        s.ok(
            migration_cmd(
                vec![ItemEdit::Edge("association".into(), Patch::Retire)],
                vec![],
            ),
            orch(),
        );

        for in_use in [false, true] {
            let item = forest_item(2, true, Card::Many);
            let key = item.key();
            let (mut s, ids) = held_forest(2, item, |st, n| {
                if in_use {
                    let (src, dst) = if st.nodes[&n[0]].uid < st.nodes[&n[1]].uid {
                        (n[0], n[1])
                    } else {
                        (n[1], n[0])
                    };
                    forest_row(st, src, dst);
                    st.nodes.get_mut(&src).unwrap().tomb = Some(Default::default());
                }
            });
            let before = repoint_state(&s.st);
            let Item::Edge(mut retired) = before.schema.items[&key].clone() else {
                unreachable!()
            };
            retired.retired = true;
            let retired = Item::Edge(retired);
            let retire = ItemEdit::Edge("association".into(), Patch::Retire);
            if in_use {
                let tomb = *ids.iter().find(|n| !before.nodes[n].live()).unwrap();
                forest_i11(&mut s, vec![retire], vec![], &[tomb]);

                let mut held = (*before).clone();
                held.schema.items.insert(key, retired);
                append_held_forest(&mut s, held);
                forest_i11(&mut s, vec![forest_rank_edit()], vec![], &[tomb]);
            } else {
                let landed = s.ok(migration_cmd(vec![retire], vec![]), orch());
                assert_eq!(
                    landed.data,
                    migration_result(&["schema:edge:association"], &[])
                );
                let after = repoint_state(&s.st);
                assert!(after.schema.edge("association").is_none());
                assert_eq!(after.schema.items[&key], retired);
                assert_eq!(after.nodes, before.nodes);
                s.ok(migration_cmd(vec![forest_rank_edit()], vec![]), orch());
            }
        }
    }

    #[test]
    fn migrate_project_forest_preserves_deferred_witness_selection() {
        use crate::schema::Card;
        for existing in [false, true] {
            let (mut s, ids) = held_forest(12, forest_item(1, false, Card::Many), |st, n| {
                forest_row(st, n[0], n[1]);
                forest_row(st, n[1], n[2]);
                forest_row(st, n[10], n[11]);
                st.nodes.remove(&n[11]);
                if existing {
                    let mut key = forest_key(n[2]);
                    key.disc = Some(st.nodes[&n[2]].uid);
                    st.nodes
                        .get_mut(&n[9])
                        .unwrap()
                        .out
                        .insert(key, Default::default());
                }
            });
            let expected = if existing {
                vec![ids[0], ids[9]]
            } else {
                vec![ids[0]]
            };
            forest_i11(&mut s, vec![forest_rank_edit()], vec![], &expected);
        }
        for bound in [1, 2] {
            let (mut s, ids) = held_forest(24, forest_item(bound, false, Card::Many), |st, n| {
                let Item::Edge(mut aux) = migration_edge() else {
                    unreachable!()
                };
                aux.name = "auxiliary".into();
                aux.lq_name = "AUXILIARY".into();
                aux.id = 65;
                aux.card = Card::Max1PerSrc;
                let item = Item::Edge(aux);
                st.schema.items.insert(item.key(), item);
                for source in &n[2..13] {
                    let node = st.nodes.get_mut(source).unwrap();
                    for &target in &n[20..22] {
                        let key = crate::state::EdgeKey {
                            kind: "auxiliary".into(),
                            ..forest_key(target)
                        };
                        node.out.insert(key, Default::default());
                    }
                }
                let mut bad = forest_key(n[20]);
                bad.disc = Some(st.nodes[&n[20]].uid);
                st.nodes
                    .get_mut(&n[0])
                    .unwrap()
                    .out
                    .insert(bad, Default::default());
                for &child in &[n[1], n[2], n[12]] {
                    forest_row(st, child, n[19]);
                }
                forest_row(st, n[19], n[20]);
            });
            let expected = if bound == 1 { &ids[1..11] } else { &ids[2..12] };
            forest_i11(&mut s, vec![forest_rank_edit()], vec![], expected);
        }
        let (mut s, ids) = held_forest(24, forest_item(1, false, Card::Many), |st, n| {
            for child in &n[..12] {
                forest_row(st, *child, n[23]);
                forest_row(st, *child, n[22]);
            }
            let mut key = forest_key(n[23]);
            key.disc = Some(st.nodes[&n[23]].uid);
            st.nodes
                .get_mut(&n[1])
                .unwrap()
                .out
                .insert(key, Default::default());
        });
        forest_i11(
            &mut s,
            vec![forest_rank_edit()],
            vec![forest_title(ids[1])],
            &ids[..10],
        );
    }

    #[test]
    fn ordinary_project_forest_refuses_graph_excluded_rows() {
        use crate::schema::{Card, Ty};
        use crate::suite::{S, orch, tx};
        for missing in [false, true] {
            let (mut s, ids) = held_forest(12, forest_item(1, false, Card::Many), |st, n| {
                let mut key = forest_key(n[11]);
                if missing {
                    st.nodes.remove(&n[11]);
                } else {
                    key.disc = Some(st.nodes[&n[11]].uid);
                    forest_row(st, n[11], n[10]);
                }
                st.nodes
                    .get_mut(&n[10])
                    .unwrap()
                    .out
                    .insert(key, Default::default());
            });
            let before = s.st.clone();
            let held = repoint_state(&s.st);
            let issues = crate::inv::project_forest_issues(&held);
            assert!(!issues.has_forest_failure());
            assert!(issues.witnesses().next().is_none());
            let expected_issue = if missing {
                "no destination"
            } else {
                "invalid project edge key"
            };
            assert!(issues.ordinary_issue().unwrap().contains(expected_issue));
            let old = crate::inv::migration_offenders(&held, &|n| s.st.alloc.uids.get(&n).copied());
            let witnesses = if missing { &ids[0..0] } else { &ids[10..11] };
            assert_eq!(old.into_iter().collect::<Vec<_>>(), witnesses);
            forest_i11(&mut s, vec![forest_rank_edit()], vec![], witnesses);
            forest_i11(
                &mut s,
                vec![forest_rank_edit()],
                vec![forest_title(ids[0])],
                witnesses,
            );
            for cmd in [
                forest_schema_cmd(migration_field("scope", Ty::Text)),
                tx(vec![forest_title(ids[0])]),
            ] {
                let r = s.run(cmd.clone(), orch());
                let e = migration_refusal(&before, &s.st, &r, "E405", 6);
                if matches!(&cmd, Cmd::Schema { .. }) {
                    assert_schema_forest_i11(e);
                } else {
                    assert!(e.detail.contains("I11"), "{e:?}");
                }
                let (valid, _) = held_forest(12, forest_item(1, false, Card::Many), |st, n| {
                    forest_row(st, n[11], n[10]);
                });
                let mut valid = S { st: valid.st };
                assert!(valid.ok(cmd, orch()).commit.is_some());
            }
        }

        // A bad discriminator earns the same ordinary ID as the independent carried row.
        // Inspect both contributions so the mixed E405 union cannot hide either one.
        let (mut s, ids) = held_forest(2, forest_item(1, true, Card::Many), |st, n| {
            let (a, b) = if st.nodes[&n[0]].uid < st.nodes[&n[1]].uid {
                (n[0], n[1])
            } else {
                (n[1], n[0])
            };
            let mut key = forest_key(b);
            key.disc = Some(st.nodes[&b].uid);
            st.nodes
                .get_mut(&a)
                .unwrap()
                .out
                .insert(key, Default::default());
        });
        let cand = forest_candidate(&s.st, forest_edit(1));
        let id = *ids
            .iter()
            .find(|n| !cand.st.nodes[n].out.is_empty())
            .unwrap();
        assert_eq!(cand.carried_forest_sources(), BTreeSet::from([id]));
        let issues = crate::inv::project_forest_issues(&cand.st);
        assert!(issues.ordinary_issue().is_some());
        assert!(!issues.has_forest_failure());
        assert_eq!(
            crate::inv::migration_offenders(&cand.st, &|n| s.st.alloc.uids.get(&n).copied()),
            BTreeSet::from([id])
        );
        forest_i11(&mut s, vec![forest_edit(1)], vec![], &[id]);
    }

    #[test]
    fn ordinary_project_forest_blocks_fresh_publication() {
        use crate::schema::{Card, Ty};
        use crate::suite::{orch, tx};
        for card in [Card::Many, Card::Chain1, Card::AnchorsMin1] {
            let (mut s, ids) = held_forest(3, forest_item(2, card == Card::Many, card), |st, n| {
                if card != Card::Many {
                    forest_row(st, n[0], n[1]);
                    forest_row(st, n[1], n[2]);
                }
            });
            let before = s.st.clone();
            let commands = [
                forest_schema_cmd(migration_field("scope", Ty::Text)),
                tx(vec![forest_title(ids[0])]),
                Cmd::TxLq {
                    lq: format!(
                        "TX {{ MATCH (n {{id: {}}}) EXPECT 1 SET n.title = 'Changed' }}",
                        ids[0]
                    ),
                    params: Params::default(),
                    message: String::new(),
                    if_targets: None,
                },
            ];
            for cmd in commands {
                for dry in [false, true] {
                    let r = s.run(cmd.clone(), Ctx { dry, ..orch() });
                    let e = migration_refusal(&before, &s.st, &r, "E405", 6);
                    if matches!(&cmd, Cmd::Schema { .. }) {
                        assert_schema_forest_i11(e);
                    } else {
                        assert!(e.detail.contains("I11"), "{e:?}");
                    }
                }
            }
            if card == Card::Many {
                let left = migration_field("left_item", Ty::Text);
                let right = migration_field("right_item", Ty::Text);
                for items in [
                    vec![],
                    vec![left.clone(), right.clone()],
                    vec![right, left.clone()],
                ] {
                    for dry in [false, true] {
                        let cmd = Cmd::Schema {
                            items: items.clone(),
                            message: String::new(),
                        };
                        let r = s.run(cmd, Ctx { dry, ..orch() });
                        let e = migration_refusal(&before, &s.st, &r, "E405", 6);
                        assert_schema_forest_i11(e);
                    }
                }
                let cmd = Cmd::Schema {
                    items: vec![left.clone(), migration_edge()],
                    message: String::new(),
                };
                let r = s.run(cmd, orch());
                let e = migration_refusal(&before, &s.st, &r, "E405", 6);
                assert_eq!(e.get("statement"), Some(&Kv::Int(2)));
                assert!(e.detail.contains("schema weakening"));
                let cmd = Cmd::Schema {
                    items: vec![left],
                    message: "bad\0message".into(),
                };
                let r = s.run(cmd, orch());
                let e = migration_refusal(&before, &s.st, &r, "bad_value", 2);
                assert_eq!(e.get("case"), Some(&Kv::Str("message".into())));
            } else {
                let mut same_rows = (*repoint_state(&s.st)).clone();
                let item = forest_item(1, false, card);
                same_rows.schema.items.insert(item.key(), item);
                let issues = crate::inv::project_forest_issues(&same_rows);
                assert!(issues.ordinary_issue().is_none());
                assert_eq!(issues.witnesses().collect::<Vec<_>>(), ids[..1]);
            }
        }
    }

    #[test]
    fn project_forest_exact_replay_precedes_fresh_checks() {
        use crate::schema::{Card, Ty};
        use crate::suite::{S, orch};
        let mut s = S::base();
        migration_schema(
            &mut s,
            vec![migration_edge(), migration_field("rank", Ty::Int)],
        );
        let ids = migration_notes(&mut s, 2);
        let cmd = migration_cmd(vec![edge_alias("ASSOC_NEXT")], vec![forest_title(ids[0])]);
        let ctx = Ctx {
            key: Some("forest-replay".into()),
            ..orch()
        };
        let original = s.ok(cmd.clone(), ctx.clone());
        let schema_cmd = forest_schema_cmd(migration_field("scope", Ty::Text));
        let schema_ctx = Ctx {
            key: Some("forest-schema-replay".into()),
            ..orch()
        };
        let schema_original = s.ok(schema_cmd.clone(), schema_ctx.clone());
        let first = repoint_state(&s.st);
        let mut invalid = (*first).clone();
        let item = forest_item(1, true, Card::Many);
        invalid.schema.items.insert(item.key(), item);
        let caller = s.st.resolve_keyed(&orch(), false, None).unwrap();
        let cs = diff(&first, &invalid);
        s.st.append_commit(
            &caller,
            Rc::new(invalid),
            cs,
            String::new(),
            "verb",
            None,
            None,
            None,
            vec![],
            true,
            Vec::new(),
        );
        let before = s.st.clone();
        let replay = s.ok(cmd, ctx);
        assert_eq!(replay.outcome, Outcome::Replayed);
        assert_eq!(
            (original.commit, original.rev_new, original.data),
            (replay.commit, replay.rev_new, replay.data)
        );
        assert_migration_untouched(&before, &s.st);
        let replay = s.ok(schema_cmd, schema_ctx);
        assert_eq!(replay.outcome, Outcome::Replayed);
        assert_eq!(
            (replay.commit, replay.rev_new, replay.data),
            (
                schema_original.commit,
                schema_original.rev_new,
                schema_original.data
            )
        );
        assert_migration_untouched(&before, &s.st);
        let r = s.run(
            forest_schema_cmd(migration_field("another_item", Ty::Text)),
            orch(),
        );
        assert_schema_forest_i11(migration_refusal(&before, &s.st, &r, "E405", 6));
        forest_i11(&mut s, vec![forest_rank_edit()], vec![], &[]);
    }

    #[test]
    fn project_forest_preserves_ordinary_controls() {
        use crate::schema::{Card, EdgePatch, Ty};
        use crate::suite::{orch, tx};
        let (mut s, ids) = held_forest(3, forest_item(2, false, Card::Many), |st, n| {
            forest_row(st, n[0], n[2]);
            forest_row(st, n[1], n[2]);
        });
        forest_i11(
            &mut s,
            vec![edge_edit(EdgePatch {
                card: Some(Card::Max1ActivePerDst),
                ..Default::default()
            })],
            vec![],
            &ids[2..],
        );
        for items in [vec![], vec![migration_field("scope", Ty::Text)]] {
            let cmd = Cmd::Schema {
                items: items.clone(),
                message: String::new(),
            };
            let before = s.st.clone();
            let dry = s.ok(
                cmd.clone(),
                Ctx {
                    dry: true,
                    ..orch()
                },
            );
            assert_eq!(dry.outcome, Outcome::Dry);
            assert!(dry.commit.is_none());
            assert_migration_untouched(&before, &s.st);
            let live = s.ok(cmd, orch());
            assert_eq!(live.outcome, Outcome::Ok);
            assert_eq!(live.data, dry.data);
            assert!(live.commit.is_some());
            let commit = &s.st.dag.commits[&live.commit.unwrap()];
            assert_eq!(commit.changeset.is_empty(), items.is_empty());
        }
        s.ok(tx(vec![forest_title(ids[0])]), orch());
    }

    #[test]
    fn migrate_changes_project_edge_alias() {
        use crate::suite::{S, link, orch, tx};

        let mut s = S::base();
        let [a, b]: [Nid; 2] = migration_notes(&mut s, 2).try_into().unwrap();
        migration_schema(&mut s, vec![migration_edge()]);
        s.ok(tx(vec![link(a.0, "association", b.0)]), orch());
        let parent = repoint_tip(&s.st);
        let sibling = s
            .ok(
                Cmd::BranchCreate {
                    name: "sibling".into(),
                    from: Some("main".into()),
                    kind: None,
                },
                orch(),
            )
            .branch
            .expect("the branch's full name");
        let before = s.st.clone();
        let refusal = s.run(
            Cmd::Schema {
                items: vec![migration_edge()],
                message: String::new(),
            },
            Ctx {
                no_dedupe: true,
                ..orch()
            },
        );
        migration_refusal(&before, &s.st, &refusal, "E405", 6);
        let result = s.ok(
            migration_cmd(vec![edge_alias("ASSOC")], vec![]),
            repoint_ctx("alias migration"),
        );
        assert_repoint_commit(&s.st, &result, parent, before.dag.commits.len());
        assert_eq!(
            result.data,
            migration_result(&["schema:edge:association"], &[])
        );
        let landed = &s.st.dag.commits[&result.commit.unwrap()];
        assert_eq!(
            (
                landed.stmt_origin,
                landed.stmt_sym.as_deref(),
                landed.stmt_hash
            ),
            ("verb", Some("migrate"), None)
        );
        assert!(landed.idem.is_some());
        let old = s.st.dag.state_from_scratch(parent, &s.st.alloc);
        let new = s.st.dag.state_from_scratch(result.commit, &s.st.alloc);
        assert_eq!(new.nodes[&a].out, old.nodes[&a].out);
        assert_eq!(
            old.schema.edge("association").unwrap().lq_name,
            "ASSOCIATION"
        );
        assert_eq!(new.schema.edge("association").unwrap().lq_name, "ASSOC");
        assert_eq!(s.st.dag.live(&sibling).unwrap().tip, parent);
        assert_eq!(*repoint_state(&s.st), new);
        s.st.dag.verify_ids(&s.st.alloc).unwrap();
    }

    #[test]
    fn migrate_binds_new_values_and_unlinks_by_row_origin() {
        use crate::schema::{EdgeFlags, EdgePatch, FieldPatch, FieldType, Ty};
        use crate::suite::{S, link, node, orch, set, t, tx};

        let mut s = S::base();
        let mut edge = migration_edge();
        let Item::Edge(def) = &mut edge else {
            unreachable!()
        };
        def.symmetric = true;
        migration_schema(&mut s, vec![edge, migration_field("code", Ty::Bool)]);
        let mut ids = migration_notes(&mut s, 2);
        ids.sort_by_key(|n| s.st.alloc.uid(*n));
        let (low, high) = (ids[0], ids[1]);
        s.ok(tx(vec![link(high.0, "association", low.0)]), orch());
        let edits = vec![
            edge_edit(EdgePatch {
                flags: Some(EdgeFlags::default()),
                ..Default::default()
            }),
            field_edit(
                "code",
                FieldPatch {
                    ty: Some(FieldType::Scalar(Ty::Text)),
                    ..Default::default()
                },
            ),
        ];
        let before = s.st.clone();
        for (name, stmts, count) in [
            (
                "gone",
                vec![association_unlink(high, low), association_unlink(high, low)],
                0,
            ),
            (
                "two",
                vec![
                    link(high.0, "association", low.0),
                    association_unlink(high, low),
                ],
                2,
            ),
            (
                "reinserted",
                vec![
                    association_unlink(high, low),
                    link(low.0, "association", high.0),
                    association_unlink(high, low),
                ],
                0,
            ),
        ] {
            let at = stmts.len();
            let refused = s.run(migration_cmd(edits.clone(), stmts), repoint_ctx(name));
            let e = migration_refusal(&before, &s.st, &refused, "E401", 4);
            assert_eq!(e.get("matched"), Some(&Kv::Int(count)));
            assert_eq!(e.get("statement"), Some(&Kv::Int(at as i64)));
        }
        let unknown = s.run(
            migration_cmd(
                edits.clone(),
                vec![Stmt::Unlink {
                    src: Target::Id(high),
                    kind: "missing_edge".into(),
                    dst: Target::Id(low),
                }],
            ),
            orch(),
        );
        migration_refusal(&before, &s.st, &unknown, "E104", 2);
        let mut change_local = set(low.0, &[("code", t("local value"))]);
        let Stmt::Set { target, .. } = &mut change_local else {
            unreachable!()
        };
        *target = Target::Var("new_note".into());
        let result = s.ok(
            migration_cmd(
                edits,
                vec![
                    association_unlink(high, low),
                    node(
                        "new_note",
                        "note",
                        &[("title", t("New note")), ("code", t("from create"))],
                    ),
                    change_local,
                ],
            ),
            orch(),
        );
        let new_id = Nid(before.next_id);
        let mut owners = vec![low, new_id];
        owners.sort();
        assert_eq!(
            result.data,
            migration_result(
                &["schema:edge:association", "schema:field:note.code"],
                &owners
            )
        );
        assert_eq!(
            repoint_state(&s.st).nodes[&new_id].text("code"),
            Some("local value")
        );

        let mut same = S::base();
        migration_schema(&mut same, vec![migration_edge()]);
        let ids = migration_notes(&mut same, 2);
        same.ok(tx(vec![link(ids[0].0, "association", ids[1].0)]), orch());
        let result = same.ok(
            migration_cmd(
                vec![edge_alias("ASSOC")],
                vec![
                    link(ids[0].0, "association", ids[1].0),
                    association_unlink(ids[0], ids[1]),
                ],
            ),
            orch(),
        );
        assert_eq!(
            result.data,
            migration_result(&["schema:edge:association"], &[ids[0]])
        );
    }

    #[test]
    fn migrate_patches_and_retires_declarations() {
        use crate::schema::{
            EnumItem, EnumPatch, FieldPatch, KindItem, KindPatch, Patch, Ty, UidDerivation,
        };
        use crate::suite::{S, orch, set, tx};
        use crate::value::Value;

        let mut s = S::base();
        let kind = Item::Kind(KindItem {
            name: "entry".into(),
            id: 64,
            uid: UidDerivation::Random,
            root_variant: false,
            existence_policy: "resurrect",
            title_derived: false,
            immutable_fields: false,
            has_done: false,
            done_derived: false,
            retired: false,
        });
        let status = Item::Enum(EnumItem {
            kind: Some("entry".into()),
            field: "status".into(),
            name: "new".into(),
            rank: 0,
            side: false,
            done: false,
            covers: vec![],
            retired: false,
        });
        let mut field = migration_field("rank", Ty::Int);
        let Item::Field(f) = &mut field else {
            unreachable!()
        };
        f.optional = false;
        f.default = Some(Value::Int(5));
        f.range = Some((0, 10));
        migration_schema(&mut s, vec![kind, status, field, migration_edge()]);
        let ids = migration_notes(&mut s, 2);
        s.ok(
            tx(vec![
                set(ids[0].0, &[("rank", P::Int(6))]),
                set(ids[1].0, &[("rank", P::Int(8))]),
            ]),
            orch(),
        );
        let before = s.st.clone();
        for patch in [
            FieldPatch {
                range_min: Some(None),
                ..Default::default()
            },
            FieldPatch {
                range_min: Some(Some(0)),
                range_max: Some(None),
                ..Default::default()
            },
        ] {
            let refused = s.run(
                migration_cmd(vec![field_edit("rank", patch)], vec![]),
                orch(),
            );
            let e = migration_refusal(&before, &s.st, &refused, "bad_value", 2);
            assert_eq!(e.get("case"), Some(&Kv::Str("shape".into())));
        }
        let narrowed = s.ok(
            migration_cmd(
                vec![field_edit(
                    "rank",
                    FieldPatch {
                        range_min: Some(Some(1)),
                        range_max: Some(Some(8)),
                        ..Default::default()
                    },
                )],
                vec![],
            ),
            orch(),
        );
        let row = repoint_state(&s.st);
        let current = row.schema.field("note", "rank").unwrap();
        assert_eq!(current.default, Some(Value::Int(5)));
        assert_eq!(current.range, Some((1, 8)));
        let result = s.ok(
            migration_cmd(
                vec![
                    field_edit(
                        "rank",
                        FieldPatch {
                            default: Some(None),
                            range_min: Some(None),
                            range_max: Some(None),
                            ..Default::default()
                        },
                    ),
                    ItemEdit::Kind(
                        "entry".into(),
                        Patch::Edit(KindPatch {
                            existence_policy: Some("delete-wins"),
                            ..Default::default()
                        }),
                    ),
                    ItemEdit::Enum(
                        "entry".into(),
                        "status".into(),
                        "new".into(),
                        Patch::Edit(EnumPatch {
                            rank: Some(12),
                            ..Default::default()
                        }),
                    ),
                ],
                vec![],
            ),
            orch(),
        );
        assert_eq!(result.rev, narrowed.commit);
        let parent = repoint_state(&s.st);
        let decl = parent.schema.field("note", "rank").unwrap().decl;
        let f = parent.schema.field("note", "rank").unwrap();
        assert_eq!(
            (f.default.as_ref(), f.range, f.ty, f.optional),
            (None, None, Ty::Int, false)
        );
        assert_eq!(
            parent.schema.value("entry", "status", "new").unwrap().rank,
            12
        );
        assert_eq!(
            parent.schema.kind("entry").unwrap().existence_policy,
            "delete-wins"
        );
        let retired = vec![
            ItemEdit::Kind("entry".into(), Patch::Retire),
            ItemEdit::Field("note".into(), "rank".into(), Patch::Retire),
            ItemEdit::Enum("entry".into(), "status".into(), "new".into(), Patch::Retire),
            ItemEdit::Edge("association".into(), Patch::Retire),
        ];
        let before = s.st.clone();
        let refused = s.run(
            migration_cmd(retired.clone(), vec![set(ids[0].0, &[("rank", P::Int(9))])]),
            orch(),
        );
        migration_refusal(&before, &s.st, &refused, "E101", 2);
        let landed = s.ok(
            migration_cmd(
                retired.clone(),
                vec![
                    set(ids[0].0, &[("rank", P::Null)]),
                    set(ids[0].0, &[("rank", P::Null)]),
                    set(ids[1].0, &[("rank", P::Null)]),
                ],
            ),
            orch(),
        );
        let again = s.st.dag.state_from_scratch(landed.commit, &s.st.alloc);
        for edit in retired {
            let k = edit.key();
            let wanted = match parent.schema.items[&k].clone() {
                Item::Kind(mut row) => {
                    row.retired = true;
                    Item::Kind(row)
                }
                Item::Field(mut row) => {
                    assert_eq!(row.decl, decl);
                    row.retired = true;
                    Item::Field(row)
                }
                Item::Enum(mut row) => {
                    row.retired = true;
                    Item::Enum(row)
                }
                Item::Edge(mut row) => {
                    row.retired = true;
                    Item::Edge(row)
                }
                _ => unreachable!(),
            };
            assert_eq!(again.schema.items[&k], wanted);
            assert_eq!(
                landed.diff[&Key::Schema(k.clone())].0,
                parent.kstate(&Key::Schema(k))
            );
        }
        assert_eq!(*repoint_state(&s.st), again);
        s.st.dag.verify_ids(&s.st.alloc).unwrap();
    }

    #[test]
    fn migrate_checks_the_entire_candidate() {
        use crate::schema::{FieldPatch, Ty};
        use crate::suite::{S, orch, set, t, tx};
        use crate::value::Value;

        let mut s = S::base();
        let mut field = migration_field("score", Ty::Int);
        let Item::Field(f) = &mut field else {
            unreachable!()
        };
        f.optional = false;
        f.default = Some(Value::Int(0));
        migration_schema(&mut s, vec![field]);
        let ids = migration_notes(&mut s, 11);
        s.ok(
            tx(ids
                .iter()
                .enumerate()
                .map(|(i, n)| set(n.0, &[("score", P::Int(if i == 0 { 7 } else { 1 }))]))
                .collect()),
            orch(),
        );
        let before = s.st.clone();
        let edits = vec![field_edit(
            "score",
            FieldPatch {
                default: Some(Some(Value::Int(7))),
                range_min: Some(Some(5)),
                range_max: Some(Some(9)),
                ..Default::default()
            },
        )];
        for (stmts, pos) in [
            (vec![], Kv::Null),
            (vec![set(ids[0].0, &[("title", t("changed"))])], Kv::Int(1)),
        ] {
            let r = s.run(migration_cmd(edits.clone(), stmts), orch());
            let e = migration_refusal(&before, &s.st, &r, "E405", 6);
            assert_eq!(e.get("statement"), Some(&pos));
            assert_eq!(e.get("written"), Some(&Kv::Bool(false)));
            assert_eq!(e.lines().len(), 11);
            assert_eq!(
                e.lines()[..10],
                ids[..10]
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
            );
        }
        let result = s.ok(
            migration_cmd(
                edits,
                ids.iter()
                    .map(|n| set(n.0, &[("score", P::Int(7))]))
                    .collect(),
            ),
            orch(),
        );
        assert_eq!(
            result.data,
            migration_result(&["schema:field:note.score"], &ids)
        );
        let state = s.st.dag.state_from_scratch(result.commit, &s.st.alloc);
        assert!(
            ids.iter()
                .all(|n| !state.nodes[n].fields.contains_key("score"))
        );
        let before = s.st.clone();
        let require = s.run(
            migration_cmd(
                vec![field_edit(
                    "score",
                    FieldPatch {
                        default: Some(None),
                        ..Default::default()
                    },
                )],
                vec![],
            ),
            orch(),
        );
        migration_refusal(&before, &s.st, &require, "E405", 6);
    }

    #[test]
    fn migrate_reports_deferred_cardinality_as_i11() {
        use crate::schema::{Card, EdgePatch};
        use crate::suite::{S, link, orch, set, t, tx};

        let mut s = S::base();
        migration_schema(&mut s, vec![migration_edge()]);
        let ids = migration_notes(&mut s, 3);
        s.ok(
            tx(vec![
                link(ids[0].0, "association", ids[1].0),
                link(ids[0].0, "association", ids[2].0),
            ]),
            orch(),
        );
        let edit = edge_edit(EdgePatch {
            card: Some(Card::Max1PerSrc),
            ..Default::default()
        });
        let before = s.st.clone();
        for (stmts, at, prefix) in [
            (vec![], Kv::Null, "Migrate"),
            (
                vec![set(ids[1].0, &[("title", t("updated"))])],
                Kv::Int(1),
                "statement 1",
            ),
        ] {
            let r = s.run(migration_cmd(vec![edit.clone()], stmts), orch());
            let e = migration_refusal(&before, &s.st, &r, "E405", 6);
            assert_eq!(
                e.detail,
                format!("{prefix}: schema conformance (I11) would be violated")
            );
            assert_eq!(e.get("statement"), Some(&at));
            assert_eq!(e.get("written"), Some(&Kv::Bool(false)));
            assert_eq!(
                e.lines(),
                &[ids[0].to_string(), "nothing was written".into()]
            );
        }
        let landed = s.ok(
            migration_cmd(vec![edit], vec![association_unlink(ids[0], ids[2])]),
            orch(),
        );
        assert_eq!(
            landed.data,
            migration_result(&["schema:edge:association"], &[ids[0]])
        );
        let before = s.st.clone();
        let ordinary = s.run(tx(vec![link(ids[0].0, "association", ids[2].0)]), orch());
        let e = migration_refusal(&before, &s.st, &ordinary, "E405", 6);
        assert_eq!(e.get("statement"), Some(&Kv::Int(1)));
        assert!(e.detail.starts_with("Cardinality:"));
    }

    #[test]
    fn migrate_keeps_retained_tombstone_rows() {
        use crate::schema::{Card, EdgePatch, Ends, EnumItem, KindItem, Patch, UidDerivation};
        use crate::suite::{S, link, node, orch, t, tx};

        let mut s = S::base();
        migration_schema(
            &mut s,
            vec![
                migration_edge(),
                Item::Kind(KindItem {
                    name: "entry".into(),
                    id: 64,
                    uid: UidDerivation::Random,
                    root_variant: false,
                    existence_policy: "resurrect",
                    title_derived: false,
                    immutable_fields: false,
                    has_done: false,
                    done_derived: false,
                    retired: false,
                }),
                Item::Enum(EnumItem {
                    kind: Some("entry".into()),
                    field: "status".into(),
                    name: "current".into(),
                    rank: 0,
                    side: false,
                    done: false,
                    covers: vec![],
                    retired: false,
                }),
            ],
        );
        let ids = migration_notes(&mut s, 3);
        let title = format!("Historical entry {}", ids[0]);
        let source = s
            .ok(
                tx(vec![node("entry1", "entry", &[("title", t(&title))])]),
                orch(),
            )
            .statements[0]
            .targets[0];
        s.ok(
            tx(vec![
                link(source.0, "association", ids[0].0),
                link(source.0, "association", ids[1].0),
                link(ids[2].0, "association", ids[1].0),
            ]),
            orch(),
        );
        s.ok(
            tx(vec![migration_delete(source), migration_delete(ids[1])]),
            orch(),
        );
        let before = s.st.clone();
        let retired = vec![
            ItemEdit::Kind("entry".into(), Patch::Retire),
            ItemEdit::Enum(
                "entry".into(),
                "status".into(),
                "current".into(),
                Patch::Retire,
            ),
            ItemEdit::Edge("association".into(), Patch::Retire),
        ];
        for (edits, offender) in [
            (retired.clone(), ids[2]),
            (
                vec![edge_edit(EdgePatch {
                    card: Some(Card::Max1PerSrc),
                    ..Default::default()
                })],
                source,
            ),
            (
                vec![edge_edit(EdgePatch {
                    src: Some(Ends::Kinds(vec!["task".into()])),
                    ..Default::default()
                })],
                source,
            ),
        ] {
            let refused = s.run(migration_cmd(edits, vec![]), orch());
            let e = migration_refusal(&before, &s.st, &refused, "E405", 6);
            assert!(e.lines().contains(&offender.to_string()));
        }
        let old = repoint_state(&s.st);
        let landed = s.ok(
            migration_cmd(retired, vec![migration_delete(ids[2])]),
            orch(),
        );
        let new = s.st.dag.state_from_scratch(landed.commit, &s.st.alloc);
        assert!(new.schema.kind("entry").is_none());
        assert!(new.schema.edge("association").is_none());
        assert_eq!(new.nodes[&source], old.nodes[&source]);
        assert_eq!(new.nodes[&source].status, "current");
        assert_eq!(new.nodes[&source].text("title"), Some(title.as_str()));
        assert_eq!(new.nodes[&source].out.len(), 3);
        assert!(
            new.nodes[&source]
                .out
                .keys()
                .any(|e| e.kind == "mentions" && e.dst == ids[0])
        );
        assert!(new.nodes[&ids[0]].live());
        assert!(!new.nodes[&ids[1]].live());
        crate::inv::i11_schema_conformance(&new).unwrap();
        s.st.dag.verify_ids(&s.st.alloc).unwrap();
    }

    #[test]
    fn migrate_reports_canonical_data_owners() {
        use crate::schema::{FieldPatch, Ty};
        use crate::state::Aspect;
        use crate::suite::{S, link, node, orch, set, t, tx};
        use crate::value::Value;

        let mut s = S::base();
        let mut field = migration_field("score", Ty::Int);
        let Item::Field(f) = &mut field else {
            unreachable!()
        };
        f.optional = false;
        f.default = Some(Value::Int(0));
        migration_schema(&mut s, vec![field, migration_edge()]);
        let ids = migration_notes(&mut s, 5);
        let tasks = s
            .ok(
                tx(vec![
                    node("parent", "task", &[("title", t("Parent"))]),
                    node("child", "task", &[("title", t("Child"))]),
                    node("dependent", "task", &[("title", t("Dependent"))]),
                ]),
                orch(),
            )
            .statements
            .iter()
            .map(|r| r.targets[0])
            .collect::<Vec<_>>();
        s.ok(
            tx(vec![
                link(tasks[2].0, "blocks", tasks[0].0),
                set(ids[1].0, &[("score", P::Int(7))]),
            ]),
            orch(),
        );
        let ctx = repoint_ctx("canonical owners");
        let cmd = migration_cmd(
            vec![field_edit(
                "score",
                FieldPatch {
                    default: Some(Some(Value::Int(7))),
                    ..Default::default()
                },
            )],
            vec![
                set(ids[0].0, &[("title", t("Temporary"))]),
                set(ids[0].0, &[("title", t("Note 0"))]),
                set(ids[1].0, &[("score", P::Int(7))]),
                set(ids[1].0, &[("title", t("Changed twice"))]),
                link(ids[4].0, "association", ids[3].0),
                Stmt::Move {
                    target: Target::Id(tasks[1]),
                    under: Some(Target::Id(tasks[2])),
                    position: None,
                },
                migration_delete(tasks[0]),
            ],
        );
        let result = s.ok(cmd.clone(), ctx.clone());
        assert_eq!(
            result.data,
            migration_result(
                &["schema:field:note.score"],
                &[ids[1], ids[4], tasks[0], tasks[1], tasks[2]]
            )
        );
        assert!(result.diff.contains_key(&Key::Node(
            tasks[2],
            Aspect::Edge(crate::state::EdgeKey {
                kind: "blocks".into(),
                dst: tasks[0],
                disc: None,
            })
        )));
        let state = repoint_state(&s.st);
        assert!(!state.nodes[&ids[2]].fields.contains_key("score"));
        s.ok(tx(vec![set(ids[3].0, &[("title", t("after"))])]), orch());
        let replay = s.run(cmd, ctx);
        assert_eq!(replay.outcome, Outcome::Replayed);
        assert_eq!(replay.data, result.data);
        assert_eq!(replay.commit, result.commit);
        assert_eq!(replay.rev_new, result.rev_new);
        assert_eq!(replay.rev, repoint_tip(&s.st));
    }

    #[test]
    fn migrate_requires_effective_edits_after_key_lookup() {
        use crate::schema::{FieldPatch, Patch, Ty};
        use crate::suite::{S, orch, set, t, tx};

        let mut s = S::base();
        migration_schema(
            &mut s,
            vec![migration_edge(), migration_field("memo", Ty::Text)],
        );
        let n = migration_notes(&mut s, 1)[0];
        let before = s.st.clone();
        let ctx = repoint_ctx("admit migration");
        for items in [vec![], vec![edge_alias("ASSOCIATION")]] {
            let reply = s.run(
                migration_cmd(
                    items,
                    vec![set(n.0, &[("missing", t("would refuse otherwise"))])],
                ),
                ctx.clone(),
            );
            let e = migration_refusal(&before, &s.st, &reply, "bad_value", 2);
            assert_eq!(e.get("case"), Some(&Kv::Str("shape".into())));
            assert!(e.detail.starts_with("items"));
        }
        let core = s.run(
            migration_cmd(
                vec![
                    edge_alias("ASSOC"),
                    ItemEdit::Kind("note".into(), Patch::Retire),
                ],
                vec![set(n.0, &[("title", t("would write"))])],
            ),
            ctx.clone(),
        );
        let e = migration_refusal(&before, &s.st, &core, "E405", 6);
        assert_eq!(e.get("statement"), Some(&Kv::Int(2)));
        let omitted = field_edit("memo", FieldPatch::default());
        let stmts = vec![
            set(n.0, &[("title", t("Temporary"))]),
            set(n.0, &[("title", t("Note 0"))]),
        ];
        let cmd = migration_cmd(vec![edge_alias("ASSOC"), omitted], stmts.clone());
        let dry = s.run(
            cmd.clone(),
            Ctx {
                dry: true,
                ..ctx.clone()
            },
        );
        assert_eq!(dry.outcome, Outcome::Dry);
        assert_eq!(
            dry.data,
            migration_result(&["schema:edge:association"], &[])
        );
        assert_eq!(dry.commit, None);
        assert_eq!(dry.rev_new, None);
        assert_eq!(before.runtime(), s.st.runtime());
        assert_eq!(before.idem.entries, s.st.idem.entries);
        assert_eq!(repoint_tip(&before), repoint_tip(&s.st));
        let landed = s.ok(cmd.clone(), ctx.clone());
        s.ok(tx(vec![set(n.0, &[("title", t("Later"))])]), orch());
        let before = s.st.clone();
        let replay = s.run(cmd, ctx.clone());
        assert_eq!(replay.outcome, Outcome::Replayed);
        assert_eq!(replay.data, landed.data);
        assert_eq!(replay.rev_new, landed.rev_new);
        assert_eq!(replay.rev, repoint_tip(&before));
        let explicit_null = field_edit(
            "memo",
            FieldPatch {
                default: Some(None),
                ..Default::default()
            },
        );
        let mismatch = s.run(
            migration_cmd(vec![edge_alias("ASSOC"), explicit_null], stmts),
            ctx,
        );
        migration_refusal(&before, &s.st, &mismatch, "E408", 9);
    }

    #[test]
    fn migrate_replays_ref_arguments_in_original_schema() {
        use crate::schema::{FieldPatch, FieldType, Ty};
        use crate::suite::{S, orch, set, t, tx};
        use crate::value::Value;

        let mut s = S::base();
        migration_schema(
            &mut s,
            vec![
                migration_edge(),
                migration_field("pointer", Ty::Ref),
                migration_field("revision", Ty::Commit),
            ],
        );
        let ids = migration_notes(&mut s, 3);
        let id_text = ids[1].to_string();
        let other_id = ids[2].to_string();
        let ctx = repoint_ctx("typed replay");
        let command = |node: &str, rev: &str| {
            migration_cmd(
                vec![edge_alias("ASSOC")],
                vec![set(ids[0].0, &[("pointer", t(node)), ("revision", t(rev))])],
            )
        };
        let original_tip = repoint_tip(&s.st).unwrap();
        let original_commit_id = s.st.dag.commits[&original_tip].id;
        let rev_prefix = format!("c{}", &crate::value::hex(&original_commit_id)[..12]);
        let original = command(&id_text, &rev_prefix);
        let landed = s.ok(original.clone(), ctx.clone());
        assert_eq!(
            repoint_state(&s.st).nodes[&ids[0]].fields["pointer"],
            Value::Ref(ids[1])
        );
        assert_eq!(
            repoint_state(&s.st).nodes[&ids[0]].fields["revision"],
            Value::Commit(original_commit_id)
        );

        s.ok(
            migration_cmd(
                vec![field_edit(
                    "pointer",
                    FieldPatch {
                        ty: Some(FieldType::Scalar(Ty::Text)),
                        ..Default::default()
                    },
                )],
                vec![set(ids[0].0, &[("pointer", t(&id_text))])],
            ),
            orch(),
        );
        let before = s.st.clone();
        let uid = format!("#u:{}", s.st.alloc.uid(ids[1]).hex());
        for command in [
            original,
            command(
                &uid,
                &format!("c{}", crate::value::hex(&original_commit_id)),
            ),
        ] {
            let replay = s.run(command, ctx.clone());
            assert_eq!(
                replay.outcome,
                Outcome::Replayed,
                "historical schema must bind the supplied reference: {replay:?}"
            );
            assert_eq!(replay.data, landed.data);
            assert_eq!(replay.rev_new, landed.rev_new);
            assert_eq!(replay.rev, repoint_tip(&before));
            assert_eq!(before.dag.commits, s.st.dag.commits);
        }
        let mismatch = s.run(command(&other_id, &rev_prefix), ctx);
        migration_refusal(&before, &s.st, &mismatch, "E408", 9);
        assert_eq!(
            repoint_state(&s.st).nodes[&ids[0]].fields["pointer"],
            Value::Text(id_text)
        );

        let default = migration_cmd(vec![edge_alias("ASSOC_AGAIN")], vec![]);
        let landed = s.ok(default.clone(), orch());
        s.ok(
            tx(vec![set(ids[2].0, &[("title", t("later commit"))])]),
            orch(),
        );
        let replay = s.run(default.clone(), orch());
        assert_eq!(replay.outcome, Outcome::Replayed);
        assert_eq!(replay.commit, landed.commit);
        let before = s.st.clone();
        let refused = s.run(
            default,
            Ctx {
                no_dedupe: true,
                ..orch()
            },
        );
        migration_refusal(&before, &s.st, &refused, "bad_value", 2);
    }

    const MIGRATION_DATE: &str = "HEAD@2026-09-22";
    const MIGRATION_DATE_MS: i64 = 1_790_035_200_000;

    fn migration_commit_text(id: [u8; 32]) -> String {
        format!("c{}", crate::value::hex(&id))
    }

    fn migration_time_fixture() -> (crate::suite::S, Vec<Nid>, u64, [u8; 32]) {
        use crate::schema::{Elem, Ty};
        use crate::suite::{S, orch, set, t, tx};

        let mut s = S::base();
        // Keep the session lease on the same boot. Only the wall time separates the held moves.
        s.st.env.wall_ms = MIGRATION_DATE_MS - 1_000;
        migration_schema(
            &mut s,
            vec![
                migration_edge(),
                migration_field("memo", Ty::Text),
                migration_field("pointer", Ty::Ref),
                migration_field("symbols", Ty::Set(Elem::Sym)),
                migration_field("revision", Ty::Commit),
                migration_field("z_revision", Ty::Commit),
            ],
        );
        let nodes = migration_notes(&mut s, 5);
        let seq = repoint_tip(&s.st).unwrap();
        let id = s.st.dag.commits[&seq].id;
        s.st.env.wall_ms = MIGRATION_DATE_MS + 1_000;
        s.ok(tx(vec![set(nodes[4].0, &[("title", t("later"))])]), orch());
        assert_ne!(repoint_tip(&s.st), Some(seq));
        assert!(
            s.st.dag
                .live("main")
                .unwrap()
                .moves
                .iter()
                .any(|m| { m.new == Some(seq) && (m.hlc >> 16) as i64 <= MIGRATION_DATE_MS })
        );
        (s, nodes, seq, id)
    }

    fn assert_migration_time_shape(
        before: &Store,
        after: &Store,
        reply: &Reply,
        coordinate: &str,
        supplied: &str,
    ) {
        let error = migration_refusal(before, after, reply, "bad_value", 2);
        let expected = Refusal::bad_value(
            "shape",
            format!(
                "{coordinate} expects a full commit ID for a keyed time selection; got {supplied}"
            ),
        );
        assert_eq!(error, &expected);
    }

    fn migration_key_contexts() -> [(Ctx, bool); 8] {
        use crate::suite::orch;

        [
            (None, false),
            (Some("temporal"), false),
            (Some("temporal"), true),
            (None, true),
        ]
        .into_iter()
        .flat_map(|(key, no_dedupe)| {
            [false, true].map(|dry| {
                (
                    Ctx {
                        key: key.map(str::to_owned),
                        no_dedupe,
                        dry,
                        ..orch()
                    },
                    key.is_some() || !no_dedupe,
                )
            })
        })
        .collect::<Vec<_>>()
        .try_into()
        .unwrap()
    }

    #[test]
    fn migrate_uses_effective_key_in_dry_mode() {
        use crate::suite::{S, set, t};

        let (fixture, nodes, _, id) = migration_time_fixture();
        let command = |value: &str| {
            migration_cmd(
                vec![edge_alias("ASSOC")],
                vec![set(nodes[0].0, &[("revision", t(value))])],
            )
        };
        let full = migration_commit_text(id);
        let mut date_rows = Vec::new();
        for (ctx, keyed) in migration_key_contexts() {
            let mut s = S {
                st: fixture.st.clone(),
            };
            let comparable = s.run(command(&full), ctx.clone());
            assert_eq!(
                comparable.outcome,
                if ctx.dry { Outcome::Dry } else { Outcome::Ok },
                "{comparable:?}"
            );
            assert_eq!(
                comparable.data,
                migration_result(&["schema:edge:association"], &nodes[..1])
            );
            if ctx.dry {
                assert_eq!(s.st.idem.entries, fixture.st.idem.entries);
                assert_eq!(s.st.dag.commits, fixture.st.dag.commits);
            } else if keyed {
                let dry = Ctx {
                    dry: true,
                    ..ctx.clone()
                };
                let before = s.st.clone();
                let replay = s.run(command(&full), dry.clone());
                assert_eq!(replay.outcome, Outcome::Replayed, "{replay:?}");
                assert_eq!(replay.commit, comparable.commit);
                assert_eq!(replay.rev_new, comparable.rev_new);
                assert_eq!(replay.data, comparable.data);
                assert_eq!(s.st.idem.entries, before.idem.entries);
                assert_eq!(s.st.dag.commits, before.dag.commits);
                if dry.key.is_some() {
                    let other = migration_commit_text([1; 32]);
                    let mismatch = s.run(command(&other), dry);
                    migration_refusal(&before, &s.st, &mismatch, "E408", 9);
                }
            }
            let mut s = S {
                st: fixture.st.clone(),
            };
            let dated = s.run(command(MIGRATION_DATE), ctx.clone());
            if keyed {
                date_rows.push((s.st, dated, ctx));
            } else {
                assert_eq!(
                    dated.outcome,
                    if ctx.dry { Outcome::Dry } else { Outcome::Ok },
                    "{dated:?}"
                );
                assert_eq!(dated.data, comparable.data);
                assert_eq!(s.st.idem.entries, fixture.st.idem.entries);
            }
        }
        for ctx in [crate::suite::orch(), repoint_ctx("retention")] {
            let mut s = S {
                st: fixture.st.clone(),
            };
            s.ok(
                Cmd::BranchCreate {
                    name: "sibling".into(),
                    from: Some("main".into()),
                    kind: None,
                },
                crate::suite::orch(),
            );
            let original = s.ok(command(&full), ctx.clone());
            let before = s.st.clone();
            let sibling = s.run(
                command(&full),
                Ctx {
                    branch: Some("lane/sibling".into()),
                    ..ctx.clone()
                },
            );
            let window = if ctx.key.is_some() {
                let error = migration_refusal(&before, &s.st, &sibling, "E408", 9);
                assert_eq!(error.detail, "the key was used on another branch");
                s.st.windows().retention_ms
            } else {
                assert_eq!(sibling.outcome, Outcome::Ok, "{sibling:?}");
                assert_ne!(sibling.commit, original.commit);
                s.st.windows().default_ms
            };
            s.st.env.wall_ms += window as i64 + 1;
            let expired_before = s.st.clone();
            let expired = s.run(command(&full), ctx);
            let error = migration_refusal(&expired_before, &s.st, &expired, "bad_value", 2);
            assert_eq!(
                error.detail,
                "items: at least one effective schema edit is required"
            );
        }

        let mut replacement = S {
            st: fixture.st.clone(),
        };
        let precursor = repoint_tip(&replacement.st).unwrap();
        let create_lane = |name: &str, from| Cmd::BranchCreate {
            name: name.into(),
            from: Some(format!("s{from}")),
            kind: Some(RefKind::Work),
        };
        let setup = Ctx {
            no_dedupe: true,
            ..crate::suite::orch()
        };
        let name = "lane/replacement";
        let ctx = crate::suite::orch_on(name);
        replacement.ok(create_lane("replacement", precursor), setup.clone());
        let old_id = replacement.st.dag.live(name).unwrap().id;
        let request = command(&full);
        let Cmd::Migrate {
            items,
            stmts,
            message,
        } = &request
        else {
            unreachable!("the fixture submits Migrate");
        };
        let project_request = |store: &Store| {
            let caller = store.resolve_keyed(&ctx, false, None).unwrap();
            assert_eq!(caller.branch, name);
            let base = store
                .dag
                .state_at(store.dag.live(name).unwrap().tip, &store.alloc);
            let shape = base.schema.migration_shape(items);
            let payload = store
                .migration_payload((items, stmts, message), &base, &shape, name, None)
                .unwrap();
            let (key, is_default) = store.key_of(&ctx, &caller, name, &payload).unwrap();
            assert!(is_default);
            (key, payload, caller.session, caller.actor)
        };
        let projected = project_request(&replacement.st);
        let original = replacement.ok(request.clone(), ctx.clone());
        assert_eq!(original.outcome, Outcome::Ok);
        let seq = original.commit.unwrap();
        let ref_seq = replacement.st.dag.commits[&seq].ref_seq;
        let entry = replacement
            .st
            .idempotency_entry(&projected.0)
            .unwrap()
            .clone();
        assert_eq!(entry.commit, Some((seq, ref_seq)));
        assert_eq!((entry.ref_id, entry.branch.as_str()), (old_id, name));
        assert_eq!(entry.payload, projected.1);
        assert!(entry.default_key);
        assert_eq!(entry.key_text, None);
        assert_eq!(entry.result.cmd, "Migrate");

        let before_replay = replacement.st.clone();
        let replay = replacement.run(request.clone(), ctx.clone());
        assert_eq!(replay.outcome, Outcome::Replayed, "{replay:?}");
        assert_eq!(
            (replay.commit, replay.rev_new, replay.rev),
            (Some(seq), original.rev_new, Some(seq))
        );
        assert_eq!(replay.data, original.data);
        assert_migration_untouched(&before_replay, &replacement.st);

        replacement.ok(create_lane("replacement-keeper", seq), setup.clone());
        replacement.ok(
            Cmd::BranchDelete {
                name: name.into(),
                force: true,
            },
            setup.clone(),
        );
        assert!(replacement.st.dag.live(name).is_none());
        assert!(replacement.st.dag.refs[&old_id].deleted);
        replacement.ok(create_lane("replacement", precursor), setup);
        assert_eq!(
            replacement
                .st
                .dag
                .live("lane/replacement-keeper")
                .unwrap()
                .tip,
            Some(seq)
        );
        let new_ref = replacement.st.dag.live(name).unwrap();
        assert_ne!(new_ref.id, old_id);
        assert_eq!(new_ref.tip, Some(precursor));
        assert!(
            replacement
                .st
                .dag
                .absorbed(new_ref.tip)
                .get(&old_id)
                .is_none_or(|v| *v < ref_seq),
            "replacement unexpectedly absorbed the prior Migrate"
        );
        assert_eq!(project_request(&replacement.st), projected);
        assert_eq!(replacement.st.idempotency_entry(&projected.0), Some(&entry));

        let before_mismatch = replacement.st.clone();
        let mismatch = replacement.run(request, ctx);
        let error = migration_refusal(&before_mismatch, &replacement.st, &mismatch, "E408", 9);
        assert_eq!(error.detail, "the key was used on another branch");
        assert_eq!(error.get("key"), Some(&Kv::Null));
        assert_eq!(
            error.get("original"),
            Some(&Kv::Obj(vec![
                ("rev".into(), Kv::Int(seq as i64)),
                ("commit".into(), Kv::Commit(seq)),
                ("ref".into(), Kv::Str(name.into())),
            ]))
        );
        assert_migration_untouched(&before_mismatch, &replacement.st);
        assert_eq!(replacement.st.dag.refs, before_mismatch.dag.refs);

        let observed: Vec<_> = date_rows
            .iter()
            .map(|(_, r, ctx)| {
                (
                    ctx.key.as_deref(),
                    ctx.no_dedupe,
                    ctx.dry,
                    r.outcome,
                    r.exit,
                )
            })
            .collect();
        assert!(
            date_rows
                .iter()
                .all(|(_, r, _)| r.outcome == Outcome::Refused && r.exit == 2),
            "effective keyed date outcomes: {observed:?}"
        );
        for (after, reply, _) in date_rows {
            assert_migration_time_shape(
                &fixture.st,
                &after,
                &reply,
                r#"stmts[1].fields["revision"]"#,
                MIGRATION_DATE,
            );
        }
    }

    #[test]
    fn migrate_resolves_unkeyed_time_in_live_snapshot() {
        use crate::suite::{S, orch, set, t, tx};
        use crate::value::Value;

        let (fixture, nodes, seq, id) = migration_time_fixture();
        let ordinary = set(nodes[0].0, &[("revision", t(MIGRATION_DATE))]);
        let mut s = S {
            st: fixture.st.clone(),
        };
        s.ok(tx(vec![ordinary.clone()]), orch());
        assert_eq!(
            repoint_state(&s.st).nodes[&nodes[0]].fields["revision"],
            Value::Commit(id)
        );
        let ctx = Ctx {
            no_dedupe: true,
            ..orch()
        };
        let dated_text = "literal HEAD@2026-01-02";
        let statements = vec![
            ordinary,
            set(nodes[1].0, &[("revision", t(&format!("s{seq}")))]),
            set(
                nodes[2].0,
                &[
                    ("memo", t(dated_text)),
                    ("symbols", P::List(vec![t(MIGRATION_DATE), t("beta")])),
                ],
            ),
        ];
        let command = migration_cmd(vec![edge_alias("ASSOC")], statements);
        let mut s = S {
            st: fixture.st.clone(),
        };
        let dry = s.ok(
            command.clone(),
            Ctx {
                dry: true,
                ..ctx.clone()
            },
        );
        assert_eq!(dry.outcome, Outcome::Dry);
        assert_eq!(s.st.dag.commits, fixture.st.dag.commits);
        assert_eq!(s.st.idem.entries, fixture.st.idem.entries);
        let landed = s.ok(command, ctx.clone());
        assert_eq!(dry.data, landed.data);
        assert_eq!(dry.diff, landed.diff);
        let state = repoint_state(&s.st);
        for n in &nodes[..2] {
            assert_eq!(state.nodes[n].fields["revision"], Value::Commit(id));
        }
        assert_eq!(
            state.nodes[&nodes[2]].fields["memo"],
            Value::Text(dated_text.into())
        );
        assert_eq!(
            state.nodes[&nodes[2]].fields["symbols"],
            Value::set(vec![
                Value::Text(MIGRATION_DATE.into()),
                Value::Text("beta".into())
            ])
            .unwrap()
        );
        let before = s.st.clone();
        let duplicate = s.run(
            migration_cmd(
                vec![edge_alias("ASSOC_NEXT")],
                vec![set(
                    nodes[2].0,
                    &[("symbols", P::List(vec![t("alpha"), t("alpha")]))],
                )],
            ),
            ctx,
        );
        let error = migration_refusal(&before, &s.st, &duplicate, "bad_value", 2);
        assert!(error.detail.contains("twice"));
    }

    fn migration_field_conflict(
        s: &mut crate::suite::S,
        n: Nid,
        field: &str,
        [base, theirs, ours]: [P; 3],
    ) {
        use crate::suite::{orch, orch_on, set, tx};

        let write = |v| tx(vec![set(n.0, &[(field, v)])]);
        s.ok(write(base), orch());
        s.ok(
            Cmd::BranchCreate {
                name: "source".into(),
                from: Some("main".into()),
                kind: None,
            },
            orch(),
        );
        let source = s.ok(write(theirs), orch_on("lane/source")).commit.unwrap();
        s.ok(write(ours), orch());
        let cherry = s.ok(
            Cmd::CherryPick {
                commit: format!("s{source}"),
                onto: Some("main".into()),
                message: String::new(),
            },
            orch(),
        );
        let Data::Merge(data) = cherry.data else {
            panic!("expected cherry-pick data");
        };
        assert_eq!(data.outcome, "landed");
        assert_eq!(data.staging_ref, None);
        assert_eq!(
            data.conflicts,
            [(format!("{n}.{field}"), "FieldEdit".into())]
        );
        assert_eq!(
            repoint_state(&s.st).nodes[&n].conflicts[&crate::state::Aspect::Field(field.into())]
                .class,
            "FieldEdit"
        );
    }

    fn migration_resolve(n: Nid, field: &str, take: tx::Take) -> Stmt {
        Stmt::Resolve {
            key: format!("{n}.{field}"),
            take,
        }
    }

    fn assert_migration_replay(r: &Reply, original: &Reply, before: &Store, after: &Store) {
        assert_eq!(r.outcome, Outcome::Replayed, "{r:?}");
        assert_eq!(r.commit, original.commit);
        assert_eq!(r.rev_new, original.rev_new);
        assert_eq!(r.rev, repoint_tip(before));
        assert_eq!(r.data, original.data);
        assert_migration_untouched(before, after);
    }

    fn check_historical_resolve_contexts(fixture: &Store, subject: Nid, full: &str) {
        use crate::suite::{orch, t};

        let mut s = crate::suite::S {
            st: fixture.clone(),
        };
        migration_field_conflict(
            &mut s,
            subject,
            "revision",
            [
                t(&migration_commit_text([1; 32])),
                t(&migration_commit_text([2; 32])),
                t(&migration_commit_text([3; 32])),
            ],
        );
        let request = |value: &str| {
            migration_cmd(
                vec![edge_alias("ASSOC")],
                vec![migration_resolve(
                    subject,
                    "revision",
                    tx::Take::Value(t(value)),
                )],
            )
        };
        let explicit = repoint_ctx("original resolve");
        let landed = s.ok(request(full), explicit.clone());
        let lost = Ctx {
            lease: Some("L-999".into()),
            marker: Some("moirai: branch=main".into()),
            ..explicit.clone()
        };
        let caller = s.st.resolve_keyed(&lost, false, None).unwrap();
        assert_eq!(caller.branch, "main");
        assert_eq!(caller.pending.unwrap().code, "E407");
        let before = s.st.clone();
        let same = s.run(request(full), lost.clone());
        assert_migration_replay(&same, &landed, &before, &s.st);
        let different = s.run(request(&migration_commit_text([4; 32])), lost.clone());
        migration_refusal(&before, &s.st, &different, "E408", 9);
        let date = s.run(request(MIGRATION_DATE), lost);
        migration_refusal(&before, &s.st, &date, "E407", 5);

        s.ok(
            Cmd::Checkout {
                target: format!("s{}", landed.commit.unwrap()),
                branch_new: None,
            },
            orch(),
        );
        let detached = s.st.resolve_keyed(&explicit, false, None).unwrap();
        assert_eq!(detached.detached, landed.commit);
        let before = s.st.clone();
        let same = s.run(request(full), explicit.clone());
        migration_refusal(&before, &s.st, &same, "E408", 9);
        let date = s.run(request(MIGRATION_DATE), explicit);
        migration_refusal(&before, &s.st, &date, "E305", 6);
    }

    #[test]
    fn migrate_guards_keyed_time_in_original_projection() {
        use crate::schema::{FieldPatch, FieldType, Ty};
        use crate::suite::{S, orch, set, t};
        use crate::value::Value;

        let (fixture, nodes, seq, id) = migration_time_fixture();
        let full = migration_commit_text(id);
        let stored = |v: &str| {
            migration_cmd(
                vec![edge_alias("ASSOC")],
                vec![set(nodes[0].0, &[("revision", t(v))])],
            )
        };
        for ctx in [orch(), repoint_ctx("original typed projection")] {
            let mut s = S {
                st: fixture.st.clone(),
            };
            let landed = s.ok(stored(&full), ctx.clone());
            let replay = s.run(stored(&format!("s{seq}")), ctx);
            assert_eq!(replay.outcome, Outcome::Replayed, "{replay:?}");
            assert_eq!(replay.commit, landed.commit);
            assert_eq!(replay.rev_new, landed.rev_new);
            assert_eq!(replay.data, landed.data);
        }

        // A current text field would allow the spelling. The reached explicit entry was commit-ref.
        let mut s = S {
            st: fixture.st.clone(),
        };
        let ctx = repoint_ctx("original typed projection");
        let landed = s.ok(stored(&full), ctx.clone());
        s.ok(
            migration_cmd(
                vec![field_edit(
                    "revision",
                    FieldPatch {
                        ty: Some(FieldType::Scalar(Ty::Text)),
                        ..Default::default()
                    },
                )],
                vec![set(nodes[0].0, &[("revision", t(&full))])],
            ),
            orch(),
        );
        assert_eq!(
            repoint_state(&s.st).nodes[&nodes[0]].fields["revision"],
            Value::Text(full.clone())
        );
        let before = s.st.clone();
        let replay = s.run(stored(&full), ctx.clone());
        assert_eq!(replay.outcome, Outcome::Replayed, "{replay:?}");
        assert_eq!(replay.commit, landed.commit);
        let dated = s.run(stored(MIGRATION_DATE), ctx);

        // Default derivation sees the same ID as the first text value. Comparison sees the original text type.
        let mut default_store = S {
            st: fixture.st.clone(),
        };
        let request = |v: &str| {
            migration_cmd(
                vec![edge_alias("ASSOC")],
                vec![set(nodes[0].0, &[("memo", t(v))])],
            )
        };
        let text_original = default_store.ok(request(&full), orch());
        default_store.ok(
            migration_cmd(
                vec![field_edit(
                    "memo",
                    FieldPatch {
                        ty: Some(FieldType::Scalar(Ty::Commit)),
                        ..Default::default()
                    },
                )],
                vec![set(nodes[0].0, &[("memo", t(&full))])],
            ),
            orch(),
        );
        let default_before = default_store.st.clone();
        let alias = default_store.run(request(&format!("s{seq}")), orch());
        let full_replay = default_store.run(request(&full), orch());
        assert_migration_replay(
            &full_replay,
            &text_original,
            &default_before,
            &default_store.st,
        );

        // Non-commit Resolve bindings retain UID canonical equality after the conflict is cleared.
        let mut conflict = S {
            st: fixture.st.clone(),
        };
        migration_field_conflict(
            &mut conflict,
            nodes[0],
            "pointer",
            [
                t(&nodes[1].to_string()),
                t(&nodes[2].to_string()),
                t(&nodes[3].to_string()),
            ],
        );
        let resolve = |value| {
            migration_cmd(
                vec![edge_alias("ASSOC")],
                vec![migration_resolve(
                    nodes[0],
                    "pointer",
                    tx::Take::Value(value),
                )],
            )
        };
        let uid = format!("#u:{}", conflict.st.alloc.uid(nodes[4]).hex());
        for ctx in [orch(), repoint_ctx("node reference resolution")] {
            let mut s = S {
                st: conflict.st.clone(),
            };
            let original = s.ok(resolve(t(&nodes[4].to_string())), ctx.clone());
            assert_eq!(
                repoint_state(&s.st).nodes[&nodes[0]].fields["pointer"],
                Value::Ref(nodes[4])
            );
            let before = s.st.clone();
            let replay = s.run(resolve(t(&uid)), ctx);
            assert_migration_replay(&replay, &original, &before, &s.st);
        }

        let prefix_request = |value: &str| {
            let prefix = crate::suite::node("draft", "note", &[("title", t("Earlier create"))]);
            let later = Stmt::Set {
                target: Target::Var("draft".into()),
                fields: vec![
                    ("memo".into(), t(MIGRATION_DATE)),
                    ("revision".into(), t(value)),
                ],
                incr: vec![],
                body: None,
                guard: None,
            };
            migration_cmd(vec![edge_alias("ASSOC_PREFIX")], vec![prefix, later])
        };
        let mut prefix = S {
            st: fixture.st.clone(),
        };
        let key = repoint_ctx("typed create prefix");
        let created = Nid(prefix.st.next_id);
        let landed_prefix = prefix.ok(prefix_request(&full), key.clone());
        assert_eq!(
            landed_prefix.data,
            migration_result(&["schema:edge:association"], &[created])
        );
        let state = repoint_state(&prefix.st);
        assert_eq!(
            state.nodes[&created].fields["memo"],
            Value::Text(MIGRATION_DATE.into())
        );
        assert_eq!(state.nodes[&created].fields["revision"], Value::Commit(id));
        prefix.ok(
            migration_cmd(
                vec![field_edit(
                    "revision",
                    FieldPatch {
                        ty: Some(FieldType::Scalar(Ty::Text)),
                        ..Default::default()
                    },
                )],
                vec![set(created.0, &[("revision", t(&full))])],
            ),
            orch(),
        );
        let prefix_before = prefix.st.clone();
        let same = prefix.run(prefix_request(&full), key.clone());
        assert_migration_replay(&same, &landed_prefix, &prefix_before, &prefix.st);
        let date = prefix.run(prefix_request(MIGRATION_DATE), key);
        assert_migration_time_shape(
            &prefix_before,
            &prefix.st,
            &date,
            r#"stmts[2].fields["revision"]"#,
            MIGRATION_DATE,
        );

        check_historical_resolve_contexts(&fixture.st, nodes[0], &full);
        let expected = format!(
            r#"stmts[1].fields["revision"] expects a full commit ID for a keyed time selection; got {MIGRATION_DATE}"#
        );
        assert_eq!(
            (
                dated
                    .error
                    .as_ref()
                    .map(|e| (e.code.as_str(), e.detail.as_str())),
                alias.error.as_ref().map(|e| e.code.as_str())
            ),
            (Some(("bad_value", expected.as_str())), Some("E408")),
            "original typed date: {dated:?}; reached default original text comparison: {alias:?}",
        );
        assert_migration_time_shape(
            &before,
            &s.st,
            &dated,
            r#"stmts[1].fields["revision"]"#,
            MIGRATION_DATE,
        );
        let mismatch = migration_refusal(&default_before, &default_store.st, &alias, "E408", 9);
        assert_eq!(mismatch.get("key"), Some(&Kv::Null));
        assert_eq!(
            mismatch.get("original"),
            Some(&Kv::Obj(vec![
                ("rev".into(), Kv::Int(text_original.commit.unwrap() as i64)),
                ("commit".into(), Kv::Commit(text_original.commit.unwrap())),
                ("ref".into(), Kv::Str("main".into())),
            ]))
        );
    }

    #[test]
    fn migrate_preserves_time_selector_syntax_and_refusal_order() {
        use crate::schema::{Acyclic, Card, EdgePatch};
        use crate::state::{Aspect, Conflict, KState, KVal};
        use crate::suite::{S, orch, set, t};

        let (fixture, nodes, seq, id) = migration_time_fixture();
        let command = |value: P| {
            migration_cmd(
                vec![edge_alias("ASSOC")],
                vec![set(nodes[0].0, &[("revision", value)])],
            )
        };
        let mut s = S {
            st: fixture.st.clone(),
        };
        let unkeyed = Ctx {
            no_dedupe: true,
            ..orch()
        };
        for (value, code, exit) in [
            (P::Int(3), "E103", 2),
            (t("HEAD@2026-02-31"), "usage", 2),
            (t("HEAD@2026-01-02junk"), "usage", 2),
            (t("HEAD@2026-01-02~4294967296"), "usage", 2),
            (t(&format!("s{seq}@2026-01-02")), "E301", 3),
            (t("main~0@2026-01-02"), "E301", 3),
            (t("main@0@2026-01-02"), "E301", 3),
            (t("HEAD@999"), "E301", 3),
        ] {
            let ordinary = s.run(command(value.clone()), unkeyed.clone());
            let expected = migration_refusal(&fixture.st, &s.st, &ordinary, code, exit);
            let keyed = s.run(command(value), orch());
            let actual = migration_refusal(&fixture.st, &s.st, &keyed, code, exit);
            assert_eq!(actual, expected);
        }
        let full = migration_commit_text(id);
        for value in [full.as_str(), "HEAD@0"] {
            s.ok(
                command(t(value)),
                Ctx {
                    dry: true,
                    ..orch()
                },
            );
        }

        let reference_pin = |kind: &str, value: &str| Stmt::Link {
            src: Target::Id(nodes[3]),
            kind: kind.into(),
            dst: Target::Id(nodes[4]),
            pinned: Some(value.into()),
        };
        let pin_cmd = |kind: &str, value: &str| {
            migration_cmd(
                vec![edge_alias("ASSOC")],
                vec![
                    set(nodes[1].0, &[("title", t("Ordinary prefix"))]),
                    reference_pin(kind, value),
                ],
            )
        };
        for (value, ctx) in [
            (full.as_str(), orch()),
            (
                MIGRATION_DATE,
                Ctx {
                    no_dedupe: true,
                    ..orch()
                },
            ),
        ] {
            let mut s = S {
                st: fixture.st.clone(),
            };
            s.ok(pin_cmd("cites", value), ctx);
            assert_eq!(
                repoint_state(&s.st).nodes[&nodes[3]].out[&crate::state::EdgeKey {
                    kind: "cites".into(),
                    dst: nodes[4],
                    disc: None,
                }]
                    .pinned,
                Some(id)
            );
        }
        let invalid_pin = format!("{MIGRATION_DATE} ");
        for (kind, value, code) in [
            ("cites", invalid_pin.as_str(), "usage"),
            ("unknown", MIGRATION_DATE, "E104"),
            ("at", MIGRATION_DATE, "E115"),
            ("mentions", MIGRATION_DATE, "E115"),
            ("association", MIGRATION_DATE, "E115"),
        ] {
            let baseline = s.run(pin_cmd(kind, value), unkeyed.clone());
            let expected = migration_refusal(&fixture.st, &s.st, &baseline, code, 2);
            let keyed = s.run(pin_cmd(kind, value), orch());
            assert_eq!(
                migration_refusal(&fixture.st, &s.st, &keyed, code, 2),
                expected
            );
        }
        let mut hierarchy = S {
            st: fixture.st.clone(),
        };
        let tasks = hierarchy.ok(
            crate::suite::tx(vec![
                crate::suite::task("parent", "Temporal parent"),
                crate::suite::task("child", "Temporal child"),
            ]),
            orch(),
        );
        let parent = tasks.statements[0].targets[0];
        let child = tasks.statements[1].targets[0];
        let before = repoint_state(&hierarchy.st);
        assert_eq!(before.nodes[&child].parent, None);
        assert_eq!(before.nodes[&parent].parent, None);
        for pin in [None, Some(MIGRATION_DATE)] {
            let mut s = S {
                st: hierarchy.st.clone(),
            };
            let placed = s.run(
                migration_cmd(
                    vec![edge_alias("ASSOC")],
                    vec![Stmt::Link {
                        src: Target::Id(child),
                        kind: "parent".into(),
                        dst: Target::Id(parent),
                        pinned: pin.map(str::to_owned),
                    }],
                ),
                orch(),
            );
            assert_eq!(
                placed.outcome,
                Outcome::Ok,
                "parent placement with pin {pin:?}: {placed:?}"
            );
            let after = repoint_state(&s.st);
            assert_eq!(after.nodes[&child].parent, Some(parent));
            assert_eq!(after.nodes[&parent].parent, None);
        }

        let (mut edge_conflict, mut ids) =
            held_forest(2, forest_item(1, true, Card::Many), |st, ids| {
                let mut order = ids.to_vec();
                order.sort_by_key(|n| st.nodes[n].uid);
                let key = Key::Node(order[0], Aspect::Edge(forest_key(order[1])));
                st.apply(
                    &BTreeMap::from([(
                        key,
                        (
                            KState::ABSENT,
                            KState::Conflict(Box::new(Conflict {
                                class: "Edge".into(),
                                base: None,
                                ours: Some(KVal::Edge(Default::default())),
                                theirs: None,
                                prov: None,
                                images: [None, None, None],
                            })),
                        ),
                    )]),
                    &AllocTable::default(),
                );
            });
        let held = repoint_state(&edge_conflict.st);
        ids.sort_by_key(|n| held.nodes[n].uid);
        let src = ids[0];
        let dst = ids[1];
        let edge = forest_key(dst);
        let aspect = Aspect::Edge(edge.clone());
        let node = &held.nodes[&src];
        assert_eq!(node.conflicts[&aspect].class, "Edge");
        assert!(!node.out[&edge].flagged);
        let key = format!("edge:{src}:association:{dst}");
        let edge_resolution = |take| {
            migration_cmd(
                vec![edge_edit(EdgePatch {
                    acyclic: Some(Acyclic::None),
                    max_depth: Some(0),
                    ..Default::default()
                })],
                vec![Stmt::Resolve {
                    key: key.clone(),
                    take,
                }],
            )
        };
        let mut control = S {
            st: edge_conflict.st.clone(),
        };
        control.ok(edge_resolution(tx::Take::Ours), orch());
        let settled = repoint_state(&control.st);
        assert_eq!(settled.nodes[&src].out, node.out);
        assert!(!settled.nodes[&src].conflicts.contains_key(&aspect));

        let before = edge_conflict.st.clone();
        let excluded =
            edge_conflict.run(edge_resolution(tx::Take::Value(t(MIGRATION_DATE))), orch());
        let actual = migration_refusal(&before, &edge_conflict.st, &excluded, "usage", 2);
        assert_eq!(
            actual,
            &Refusal::usage(format!("{key} takes a side, not a value"))
        );
        assert_migration_untouched(&before, &edge_conflict.st);
        assert_eq!(edge_conflict.st.dag.refs, before.dag.refs);

        let mut pinned = S {
            st: fixture.st.clone(),
        };
        let date_pin = pinned.run(pin_cmd("cites", MIGRATION_DATE), orch());
        let typed_guard = s.run(
            migration_cmd(
                vec![edge_alias("ASSOC")],
                vec![
                    migration_failing_guard(nodes[0]),
                    set(nodes[1].0, &[("revision", t(MIGRATION_DATE))]),
                ],
            ),
            orch(),
        );
        let mut fields = Vec::new();
        for (field, wrong) in [
            ("memo", P::Int(3)),
            ("symbols", t("scalar")),
            ("symbols", P::List(vec![t("first"), P::Int(3)])),
        ] {
            for create in [false, true] {
                let stmt = |supplied: &[(&str, P)]| {
                    if create {
                        crate::suite::node("draft", "note", supplied)
                    } else {
                        set(nodes[0].0, supplied)
                    }
                };
                let ordinary = s.run(
                    migration_cmd(
                        vec![edge_alias("ASSOC")],
                        vec![stmt(&[(field, wrong.clone())])],
                    ),
                    unkeyed.clone(),
                );
                let expected = migration_refusal(&fixture.st, &s.st, &ordinary, "E103", 2);
                // Supply the later field first. Bytewise order puts the type failure ahead of its date.
                let later = s.run(
                    migration_cmd(
                        vec![edge_alias("ASSOC")],
                        vec![stmt(&[
                            ("z_revision", t(MIGRATION_DATE)),
                            (field, wrong.clone()),
                        ])],
                    ),
                    orch(),
                );
                assert_eq!(
                    migration_refusal(&fixture.st, &s.st, &later, "E103", 2),
                    expected
                );
                if field == "symbols" {
                    let earlier = s.run(
                        migration_cmd(
                            vec![edge_alias("ASSOC")],
                            vec![stmt(&[
                                (field, wrong.clone()),
                                ("revision", t(MIGRATION_DATE)),
                            ])],
                        ),
                        orch(),
                    );
                    fields.push(earlier);
                }
            }
        }
        let duplicate_items = s.run(
            migration_cmd(vec![edge_alias("ASSOC"), edge_alias("ASSOC_NEXT")], vec![]),
            orch(),
        );
        let duplicate = migration_refusal(&fixture.st, &s.st, &duplicate_items, "bad_value", 2);
        assert!(duplicate.detail.contains("more than once"));

        let mut conflict = S {
            st: fixture.st.clone(),
        };
        migration_field_conflict(
            &mut conflict,
            nodes[0],
            "revision",
            [
                t(&migration_commit_text([1; 32])),
                t(&migration_commit_text([2; 32])),
                t(&migration_commit_text([3; 32])),
            ],
        );
        let request = |take| {
            migration_cmd(
                vec![edge_alias("ASSOC")],
                vec![migration_resolve(nodes[0], "revision", take)],
            )
        };
        let mut resolved = S {
            st: conflict.st.clone(),
        };
        resolved.ok(request(tx::Take::Value(t(&full))), orch());
        let state = repoint_state(&resolved.st);
        assert_eq!(
            state.nodes[&nodes[0]].fields["revision"],
            crate::value::Value::Commit(id)
        );
        assert!(state.nodes[&nodes[0]].conflicts.is_empty());
        let mut resolved = S {
            st: conflict.st.clone(),
        };
        resolved.ok(request(tx::Take::Ours), orch());
        assert!(
            repoint_state(&resolved.st).nodes[&nodes[0]]
                .conflicts
                .is_empty()
        );

        let mut node_refs = S {
            st: fixture.st.clone(),
        };
        migration_field_conflict(
            &mut node_refs,
            nodes[0],
            "pointer",
            [
                t(&nodes[1].to_string()),
                t(&nodes[2].to_string()),
                t(&nodes[3].to_string()),
            ],
        );
        for (start, has_conflict) in [(&fixture.st, false), (&node_refs.st, true)] {
            let mut s = S { st: start.clone() };
            for (value, binder_code) in [
                (t(&format!("#u:{}", "ab".repeat(16))), "E111"),
                (P::Int(3), "E103"),
            ] {
                let cmd = migration_cmd(
                    vec![edge_alias("ASSOC")],
                    vec![migration_resolve(
                        nodes[0],
                        "pointer",
                        tx::Take::Value(value),
                    )],
                );
                let (code, exit) = if has_conflict {
                    (binder_code, 2)
                } else {
                    ("not_found", 3)
                };
                let expected = s.run(cmd.clone(), unkeyed.clone());
                let actual = s.run(cmd, orch());
                assert_eq!(
                    migration_refusal(start, &s.st, &actual, code, exit),
                    migration_refusal(start, &s.st, &expected, code, exit),
                );
            }
        }

        let mut linked_forest = S {
            st: conflict.st.clone(),
        };
        linked_forest.ok(
            migration_cmd(
                vec![forest_edit(2)],
                vec![
                    crate::suite::link(nodes[1].0, "association", nodes[2].0),
                    crate::suite::link(nodes[2].0, "association", nodes[3].0),
                ],
            ),
            orch(),
        );
        let mut forest_dates = Vec::new();
        for ctx in [orch(), repoint_ctx("forest temporal comparison")] {
            for depth in [0, 1] {
                let mut s = S {
                    st: linked_forest.st.clone(),
                };
                let paired = |v| {
                    migration_cmd(
                        vec![
                            forest_edit(depth),
                            field_edit(
                                "memo",
                                crate::schema::FieldPatch {
                                    index: Some("column"),
                                    ..Default::default()
                                },
                            ),
                        ],
                        vec![migration_resolve(nodes[0], "revision", tx::Take::Value(v))],
                    )
                };
                let comparable = s.run(paired(t(&full)), ctx.clone());
                if depth == 0 {
                    assert_forest_shape(&linked_forest.st, &s, &comparable);
                } else {
                    let error = migration_refusal(&linked_forest.st, &s.st, &comparable, "E405", 6);
                    assert_eq!(error.get("statement"), Some(&Kv::Int(1)));
                    assert_eq!(error.get("written"), Some(&Kv::Bool(false)));
                    assert_eq!(
                        error.detail,
                        "statement 1: schema conformance (I11) would be violated"
                    );
                    assert_eq!(
                        error.lines(),
                        [nodes[1].to_string(), "nothing was written".into()]
                    );
                }
                let date = s.run(paired(t("HEAD@2026-01-02")), ctx.clone());
                forest_dates.push((s.st, date));
            }
        }

        let mut dates = Vec::new();
        let mut absent_numeric = Vec::new();
        for (start, cleared) in [(&fixture.st, false), (&conflict.st, true)] {
            let request = |v: &str| {
                let mut stmts = Vec::new();
                if cleared {
                    stmts.push(migration_resolve(nodes[0], "revision", tx::Take::Ours));
                }
                stmts.push(migration_resolve(
                    nodes[0],
                    "revision",
                    tx::Take::Value(t(v)),
                ));
                migration_cmd(vec![edge_alias("ASSOC")], stmts)
            };
            for (ctx, keyed) in migration_key_contexts() {
                let mut s = S { st: start.clone() };
                let expected = Refusal::not_found("conflict key", format!("{}.revision", nodes[0]));
                for value in [full.as_str(), "HEAD@{0}"] {
                    let r = s.run(request(value), ctx.clone());
                    let actual = migration_refusal(start, &s.st, &r, "not_found", 3);
                    assert_eq!(actual, &expected);
                }
                let r = s.run(request(MIGRATION_DATE), ctx.clone());
                if !keyed {
                    assert_eq!(
                        migration_refusal(start, &s.st, &r, "not_found", 3),
                        &expected
                    );
                } else {
                    dates.push((
                        start,
                        s.st.clone(),
                        r,
                        if cleared {
                            "stmts[2].value"
                        } else {
                            "stmts[1].value"
                        },
                    ));
                    let unavailable = s.run(request("HEAD@999"), ctx);
                    absent_numeric.push((start, s.st, unavailable));
                }
            }
        }
        let date_codes: Vec<_> = dates
            .iter()
            .map(|(_, _, r, coord)| (*coord, r.error.as_ref().map(|e| e.code.as_str())))
            .collect();
        let numeric_codes: Vec<_> = absent_numeric
            .iter()
            .map(|(_, _, r)| r.error.as_ref().map(|e| e.code.as_str()))
            .collect();
        assert!(
            date_codes
                .iter()
                .all(|(_, code)| *code == Some("bad_value"))
                && numeric_codes.iter().all(|code| *code == Some("E301")),
            "expected projected date shape and unavailable numeric selector: {date_codes:?}, {numeric_codes:?}"
        );
        for (before, after, r, coordinate) in dates {
            assert_migration_time_shape(before, &after, &r, coordinate, MIGRATION_DATE);
        }
        for (before, after, r) in absent_numeric {
            migration_refusal(before, &after, &r, "E301", 3);
        }
        for (after, r) in forest_dates {
            assert_migration_time_shape(
                &linked_forest.st,
                &after,
                &r,
                "stmts[1].value",
                "HEAD@2026-01-02",
            );
        }
        assert_migration_time_shape(
            &fixture.st,
            &pinned.st,
            &date_pin,
            "stmts[2].pinned",
            MIGRATION_DATE,
        );
        assert_migration_time_shape(
            &fixture.st,
            &s.st,
            &typed_guard,
            r#"stmts[2].fields["revision"]"#,
            MIGRATION_DATE,
        );
        for r in fields {
            assert_migration_time_shape(
                &fixture.st,
                &s.st,
                &r,
                r#"stmts[1].fields["revision"]"#,
                MIGRATION_DATE,
            );
        }
    }

    #[test]
    fn migrate_runs_typed_query_statements_in_order() {
        use crate::suite::{S, orch, set, t};

        let mut s = S::base();
        migration_schema(&mut s, vec![migration_edge()]);
        let n = migration_notes(&mut s, 1)[0];
        let query = |name| {
            MigrationStmt::DefineQuery(format!(
                "DEFINE QUERY {name}() SHAPE table AS {{ MATCH (a:note)-[:ASSOC]->(b:note) RETURN b.title AS title }}"
            ))
        };
        let landed = s.ok(
            Cmd::Migrate {
                items: vec![edge_alias("ASSOC")],
                stmts: vec![
                    query("temporary"),
                    MigrationStmt::DropQuery("temporary".into()),
                    Stmt::Call {
                        proc: "tx.reclaim".into(),
                        args: vec![],
                    }
                    .into(),
                    query("retained"),
                ],
                message: String::new(),
            },
            orch(),
        );
        let state = s.st.dag.state_from_scratch(landed.commit, &s.st.alloc);
        assert!(state.schema.query("temporary").is_none());
        assert!(state.schema.query("retained").is_some());
        assert!(
            landed
                .diff
                .contains_key(&Key::Schema(ItemKey::Query("retained".into())))
        );
        assert_eq!(
            landed.data,
            migration_result(&["schema:edge:association"], &[])
        );

        let before = s.st.clone();
        let failure = s.run(
            Cmd::Migrate {
                items: vec![edge_alias("ASSOC_NEXT")],
                stmts: vec![
                    MigrationStmt::DropQuery("retained".into()),
                    set(n.0, &[("missing", t("failure"))]).into(),
                ],
                message: String::new(),
            },
            orch(),
        );
        migration_refusal(&before, &s.st, &failure, "E101", 2);
        // A query left behind by a later edit must still bind under V10.
        let invalid = s.run(
            migration_cmd(vec![edge_alias("ASSOC_NEXT")], vec![]),
            orch(),
        );
        let e = migration_refusal(&before, &s.st, &invalid, "E405", 6);
        assert!(e.detail.contains("QueryInvalid"), "{e:?}");
    }

    #[test]
    fn migrate_refuses_repeated_item_keys_on_fresh_execution() {
        use crate::schema::{EdgePatch, FieldPatch, Patch, Ty};
        use crate::suite::{S, node, t};

        let mut s = S::base();
        migration_schema(
            &mut s,
            vec![migration_edge(), migration_field("association", Ty::Text)],
        );
        let before = s.st.clone();
        let ctx = repoint_ctx("repeated declarations");
        let insert = node("new", "note", &[("title", t("Atomic insertion"))]);
        for second in [
            edge_edit(EdgePatch {
                reading: Some("{a} accompanies {b}".into()),
                ..Default::default()
            }),
            edge_alias("ASSOC_AGAIN"),
            ItemEdit::Edge("association".into(), Patch::Retire),
        ] {
            let refused = s.run(
                migration_cmd(vec![edge_alias("ASSOC"), second], vec![insert.clone()]),
                ctx.clone(),
            );
            let e = migration_refusal(&before, &s.st, &refused, "bad_value", 2);
            assert_eq!(e.get("case"), Some(&Kv::Str("shape".into())));
            assert!(e.detail.contains("more than once"), "{e:?}");
        }
        let cmd = migration_cmd(
            vec![
                edge_alias("ASSOC"),
                field_edit(
                    "association",
                    FieldPatch {
                        index: Some("column"),
                        ..Default::default()
                    },
                ),
            ],
            vec![insert],
        );
        let landed = s.ok(cmd.clone(), ctx.clone());
        assert_eq!(
            landed.data,
            migration_result(
                &["schema:edge:association", "schema:field:note.association"],
                &[Nid(before.next_id)]
            )
        );
        let replay = s.run(cmd, ctx);
        assert_eq!(replay.outcome, Outcome::Replayed);
        assert_eq!(replay.data, landed.data);
        assert_eq!(replay.commit, landed.commit);
    }

    #[test]
    fn migrate_refuses_unknown_project_declaration_on_fresh_execution() {
        use crate::schema::{EdgePatch, Patch};
        use crate::suite::{S, node, orch, t};

        let mut s = S::base();
        migration_schema(&mut s, vec![migration_edge()]);
        let before = s.st.clone();
        let ctx = Ctx {
            no_dedupe: true,
            ..orch()
        };
        let insert = node("new", "note", &[("title", t("Atomic insertion"))]);
        let known = edge_alias("ASSOC");
        let missing = ItemEdit::Edge(
            "missing_association".into(),
            Patch::Edit(EdgePatch {
                lq_name: Some("MISSING_ASSOC".into()),
                ..Default::default()
            }),
        );
        let refused = s.run(
            migration_cmd(vec![known.clone(), missing], vec![insert.clone()]),
            ctx.clone(),
        );
        assert_eq!(refused.outcome, Outcome::Refused, "{refused:?}");
        assert_eq!(refused.exit, 3);
        let error = refused.error.as_ref().unwrap();
        assert_eq!(error.code, "not_found");
        assert_eq!(error.get("what"), Some(&Kv::Str("schema item".into())));
        assert_eq!(
            error.get("value"),
            Some(&Kv::Str("schema:edge:missing_association".into()))
        );
        assert_eq!(refused.commit, None);
        assert_eq!(refused.rev_new, None);
        assert_migration_untouched(&before, &s.st);

        let admitted = s.run(migration_cmd(vec![known], vec![insert]), ctx);
        assert_eq!(admitted.outcome, Outcome::Ok, "{admitted:?}");
        assert_eq!(
            admitted.data,
            migration_result(&["schema:edge:association"], &[Nid(before.next_id)])
        );
    }

    fn assert_migration_untouched(before: &Store, after: &Store) {
        assert_eq!(repoint_tip(before), repoint_tip(after));
        assert_eq!(repoint_state(before), repoint_state(after));
        assert_eq!(before.dag.commits, after.dag.commits);
        assert_eq!(before.commit_seq, after.commit_seq);
        assert_eq!(before.alloc.rows, after.alloc.rows);
        assert_eq!(before.next_id, after.next_id);
        assert_eq!(before.next_anchor, after.next_anchor);
        assert_eq!(before.fence, after.fence);
        assert_eq!(before.leases, after.leases);
        assert_eq!(before.idem.entries, after.idem.entries);
        assert_eq!(before.runtime(), after.runtime());
        assert_eq!(before.feed.rows, after.feed.rows);
    }

    fn assert_cold_migration(s: &mut crate::suite::S, rev: u64, warm: Rc<State>) -> Rc<State> {
        use crate::suite::{node, orch, set, t, tx};

        let ticker = s
            .ok(
                tx(vec![node("ticker", "note", &[("title", t("Ticker"))])]),
                orch(),
            )
            .statements[0]
            .targets[0];
        for i in 0..crate::dag::RECENT {
            s.ok(
                tx(vec![set(ticker.0, &[("title", t(&format!("Tick {i}")))])]),
                orch(),
            );
        }
        let cold = s.st.dag.state_at(Some(rev), &s.st.alloc);
        assert!(
            !Rc::ptr_eq(&warm, &cold),
            "historical lookup must miss the cache"
        );
        assert_eq!(*warm, *cold, "cache-miss migration fold");
        assert_eq!(
            *warm,
            s.st.dag.state_from_scratch(Some(rev), &s.st.alloc),
            "cache-free migration fold"
        );
        cold
    }

    fn status_pair(status: &str) -> KState {
        KState::Plain(Some(KVal::Status {
            status: status.into(),
            resolution: "none".into(),
        }))
    }

    #[test]
    fn migrate_refolds_explicit_initial_status_transition() {
        use crate::schema::{EnumItem, EnumPatch, KindItem, Patch, UidDerivation};
        use crate::state::Aspect;
        use crate::suite::{S, node, orch, set, t, tx};

        let mut s = S::base();
        let kind = Item::Kind(KindItem {
            name: "entry".into(),
            id: 64,
            uid: UidDerivation::Random,
            root_variant: false,
            existence_policy: "resurrect",
            title_derived: false,
            immutable_fields: false,
            has_done: false,
            done_derived: false,
            retired: false,
        });
        let status = |name: &str, rank| {
            Item::Enum(EnumItem {
                kind: Some("entry".into()),
                field: "status".into(),
                name: name.into(),
                rank,
                side: false,
                done: false,
                covers: vec![],
                retired: false,
            })
        };
        migration_schema(
            &mut s,
            vec![
                kind,
                status("new", 0),
                status("ready", 1),
                status("other", 2),
            ],
        );
        let ids = s
            .ok(
                tx(["acquires", "physical", "loses", "stable"]
                    .into_iter()
                    .map(|name| node(name, "entry", &[("title", t(name))]))
                    .collect()),
                orch(),
            )
            .statements
            .into_iter()
            .map(|r| r.targets[0])
            .collect::<Vec<_>>();
        let [acquires, physical, loses, stable] = ids[..] else {
            unreachable!()
        };
        let status_key = |n| Key::Node(n, Aspect::Status);
        let ordinary = s.ok(tx(vec![set(loses.0, &[("status", t("ready"))])]), orch());
        assert_eq!(
            ordinary.diff[&status_key(loses)],
            (KState::ABSENT, status_pair("ready"))
        );
        s.ok(tx(vec![set(stable.0, &[("status", t("other"))])]), orch());

        let edit = |name: &str, rank| {
            ItemEdit::Enum(
                "entry".into(),
                "status".into(),
                name.into(),
                Patch::Edit(EnumPatch {
                    rank: Some(rank),
                    ..Default::default()
                }),
            )
        };
        let cmd = migration_cmd(
            vec![edit("new", 1), edit("ready", 0)],
            vec![set(physical.0, &[("status", t("ready"))])],
        );
        let ctx = repoint_ctx("initial status");
        let before = s.st.clone();
        let result = migration_result(
            &[
                "schema:enum:entry.status.new",
                "schema:enum:entry.status.ready",
            ],
            &[acquires, loses],
        );
        let held = BTreeMap::from([(
            status_key(physical),
            (status_pair("new"), status_pair("ready")),
        )]);
        let status_rows = |reply: &Reply| {
            reply
                .diff
                .iter()
                .filter(|(k, _)| matches!(k, Key::Node(_, Aspect::Status)))
                .map(|(k, row)| (k.clone(), row.clone()))
                .collect::<BTreeMap<_, _>>()
        };

        let dry = s.run(
            cmd.clone(),
            Ctx {
                dry: true,
                ..ctx.clone()
            },
        );
        assert_eq!(dry.outcome, Outcome::Dry, "{dry:?}");
        assert_migration_untouched(&before, &s.st);
        assert_eq!(dry.data, result);
        assert_eq!(
            status_rows(&dry),
            held,
            "full physical initial-to-initial row"
        );

        let fresh = s.ok(cmd.clone(), ctx.clone());
        assert_eq!(fresh.data, result);
        assert_eq!(status_rows(&fresh), held);
        let rev = fresh.commit.unwrap();
        let id = s.st.dag.commits[&rev].id;
        assert_eq!(s.st.dag.commits[&rev].changeset, fresh.diff);
        let parent = repoint_state(&before);
        let warm = repoint_state(&s.st);
        assert_eq!(parent.kstate(&status_key(physical)), KState::ABSENT);
        assert_eq!(warm.kstate(&status_key(physical)), KState::ABSENT);
        assert_eq!(parent.kstate(&status_key(acquires)), KState::ABSENT);
        assert_eq!(warm.kstate(&status_key(acquires)), status_pair("new"));
        assert_eq!(parent.kstate(&status_key(loses)), status_pair("ready"));
        assert_eq!(warm.kstate(&status_key(loses)), KState::ABSENT);
        for (n, status) in [
            (acquires, "new"),
            (physical, "ready"),
            (loses, "ready"),
            (stable, "other"),
        ] {
            assert_eq!(warm.nodes[&n].status, status);
            assert_eq!(warm.nodes[&n].resolution, "none");
        }
        let mut legacy = (*parent).clone();
        let mut legacy_rows = fresh.diff.clone();
        legacy_rows.insert(status_key(physical), (status_pair("new"), KState::ABSENT));
        legacy.apply(&legacy_rows, &s.st.alloc);
        assert_eq!(
            legacy, *warm,
            "a legacy absent-after status uses the newly applied initial"
        );

        assert_cold_migration(&mut s, rev, warm);
        s.st.dag.verify_ids(&s.st.alloc).unwrap();
        let after = s.st.clone();
        let replay = s.run(cmd, ctx);
        assert_eq!(replay.outcome, Outcome::Replayed, "{replay:?}");
        assert_eq!(replay.rev, repoint_tip(&s.st));
        assert_eq!(replay.commit, Some(rev));
        assert_eq!(replay.rev_new, Some(rev));
        assert_eq!(s.st.dag.commits[&replay.rev_new.unwrap()].id, id);
        assert_eq!(replay.data, result);
        assert_migration_untouched(&after, &s.st);
    }

    fn migration_incr(n: Nid, field: &str, delta: i64) -> Stmt {
        Stmt::Set {
            target: Target::Id(n),
            fields: vec![],
            incr: vec![(field.into(), delta)],
            body: None,
            guard: None,
        }
    }

    fn field_state(value: Option<crate::value::Value>) -> KState {
        KState::Plain(value.map(KVal::Value))
    }

    fn migration_field_rows(
        reply: &Reply,
        n: Nid,
        name: &str,
        field: Option<(Option<crate::value::Value>, Option<crate::value::Value>)>,
        counter: Option<(Option<i64>, Option<i64>)>,
    ) {
        use crate::{state::Aspect, value::Value};

        let field = field.map(|(before, after)| (field_state(before), field_state(after)));
        let counter = counter.map(|(before, after)| {
            (
                field_state(before.map(Value::Counter)),
                field_state(after.map(Value::Counter)),
            )
        });
        assert_eq!(
            reply.diff.get(&Key::Node(n, Aspect::Field(name.into()))),
            field.as_ref(),
            "{n}.{name} field row"
        );
        assert_eq!(
            reply.diff.get(&Key::Node(n, Aspect::Counter(name.into()))),
            counter.as_ref(),
            "{n}.{name} counter row"
        );
    }

    #[test]
    fn migrate_refolds_counter_as_scalar_with_typed_rows() {
        use crate::schema::{FieldPatch, FieldType, Ty};
        use crate::suite::{S, node, orch, set, t, tx};
        use crate::value::Value;

        let mut s = S::base();
        migration_schema(
            &mut s,
            vec![
                migration_field("score", Ty::Counter),
                migration_field("flagged", Ty::Counter),
            ],
        );
        let ids = migration_notes(&mut s, 5);
        let task = s
            .ok(
                tx(vec![node("task", "task", &[("title", t("Task"))])]),
                orch(),
            )
            .statements[0]
            .targets[0];
        s.ok(
            tx(vec![
                migration_incr(ids[0], "score", 7),
                migration_incr(ids[1], "score", 9),
                migration_incr(ids[4], "flagged", 5),
                migration_incr(task, "reopen_count", 1),
            ]),
            orch(),
        );
        let ordinary = s.ok(
            tx(vec![
                migration_incr(task, "reopen_count", 1),
                set(ids[0].0, &[("title", t("Ordinary"))]),
            ]),
            orch(),
        );
        migration_field_rows(
            &ordinary,
            task,
            "reopen_count",
            None,
            Some((Some(1), Some(2))),
        );
        migration_field_rows(
            &ordinary,
            ids[0],
            "title",
            Some((
                Some(Value::Text("Note 0".into())),
                Some(Value::Text("Ordinary".into())),
            )),
            None,
        );
        let cmd = migration_cmd(
            vec![
                field_edit(
                    "score",
                    FieldPatch {
                        ty: Some(FieldType::Scalar(Ty::Int)),
                        optional: Some(false),
                        default: Some(Some(Value::Int(0))),
                        ..Default::default()
                    },
                ),
                field_edit(
                    "flagged",
                    FieldPatch {
                        ty: Some(FieldType::Scalar(Ty::Bool)),
                        ..Default::default()
                    },
                ),
            ],
            vec![
                set(ids[0].0, &[("score", P::Int(7))]),
                set(ids[1].0, &[("score", P::Int(0))]),
                set(ids[2].0, &[("score", P::Int(11))]),
                set(ids[4].0, &[("flagged", P::Bool(true))]),
            ],
        );
        let landed = s.ok(cmd, orch());
        migration_field_rows(
            &landed,
            ids[0],
            "score",
            Some((None, Some(Value::Int(7)))),
            Some((Some(7), None)),
        );
        migration_field_rows(
            &landed,
            ids[4],
            "flagged",
            Some((None, Some(Value::Bool(true)))),
            Some((Some(5), None)),
        );
        migration_field_rows(&landed, ids[1], "score", None, Some((Some(9), None)));
        migration_field_rows(
            &landed,
            ids[2],
            "score",
            Some((None, Some(Value::Int(11)))),
            None,
        );
        migration_field_rows(&landed, ids[3], "score", None, None);
        let warm = repoint_state(&s.st);
        let folded = assert_cold_migration(&mut s, landed.commit.unwrap(), warm);
        for (n, field, value) in [
            (ids[0], "score", Some(Value::Int(7))),
            (ids[1], "score", None),
            (ids[2], "score", Some(Value::Int(11))),
            (ids[3], "score", None),
            (ids[4], "flagged", Some(Value::Bool(true))),
            (task, "reopen_count", Some(Value::Counter(2))),
        ] {
            assert_eq!(folded.nodes[&n].fields.get(field), value.as_ref());
        }
    }

    #[test]
    fn migrate_refolds_scalar_as_counter_with_typed_rows() {
        use crate::schema::{FieldPatch, FieldType, Ty};
        use crate::suite::{S, orch, set, t, tx};
        use crate::value::Value;

        let mut s = S::base();
        let mut item = migration_field("score", Ty::Int);
        let Item::Field(f) = &mut item else {
            unreachable!()
        };
        f.optional = false;
        f.default = Some(Value::Int(2));
        migration_schema(&mut s, vec![item]);
        let ids = migration_notes(&mut s, 4);
        s.ok(
            tx(vec![
                set(ids[0].0, &[("score", P::Int(7))]),
                set(ids[2].0, &[("score", P::Int(9))]),
            ]),
            orch(),
        );
        let landed = s.ok(
            migration_cmd(
                vec![field_edit(
                    "score",
                    FieldPatch {
                        ty: Some(FieldType::Scalar(Ty::Counter)),
                        class: Some("counter"),
                        default: Some(Some(Value::Counter(0))),
                        ..Default::default()
                    },
                )],
                vec![
                    migration_incr(ids[0], "score", 7),
                    migration_incr(ids[1], "score", 11),
                    migration_incr(ids[2], "score", 0),
                    set(ids[0].0, &[("title", t("Ordinary field"))]),
                ],
            ),
            orch(),
        );
        migration_field_rows(
            &landed,
            ids[0],
            "score",
            Some((Some(Value::Int(7)), None)),
            Some((None, Some(7))),
        );
        migration_field_rows(&landed, ids[1], "score", None, Some((None, Some(11))));
        migration_field_rows(
            &landed,
            ids[2],
            "score",
            Some((Some(Value::Int(9)), None)),
            None,
        );
        migration_field_rows(&landed, ids[3], "score", None, None);
        migration_field_rows(
            &landed,
            ids[0],
            "title",
            Some((
                Some(Value::Text("Note 0".into())),
                Some(Value::Text("Ordinary field".into())),
            )),
            None,
        );
        let warm = repoint_state(&s.st);
        let folded = assert_cold_migration(&mut s, landed.commit.unwrap(), warm);
        for (n, expected) in [
            (ids[0], Some(Value::Counter(7))),
            (ids[1], Some(Value::Counter(11))),
            (ids[2], None),
            (ids[3], None),
        ] {
            assert_eq!(folded.nodes[&n].fields.get("score"), expected.as_ref());
        }
    }

    #[test]
    fn migrate_refuses_unrepresentable_counter_retype_delta() {
        use crate::schema::{FieldPatch, FieldType, Patch, Ty};
        use crate::state::Aspect;
        use crate::suite::{S, node, orch, set, t, tx};
        use crate::value::Value;

        let mut refusals = Vec::new();
        let mut successes = Vec::new();
        for route in ["retype", "retirement", "accumulation"] {
            for total in [i64::MIN + 1, i64::MIN] {
                let mut s = S::base();
                migration_schema(
                    &mut s,
                    vec![migration_field("score", Ty::Counter), migration_edge()],
                );
                let n = migration_notes(&mut s, 1)[0];
                s.ok(tx(vec![migration_incr(n, "score", total)]), orch());
                let (edit, mut stmts) = match route {
                    "retype" => (
                        field_edit(
                            "score",
                            FieldPatch {
                                ty: Some(FieldType::Scalar(Ty::Int)),
                                ..Default::default()
                            },
                        ),
                        vec![set(n.0, &[("score", P::Int(7))])],
                    ),
                    "retirement" => (
                        ItemEdit::Field("note".into(), "score".into(), Patch::Retire),
                        vec![set(n.0, &[("score", P::Null)])],
                    ),
                    _ => (
                        edge_alias("ASSOC"),
                        vec![
                            migration_incr(n, "score", i64::MAX),
                            migration_incr(n, "score", 1),
                        ],
                    ),
                };
                if route == "accumulation" && total == i64::MIN + 1 {
                    stmts.pop();
                }
                stmts.push(node("draft", "note", &[("title", t("Allocation witness"))]));
                let cmd = migration_cmd(vec![edit], stmts);
                let before = s.st.clone();
                let reply = s.run(cmd, repoint_ctx(route));
                if total == i64::MIN {
                    if reply.outcome == Outcome::Refused {
                        let e = migration_refusal(&before, &s.st, &reply, "bad_value", 2);
                        assert_eq!(e.get("case"), Some(&Kv::Str("shape".into())));
                        assert!(
                            e.detail.contains("score") && e.detail.contains("overflow"),
                            "{e:?}"
                        );
                        assert_migration_untouched(&before, &s.st);
                    }
                    refusals.push((route, reply.outcome));
                } else {
                    successes.push((route, n, s, before, reply));
                }
            }
        }
        assert_eq!(
            refusals,
            [
                ("retype", Outcome::Refused),
                ("retirement", Outcome::Refused),
                ("accumulation", Outcome::Refused)
            ]
        );

        for (route, n, s, before, reply) in successes {
            assert_eq!(reply.outcome, Outcome::Ok, "{route}: {reply:?}");
            let field = (route == "retype").then_some(Value::Int(7));
            let expected_row = field.clone().map(|v| (None, Some(v)));
            migration_field_rows(
                &reply,
                n,
                "score",
                expected_row,
                Some((Some(i64::MIN + 1), None)),
            );
            let folded = s.st.dag.state_from_scratch(reply.commit, &s.st.alloc);
            assert_eq!(*repoint_state(&s.st), folded);
            assert_eq!(folded.nodes[&n].fields.get("score"), field.as_ref());
            let draft = Nid(before.next_id);
            assert!(
                reply
                    .diff
                    .contains_key(&Key::Node(draft, Aspect::Existence))
            );
        }

        // A newly created node carries its counter in the existence image.
        let mut s = S::base();
        migration_schema(
            &mut s,
            vec![migration_field("score", Ty::Counter), migration_edge()],
        );
        let n = Nid(s.st.next_id);
        let landed = s.ok(
            migration_cmd(
                vec![edge_alias("ASSOC")],
                vec![
                    node(
                        "created",
                        "note",
                        &[("title", t("Created with a minimum counter"))],
                    ),
                    migration_incr(n, "score", i64::MIN),
                ],
            ),
            orch(),
        );
        assert!(landed.diff.contains_key(&Key::Node(n, Aspect::Existence)));
        assert_eq!(
            s.st.dag
                .state_from_scratch(landed.commit, &s.st.alloc)
                .nodes[&n]
                .fields
                .get("score"),
            Some(&Value::Counter(i64::MIN))
        );

        let removed = s.ok(
            migration_cmd(vec![edge_alias("ASSOC_NEXT")], vec![migration_delete(n)]),
            orch(),
        );
        assert!(matches!(
            removed.diff[&Key::Node(n, Aspect::Existence)].1,
            KState::Plain(Some(KVal::Deleted { .. }))
        ));
        migration_field_rows(&removed, n, "score", None, Some((Some(i64::MIN), None)));
        assert_eq!(
            *repoint_state(&s.st),
            s.st.dag.state_from_scratch(removed.commit, &s.st.alloc)
        );
    }

    fn migration_failing_guard(n: Nid) -> Stmt {
        Stmt::Set {
            target: Target::Id(n),
            fields: vec![("title".into(), P::Text("Guarded change".into()))],
            incr: vec![],
            body: None,
            guard: Some(crate::tx::Guard {
                if_rev: Some(0),
                ..Default::default()
            }),
        }
    }

    #[test]
    fn migrate_refuses_zero_commit_reference_default() {
        use crate::schema::{FieldPatch, Patch, Ty};
        use crate::suite::{S, node, orch, t};
        use crate::value::Value;

        let mut s = S::base();
        let mut field = migration_field("revision", Ty::Commit);
        let Item::Field(f) = &mut field else {
            unreachable!()
        };
        f.optional = false;
        f.default = Some(Value::Commit([2; 32]));
        migration_schema(&mut s, vec![field.clone(), migration_edge()]);
        let n = migration_notes(&mut s, 1)[0];
        let before = s.st.clone();
        let ctx = repoint_ctx("default key");
        let edit = |id| {
            field_edit(
                "revision",
                FieldPatch {
                    default: Some(Some(Value::Commit(id))),
                    ..Default::default()
                },
            )
        };
        let side_effect = || node("draft", "note", &[("title", t("Candidate allocation"))]);
        let assert_default = |reply, before: &Store, after: &Store| {
            let e = migration_refusal(before, after, reply, "E103", 2);
            assert_eq!(
                e.detail,
                "the default of note.revision does not conform to its declaration"
            );
            assert_eq!(e.get("statement"), None);
            assert_migration_untouched(before, after);
        };
        let invalid = migration_cmd(
            vec![edge_alias("ASSOC"), edit([0; 32])],
            vec![side_effect()],
        );
        let admission = s.run(invalid, ctx.clone());
        assert_default(&admission, &before, &s.st);

        let guarded = vec![side_effect(), migration_failing_guard(n)];
        let r = s.run(
            migration_cmd(vec![edge_alias("ASSOC"), edit([0; 32])], guarded.clone()),
            ctx.clone(),
        );
        assert_default(&r, &before, &s.st);
        let id = [1; 32];
        assert!(!s.st.dag.commits.values().any(|c| c.id == id));
        let r = s.run(
            migration_cmd(vec![edge_alias("ASSOC"), edit(id)], guarded),
            ctx.clone(),
        );
        let e = migration_refusal(&before, &s.st, &r, "E401", 4);
        assert_eq!(e.get("statement"), Some(&Kv::Int(2)));
        assert_migration_untouched(&before, &s.st);
        s.ok(
            migration_cmd(vec![edge_alias("ASSOC"), edit(id)], vec![side_effect()]),
            ctx,
        );
        assert_eq!(
            repoint_state(&s.st).schema.default_of("note", "revision"),
            Some(Value::Commit(id))
        );

        let legacy = |retired| {
            let mut s = S::base();
            let mut field = field.clone();
            let Item::Field(f) = &mut field else {
                unreachable!()
            };
            f.default = Some(Value::Commit([0; 32]));
            f.retired = retired;
            migration_schema(&mut s, vec![field, migration_edge()]);
            s
        };
        let mut s = legacy(false);
        let before = s.st.clone();
        let inherited = s.run(
            migration_cmd(vec![edge_alias("ASSOC")], vec![side_effect()]),
            orch(),
        );
        assert_default(&inherited, &before, &s.st);
        s.ok(
            migration_cmd(vec![edge_alias("ASSOC"), edit(id)], vec![side_effect()]),
            orch(),
        );
        assert_eq!(
            repoint_state(&s.st).schema.default_of("note", "revision"),
            Some(Value::Commit(id))
        );

        for already_retired in [false, true] {
            let mut s = legacy(already_retired);
            let k = ItemKey::Field("note".into(), "revision".into());
            let mut wanted = repoint_state(&s.st).schema.items[&k].clone();
            let Item::Field(f) = &mut wanted else {
                unreachable!()
            };
            f.retired = true;
            let mut edits = vec![edge_alias("ASSOC")];
            if !already_retired {
                edits.push(ItemEdit::Field(
                    "note".into(),
                    "revision".into(),
                    Patch::Retire,
                ));
            }
            s.ok(migration_cmd(edits, vec![]), orch());
            assert_eq!(repoint_state(&s.st).schema.items[&k], wanted);
        }
    }

    #[test]
    fn migrate_completes_and_settles_links_atomically() {
        use crate::links::{EnvGitCommit, EnvHead, file_node, git_hex};
        use crate::r4::{cascade::EpochKind, tree::TreeOp};
        use crate::state::Aspect;
        use crate::suite::{S, node, orch, t, tx};
        use crate::value::Algo;

        const TREE: &str = "C:/work/migration";
        const OLD: &str = "docs/api.md";
        const NEW: &str = "docs/moved.md";
        const HEAD: &str = "sha1:3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c3c";
        const NEXT: &str = "sha1:7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a7a";
        const BLOB: &str = "sha1:4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d4d";
        let tree = |ops| Cmd::EnvTree {
            tree: TREE.into(),
            volume: Some("C".into()),
            caps: None,
            ops,
        };
        let observe = |commit: &str, path: &str, parents| Cmd::EnvGit {
            repo: "moirai".into(),
            algo: Some(Algo::Sha1),
            commits: vec![EnvGitCommit {
                id: commit.into(),
                parents,
                committer_time: 1_789_999_000,
                author_time: 1_789_999_000,
                tree: vec![(path.into(), BLOB.into())],
            }],
            refs: vec![("refs/heads/main".into(), Some(commit.into()))],
            heads: vec![(TREE.into(), EnvHead::Ref("refs/heads/main".into()))],
        };
        let mut s = S::base();
        migration_schema(&mut s, vec![migration_edge()]);
        let task = s
            .ok(
                tx(vec![node("task", "task", &[("title", t("Ship API"))])]),
                orch(),
            )
            .statements[0]
            .targets[0];
        let r = s.ok(
            tree(vec![
                TreeOp::Mkdir {
                    path: "docs".into(),
                    case_sensitive: None,
                },
                TreeOp::Write {
                    path: OLD.into(),
                    bytes: b"# API\n\n## Commands\n\nTx, Mutation and Apply.\n".to_vec(),
                    btime_ns: None,
                },
            ]),
            Ctx::default(),
        );
        let Data::Tree(tree_data) = r.data else {
            panic!("{:?}", r.data)
        };
        assert_eq!((tree_data.tree.as_str(), tree_data.files), (TREE, 1));
        assert_eq!(
            s.ok(observe(HEAD, OLD, vec![]), Ctx::default()).data,
            Data::Git("moirai".into(), 1)
        );
        let bound = s.ok(
            Cmd::WorktreeBind {
                dir: TREE.into(),
                ref_: "main".into(),
                replace: false,
            },
            orch(),
        );
        let Data::Bind(binding) = bound.data else {
            panic!("{:?}", bound.data)
        };
        assert!(binding.designated);
        assert_eq!(binding.base.as_deref(), Some(HEAD));

        let link_ctx = Ctx {
            tree: Some(TREE.into()),
            ..orch()
        };
        let granted = s.ok(
            Cmd::Claim {
                ids: vec![Target::Id(task)],
                next: false,
                scope: None,
                role: Some("orchestrator".into()),
                agent: Some("orch".into()),
                ttl: None,
                start: true,
                run: None,
                session: false,
            },
            orch(),
        );
        let lease = granted.yields[0].rows[0][0].1.clone();
        let lease_id =
            s.st.leases
                .values()
                .find(|l| l.task == Some(task) && l.ended.is_none())
                .unwrap()
                .id;
        let ctx = Ctx {
            lease: Some(lease),
            key: Some("complete with settlement".into()),
            ..link_ctx.clone()
        };
        s.ok(
            Cmd::LinkFile {
                node: Target::Id(task),
                specs: vec![format!("{OLD}:3")],
                watch: None,
                planned: false,
                quote: None,
                end: None,
            },
            link_ctx,
        );
        let original = repoint_state(&s.st);
        let (at, anchor) = original.nodes[&task]
            .out
            .iter()
            .find(|(k, _)| k.kind == "at")
            .map(|(k, p)| (k.clone(), p.clone()))
            .unwrap();
        let artifact = at.dst;
        let uid = original.nodes[&artifact].uid;
        let old_file = file_node(artifact, &original.nodes[&artifact], 0);
        let blob = Some(git_hex(BLOB));
        assert_eq!(old_file.path, OLD);
        assert_eq!(old_file.observed_git, Some(git_hex(HEAD)));
        assert_eq!(old_file.observed_blob, blob);
        assert!(at.disc.is_some() && anchor.anchor.is_some());

        s.ok(
            tree(vec![TreeOp::Mv {
                from: OLD.into(),
                to: NEW.into(),
            }]),
            Ctx::default(),
        );
        assert_eq!(
            s.ok(observe(NEXT, NEW, vec![HEAD.into()]), Ctx::default())
                .data,
            Data::Git("moirai".into(), 2)
        );
        let before = s.st.clone();
        let obs_key = (artifact.0, TREE.into());
        let assert_unchanged = |before: &Store, after: &Store| {
            assert_migration_untouched(before, after);
            assert_eq!(
                before.files.rt.fileobs[&obs_key],
                after.files.rt.fileobs[&obs_key]
            );
            assert_eq!(
                before
                    .files
                    .rt
                    .trees
                    .get(TREE)
                    .map(|t| (&t.epochs, t.last_settle_hlc)),
                after
                    .files
                    .rt
                    .trees
                    .get(TREE)
                    .map(|t| (&t.epochs, t.last_settle_hlc)),
            );
        };

        let complete = Stmt::Call {
            proc: "tx.complete".into(),
            args: vec![
                ("id".into(), t(&task.to_string())),
                ("outcome".into(), t("done")),
                ("summary".into(), t("Written")),
            ],
        };
        let cmd = migration_cmd(vec![edge_alias("ASSOC")], vec![complete.clone()]);
        let expected = migration_result(&["schema:edge:association"], &[task]);
        let dry = s.run(
            cmd.clone(),
            Ctx {
                dry: true,
                ..ctx.clone()
            },
        );
        assert_eq!(dry.outcome, Outcome::Dry, "{dry:?}");
        assert_eq!(dry.data, expected);
        assert_unchanged(&before, &s.st);

        let mut rollback = S::base();
        rollback.st = before.clone();
        let refused = rollback.run(
            migration_cmd(
                vec![edge_alias("ASSOC")],
                vec![complete, migration_failing_guard(task)],
            ),
            ctx.clone(),
        );
        let err = migration_refusal(&before, &rollback.st, &refused, "E401", 4);
        assert_eq!(err.get("statement"), Some(&Kv::Int(2)));
        assert_unchanged(&before, &rollback.st);

        let r = s.ok(cmd.clone(), ctx.clone());
        let primary = r.commit.unwrap();
        assert_eq!(r.rev, repoint_tip(&before));
        assert_eq!(r.rev_new, Some(primary));
        let settle = repoint_tip(&s.st).unwrap();
        assert_eq!(
            s.st.dag.commits.len(),
            before.dag.commits.len() + 2,
            "completion must append a separate settlement"
        );
        assert_eq!(
            s.st.dag.commits[&primary].parents,
            [repoint_tip(&before).unwrap()]
        );
        assert_eq!(s.st.dag.commits[&settle].parents, [primary]);
        assert_eq!(r.data, expected);
        assert_eq!(r.diff, dry.diff);
        assert_eq!(r.diff, s.st.dag.commits[&primary].changeset);
        assert!(r.diff.contains_key(&Key::Node(task, Aspect::Status)));
        assert!(
            !r.diff
                .keys()
                .any(|k| matches!(k, Key::Node(n, _) if *n == artifact))
        );
        assert!(r.yields.is_empty());

        let landed = s.st.dag.state_from_scratch(Some(primary), &s.st.alloc);
        let settled = s.st.dag.state_from_scratch(Some(settle), &s.st.alloc);
        assert_eq!(*s.st.dag.state_at(Some(primary), &s.st.alloc), landed);
        assert_eq!(*repoint_state(&s.st), settled);
        let item = ItemKey::Edge("association".into());
        assert_eq!(
            landed.kstate(&Key::Schema(item.clone())),
            r.diff[&Key::Schema(item)].1
        );
        assert_eq!(landed.schema.edge("association").unwrap().lq_name, "ASSOC");
        assert_eq!(landed.schema, settled.schema);
        assert_eq!(
            (
                &landed.nodes[&task].status[..],
                &landed.nodes[&task].resolution[..]
            ),
            ("done", "completed")
        );
        assert_eq!(settled.nodes[&task], landed.nodes[&task]);
        assert_eq!(landed.nodes[&task].out[&at], anchor);
        assert_eq!(landed.nodes[&artifact], original.nodes[&artifact]);
        assert_eq!(settled.nodes[&artifact].uid, uid);
        let rebound = file_node(artifact, &settled.nodes[&artifact], 0);
        assert_eq!(rebound.path, NEW);
        assert_eq!(rebound.observed_git, Some(git_hex(NEXT)));
        assert_eq!(rebound.observed_blob, blob);
        assert_eq!(
            s.st.leases[&lease_id].ended,
            Some(lease::EndReason::Complete)
        );
        let epochs = &s.st.files.rt.trees[TREE];
        let prior_epoch = before
            .files
            .rt
            .trees
            .get(TREE)
            .map_or(0, |row| row.last_settle_hlc);
        assert!(epochs.last_settle_hlc > prior_epoch);
        assert!(
            epochs
                .epochs
                .contains(&(EpochKind::Partial, epochs.last_settle_hlc))
        );
        assert_ne!(
            s.st.files.rt.fileobs[&obs_key],
            before.files.rt.fileobs[&obs_key]
        );

        let after = s.st.clone();
        let replay = s.run(cmd, ctx);
        assert_eq!(replay.outcome, Outcome::Replayed, "{replay:?}");
        assert_eq!(replay.rev, Some(settle));
        assert_eq!(replay.commit, Some(primary));
        assert_eq!(replay.rev_new, Some(primary));
        assert_eq!(replay.data, expected);
        assert_unchanged(&after, &s.st);
    }

    const DUPLICATE: &str = "duplicate_of";
    const REPOINT_REASON: &str = "obsolete duplicate target";

    fn duplicate_repoint_fixture() -> (crate::suite::S, [Nid; 4]) {
        use crate::suite::{S, link, node, orch, t, tx};

        let mut s = S::base();
        let create = s.ok(
            tx([("a", "A"), ("b", "B"), ("c", "original C"), ("d", "D")]
                .into_iter()
                .map(|(name, title)| node(name, "note", &[("title", t(title))]))
                .collect()),
            orch(),
        );
        let ids: [Nid; 4] = create
            .statements
            .iter()
            .map(|stmt| stmt.targets[0])
            .collect::<Vec<_>>()
            .try_into()
            .expect("four allocated notes");
        let [a, b, _, _] = ids;
        s.ok(tx(vec![link(a.0, DUPLICATE, b.0)]), orch());
        (s, ids)
    }

    fn replace_duplicate_target(deleted: Nid, replacement: Nid) -> Stmt {
        Stmt::Delete {
            target: Target::Id(deleted),
            policy: None,
            replaced_by: Some(Target::Id(replacement)),
            release: false,
            reason: Some(REPOINT_REASON.into()),
        }
    }

    fn unlink_duplicate(src: Nid, dst: Nid) -> Stmt {
        Stmt::Unlink {
            src: Target::Id(src),
            kind: DUPLICATE.into(),
            dst: Target::Id(dst),
        }
    }

    fn duplicate_key(dst: Nid) -> crate::state::EdgeKey {
        crate::state::EdgeKey {
            kind: DUPLICATE.into(),
            dst,
            disc: None,
        }
    }

    fn repoint_ctx(key: &str) -> Ctx {
        Ctx {
            key: Some(key.into()),
            ..crate::suite::orch()
        }
    }

    fn repoint_tip(store: &Store) -> Option<u64> {
        store.dag.live("main").expect("main ref").tip
    }

    fn repoint_state(store: &Store) -> Rc<State> {
        store.dag.state_at(repoint_tip(store), &store.alloc)
    }

    fn assert_repoint_rollback(before: &Store, after: &Store, a: Nid, b: Nid) {
        let tip = repoint_tip(after);
        assert_eq!(tip, repoint_tip(before), "work tip");
        assert_eq!(after.snapshot("main", tip), before.snapshot("main", tip));
        assert_eq!(after.dag.commits, before.dag.commits, "commit history");
        assert_eq!(
            after.runtime(),
            before.runtime(),
            "runtime including markers"
        );
        assert_eq!(after.feed.rows, before.feed.rows, "entire change feed");
        assert_eq!(
            after.idem.entries, before.idem.entries,
            "all idempotency entries"
        );

        let state = repoint_state(after);
        assert!(
            state.nodes[&b].tomb.is_none(),
            "no deletion provenance for B"
        );
        assert_eq!(
            state.nodes[&a].out,
            BTreeMap::from([(
                duplicate_key(b),
                repoint_state(before).nodes[&a].out[&duplicate_key(b)].clone()
            )]),
            "the original duplicate edge and its properties"
        );
    }

    fn assert_i7_repoint_envelope(reply: &Reply, index: i64) -> &Refusal {
        assert_eq!(reply.outcome, Outcome::Refused, "{reply:?}");
        assert_eq!(reply.exit, 6);
        let error = reply.error.as_ref().expect("refusal");
        assert_eq!(error.code, "E405");
        assert_eq!(error.exit, 6);
        assert_eq!(error.help_text(), None);
        assert_eq!(
            error.keys,
            [
                ("statement".into(), Kv::Int(index)),
                ("written".into(), Kv::Bool(false)),
            ]
        );
        error
    }

    fn assert_i7_repoint_diagnostic(error: &Refusal, index: i64, src: Nid, dst: Nid) {
        let message =
            format!("statement {index}: canonical duplicate target (I7) would be violated");
        let lines = [
            format!("{src} -[:duplicate_of]-> {dst}"),
            "nothing was written".into(),
        ];
        assert_eq!(
            (error.detail.as_str(), error.lines()),
            (message.as_str(), lines.as_slice())
        );
    }

    fn assert_repoint_commit(
        store: &Store,
        reply: &Reply,
        parent: Option<u64>,
        history_len: usize,
    ) {
        assert_eq!(reply.outcome, Outcome::Ok, "{:?}", reply.error);
        assert_eq!(reply.rev, parent);
        let committed = reply.commit.expect("the block adds a commit");
        assert_eq!(repoint_tip(store), Some(committed));
        assert_eq!(store.dag.commits.len(), history_len + 1);
        assert_eq!(store.dag.commits[&committed].parents, vec![parent.unwrap()]);
        assert_eq!(store.dag.commits[&committed].changeset, reply.diff);
    }

    fn assert_repoint_tombstone(state: &State, deleted: Nid, replacement: Nid) {
        let tomb = state.nodes[&deleted].tomb.as_ref().expect("deleted node");
        assert_eq!(tomb.replaced_by, Some(replacement));
        assert_eq!(tomb.reason.as_deref(), Some(REPOINT_REASON));
    }

    fn repoint_edge_changes(reply: &Reply) -> Changeset {
        use crate::state::Aspect;

        reply
            .diff
            .iter()
            .filter(|(key, _)| matches!(key, Key::Node(_, Aspect::Edge(_))))
            .map(|(key, change)| (key.clone(), change.clone()))
            .collect()
    }

    #[test]
    fn duplicate_repoint_to_self_refuses_the_whole_block() {
        use crate::suite::{set, t, tx};
        use crate::value::Value;

        let cases = [false, true].map(|with_edit| {
            let (mut s, [a, b, c, _]) = duplicate_repoint_fixture();
            let before = s.st.clone();
            let mut stmts = vec![replace_duplicate_target(b, a)];
            if with_edit {
                stmts.push(set(c.0, &[("title", t("changed in refused block"))]));
            }
            let reply = s.run(tx(stmts), repoint_ctx("self-repoint-rollback"));
            (before, s.st, [a, b, c], reply)
        });
        assert_eq!(
            cases.each_ref().map(|(_, _, _, reply)| &reply.outcome),
            [&Outcome::Refused, &Outcome::Refused],
            "both blocks must refuse"
        );
        for (index, (before, after, [a, b, c], reply)) in (1..=2).zip(&cases) {
            assert_i7_repoint_envelope(reply, index);
            assert_repoint_rollback(before, after, *a, *b);
            assert_eq!(
                repoint_state(after).nodes[c].fields["title"],
                Value::Text("original C".into())
            );
        }
        for (index, (_, _, [a, _, _], reply)) in (1..=2).zip(cases) {
            assert_i7_repoint_diagnostic(reply.error.as_ref().unwrap(), index, a, a);
        }
    }

    #[test]
    fn duplicate_repoint_to_self_reports_witness_with_two_out_edges() {
        use crate::suite::{link, tx};

        let (mut s, [a, b, c, _]) = duplicate_repoint_fixture();
        let before = s.st.clone();
        let reply = s.run(
            tx(vec![
                link(a.0, DUPLICATE, c.0),
                replace_duplicate_target(b, a),
            ]),
            repoint_ctx("self-repoint-two-out"),
        );
        assert_eq!(reply.outcome, Outcome::Refused, "{reply:?}");
        assert_repoint_rollback(&before, &s.st, a, b);
        assert_i7_repoint_diagnostic(assert_i7_repoint_envelope(&reply, 2), 2, a, a);
    }

    #[test]
    fn duplicate_repoint_self_edge_can_be_removed_before_v07() {
        use crate::state::Aspect;
        use crate::suite::{orch, tx};

        let (mut s, [a, b, _, _]) = duplicate_repoint_fixture();
        let parent = repoint_tip(&s.st);
        let history_len = s.st.dag.commits.len();
        let old_props = repoint_state(&s.st).nodes[&a].out[&duplicate_key(b)].clone();
        let reply = s.run(
            tx(vec![replace_duplicate_target(b, a), unlink_duplicate(a, a)]),
            orch(),
        );
        assert_repoint_commit(&s.st, &reply, parent, history_len);

        let state = repoint_state(&s.st);
        assert_repoint_tombstone(&state, b, a);
        assert!(state.live(a).expect("A remains live").out.is_empty());
        assert_eq!(
            repoint_edge_changes(&reply),
            Changeset::from([(
                Key::Node(a, Aspect::Edge(duplicate_key(b))),
                (KState::Plain(Some(KVal::Edge(old_props))), KState::ABSENT),
            )])
        );
    }

    #[test]
    fn duplicate_repoint_keeps_immediate_refusals_first() {
        use crate::suite::tx;

        let (mut s, [a, b, c, d]) = duplicate_repoint_fixture();
        let before = s.st.clone();
        for (replacement, code, statement, key) in [
            (a, "E401", 2, "self-repoint-missing-edge"),
            (b, "E409", 1, "self-repoint-deleted-replacement"),
        ] {
            let reply = s.run(
                tx(vec![
                    replace_duplicate_target(b, replacement),
                    unlink_duplicate(c, d),
                ]),
                repoint_ctx(key),
            );
            assert_eq!(reply.outcome, Outcome::Refused, "{reply:?}");
            let error = reply.error.expect("immediate refusal");
            assert_eq!(error.code, code);
            assert_eq!(error.get("statement"), Some(&Kv::Int(statement)));
            if code == "E409" {
                assert_eq!(
                    error.detail,
                    format!("replacement {b} is in the deleted set")
                );
            }
            assert_repoint_rollback(&before, &s.st, a, b);
        }
    }

    #[test]
    fn duplicate_repoint_preserves_valid_distinct_and_convergent_targets() {
        use crate::state::Aspect;
        use crate::suite::{link, node, orch, t, tx};

        for convergent in [false, true] {
            let (mut s, [a, b, c, d]) = duplicate_repoint_fixture();
            let mut retained_source = None;
            let mut sources = vec![a];
            if convergent {
                let added = s.ok(tx(vec![node("e", "note", &[("title", t("E"))])]), orch());
                let e = added.statements[0].targets[0];
                s.ok(
                    tx(vec![link(d.0, DUPLICATE, b.0), link(e.0, DUPLICATE, c.0)]),
                    orch(),
                );
                retained_source = Some(e);
                sources.push(d);
            }
            let parent = repoint_tip(&s.st);
            let history_len = s.st.dag.commits.len();
            let before = repoint_state(&s.st);
            let reply = s.run(tx(vec![replace_duplicate_target(b, c)]), orch());
            assert_repoint_commit(&s.st, &reply, parent, history_len);

            let after = repoint_state(&s.st);
            let mut edge_changes = Changeset::new();
            for src in sources {
                let props = before.nodes[&src].out[&duplicate_key(b)].clone();
                assert_eq!(
                    after.live(src).expect("duplicate source remains live").out,
                    BTreeMap::from([(duplicate_key(c), props.clone())])
                );
                let value = KState::Plain(Some(KVal::Edge(props)));
                edge_changes.insert(
                    Key::Node(src, Aspect::Edge(duplicate_key(b))),
                    (value.clone(), KState::ABSENT),
                );
                edge_changes.insert(
                    Key::Node(src, Aspect::Edge(duplicate_key(c))),
                    (KState::ABSENT, value),
                );
            }
            assert_eq!(repoint_edge_changes(&reply), edge_changes);
            assert!(after.live(c).expect("canonical replacement").out.is_empty());
            if let Some(e) = retained_source {
                assert_eq!(after.nodes[&e].out, before.nodes[&e].out);
            }
            assert_repoint_tombstone(&after, b, c);
        }
    }

    #[test]
    fn duplicate_repoint_to_distinct_noncanonical_target_refuses() {
        use crate::suite::{link, orch, tx};

        let (mut s, [a, b, c, d]) = duplicate_repoint_fixture();
        s.ok(tx(vec![link(c.0, DUPLICATE, d.0)]), orch());
        let before = s.st.clone();
        let reply = s.run(
            tx(vec![replace_duplicate_target(b, c)]),
            repoint_ctx("distinct-noncanonical-repoint"),
        );
        assert_eq!(reply.outcome, Outcome::Refused, "{reply:?}");
        assert_repoint_rollback(&before, &s.st, a, b);
        assert_eq!(
            repoint_state(&s.st).nodes[&c].out,
            repoint_state(&before).nodes[&c].out
        );
        assert_i7_repoint_diagnostic(assert_i7_repoint_envelope(&reply, 1), 1, a, c);
    }

    #[test]
    fn payloads_are_over_the_arguments_as_given() {
        let with = |from: Option<&str>| {
            let mut a = BTreeMap::new();
            a.insert("name".to_string(), Cj::Str("a".into()));
            if let Some(f) = from {
                a.insert("from".to_string(), Cj::Str(f.into()));
            }
            cmd_payload("BranchCreate", a)
        };
        assert_ne!(
            with(None),
            with(Some("main")),
            "an omitted argument stays omitted"
        );
        assert_eq!(
            p_cj(&P::List(vec![P::Int(1), P::Text("x".into()), P::Null])).text(),
            "[1,\"x\",null]"
        );
    }

    #[test]
    fn a_created_node_is_found_by_its_existence_key() {
        let mut cs = Changeset::new();
        cs.insert(
            Key::Node(Nid(4), crate::state::Aspect::Existence),
            (
                KState::ABSENT,
                KState::Plain(Some(KVal::Live("run".into()))),
            ),
        );
        assert_eq!(created_of_kind(&cs, "run"), Some(Nid(4)));
        assert_eq!(created_of_kind(&cs, "task"), None);
    }

    #[test]
    fn keyed_commands_are_looked_up_before_their_preconditions() {
        let mut st = Store::new();
        st.run(
            &Cmd::Init {
                seed: 7,
                params: vec![
                    "store.log-extent-bytes=64KiB".into(),
                    "store.commit.inline-max-bytes=4KiB".into(),
                ],
                default_branch: None,
                tree: None,
            },
            &Ctx::default(),
        );
        let ctx = Ctx {
            agent: Some("a".into()),
            client: Some("claude".into()),
            ..Ctx::default()
        };
        let note = Cmd::Tx {
            stmts: vec![Stmt::Create {
                name: None,
                kind: "note".into(),
                fields: vec![("title".into(), P::Text("n".into()))],
                body: None,
                under: None,
                position: None,
                edges_out: vec![],
                edges_in: vec![],
            }],
            message: String::new(),
        };
        assert_eq!(st.run(&note, &ctx).outcome, Outcome::Ok);
        let again = st.run(&note, &ctx);
        assert_eq!(again.outcome, Outcome::Replayed);
        assert_eq!(again.rev_new, Some(1));
        assert_eq!(st.idem.entries.len(), 1);
    }
}
