//! Format strings, as `core::fmt::Arguments` wants them.

use crate::tree::Show;

/// An argument by place, or by name.
#[derive(Clone, PartialEq, Debug)]
pub enum Arg {
    At(usize),
    Name(String),
}

#[derive(Default)]
struct Spec {
    fill: Option<char>,
    align: Option<u32>,
    flags: u32,
    width: Option<Count>,
    precision: Option<Count>,
}
enum Count {
    Is(u16),
    Arg(Arg),
}

pub struct Format {
    pub template: Vec<u8>,
    /// Whether the template is only text, without the encoding.
    pub plain: bool,
    pub uses: Vec<(usize, Show)>,
}

/// Reads a format string. `place` gives the number of a named argument.
/// Puts arguments that are literals into the text, as rustc does: `panic!("{}", 1)` then has a text that is
/// known. `literal` gets the number or name of an argument.
pub fn inline(s: &str, literal: impl Fn(Result<usize, &str>) -> Option<String>) -> Option<String> {
    let (mut out, mut next, mut any) = (String::new(), 0, false);
    let mut rest = s;
    while let Some(k) = rest.find(['{', '}']) {
        out += &rest[..k];
        rest = &rest[k..];
        if rest.starts_with("{{") || rest.starts_with("}}") {
            out += &rest[..2];
            rest = &rest[2..];
            continue;
        }
        let end = rest.find('}').filter(|_| rest.starts_with('{'))?;
        let (name, how) = rest[1..end].split_once(':').unwrap_or((&rest[1..end], ""));
        rest = &rest[end + 1..];
        // Takes two arguments.
        if how.contains(".*") {
            return None;
        }
        let name = name.trim();
        let arg = if name.is_empty() {
            next += 1;
            Ok(next - 1)
        } else {
            name.parse().map_err(|_| name)
        };
        if how.trim().is_empty()
            && let Some(text) = literal(arg)
        {
            out += &text.replace('{', "{{").replace('}', "}}");
            any = true;
            continue;
        }
        out += &match arg {
            Ok(k) => format!("{{{k}:{how}}}"),
            Err(n) => format!("{{{n}:{how}}}"),
        };
    }
    any.then(|| out + rest)
}

pub fn parse(s: &str, mut place: impl FnMut(&str) -> Option<usize>) -> Option<Format> {
    let mut out: Vec<u8> = vec![];
    let mut uses: Vec<(usize, Show)> = vec![];
    let mut text = String::new();
    let mut next = 0;
    let mut implicit = 0;
    let c: Vec<char> = s.chars().collect();
    let mut k = 0;
    while k < c.len() {
        if (c[k] == '{' || c[k] == '}') && c.get(k + 1) == Some(&c[k]) {
            text.push(c[k]);
            k += 2;
            continue;
        }
        if c[k] != '{' {
            text.push(c[k]);
            k += 1;
            continue;
        }
        k += 1;
        put_text(&mut out, &mut text);
        let end = k + c[k..].iter().position(|&x| x == '}')?;
        let inner = &c[k..end];
        k = end + 1;
        let (name, spec) = match inner.iter().position(|&x| x == ':') {
            Some(p) => (&inner[..p], &inner[p + 1..]),
            None => (inner, &[][..]),
        };
        let name: String = name.iter().collect::<String>().trim().to_string();
        let (o, show, star) = read(spec)?;
        // `{:.*}` takes the precision from the next argument first.
        let precision = if star {
            next += 1;
            Some(Count::Arg(Arg::At(next - 1)))
        } else {
            o.precision
        };
        let mut find = |a: &Arg| match a {
            Arg::At(k) => Some(*k),
            Arg::Name(n) => place(n),
        };
        let arg = if name.is_empty() {
            next += 1;
            next - 1
        } else {
            find(&arg(&name))?
        };
        let mut put = |a: usize, s: Show| match uses.iter().position(|u| *u == (a, s)) {
            Some(p) => p,
            None => {
                uses.push((a, s));
                uses.len() - 1
            }
        };
        let position = put(arg, show);
        let at = out.len();
        out.push(0xc0);
        let flags = o.fill.unwrap_or(' ') as u32 | o.flags | (o.width.is_some() as u32) << 27 | (precision.is_some() as u32) << 28 | o.align.unwrap_or(3) << 29;
        if flags != 0x6000_0020 {
            out[at] |= 1;
            out.extend(flags.to_le_bytes());
            for (bit, count) in [(1, &o.width), (2, &precision)] {
                let (indirect, v) = match count {
                    None => continue,
                    Some(Count::Is(n)) => (false, *n),
                    Some(Count::Arg(a)) => (true, put(find(a)?, Show::Usize) as u16),
                };
                if indirect || v != 0 {
                    out[at] |= 1 << bit | (indirect as u8) << (bit + 3);
                    out.extend(v.to_le_bytes());
                }
            }
        }
        if position != implicit {
            out[at] |= 1 << 3;
            out.extend((position as u16).to_le_bytes());
        }
        implicit = position + 1;
    }
    if out.is_empty() {
        return Some(Format { template: text.into_bytes(), plain: true, uses });
    }
    put_text(&mut out, &mut text);
    out.push(0);
    Some(Format { template: out, plain: false, uses })
}

fn put_text(out: &mut Vec<u8>, text: &mut String) {
    let mut s = text.as_str();
    while !s.is_empty() {
        let len = s.floor_char_boundary(u16::MAX as usize);
        if len < 0x80 {
            out.push(len as u8);
        } else {
            out.push(0x80);
            out.extend((len as u16).to_le_bytes());
        }
        out.extend(&s.as_bytes()[..len]);
        s = &s[len..];
    }
    text.clear();
}

fn arg(s: &str) -> Arg {
    s.parse().map_or_else(|_| Arg::Name(s.to_string()), Arg::At)
}

/// What follows the `:`; also whether the precision is `*`.
fn read(c: &[char]) -> Option<(Spec, Show, bool)> {
    let mut o = Spec::default();
    let mut k = 0;
    let align = |x: Option<&char>| "<>^".find(*x?).map(|p| p as u32);
    if let Some(a) = align(c.get(1)) {
        (o.fill, o.align, k) = (Some(c[0]), Some(a), 2);
    } else if let Some(a) = align(c.first()) {
        (o.align, k) = (Some(a), 1);
    }
    let mut flag = |k: &mut usize, x: char, bit: u32| {
        if c.get(*k) == Some(&x) {
            o.flags |= 1 << bit;
            *k += 1;
        }
    };
    flag(&mut k, '+', 21);
    flag(&mut k, '-', 22);
    flag(&mut k, '#', 23);
    // `0$` is a width.
    if c.get(k + 1) != Some(&'$') {
        flag(&mut k, '0', 24);
    }
    let count = |k: &mut usize| {
        let from = *k;
        while c.get(*k).is_some_and(|x| x.is_alphanumeric() || *x == '_') {
            *k += 1;
        }
        let word: String = c[from..*k].iter().collect();
        if c.get(*k) == Some(&'$') {
            *k += 1;
            return Some(Count::Arg(arg(&word)));
        }
        let digits = word.chars().take_while(char::is_ascii_digit).count();
        *k = from + digits;
        word[..digits].parse().ok().map(Count::Is)
    };
    o.width = count(&mut k);
    let mut star = false;
    if c.get(k) == Some(&'.') {
        k += 1;
        if c.get(k) == Some(&'*') {
            (star, k) = (true, k + 1);
        } else {
            o.precision = count(&mut k);
        }
    }
    let kind: String = c[k..].iter().collect();
    let show = match kind.trim_end() {
        "" => Show::Display,
        "?" => Show::Debug,
        "x?" => {
            o.flags |= 1 << 25;
            Show::Debug
        }
        "X?" => {
            o.flags |= 1 << 26;
            Show::Debug
        }
        "o" => Show::Octal,
        "x" => Show::LowerHex,
        "X" => Show::UpperHex,
        "p" => Show::Pointer,
        "b" => Show::Binary,
        "e" => Show::LowerExp,
        "E" => Show::UpperExp,
        _ => return None,
    };
    Some((o, show, star))
}

pub use ftl_syntax::lex::unescape;

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs the real `format_args!` on what this makes.
    #[test]
    fn templates() {
        let f = |s: &str| parse(s, |n| (n == "w").then_some(1)).map(|f| (f.template, f.uses));
        assert_eq!(f("a{{b"), Some((b"a{b".to_vec(), vec![])));
        assert_eq!(f("a{}b{0:?}"), Some((b"\x01a\xc0\x01b\xc0\x00".to_vec(), vec![(0, Show::Display), (0, Show::Debug)])));
        let (t, uses) = f("{:>w$.3}").unwrap();
        assert_eq!(uses, [(0, Show::Display), (1, Show::Usize)]);
        assert_eq!(t, [0xc0 | 1 | 2 | 4 | 16, 0x20, 0, 0, 0x38, 1, 0, 3, 0, 0]);
    }

    #[test]
    fn escapes() {
        assert_eq!(
            unescape(
                r#""a\n\x41\u{e9}\
            b""#
            ),
            "a\nA\u{e9}b".as_bytes()
        );
        assert_eq!(unescape(r##"br#"\n"#"##), b"\\n");
    }
}
