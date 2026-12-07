//! WP-65: the path rules of `moirai-files` ([OS/path §8.1], §8.2; [F20 §3.3]-[F20 §3.6]) under libFuzzer.
//!
//! The input is split on `0x00`: the first field is the segment under test, the rest are the siblings, spellings and
//! entries the rules compare it with. Every field is read through `String::from_utf8_lossy`, so the target needs no
//! `arbitrary` and no new dependency. Nothing here asserts what the module does not promise: the target hunts panics,
//! slice faults and allocation failures, and a wrong invariant would manufacture a crash of the target's own.

#![no_main]

use libfuzzer_sys::fuzz_target;
use moirai_files::path::{
    Collision, Os, TwinMember, ceq_equivalents, collision, device_name_stem, fold_equivalents,
    is_device_name, portable_issues, representable, twin_candidate_groups, twin_sets,
};

fuzz_target!(|data: &[u8]| {
    moirai_fuzz::record(data);

    let fields: Vec<String> = data
        .split(|&b| b == 0)
        .map(|f| String::from_utf8_lossy(f).into_owned())
        .collect();
    let refs: Vec<&str> = fields.iter().map(String::as_str).collect();
    let Some((&segment, rest)) = refs.split_first() else {
        return;
    };

    let mut sink = 0u64;
    for os in Os::ALL {
        sink += u64::from(representable(os, segment));
    }
    sink += device_name_stem(segment).map_or(0, |s| s.len() as u64);
    sink += u64::from(is_device_name(segment));

    let issues = portable_issues(segment, rest.iter().copied());
    sink += issues.iter().count() as u64;
    sink += issues.device_stem.map_or(0, |s| s.len() as u64);
    sink += u64::from(issues.trailing_dot_or_space);
    sink += issues.reserved_char.map_or(0, |c| u64::from(c as u32));
    sink += u64::from(issues.too_long);
    sink += issues.fold_sibling.map_or(0, |s| s.len() as u64);

    sink += fold_equivalents(segment, refs.iter().copied()).len() as u64;
    sink += ceq_equivalents(segment, refs.iter().copied()).len() as u64;

    // A `u32` folded from the whole input: the synthetic file identities of the twin members below.
    let base = data.iter().fold(0u32, |acc, &b| {
        acc.wrapping_mul(31).wrapping_add(u32::from(b))
    });

    for group in twin_candidate_groups(refs.iter().copied()) {
        // `twin_sets` keeps only members that stat to an identity which is `same` as itself, and emits a class only
        // when at least one of its members is a node's path. Member 0 is therefore always a node with an identity,
        // and the identities alternate so that a class of two or more members can form; a member whose byte says so
        // does not stat, and a member whose byte says so is not a node.
        let members: Vec<TwinMember<'_, u32>> = group
            .iter()
            .enumerate()
            .map(|(i, &path)| {
                let b = data.get(i).copied().unwrap_or(0);
                let node = i == 0 || b & 1 == 1;
                let file = if i == 0 || b & 2 == 2 {
                    Some(base.wrapping_add((i % 2) as u32))
                } else {
                    None
                };
                TwinMember { path, node, file }
            })
            .collect();
        for set in twin_sets(&members, |a, b| a == b) {
            let spellings: Vec<&str> = set.iter().map(|&j| members[j].path).collect();
            sink += match collision(&spellings) {
                Collision::Case => 1,
                Collision::Normalization => 2,
            };
        }
    }

    std::hint::black_box(sink);
});
