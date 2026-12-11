//! Typed execution for the initial GT10 EnvSlots hold record.

use super::{record, script::GroupedRecord, value};
use crate::api::{Cmd, Ctx, Reply, Store};
use crate::clock::EnvSlots;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct OutsideBootstrap {
    pub(super) line: usize,
    pub(super) column: usize,
}

pub(super) fn run_bootstrap(
    group: &GroupedRecord<'_>,
    store: &mut Store,
) -> Result<Reply, OutsideBootstrap> {
    let outside = || OutsideBootstrap {
        line: group.head.scanned.line,
        column: 1,
    };
    let record::Kind::Numbered {
        ordinal,
        command,
        fields,
        capture: None,
        ..
    } = &group.head.kind
    else {
        return Err(outside());
    };
    if ordinal.raw != "1" || command.raw != "EnvSlots" || store.n != 0 {
        return Err(outside());
    }

    let ([field], [parsed]) = (fields.as_slice(), group.values.as_slice()) else {
        return Err(outside());
    };
    if field.kind != record::FieldKind::Argument || field.key != "hold" {
        return Err(outside());
    }
    let [root, child] = parsed.nodes.as_slice() else {
        return Err(outside());
    };
    if root.kind != value::Kind::Array
        || child.kind != value::Kind::Word
        || !parsed.labels.is_empty()
    {
        return Err(outside());
    }
    let identity = parsed.raw(child.span.clone());
    if !matches!(
        identity.split_once(':'),
        Some(("claude" | "codex", suffix)) if !suffix.is_empty()
    ) {
        return Err(outside());
    }

    let args = EnvSlots {
        hold: vec![identity.to_owned()],
        ..EnvSlots::default()
    };
    Ok(store.run(&Cmd::EnvSlots(args), &Ctx::default()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{Data, Outcome};
    use crate::clock::{Slot, SlotsResult};
    use crate::suite::gt10::{Kind, Payload, parse, script::PreparedScript};
    use std::{collections::BTreeMap, ops::Range};

    #[derive(Debug, PartialEq, Eq)]
    struct SlotState {
        slots: BTreeMap<String, Slot>,
        readable: bool,
        initialized: bool,
        n: u64,
    }

    fn state(store: &Store) -> SlotState {
        SlotState {
            slots: store.env.slots.clone(),
            readable: store.env.readable,
            initialized: store.inited.is_some(),
            n: store.n,
        }
    }

    fn assert_empty_store(store: &Store, n: u64) {
        assert!(store.env.slots.is_empty());
        assert!(store.env.readable);
        assert!(store.inited.is_none());
        assert_eq!(store.n, n);
    }

    fn with_group<T>(row: &str, check: impl FnOnce(&GroupedRecord<'_>) -> T) -> T {
        let source = format!("%% case synthetic\n%% script\n{row}\n%% end\n");
        let frames = parse(source.as_bytes()).expect("synthetic case must frame");
        let [case] = frames.cases.as_slice() else {
            panic!("expected exactly one framed case");
        };
        let [directive] = case.directives.as_slice() else {
            panic!("expected exactly one directive");
        };
        assert_eq!(directive.kind, Kind::Script);
        let Payload::Block(rows) = &directive.payload else {
            panic!("expected Script block");
        };
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].line, rows[0].text), (3, row));
        let prepared = PreparedScript::new(rows);
        let groups = prepared.group().expect("synthetic row must group");
        let [group] = groups.as_slice() else {
            panic!("expected exactly one grouped head");
        };
        assert_eq!((group.head.scanned.line, group.head.scanned.text), (3, row));
        assert!(group.literal.is_none());
        assert!(group.statements.is_empty());
        check(group)
    }

    fn assert_hold_shape(
        group: &GroupedRecord<'_>,
        raw_ordinal: &str,
        ordinal_span: Range<usize>,
        identity: &str,
    ) {
        let record::Kind::Numbered {
            ordinal,
            command,
            mutation_name,
            fields,
            capture,
        } = &group.head.kind
        else {
            panic!("expected a numbered hold");
        };
        assert_eq!(ordinal.raw, raw_ordinal);
        assert_eq!(ordinal.token.span, ordinal_span);
        assert_eq!(ordinal.token.column(), 1);
        assert_eq!(command.raw, "EnvSlots");
        assert!(mutation_name.is_none());
        assert!(capture.is_none());
        let ([field], [parsed]) = (fields.as_slice(), group.values.as_slice()) else {
            panic!("expected one paired field and value");
        };
        assert_eq!(field.kind, record::FieldKind::Argument);
        assert_eq!(field.key, "hold");
        assert_eq!(parsed.line, 3);
        assert!(parsed.labels.is_empty());
        let [root, child] = parsed.nodes.as_slice() else {
            panic!("expected array and one child");
        };
        assert_eq!((root.kind, root.subtree_end), (value::Kind::Array, 2));
        assert_eq!((child.kind, child.subtree_end), (value::Kind::Word, 2));
        assert!(child.labels.is_empty());
        assert_eq!(parsed.raw(child.span.clone()), identity);
    }

    fn assert_slots_reply(reply: &Reply, held: Vec<String>) {
        assert_eq!(reply.outcome, Outcome::Ok);
        assert_eq!(reply.exit, 0);
        assert_eq!(
            reply.data,
            Data::Slots(SlotsResult {
                held,
                unheld: Vec::new(),
                readable: true,
            })
        );
    }

    fn assert_held(store: &Store, identity: &str) {
        assert_eq!(
            store.env.slots.get(identity),
            Some(&Slot {
                identity: identity.to_owned(),
                alias: None,
            }),
            "missing or incorrect held slot for {identity}",
        );
        assert_eq!(store.env.slots.len(), 1);
        assert!(store.env.readable);
        assert!(store.inited.is_none());
        assert_eq!(store.n, 1, "caller store must advance once");
    }

    fn typed_hold_control(identity: &str) -> Reply {
        let mut control = Store::new();
        assert_empty_store(&control, 0);
        let reply = control.run(
            &Cmd::EnvSlots(EnvSlots {
                hold: vec![identity.to_owned()],
                ..EnvSlots::default()
            }),
            &Ctx::default(),
        );
        assert_slots_reply(&reply, vec![identity.to_owned()]);
        assert_held(&control, identity);
        reply
    }

    fn with_hold_group<T>(
        raw_ordinal: &str,
        ordinal_span: Range<usize>,
        identity: &str,
        check: impl FnOnce(&GroupedRecord<'_>) -> T,
    ) -> T {
        let row = format!("{raw_ordinal} EnvSlots hold=[{identity}]");
        with_group(&row, |group| {
            assert_hold_shape(group, raw_ordinal, ordinal_span, identity);
            check(group)
        })
    }

    #[test]
    fn executes_hold_bootstrap_on_caller_store() {
        for identity in ["claude:s1", "codex:s7"] {
            with_hold_group("1", 0..1, identity, |group| {
                let expected = typed_hold_control(identity);
                let mut store = Store::new();
                assert_empty_store(&store, 0);
                let reply = run_bootstrap(group, &mut store).unwrap();
                assert_eq!(reply, expected);
                assert_held(&store, identity);
            });
        }
    }

    #[test]
    fn refuses_records_outside_hold_scope() {
        let rows = [
            "1 EnvSlots hold=[claude:s1] hold=[codex:s7]",
            "1 EnvSlots hold=[claude:s1] release=[codex:s7]",
            "1 EnvSlots hold=[claude:s1] @agent=claude",
            "1 EnvSlots hold=[claude:s1] => captured",
            "1 Synthetic hold=[claude:s1]",
            "1 EnvSlots hold=claude:s1",
            "1 EnvSlots hold=[]",
            "1 EnvSlots hold=[claude:s1,codex:s7]",
            "1 EnvSlots hold=[\"claude:s1\"]",
            "1 EnvSlots hold=[claude:$session]",
            "1 EnvSlots hold=[s1]",
            "1 EnvSlots hold=[claude:]",
        ];
        for row in rows {
            let mut store = Store::new();
            assert_empty_store(&store, 0);
            let before = state(&store);
            let observed = with_group(row, |group| run_bootstrap(group, &mut store));
            assert_eq!(
                observed,
                Err(OutsideBootstrap { line: 3, column: 1 }),
                "{row}"
            );
            assert_eq!(state(&store), before, "{row}");
        }
    }

    #[test]
    fn refuses_noninitial_hold_bootstrap() {
        let identity = "claude:s1";
        let expected = typed_hold_control(identity);
        let mut canonical = Store::new();
        assert_empty_store(&canonical, 0);
        let reply = with_hold_group("1", 0..1, identity, |group| {
            run_bootstrap(group, &mut canonical)
        })
        .unwrap();
        assert_eq!(reply, expected);
        assert_held(&canonical, identity);

        let mut padded = Store::new();
        let mut second = Store::new();
        let mut spent = Store::new();
        assert_empty_store(&padded, 0);
        assert_empty_store(&second, 0);
        assert_empty_store(&spent, 0);
        let reply = spent.run(&Cmd::EnvSlots(EnvSlots::default()), &Ctx::default());
        assert_slots_reply(&reply, Vec::new());
        assert_empty_store(&spent, 1);

        let refusals = [
            ("01", 0..2, &mut padded),
            ("2", 0..1, &mut second),
            ("1", 0..1, &mut spent),
        ]
        .map(|(raw_ordinal, span, store)| {
            let before = state(store);
            let observed = with_hold_group(raw_ordinal, span, identity, |group| {
                run_bootstrap(group, store)
            });
            (raw_ordinal, before, observed, state(store))
        });
        for (raw_ordinal, before, observed, after) in &refusals {
            assert_eq!(
                *observed,
                Err(OutsideBootstrap { line: 3, column: 1 }),
                "raw ordinal {raw_ordinal:?} at position {}. All observations: {refusals:?}",
                before.n,
            );
            assert_eq!(after, before, "raw ordinal {raw_ordinal:?}");
        }
    }
}
