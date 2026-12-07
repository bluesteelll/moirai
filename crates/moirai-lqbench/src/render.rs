//! §2.4's order: the header line, the reading echo, the body and the footer block, each line ended by LF. Rung 1
//! assembles the header line, the echo and the body; the footer block joins it in a later commit.

use crate::echo::render_echo;
use crate::header::render_header;
use crate::input::Input;
use crate::shape::render_body;

/// Renders one input: the result's bytes, LF-ended.
pub fn render(input: &Input) -> String {
    let mut out = String::new();
    out.push_str(&render_header(&input.header));
    out.push('\n');
    out.push_str(&render_echo(&input.reads));
    out.push_str(&render_body(&input.body));
    out
}
