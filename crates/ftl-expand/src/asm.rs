//! The operands of `asm!`. The template itself is only understood by the code generator.

use std::ops::Range;

use ftl_syntax::Tokens;
use ftl_syntax::lex::{IDENT, TEXT};

use crate::rules::text_of;
use crate::{Out, Session};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    /// `in`, `out` and so on.
    Value,
    Const,
    Sym,
}

/// One operand: where its register and its expressions are among the tokens.
pub struct Operand {
    pub role: Role,
    /// The class or, in quotes, the name.
    pub reg: String,
    /// `{name}` in the template.
    pub name: Option<String>,
    /// Its register may be that of something which only goes in.
    pub late: bool,
    pub input: Option<Range<usize>>,
    pub output: Option<Range<usize>>,
}

pub enum Line {
    /// As it is written, with quotes.
    Written(String),
    /// What `concat!` and the like give.
    Text(String),
    /// Another macro, whose text is known once it is expanded.
    Expr(Range<usize>),
}

pub struct Asm {
    pub lines: Vec<Line>,
    pub operands: Vec<Operand>,
    pub options: Vec<String>,
}

impl Session {
    /// Reads what is between the brackets of `asm!`: the lines of the template, and the operands.
    pub fn asm(&self, krate: usize, t: &Tokens, range: Range<usize>) -> Option<Asm> {
        let mut asm = Asm { lines: vec![], operands: vec![], options: vec![] };
        let mut p = range.start;
        while p < range.end {
            let mut end = p;
            // Inside of `::<..>`, a comma ends nothing.
            let mut angles = 0;
            while end < range.end && (t.kind[end] != b',' || angles > 0) {
                match t.kind[end] {
                    b'(' | b'[' | b'{' => end = t.data[end] as usize,
                    b'<' if angles > 0 || end > p && t.kind[end - 1] == b':' => angles += 1,
                    b'>' if angles > 0 && t.kind[end - 1] != b'-' => angles -= 1,
                    _ => {}
                }
                end += 1;
            }
            // An argument that `#[cfg]` may leave out.
            let mut live = true;
            while t.kind[p] == b'#' && t.kind[p + 1] == b'[' {
                let mut k = p + 2;
                if t.kind[k] == IDENT && self.names.get(t.data[k]) == "cfg" {
                    k += 2;
                    live &= self.holds(krate, t, &mut k);
                }
                p = t.data[p + 1] as usize + 1;
            }
            if !live {
                p = end + 1;
                continue;
            }
            if t.kind[p] == TEXT {
                asm.lines.push(Line::Written(text_of(&self.text, t.start[p]).to_string()));
                p = end + 1;
                continue;
            }
            if t.kind[p] != IDENT {
                return None;
            }
            // `concat!(..)`
            if t.kind[p + 1] == b'!' {
                let from = p;
                asm.lines.push(self.constant(krate, t, &mut p).map_or(Line::Expr(from..end), Line::Text));
                p = end + 1;
                continue;
            }
            // `name = in(reg) x`
            let mut name = None;
            if t.kind[p + 1] == b'=' {
                name = Some(self.names.get(t.data[p]).to_string());
                p += 2;
            }
            let kind = self.names.get(t.data[p]).trim_start_matches("r#").to_string();
            match kind.as_str() {
                "options" => asm.options.extend((p + 2..end).filter(|&k| t.kind[k] == IDENT).map(|k| self.names.get(t.data[k]).to_string())),
                "clobber_abi" => {}
                "const" | "sym" => {
                    let role = if kind == "sym" { Role::Sym } else { Role::Const };
                    asm.operands.push(Operand { role, reg: String::new(), name, late: false, input: Some(p + 1..end), output: None });
                }
                "in" | "out" | "lateout" | "inout" | "inlateout" if t.kind[p + 1] == b'(' => {
                    let close = t.data[p + 1] as usize;
                    let reg = match t.kind[p + 2] {
                        IDENT => self.names.get(t.data[p + 2]).to_string(),
                        _ => text_of(&self.text, t.start[p + 2]).to_string(),
                    };
                    let from = close + 1;
                    let arrow = (from..end).find(|&k| t.kind[k] == b'=' && t.kind[k + 1] == b'>');
                    let (input, output) = match (kind.starts_with("in"), kind.ends_with("out"), arrow) {
                        (true, true, Some(k)) => (Some(from..k), Some(k + 2..end)),
                        (true, true, None) => (Some(from..end), Some(from..end)),
                        (true, ..) => (Some(from..end), None),
                        _ => (None, Some(from..end)),
                    };
                    // `_` is no place.
                    let place = |r: Range<usize>| (r.len() != 1 || t.kind[r.start] != IDENT || self.names.get(t.data[r.start]) != "_").then_some(r);
                    asm.operands.push(Operand { role: Role::Value, reg, name, late: kind == "lateout", input, output: output.and_then(place) });
                }
                _ => return None,
            }
            p = end + 1;
        }
        Some(asm)
    }
    /// The expressions of the operands as one list.
    pub(crate) fn asm_exprs(&self, krate: usize, t: &Tokens, range: Range<usize>) -> Option<Tokens> {
        let mut out = Out::default();
        let asm = self.asm(krate, t, range)?;
        let lines = asm.lines.into_iter().filter_map(|l| if let Line::Expr(r) = l { Some(r) } else { None });
        for r in lines.chain(asm.operands.into_iter().flat_map(|o| [o.input, o.output]).flatten()) {
            out.copy(t, r.clone(), None);
            out.push(b',', t.start[r.start], 0, 0);
        }
        out.t.end(u32::MAX);
        Some(out.t)
    }
}
