//! How tokens become text, for `stringify!` and for `to_string` in procedural macros: this file is
//! also a part of `tools/proc_macro`. Programs read this text, so it is what rustc writes.

const WIDTH: isize = 78;
/// What a line has at least, however far in it begins.
const LEAST: isize = 60;

#[derive(Clone, Copy, PartialEq)]
pub enum What {
    /// Whether it is a word of the language.
    Word(bool),
    Sign,
    /// The bracket, or 0 for a group that a macro variable stands for.
    Open(u8),
    Close(u8),
    Other,
}

pub struct Piece {
    pub text: String,
    pub what: What,
    /// It keeps its distance from what follows, unless the two obviously belong together.
    pub alone: bool,
}

enum Print {
    Text(String),
    /// A space, or the end of a line that is indented by so much more.
    Break(isize),
    /// What is indented by so much more, and whether all of its breaks are the same.
    Begin(isize, bool),
    End,
}

pub const SIGNS: [&str; 24] =
    ["<<=", ">>=", "...", "..=", "==", "!=", "<=", ">=", "&&", "||", "+=", "-=", "*=", "/=", "%=", "^=", "&=", "|=", "<<", ">>", "->", "=>", "::", ".."];

/// Those that are not names in any edition, or not in newer ones.
#[rustfmt::skip]
pub const WORDS: [&str; 52] = [
    "_", "abstract", "as", "async", "await", "become", "box", "break", "const", "continue", "crate", "do", "dyn", "else",
    "enum", "extern", "false", "final", "fn", "for", "if", "impl", "in", "let", "loop", "macro", "match", "mod", "move",
    "mut", "override", "priv", "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true",
    "try", "type", "typeof", "unsafe", "unsized", "use", "virtual", "where", "while", "yield",
];

/// The text of all of them.
pub fn text(all: &[Piece]) -> String {
    lines(prints(all))
}

/// Whether there is a space between two pieces when the source does not tell.
fn apart(a: &Piece, b: &Piece) -> bool {
    let sign = |p: &Piece| p.what == What::Sign;
    match (&*a.text, a.what, &*b.text, b.what) {
        (".", What::Sign, ..) if !sign(b) => false,
        ("$", What::Sign, _, What::Word(_)) => false,
        (_, _, "," | ";" | ".", What::Sign) if !sign(a) => false,
        (_, What::Word(false), "!", What::Sign) => false,
        (_, What::Word(false), _, What::Open(b'(')) | ("fn" | "Self" | "pub", What::Word(_), _, What::Open(b'(')) => false,
        ("#", What::Sign, _, What::Open(b'[')) => false,
        _ => true,
    }
}

fn prints(all: &[Piece]) -> Vec<Print> {
    let mut out = vec![];
    // Whether the braces around have spaces inside.
    let mut inside = vec![];
    for (k, p) in all.iter().enumerate() {
        let next = all.get(k + 1);
        match p.what {
            What::Open(c) => {
                if c == b'{' {
                    out.push(Print::Begin(4, true));
                }
                out.push(Print::Text(p.text.clone()));
                let space = c == b'{' && p.alone && next.is_some_and(|n| !matches!(n.what, What::Close(_)));
                if space {
                    out.push(Print::Break(0));
                }
                inside.push(space);
                out.push(Print::Begin(0, false));
                continue;
            }
            What::Close(c) => {
                out.push(Print::End);
                if inside.pop() == Some(true) {
                    out.push(Print::Break(-4));
                }
                out.push(Print::Text(p.text.clone()));
                if c == b'}' {
                    out.push(Print::End);
                }
            }
            _ => out.push(Print::Text(p.text.clone())),
        }
        if let Some(n) = next
            && !matches!(n.what, What::Close(_))
            && if p.alone { apart(p, n) } else { matches!((p.what, n.what), (What::Word(_), What::Word(_))) }
        {
            out.push(Print::Break(0));
        }
    }
    out
}

/// Breaks lines as rustc does, after Oppen's "Prettyprinting".
fn lines(all: Vec<Print>) -> String {
    let width: isize = all.iter().map(|p| if let Print::Text(s) = p { s.len() as isize } else { matches!(p, Print::Break(_)) as isize }).sum();
    if width <= WIDTH {
        return all
            .iter()
            .map(|p| match p {
                Print::Text(s) => s,
                Print::Break(_) => " ",
                _ => "",
            })
            .collect();
    }
    // How far it is from each one to the next break that is not deeper.
    let mut size = vec![0; all.len()];
    let (mut at, mut next) = (width, vec![width]);
    for (k, p) in all.iter().enumerate().rev() {
        match p {
            Print::Text(s) => at -= s.len() as isize,
            Print::Break(_) => {
                at -= 1;
                size[k] = next.last().unwrap() - at;
                *next.last_mut().unwrap() = at;
            }
            Print::End => next.push(*next.last().unwrap()),
            Print::Begin(..) => {
                next.pop();
                size[k] = next.last().unwrap() - at;
            }
        }
    }
    let mut s = String::new();
    // The indent and the breaks of what is too long for a line.
    let mut frames: Vec<Option<(isize, bool)>> = vec![Some((0, false))];
    let (mut space, mut indent, mut blank) = (WIDTH, 0, 0);
    for (p, size) in all.iter().zip(size) {
        match p {
            Print::Text(t) => {
                if !t.is_empty() {
                    s.extend(std::iter::repeat_n(' ', std::mem::take(&mut blank) as usize));
                }
                s += t;
                space -= t.len() as isize;
            }
            Print::Begin(more, same) if size > space => {
                frames.push(Some((indent, *same)));
                indent += more;
            }
            Print::Begin(..) => frames.push(None),
            Print::End => {
                if let Some(Some((old, _))) = frames.pop() {
                    indent = old;
                }
            }
            Print::Break(more) => match frames.last() {
                Some(Some((_, same))) if *same || size > space => {
                    s.push('\n');
                    blank = indent + more;
                    space = (WIDTH - blank).max(LEAST);
                }
                _ => {
                    blank += 1;
                    space -= 1;
                }
            },
        }
    }
    s
}
