//! LQ-Bench (GT13): the fixture-store generator, the corpus, the scorer, the JSON IR to model AST converter, the
//! reference renderer, the `q`/`tx`-shaped CLI shims, the MCP-shaped server, the headless Claude Code runner and the
//! generic stdio client.
//!
//! Test-only crate; checked by GT20 (e) on every target. Filled by WP-70, WP-71a, WP-71b and WP-72 (R-BENCH).
//! Sources: [50 §7.4], [90 §8.3], [60 §3.1] item 10; `docs/m0/PLAN.md` §2.2, §3.2 item 10.
//!
//! WP-71a's reference renderer: `input` holds the render input model and its strict loader, `header` the header
//! line with the per-part byte counts of F19 §4.2, `value` the renderings of §5.2 with §5.16's quoting, `shape`
//! the body shapes of §5.3 to §5.7, `echo` the reading-echo lines, `footer` the footer block, and `render` the assembly of §2.4's
//! order.

pub mod echo;
pub mod footer;
pub mod header;
pub mod input;
pub mod render;
pub mod shape;
pub mod value;
