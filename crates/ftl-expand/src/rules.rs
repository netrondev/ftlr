//! `macro_rules!`: compiling definitions, matching arguments and writing the result.

use ftl_syntax::lex::{DOC, EOF, GROUP, IDENT, LIFETIME, NUMBER, TEXT, TYPE_GROUP, kw};
use ftl_syntax::{Fragment, Fragments, Names, Tokens};

/// Text of a token, for the few comparisons that need it.
pub fn text_of(text: &str, at: u32) -> &str {
    let s = &text[at as usize..];
    let b = s.as_bytes();
    let first = b.first().copied().unwrap_or(0);
    let mut k = 0;
    if first.is_ascii_digit() {
        let hex = first == b'0' && matches!(b.get(1), Some(b'x' | b'b' | b'o'));
        while k < b.len() {
            // `1e-4`
            let sign = !hex && matches!(b[k], b'+' | b'-') && matches!(b[k - 1], b'e' | b'E');
            // Only one: `x.0.0.0` has the number `0.0` and then `.0`.
            let point = b[k] == b'.' && !s[..k].contains('.');
            // `256.`, but not in `0..3` or `1.max(2)`.
            let ends = |c: &u8| !(c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | 0x80..));
            if point && !hex && b.get(k + 1).is_none_or(ends) {
                return &s[..k + 1];
            }
            if !(b[k].is_ascii_alphanumeric() || b[k] == b'_' || (sign || point) && b.get(k + 1).is_some_and(u8::is_ascii_digit)) {
                break;
            }
            k += 1;
        }
        return &s[..k];
    }
    while k < b.len() && b[k] != b'"' && b[k] != b'\'' {
        k += 1;
    }
    let q = b.get(k).copied().unwrap_or(0);
    let hashes = s[..k].bytes().filter(|&b| b == b'#').count();
    let q_at = k;
    k += 1;
    while k < b.len() {
        if b[k] == b'\\' && hashes == 0 && !s[..q_at].contains('r') {
            k += 1;
        } else if b[k] == q && s[k + 1..].bytes().take(hashes).filter(|&b| b == b'#').count() == hashes {
            return &s[..k + 1 + hashes];
        }
        k += 1;
    }
    s
}

/// Length of the operator at token `p`, as rustc splits them; 1 for other tokens.
fn unit(t: &Tokens, p: usize) -> usize {
    if !t.joint(p) {
        return 1;
    }
    let (a, b) = (t.kind[p], t.kind[p + 1]);
    let two = match b {
        b'=' => matches!(a, b'=' | b'!' | b'<' | b'>' | b'+' | b'-' | b'*' | b'/' | b'%' | b'^' | b'&' | b'|'),
        b'>' => matches!(a, b'-' | b'=' | b'>'),
        b'-' => a == b'<',
        _ => a == b && matches!(a, b':' | b'&' | b'|' | b'<' | b'.'),
    };
    if !two {
        return 1;
    }
    let three = t.joint(p + 1) && matches!((a, b, t.kind[p + 2]), (b'<', b'<', b'=') | (b'>', b'>', b'=') | (b'.', b'.', b'.' | b'='));
    2 + three as usize
}

/// First token and length of a separator.
type Sep = Option<(u32, u8)>;

#[derive(Clone, Copy, Debug)]
enum Frag {
    Tt,
    Ident,
    Lifetime,
    Literal,
    Parsed(Fragment, u8),
}

#[derive(Debug)]
enum M {
    /// Tokens of the definition that must appear literally.
    Token(u32, u8),
    Bracket(u8, Vec<M>),
    Var(u16, Frag),
    /// The variables inside are `vars.0..vars.1`.
    Repeat {
        vars: (u16, u16),
        body: Vec<M>,
        sep: Sep,
        op: u8,
    },
}

#[derive(Debug)]
enum T {
    /// A range of the definition's tokens.
    Copy(u32, u32),
    Var(u16),
    Repeat {
        vars: Vec<u16>,
        body: Vec<T>,
        sep: Sep,
    },
    /// `$crate`
    Crate,
    /// `$crate::`, for `#[macro_export(local_inner_macros)]`.
    Here,
    Index,
    Count(u16),
    Concat(Vec<T>),
}

pub struct Rule {
    pattern: Vec<M>,
    /// Whether a repetition may take what belongs to the next round, or to what follows it.
    unsure: bool,
    vars: usize,
    body: Vec<T>,
}

/// In place of a bracket for what the parser would not take in one.
const WHOLE: u8 = u8::MAX;
/// The same for a name, which is only marked.
const NAME: u8 = u8::MAX - 1;

/// What a variable stands for: tokens of the arguments, and the bracket to put around them.
#[derive(Clone, Debug)]
enum B {
    None,
    Tokens(u32, u32, u8),
    Many(Vec<B>),
}

struct Compiler<'a> {
    t: &'a Tokens,
    names: &'a Names,
    vars: Vec<(u32, u32)>,
    /// Whether `pat` allows `|` at the top.
    or: bool,
    inner: bool,
}

type R<T> = Result<T, &'static str>;

/// Compiles the rules of the definition whose first bracket is at token `open`.
pub fn compile(t: &Tokens, names: &Names, open: usize, edition: u32, inner: bool) -> R<Vec<Rule>> {
    let mut rules = vec![];
    let mut rule = |pattern: usize, body: usize| -> R<()> {
        let mut c = Compiler { t, names, vars: vec![], or: edition >= 2021, inner };
        let pattern = c.pattern(pattern + 1, t.data[pattern] as usize)?;
        let body = c.body(body + 1, t.data[body] as usize)?;
        let unsure = is_unsure(t, &pattern, &[]);
        rules.push(Rule { pattern, unsure, vars: c.vars.len(), body });
        Ok(())
    };
    let end = t.data[open] as usize;
    if t.kind[open] == b'(' && t.kind[end + 1] == b'{' {
        // `macro name(..) {..}`; for `macro_rules! name (..)` a `;` follows.
        rule(open, end + 1)?;
        return Ok(rules);
    }
    let mut p = open + 1;
    while p < end {
        // `attr` and `derive` rules are never used by calls with `!`.
        let mut plain = true;
        while t.kind[p] == IDENT {
            plain = false;
            p += 1;
            if matches!(t.kind[p], b'(' | b'[' | b'{') && t.kind[t.data[p] as usize + 1] != b'=' {
                p = t.data[p] as usize + 1;
            }
        }
        let body = t.data[p] as usize + 3;
        if !matches!(t.kind[p], b'(' | b'[' | b'{') || !matches!(t.kind[body], b'(' | b'[' | b'{') {
            return Err("malformed macro definition");
        }
        if plain {
            rule(p, body)?;
        }
        p = t.data[body] as usize + 1;
        while matches!(t.kind[p], b';' | b',') {
            p += 1;
        }
    }
    Ok(rules)
}

/// The tokens that a pattern may begin with, and whether it may be nothing.
fn starts(t: &Tokens, pattern: &[M], out: &mut Vec<(u8, u32)>) -> bool {
    for m in pattern {
        match m {
            &M::Token(at, _) => {
                let k = t.kind[at as usize];
                out.push((k, if matches!(k, IDENT | LIFETIME) { t.data[at as usize] } else { 0 }));
                return false;
            }
            &M::Bracket(k, _) => {
                out.push((k, 0));
                return false;
            }
            M::Var(_, Frag::Parsed(Fragment::Vis, _)) => {}
            M::Var(..) => return false,
            M::Repeat { body, op, .. } => {
                if !starts(t, body, out) && *op == b'+' {
                    return false;
                }
            }
        }
    }
    true
}

/// Whether the next token alone may not tell if there is another round of some repetition: after
/// `$(, $name:ident $(,)?)*` a comma may be the last one, or the first of the next round.
fn is_unsure(t: &Tokens, pattern: &[M], after: &[(u8, u32)]) -> bool {
    pattern.iter().enumerate().any(|(k, m)| match m {
        M::Bracket(_, body) => is_unsure(t, body, &[]),
        M::Repeat { body, sep, op, .. } => {
            let rest = &pattern[k + 1..];
            let mut follow = vec![];
            // The usual `$(,)?` at the end is no problem.
            let usual = after.is_empty() && matches!(rest, [M::Repeat { body, op: b'?', .. }] if matches!(body[..], [M::Token(..)]));
            if !usual && starts(t, rest, &mut follow) {
                follow.extend(after);
            }
            let mut next = vec![];
            starts(t, body, &mut next);
            if let Some((at, _)) = sep {
                next.push((t.kind[*at as usize], 0));
            }
            if next.iter().any(|x| follow.contains(x)) {
                return true;
            }
            if *op != b'?' {
                follow.extend(if sep.is_some() { &next[next.len() - 1..] } else { &next[..] });
            }
            is_unsure(t, body, &follow)
        }
        _ => false,
    })
}

impl Compiler<'_> {
    /// The separator and operator after a repetition's bracket, and what follows them.
    fn repeat(&self, mut p: usize) -> R<(Sep, u8, usize)> {
        let op = |k: u8| matches!(k, b'*' | b'+' | b'?');
        let mut sep = None;
        if !op(self.t.kind[p]) {
            let n = unit(self.t, p);
            sep = Some((p as u32, n as u8));
            p += n;
        }
        if op(self.t.kind[p]) { Ok((sep, self.t.kind[p], p + 1)) } else { Err("expected `*`, `+` or `?`") }
    }
    fn pattern(&mut self, mut p: usize, end: usize) -> R<Vec<M>> {
        let t = self.t;
        let mut out = vec![];
        while p < end {
            match t.kind[p] {
                // rustc looks past documentation in a pattern too, and there are macros that need it.
                DOC => p += 1,
                b'$' if t.kind[p + 1] == b'(' => {
                    let close = t.data[p + 1] as usize;
                    let from = self.vars.len() as u16;
                    let body = self.pattern(p + 2, close)?;
                    let (sep, op, next) = self.repeat(close + 1)?;
                    out.push(M::Repeat { vars: (from, self.vars.len() as u16), body, sep, op });
                    p = next;
                }
                b'$' if t.kind[p + 1] == IDENT && t.kind[p + 2] == b':' && t.kind[p + 3] == IDENT => {
                    let f = match self.names.get(t.data[p + 3]) {
                        "tt" => Frag::Tt,
                        "ident" => Frag::Ident,
                        "lifetime" => Frag::Lifetime,
                        "literal" => Frag::Literal,
                        "expr" | "expr_2021" => Frag::Parsed(Fragment::Expr, GROUP),
                        "ty" => Frag::Parsed(Fragment::Type, TYPE_GROUP),
                        "path" => Frag::Parsed(Fragment::Path, WHOLE),
                        "pat" if self.or => Frag::Parsed(Fragment::Pattern, GROUP),
                        "pat" | "pat_param" => Frag::Parsed(Fragment::PatternNoOr, GROUP),
                        "stmt" => Frag::Parsed(Fragment::Statement, WHOLE),
                        "block" => Frag::Parsed(Fragment::Block, WHOLE),
                        "item" => Frag::Parsed(Fragment::Item, WHOLE),
                        "meta" => Frag::Parsed(Fragment::Meta, WHOLE),
                        "vis" => Frag::Parsed(Fragment::Vis, WHOLE),
                        _ => return Err("unknown fragment"),
                    };
                    out.push(M::Var(self.vars.len() as u16, f));
                    self.vars.push((t.data[p + 1], t.from(p as u32 + 1)));
                    p += 4;
                }
                k @ (b'(' | b'[' | b'{') => {
                    let close = t.data[p] as usize;
                    out.push(M::Bracket(k, self.pattern(p + 1, close)?));
                    p = close + 1;
                }
                _ => {
                    let n = unit(t, p);
                    out.push(M::Token(p as u32, n as u8));
                    p += n;
                }
            }
        }
        Ok(out)
    }
    /// The variable that a token names. Those that different expansions wrote are not the same.
    fn var(&self, k: usize) -> Option<u16> {
        let v = (self.t.data[k], self.t.from(k as u32));
        self.vars.iter().position(|&x| x == v).map(|k| k as u16)
    }
    fn body(&mut self, mut p: usize, end: usize) -> R<Vec<T>> {
        let t = self.t;
        let mut out = vec![];
        let mut from = p;
        while p < end {
            if t.kind[p] != b'$' {
                let call = self.inner && t.kind[p] == IDENT && t.kind[p + 1] == b'!' && matches!(t.kind[p + 2], b'(' | b'[' | b'{') && t.kind[p - 1] != b':';
                if call && !crate::spaces::WORDS.contains(&self.names.get(t.data[p])) {
                    if from < p {
                        out.push(T::Copy(from as u32, p as u32));
                    }
                    out.push(T::Here);
                    from = p;
                }
                p += 1;
                continue;
            }
            let (item, next) = match t.kind[p + 1] {
                b'(' => {
                    let close = t.data[p + 1] as usize;
                    let body = self.body(p + 2, close)?;
                    let (sep, _, next) = self.repeat(close + 1)?;
                    let mut vars = vec![];
                    fn used(b: &[T], out: &mut Vec<u16>) {
                        for x in b {
                            match x {
                                T::Var(v) if !out.contains(v) => out.push(*v),
                                T::Repeat { vars, .. } => vars.iter().for_each(|v| {
                                    if !out.contains(v) {
                                        out.push(*v)
                                    }
                                }),
                                T::Concat(b) => used(b, out),
                                _ => {}
                            }
                        }
                    }
                    used(&body, &mut vars);
                    // `${ignore($x)}` writes nothing but repeats along with `$x`.
                    let mut k = p + 2;
                    while k + 4 < close {
                        if t.kind[k] == b'{' && t.kind[k + 1] == IDENT && self.names.get(t.data[k + 1]) == "ignore" {
                            let name = if t.kind[k + 3] == b'$' { k + 4 } else { k + 3 };
                            vars.extend(self.var(name).filter(|v| !vars.contains(v)));
                        }
                        k += 1;
                    }
                    (T::Repeat { vars, body, sep }, next)
                }
                b'{' => {
                    let close = t.data[p + 1] as usize;
                    let args = (p + 4..close - 1).filter(|&k| !matches!(t.kind[k], b'$' | b','));
                    let item = match self.names.get(t.data[p + 2]) {
                        "ignore" => T::Concat(vec![]),
                        "index" => T::Index,
                        "count" => T::Count(self.var(args.clone().next().unwrap_or(0)).ok_or("unknown variable")?),
                        "concat" => T::Concat(
                            args.map(|k| match self.var(k) {
                                Some(v) if t.kind[k - 1] == b'$' => T::Var(v),
                                _ => T::Copy(k as u32, k as u32 + 1),
                            })
                            .collect(),
                        ),
                        _ => return Err("unknown macro expression"),
                    };
                    (item, close + 1)
                }
                b'$' => (T::Copy(p as u32, p as u32 + 1), p + 2),
                IDENT if t.data[p + 1] == kw::crate_ => (T::Crate, p + 2),
                IDENT if let Some(v) = self.var(p + 1) => (T::Var(v), p + 2),
                // For a macro that this one defines.
                _ => {
                    p += 1;
                    continue;
                }
            };
            if from < p {
                out.push(T::Copy(from as u32, p as u32));
            }
            out.push(item);
            p = next;
            from = next;
        }
        if from < end {
            out.push(T::Copy(from as u32, end as u32));
        }
        Ok(out)
    }
}

/// What comes after a part of a pattern: gets the place, and tells whether all of the rest matches.
type Then<'a, 'b> = &'a mut dyn FnMut(&mut Matcher<'b>, usize, &mut [B]) -> bool;

/// So many steps are enough for any macro that has a meaning.
const MOST_STEPS: usize = 1 << 21;

struct Matcher<'a> {
    /// How many steps `seek` has made.
    steps: usize,
    def: &'a Tokens,
    t: &'a Tokens,
    text: &'a str,
    fragments: Fragments<'a>,
}

impl<'b> Matcher<'b> {
    fn same(&self, at: u32, n: u8, p: usize) -> bool {
        let (d, t) = (self.def, self.t);
        let at = at as usize;
        match d.kind[at] {
            k if k != t.kind[p] => false,
            IDENT | LIFETIME => d.data[at] == t.data[p],
            NUMBER | TEXT => {
                // Documentation counts as a raw string.
                let written = |at: u32| match crate::procs::is_comment(self.text, at) {
                    true => crate::procs::raw(crate::procs::doc_of(self.text, at)).into(),
                    false => std::borrow::Cow::Borrowed(text_of(self.text, at)),
                };
                written(d.start[at]) == written(t.start[p])
            }
            _ if n == 1 => unit(t, p) == 1,
            _ => unit(t, p) == n as usize && (1..n as usize).all(|k| d.kind[at + k] == t.kind[p + k]),
        }
    }
    fn run(&mut self, pattern: &[M], p: &mut usize, end: usize, out: &mut [B]) -> bool {
        for m in pattern {
            match m {
                &M::Token(at, n) => {
                    if *p >= end || !self.same(at, n, *p) {
                        return false;
                    }
                    *p += n as usize;
                }
                M::Bracket(k, body) => {
                    if *p >= end || self.t.kind[*p] != *k {
                        return false;
                    }
                    let close = self.t.data[*p] as usize;
                    let mut q = *p + 1;
                    if !self.run(body, &mut q, close, out) || q != close {
                        return false;
                    }
                    *p = close + 1;
                }
                &M::Var(v, f) => {
                    let Some((to, b)) = self.var(f, *p, end) else { return false };
                    out[v as usize] = b;
                    *p = to;
                }
                M::Repeat { vars, body, sep, op } => {
                    let range = vars.0 as usize..vars.1 as usize;
                    let mut all: Vec<Vec<B>> = vec![vec![]; range.len()];
                    let mut count = 0;
                    loop {
                        let start = *p;
                        if count > 0
                            && let &Some((at, n)) = sep
                        {
                            if *p >= end || !self.same(at, n, *p) {
                                break;
                            }
                            *p += n as usize;
                        }
                        let before = *p;
                        let matched = if before < end || *p != start { self.run(body, p, end, out) } else { body.is_empty() };
                        // In `$($($t:ident),*);*` a part may be nothing, but not without a separator.
                        let next = |at: u32, n: u8| *p < end && self.same(at, n, *p);
                        if !matched || *p == before && *p == start && !matches!(sep, &Some((at, n)) if next(at, n)) {
                            *p = start;
                            break;
                        }
                        for (all, k) in all.iter_mut().zip(range.clone()) {
                            all.push(std::mem::replace(&mut out[k], B::None));
                        }
                        count += 1;
                        if *op == b'?' {
                            break;
                        }
                    }
                    if *op == b'+' && count == 0 {
                        return false;
                    }
                    for (all, k) in all.into_iter().zip(range) {
                        out[k] = B::Many(all);
                    }
                }
            }
        }
        true
    }
    /// Where a variable ends, and what it stands for.
    fn var(&mut self, f: Frag, p: usize, end: usize) -> Option<(usize, B)> {
        let (to, group) = self.fragment(f, p, end)?;
        // No bracket for a single token, or for what has one already.
        let whole = to <= p + 1
            || group == WHOLE && self.t.whole_at(p) == Some(to)
            || (matches!(self.t.kind[p], GROUP | TYPE_GROUP) && self.t.data[p] as usize + 1 == to);
        // Procedural macros see that a token is what an `$e:expr` stands for.
        let single = to == p + 1 && group != 0;
        let around = match group {
            NAME => NAME,
            _ if single => WHOLE,
            _ if whole => 0,
            g => g,
        };
        Some((to, B::Tokens(p as u32, to as u32, around)))
    }
    /// As `run`, but if what follows does not match, it goes back and tries less of a repetition.
    fn seek(&mut self, pattern: &[M], p: usize, end: usize, out: &mut [B], then: Then<'_, 'b>) -> bool {
        self.steps += 1;
        if self.steps > MOST_STEPS {
            return false;
        }
        let Some((m, rest)) = pattern.split_first() else { return then(self, p, out) };
        match m {
            &M::Token(at, n) => p < end && self.same(at, n, p) && self.seek(rest, p + n as usize, end, out, then),
            M::Bracket(k, body) => {
                if p >= end || self.t.kind[p] != *k {
                    return false;
                }
                let close = self.t.data[p] as usize;
                self.seek(body, p + 1, close, out, &mut |s, q, out| q == close && s.seek(rest, close + 1, end, out, then))
            }
            &M::Var(v, f) => {
                let Some((to, b)) = self.var(f, p, end) else { return false };
                out[v as usize] = b;
                self.seek(rest, to, end, out, then)
            }
            M::Repeat { .. } => self.rounds(m, rest, &mut vec![], p, end, out, then),
        }
    }
    /// The rounds of a repetition after those in `all`, and then the rest of the pattern.
    #[allow(clippy::too_many_arguments)]
    fn rounds(&mut self, m: &M, rest: &[M], all: &mut Vec<Vec<B>>, p: usize, end: usize, out: &mut [B], then: Then<'_, 'b>) -> bool {
        let M::Repeat { vars, body, sep, op } = m else { unreachable!() };
        let range = vars.0 as usize..vars.1 as usize;
        let from = match sep {
            _ if *op == b'?' && !all.is_empty() => None,
            &Some((at, n)) if !all.is_empty() => (p < end && self.same(at, n, p)).then_some(p + n as usize),
            _ => Some(p),
        };
        if let Some(from) = from {
            let more = self.seek(body, from, end, out, &mut |s, q, out| {
                // A part may be nothing, but not without a separator.
                if q == p && !matches!(sep, &Some((at, n)) if q < end && s.same(at, n, q)) {
                    return false;
                }
                all.push(range.clone().map(|k| std::mem::replace(&mut out[k], B::None)).collect());
                let fits = s.rounds(m, rest, all, q, end, out, then);
                // The same round may come again with another end.
                let round = all.pop().unwrap();
                if !fits {
                    out[range.clone()].iter_mut().zip(round).for_each(|(o, b)| *o = b);
                }
                fits
            });
            if more {
                return true;
            }
        }
        if *op == b'+' && all.is_empty() {
            return false;
        }
        for (n, k) in range.enumerate() {
            out[k] = B::Many(all.iter().map(|round| round[n].clone()).collect());
        }
        self.seek(rest, p, end, out, then)
    }
    fn fragment(&mut self, f: Frag, p: usize, end: usize) -> Option<(usize, u8)> {
        let t = self.t;
        if let Frag::Parsed(Fragment::Vis, _) = f
            && p >= end
        {
            return Some((p, 0));
        }
        if p >= end {
            return None;
        }
        match f {
            Frag::Tt if let Some(to) = t.whole_at(p).filter(|&to| to <= end) => Some((to, 0)),
            Frag::Tt => match t.kind[p] {
                b'(' | b'[' | b'{' | GROUP | TYPE_GROUP => Some((t.data[p] as usize + 1, 0)),
                _ => Some((p + unit(t, p), 0)),
            },
            Frag::Ident => (t.kind[p] == IDENT && t.data[p] != kw::underscore_).then_some((p + 1, NAME)),
            Frag::Lifetime => (t.kind[p] == LIFETIME).then_some((p + 1, WHOLE)),
            Frag::Literal => {
                let mut k = p;
                if t.kind[k] == GROUP {
                    let to = t.data[k] as usize + 1;
                    let (inner, _) = self.fragment(f, p + 1, to - 1)?;
                    return (inner == to - 1).then_some((to, 0));
                }
                if t.kind[k] == b'-' {
                    k += 1;
                }
                let word = t.kind[k] == IDENT && matches!(t.data[k], kw::true_ | kw::false_);
                (word || t.kind[k] == NUMBER || (t.kind[k] == TEXT && k == p)).then_some((k + 1, GROUP))
            }
            Frag::Parsed(what, group) => self.fragments.end(what, p).filter(|&e| e <= end).map(|e| (e, group)),
        }
    }
}

/// Tokens being written; matches their brackets.
#[derive(Default)]
pub struct Out {
    pub t: Tokens,
    open: Vec<u32>,
}

impl Out {
    pub fn push(&mut self, kind: u8, start: u32, mut data: u32, from: u32) {
        let here = self.t.kind.len() as u32;
        match kind {
            b'(' | b'[' | b'{' | GROUP | TYPE_GROUP => self.open.push(here),
            b')' | b']' | b'}' | ftl_syntax::lex::END_GROUP => {
                data = self.open.pop().unwrap_or(0);
                self.t.data[data as usize] = here;
            }
            _ => {}
        }
        self.t.kind.push(kind);
        self.t.start.push(start);
        self.t.data.push(data);
        self.t.from.push(from);
    }
    /// `from` is for tokens that do not come from an expansion themselves.
    pub fn copy(&mut self, t: &Tokens, range: std::ops::Range<usize>, from: Option<u32>) {
        if !t.whole.is_empty() {
            let here = self.t.len();
            let at = t.whole.partition_point(|w| (w.0 as usize) < range.start);
            for w in t.whole[at..].iter().take_while(|w| (w.0 as usize) < range.end).filter(|w| w.1 as usize <= range.end) {
                self.t.whole.push(((w.0 as usize - range.start + here) as u32, (w.1 as usize - range.start + here) as u32));
            }
        }
        for k in range {
            let from = from.unwrap_or_else(|| t.from.get(k).copied().unwrap_or(0));
            self.push(t.kind[k], t.start[k], t.data[k], from);
        }
    }
}

/// Copies arguments with documentation turned into `#[doc = ".."]`, which is how macros see it.
pub fn without_docs(t: &Tokens, range: std::ops::Range<usize>, doc: u32) -> Tokens {
    let mut out = Out::default();
    // Where each token went.
    let mut places = vec![];
    for k in range.clone() {
        places.push(out.t.len() as u32);
        let (s, from) = (t.start[k], t.from.get(k).copied().unwrap_or(0));
        if t.kind[k] != DOC {
            out.push(t.kind[k], s, t.data[k], from);
            continue;
        }
        out.push(b'#', s, 0, from);
        if t.data[k] == 1 {
            out.push(b'!', s, 0, from);
        }
        out.push(b'[', s, 0, from);
        out.push(IDENT, s, doc, from);
        out.push(b'=', s, 0, from);
        out.push(TEXT, s, 0, from);
        out.push(b']', s, 0, from);
    }
    places.push(out.t.len() as u32);
    let place = |k: u32| (k as usize).checked_sub(range.start).and_then(|k| places.get(k).copied());
    out.t.whole = t.whole.iter().filter_map(|w| Some((place(w.0)?, place(w.1)?))).collect();
    out.t.end(u32::MAX);
    out.t
}

struct Writer<'a> {
    def: &'a Tokens,
    args: &'a Tokens,
    names: &'a mut Names,
    text: &'a mut String,
    out: Out,
    from: u32,
    krate: u32,
    index: Vec<usize>,
    /// What wrote the definition, and the marks for its tokens that come from elsewhere.
    home: u32,
    marks: Vec<(u32, u32)>,
    mixed: &'a mut Vec<(u32, u32)>,
}

impl Writer<'_> {
    /// Copies a part of the definition. What an outer macro put there keeps its origin under the
    /// mark of this expansion.
    fn own(&mut self, range: std::ops::Range<usize>) {
        if self.def.from.is_empty() {
            return self.out.copy(self.def, range, Some(self.from));
        }
        for k in range {
            let g = self.def.from(k as u32);
            let mark = if g == self.home {
                self.from
            } else if let Some(m) = self.marks.iter().find(|m| m.0 == g) {
                m.1
            } else {
                self.mixed.push((self.from, g));
                let m = MIXED | (self.mixed.len() as u32 - 1);
                self.marks.push((g, m));
                m
            };
            self.out.push(self.def.kind[k], self.def.start[k], self.def.data[k], mark);
        }
    }
    fn number(&mut self, n: usize) {
        self.text.push(' ');
        let at = self.text.len() as u32;
        self.text.push_str(&n.to_string());
        self.text.push(' ');
        self.out.push(NUMBER, at, 0, self.from);
    }
    fn run(&mut self, body: &[T], env: &mut Vec<&B>) -> R<()> {
        for x in body {
            match x {
                &T::Copy(a, b) => self.own(a as usize..b as usize),
                T::Crate => self.out.push(IDENT, u32::MAX / 2, self.krate, self.from),
                T::Here => {
                    self.out.push(IDENT, u32::MAX / 2, self.krate, self.from);
                    // They have to be next to each other.
                    self.text.push_str(" :: ");
                    let at = self.text.len() as u32 - 3;
                    self.out.push(b':', at, 0, self.from);
                    self.out.push(b':', at + 1, 0, self.from);
                }
                &T::Var(v) => {
                    let &B::Tokens(a, b, group) = env[v as usize] else { return Err("variable used at the wrong depth") };
                    let whole = group == WHOLE;
                    let start = u32::MAX / 2;
                    let begin = self.out.t.len() as u32;
                    if whole {
                        self.out.t.whole.push((begin, begin + b - a));
                    } else if group == NAME {
                        self.out.t.whole.push((begin, begin));
                    }
                    let group = if whole || group == NAME { 0 } else { group };
                    if group != 0 {
                        self.out.push(group, start, 0, self.from);
                    }
                    self.out.copy(self.args, a as usize..b as usize, None);
                    if group != 0 {
                        self.out.push(ftl_syntax::lex::END_GROUP, start, 0, self.from);
                    }
                }
                T::Repeat { vars, body, sep } => {
                    let mut many: Vec<(usize, &Vec<B>)> = vec![];
                    for &v in vars {
                        if let B::Many(all) = env[v as usize] {
                            many.push((v as usize, all));
                        }
                    }
                    let n = many.first().ok_or("nothing repeats here")?.1.len();
                    if many.iter().any(|m| m.1.len() != n) {
                        return Err("variables repeat a different number of times");
                    }
                    let old: Vec<_> = many.iter().map(|m| env[m.0]).collect();
                    for k in 0..n {
                        if k > 0
                            && let &Some((at, n)) = sep
                        {
                            self.own(at as usize..at as usize + n as usize);
                        }
                        many.iter().for_each(|m| env[m.0] = &m.1[k]);
                        self.index.push(k);
                        self.run(body, env)?;
                        self.index.pop();
                    }
                    many.iter().zip(old).for_each(|(m, old)| env[m.0] = old);
                }
                T::Index => {
                    let k = *self.index.last().ok_or("no repetition here")?;
                    self.number(k);
                }
                T::Count(v) => {
                    let B::Many(all) = env[*v as usize] else { return Err("this does not repeat") };
                    self.number(all.len());
                }
                T::Concat(parts) if !parts.is_empty() => {
                    let mut s = String::new();
                    for x in parts {
                        let (t, k) = match *x {
                            T::Copy(a, _) => (self.def, a as usize),
                            T::Var(v) => match env[v as usize] {
                                &B::Tokens(a, ..) => (self.args, a as usize),
                                _ => return Err("variable used at the wrong depth"),
                            },
                            _ => continue,
                        };
                        match t.kind[k] {
                            IDENT => s.push_str(self.names.get(t.data[k])),
                            _ => s.push_str(text_of(self.text, t.start[k]).trim_matches('"')),
                        }
                    }
                    let name = self.names.intern(s.as_bytes());
                    self.out.push(IDENT, u32::MAX / 2, name, self.from);
                }
                T::Concat(_) => {}
            }
        }
        Ok(())
    }
}

pub struct Call<'a> {
    pub def: &'a Tokens,
    pub args: &'a Tokens,
    pub range: std::ops::Range<usize>,
    /// Marks the tokens that this expansion writes.
    pub from: u32,
    /// The name that stands for the defining crate.
    pub krate: u32,
    /// The mark of the definition itself.
    pub home: u32,
}

/// Set in marks that are places in `Session::mixed`.
pub const MIXED: u32 = 1 << 31;

/// Applies the first rule that matches.
pub fn expand(rules: &[Rule], call: &Call, names: &mut Names, text: &mut String, mixed: &mut Vec<(u32, u32)>) -> R<Tokens> {
    debug_assert!(call.args.kind.last() == Some(&EOF));
    let mut m = Matcher { steps: 0, def: call.def, t: call.args, text, fragments: Fragments::new(call.args) };
    for r in rules {
        let mut binds = vec![B::None; r.vars];
        let mut p = call.range.start;
        let end = call.range.end;
        if !m.run(&r.pattern, &mut p, end, &mut binds) || p != end {
            if !r.unsure {
                continue;
            }
            binds.fill(B::None);
            m.steps = 0;
            if !m.seek(&r.pattern, call.range.start, end, &mut binds, &mut |_, p, _| p == end) {
                continue;
            }
        }
        let mut w = Writer {
            def: call.def,
            args: call.args,
            names,
            text,
            out: Out::default(),
            from: call.from,
            krate: call.krate,
            index: vec![],
            home: call.home,
            marks: vec![],
            mixed,
        };
        w.run(&r.body, &mut binds.iter().collect())?;
        w.out.t.end(u32::MAX);
        return Ok(w.out.t);
    }
    Err("no rule matches")
}
