//! Tokens. Punctuation is one token per character, whose kind is the character itself; the parser
//! joins characters that touch. That way `>>` needs no splitting in types.

use crate::Error;

pub const EOF: u8 = 0;
pub const IDENT: u8 = 1;
pub const LIFETIME: u8 = 2;
pub const NUMBER: u8 = 3;
/// Strings, characters and their byte and C variants.
pub const TEXT: u8 = 4;
/// `///`, `/** */`, `//!` and `/*! */`: attributes in another form.
pub const DOC: u8 = 5;

/// Around an expression or pattern, and around a type, that a macro put in as a whole. Both end with
/// `END_GROUP`.
pub const GROUP: u8 = 6;
pub const END_GROUP: u8 = 7;
pub const TYPE_GROUP: u8 = 8;

#[derive(Default, Clone)]
pub struct Tokens {
    pub kind: Vec<u8>,
    /// Where the text is, among the text of all files.
    pub start: Vec<u32>,
    /// The name of an identifier or lifetime; the matching bracket's index of a bracket. For
    /// numbers 1 if they end with a dot and 2 if one is inside; 1 for inner documentation.
    pub data: Vec<u32>,
    /// The expansion that wrote each token, for hygiene; empty if all are from a file.
    pub from: Vec<u32>,
    /// Where macro variables such as `$p:path` begin and end: another macro sees them as one tree.
    /// Also where a single token is what a variable like `$e:expr` stands for.
    /// By the beginning, and what is outside comes first.
    pub whole: Vec<(u32, u32)>,
}

impl Tokens {
    /// Whether an `$x:ident` of a macro stands for this name, which only its text shows.
    pub fn is_put_in(&self, k: usize) -> bool {
        let at = self.whole.partition_point(|w| w.0 < k as u32);
        self.whole[at..].iter().take_while(|w| w.0 == k as u32).any(|w| w.1 == k as u32)
    }
    /// The end of the outermost macro variable that begins at a token.
    pub fn whole_at(&self, k: usize) -> Option<usize> {
        self.all_at(k).next().filter(|&to| to > k + 1)
    }
    /// The ends of all that begin at a token.
    pub fn all_at(&self, k: usize) -> impl Iterator<Item = usize> {
        let at = self.whole.partition_point(|w| w.0 < k as u32);
        self.whole[at..].iter().take_while(move |w| w.0 == k as u32).map(|w| w.1 as usize).filter(move |&to| to > k)
    }
    /// The expansion that wrote a token; 0 if it is from a file.
    pub fn from(&self, k: u32) -> u32 {
        self.from.get(k as usize).copied().unwrap_or(0)
    }
    pub fn len(&self) -> usize {
        self.kind.len()
    }
    pub fn is_empty(&self) -> bool {
        self.kind.is_empty()
    }
    /// Whether tokens `k` and `k + 1` are characters that touch.
    pub fn joint(&self, k: usize) -> bool {
        // The marks for the end may be at the largest number.
        self.start[k].wrapping_add(1) == self.start[k + 1]
    }
    /// Enough that the parser can look ahead without a check.
    pub fn end(&mut self, at: u32) {
        for _ in 0..4 {
            self.kind.push(EOF);
            self.start.push(at);
            self.data.push(0);
        }
    }
}

/// Interned names. The keywords come first, so that their numbers are constants.
pub struct Names {
    table: Vec<u32>,
    ends: Vec<u32>,
    hashes: Vec<u32>,
    text: Vec<u8>,
}

macro_rules! keywords {
    ($($name:ident)*) => {
        #[allow(non_upper_case_globals)]
        pub mod kw {
            #[repr(u32)]
            #[allow(non_camel_case_types, clippy::upper_case_acronyms)]
            enum E { $($name),* }
            $(pub const $name: u32 = E::$name as u32;)*
            pub const ALL: &[&str] = &[$(stringify!($name)),*];
        }
    };
}
// `Self_` and the like stand for the words that cannot be identifiers here. Those up to `while_`
// are reserved in every edition.
keywords! {
    as_ break_ const_ continue_ crate_ else_ enum_ extern_ false_ fn_ for_ if_ impl_ in_ let_ loop_
    match_ mod_ move_ mut_ pub_ ref_ return_ self_ Self_ static_ struct_ super_ trait_ true_ type_
    unsafe_ use_ where_ while_
    async_ await_ dyn_ try_ gen_ union_ auto_ default_ final_ safe_ macro_ macro_rules_ raw_ box_ yield_
    become_ do_ yeet_ macro_use_ builtin_ offset_of_ k_ underscore_
}

impl Default for Names {
    fn default() -> Self {
        let mut n = Names { table: vec![0; 1 << 12], ends: vec![0], hashes: vec![], text: vec![] };
        for k in kw::ALL {
            let k = k.strip_suffix('_').unwrap();
            n.intern(if k == "underscore" { b"_" } else { k.as_bytes() });
        }
        n
    }
}

impl Names {
    pub fn get(&self, k: u32) -> &str {
        std::str::from_utf8(self.bytes(k)).unwrap()
    }
    fn bytes(&self, k: u32) -> &[u8] {
        &self.text[self.ends[k as usize] as usize..self.ends[k as usize + 1] as usize]
    }
    pub fn len(&self) -> usize {
        self.hashes.len()
    }
    pub fn is_empty(&self) -> bool {
        false
    }
    fn hash(s: &[u8]) -> u32 {
        let mut h = s.len() as u64;
        let (words, rest) = s.as_chunks::<8>();
        for w in words {
            h = (h.rotate_left(5) ^ u64::from_le_bytes(*w)).wrapping_mul(0x517c_c1b7_2722_0a95);
        }
        let mut last = 0;
        for &b in rest {
            last = last << 8 | b as u64;
        }
        h = (h.rotate_left(5) ^ last).wrapping_mul(0x517c_c1b7_2722_0a95);
        (h >> 32) as u32
    }
    /// The name's number, or the free place in the table for it.
    fn slot(&self, s: &[u8], h: u32) -> Result<u32, usize> {
        let mut at = h as usize & (self.table.len() - 1);
        loop {
            match self.table[at] {
                0 => return Err(at),
                k if self.hashes[k as usize - 1] == h && self.bytes(k - 1) == s => return Ok(k - 1),
                _ => at = (at + 1) & (self.table.len() - 1),
            }
        }
    }
    /// Makes room for more: one `part`th of what there is.
    pub fn reserve(&mut self, part: usize) {
        self.ends.reserve(self.ends.len() / part);
        self.hashes.reserve(self.hashes.len() / part);
        self.text.reserve(self.text.len() / part);
    }
    /// The number of a name that some text has.
    pub fn find(&self, s: &[u8]) -> Option<u32> {
        self.slot(s, Self::hash(s)).ok()
    }
    pub fn intern(&mut self, s: &[u8]) -> u32 {
        let h = Self::hash(s);
        let at = match self.slot(s, h) {
            Ok(k) => return k,
            Err(at) => at,
        };
        self.hashes.push(h);
        self.text.extend_from_slice(s);
        self.ends.push(self.text.len() as u32);
        self.table[at] = self.hashes.len() as u32;
        if self.hashes.len() * 2 > self.table.len() {
            let size = self.table.len() * 4;
            self.table = vec![0; size];
            for (k, h) in self.hashes.iter().enumerate() {
                let mut at = *h as usize & (size - 1);
                while self.table[at] != 0 {
                    at = (at + 1) & (size - 1);
                }
                self.table[at] = k as u32 + 1;
            }
        }
        self.hashes.len() as u32 - 1
    }
}

const START: u8 = 1;
const DIGIT: u8 = 2;
const SPACE: u8 = 4;
/// What each byte can be. All of UTF-8's multi-byte sequences count as letters.
const CLASS: [u8; 256] = {
    let mut t = [0; 256];
    let mut k = 0;
    while k < 256 {
        let b = k as u8;
        t[k] = if b.is_ascii_alphabetic() || b == b'_' || b >= 128 {
            START
        } else if b.is_ascii_digit() {
            DIGIT
        } else if b.is_ascii_whitespace() || b == 11 {
            SPACE
        } else {
            0
        };
        k += 1;
    }
    t
};

/// A number as `concat!` writes it: `0x10_u8` is `16`, and `4f32` is `4`.
pub fn plain_number(s: &str) -> String {
    let s = s.replace('_', "");
    let (digits, radix) = match s.get(..2) {
        Some("0x") => (&s[2..], 16),
        Some("0o") => (&s[2..], 8),
        Some("0b") => (&s[2..], 2),
        _ => (&s[..], 10),
    };
    let suffixes = ["i8", "i16", "i32", "i64", "i128", "isize", "u8", "u16", "u32", "u64", "u128", "usize"];
    let suffix = suffixes.iter().find(|x| digits.ends_with(**x)).map_or(0, |x| x.len());
    if let Ok(n) = u128::from_str_radix(&digits[..digits.len() - suffix], radix) {
        return n.to_string();
    }
    let float = ["f16", "f32", "f64", "f128"].iter().find_map(|x| s.strip_suffix(x));
    float.unwrap_or(&s).into()
}

/// `base` is where this file's text starts among the text of all files.
pub fn lex(src: &str, base: u32, names: &mut Names) -> Result<Tokens, Error> {
    let s = src.as_bytes();
    // Looking past the end gives 0, which is no part of any token.
    let at = |p: usize| s.get(p).copied().unwrap_or(0);
    // Spaces that are not in ASCII: a new line, marks for the direction, separators.
    let space = |p: usize| match at(p) {
        0xc2 if at(p + 1) == 0x85 => 2,
        0xe2 if at(p + 1) == 0x80 && matches!(at(p + 2), 0x8e | 0x8f | 0xa8 | 0xa9) => 3,
        _ => 0,
    };
    let word = |mut p: usize| {
        while CLASS[at(p) as usize] & (START | DIGIT) != 0 && (at(p) < 0xc2 || space(p) == 0) {
            p += 1;
        }
        p
    };
    let quoted = |mut p: usize, q: u8| {
        let from = p;
        loop {
            match at(p) {
                b'\\' => p += 2,
                b if b == q => return Ok(word(p + 1)),
                0 if p >= s.len() => return Err(Error { at: from as u32, what: "the end of this text is missing" }),
                _ => p += 1,
            }
        }
    };
    let mut t = Tokens::default();
    let guess = s.len() / 4 + 8;
    t.kind.reserve(guess);
    t.start.reserve(guess);
    t.data.reserve(guess);
    let mut open: Vec<u32> = vec![];
    let mut p = if s.starts_with(b"\xef\xbb\xbf") { 3 } else { 0 };
    if s[p..].starts_with(b"#!") && !src[p + 2..].trim_start().starts_with('[') {
        p = s.iter().position(|&b| b == b'\n').unwrap_or(s.len());
    }
    loop {
        while CLASS[at(p) as usize] == SPACE {
            p += 1;
        }
        let b = at(p);
        if b >= 0xc2 && space(p) > 0 {
            p += space(p);
            continue;
        }
        let from = p;
        let err = |what| Err(Error { at: from as u32, what });
        let mut data = 0;
        let kind = match b {
            0 if p >= s.len() => break,
            b'/' if at(p + 1) == b'/' => {
                p = s[p..].iter().position(|&b| b == b'\n').map_or(s.len(), |n| p + n);
                let doc = at(from + 2) == b'!' || (at(from + 2) == b'/' && at(from + 3) != b'/');
                if !doc {
                    continue;
                }
                data = (at(from + 2) == b'!') as u32;
                DOC
            }
            b'/' if at(p + 1) == b'*' => {
                let mut depth = 0;
                loop {
                    match (at(p), at(p + 1)) {
                        (b'/', b'*') => {
                            depth += 1;
                            p += 2;
                        }
                        (b'*', b'/') => {
                            depth -= 1;
                            p += 2;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ if p >= s.len() => return err("the end of this comment is missing"),
                        _ => p += 1,
                    }
                }
                let doc = at(from + 2) == b'!' || (at(from + 2) == b'*' && at(from + 3) != b'*' && p - from > 4);
                if !doc {
                    continue;
                }
                data = (at(from + 2) == b'!') as u32;
                DOC
            }
            b'"' => {
                p = quoted(p + 1, b'"')?;
                TEXT
            }
            b'\'' => {
                let len = match at(p + 1) {
                    0..=127 => 1,
                    128..=223 => 2,
                    224..=239 => 3,
                    _ => 4,
                };
                if at(p + 1) == b'\\' || at(p + 1 + len) == b'\'' {
                    p = if at(p + 1) == b'\\' { quoted(p + 1, b'\'')? } else { word(p + 2 + len) };
                    TEXT
                } else if CLASS[at(p + 1) as usize] == START {
                    let raw = s[p + 1..].starts_with(b"r#") && CLASS[at(p + 3) as usize] == START;
                    p = word(p + 1 + 2 * raw as usize);
                    data = names.intern(&s[from..p]);
                    LIFETIME
                } else {
                    return err("a stray quote");
                }
            }
            _ if CLASS[b as usize] == START => {
                p = word(p);
                let w = &s[from..p];
                let q = at(p);
                if (q == b'"' || q == b'#') && matches!(w, b"r" | b"br" | b"cr") {
                    let hashes = s[p..].iter().take_while(|&&b| b == b'#').count();
                    if at(p + hashes) == b'"' {
                        p += hashes + 1;
                        loop {
                            match s[p.min(s.len())..].iter().position(|&b| b == b'"') {
                                None => return err("the end of this text is missing"),
                                Some(n) => p += n + 1,
                            }
                            if s[p..].iter().take(hashes).filter(|&&b| b == b'#').count() == hashes {
                                break;
                            }
                        }
                        p = word(p + hashes);
                        TEXT
                    } else if hashes == 1 && w == b"r" && CLASS[at(p + 1) as usize] == START {
                        p = word(p + 1);
                        // `r#type` is a name of its own; `r#name` is the same as `name`. `gen` is a
                        // name in older crates, which newer ones write as `r#gen`.
                        let k = names.intern(&s[from + 2..p]);
                        data = if k < kw::ALL.len() as u32
                            && !matches!(
                                k,
                                kw::union_
                                    | kw::auto_
                                    | kw::default_
                                    | kw::safe_
                                    | kw::macro_rules_
                                    | kw::raw_
                                    | kw::yeet_
                                    | kw::macro_use_
                                    | kw::builtin_
                                    | kw::offset_of_
                                    | kw::k_
                                    | kw::gen_
                            ) {
                            names.intern(&s[from..p])
                        } else {
                            k
                        };
                        IDENT
                    } else {
                        data = names.intern(w);
                        IDENT
                    }
                } else if (q == b'"' && matches!(w, b"b" | b"c")) || (q == b'\'' && w == b"b") {
                    p = quoted(p + 1, q)?;
                    TEXT
                } else {
                    data = names.intern(w);
                    IDENT
                }
            }
            b'0'..=b'9' => {
                let radix = b == b'0' && matches!(at(p + 1), b'x' | b'o' | b'b');
                let digits = |mut p: usize| {
                    while matches!(at(p), b'0'..=b'9' | b'_') {
                        p += 1;
                    }
                    p
                };
                if !radix {
                    p = digits(p);
                    // `self.0.$name` in a macro
                    if at(p) == b'.' && !matches!(at(p + 1), b'.' | b'$') && CLASS[at(p + 1) as usize] != START {
                        p = digits(p + 1);
                    }
                    if matches!(at(p), b'e' | b'E') {
                        let sign = matches!(at(p + 1), b'+' | b'-') as usize;
                        if at(p + 1 + sign).is_ascii_digit() || at(p + 1) == b'_' {
                            p += 1 + sign;
                        }
                    }
                }
                if let Some(k) = s[from..p].iter().position(|&b| b == b'.') {
                    data = if from + k + 1 == p { 1 } else { 2 };
                }
                p = word(p);
                NUMBER
            }
            b'(' | b'[' | b'{' => {
                open.push(t.kind.len() as u32);
                p += 1;
                b
            }
            b')' | b']' | b'}' => {
                let Some(o) = open.pop() else { return err("this bracket was never opened") };
                let want = match t.kind[o as usize] {
                    b'(' => b')',
                    b'[' => b']',
                    _ => b'}',
                };
                if b != want {
                    return err("this bracket does not match the one it closes");
                }
                t.data[o as usize] = t.kind.len() as u32;
                data = o;
                p += 1;
                b
            }
            b'!' | b'#' | b'$' | b'%' | b'&' | b'*' | b'+' | b',' | b'-' | b'.' | b'/' | b':' | b';' | b'<' | b'=' | b'>' | b'?' | b'@' | b'^' | b'|'
            | b'~' => {
                p += 1;
                b
            }
            _ => return err("no token starts with this character"),
        };
        t.kind.push(kind);
        t.start.push(base + from as u32);
        t.data.push(data);
    }
    if let Some(&o) = open.last() {
        return Err(Error { at: t.start[o as usize] - base, what: "this bracket is never closed" });
    }
    t.end(base + s.len() as u32);
    Ok(t)
}

/// What a string, byte string or C string literal stands for.
pub fn unescape(s: &str) -> Vec<u8> {
    let quote = s.find(['"', '\'']).unwrap_or(0);
    let raw = s[..quote].contains('r');
    let end = s.rfind(['"', '\'']).unwrap_or(s.len());
    let mut out = vec![];
    let mut c = s[quote + 1..end].chars().peekable();
    while let Some(x) = c.next() {
        if x == '\r' && c.peek() == Some(&'\n') {
            continue;
        }
        if x != '\\' || raw {
            out.extend(x.encode_utf8(&mut [0; 4]).bytes());
            continue;
        }
        match c.next() {
            Some('n') => out.push(b'\n'),
            Some('r') => out.push(b'\r'),
            Some('t') => out.push(b'\t'),
            Some('0') => out.push(0),
            Some('x') => {
                let v: String = c.by_ref().take(2).collect();
                out.push(u8::from_str_radix(&v, 16).unwrap_or(0));
            }
            Some('u') => {
                let v: String = c.by_ref().skip(1).take_while(|&x| x != '}').filter(|&x| x != '_').collect();
                let x = u32::from_str_radix(&v, 16).ok().and_then(char::from_u32).unwrap_or('?');
                out.extend(x.encode_utf8(&mut [0; 4]).bytes());
            }
            Some('\n' | '\r') => while c.next_if(|x| x.is_ascii_whitespace()).is_some() {},
            Some(x) => out.extend(x.encode_utf8(&mut [0; 4]).bytes()),
            None => {}
        }
    }
    out
}
