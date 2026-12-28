//! What `stringify!` makes of tokens. Programs read this text, so it is what rustc writes: spaces
//! where the source has some, spaces around almost everything that a macro wrote, and lines of 78.
use ftl_syntax::lex::{self, GROUP, IDENT, LIFETIME, TEXT, TYPE_GROUP, Tokens};

use crate::spaces::{Piece, SIGNS, WORDS, What, text};
use crate::{Session, procs, rules};

impl Session {
    pub(crate) fn written_tokens(&self, t: &Tokens, range: std::ops::Range<usize>) -> String {
        text(&self.pieces(t, range))
    }
    fn pieces(&self, t: &Tokens, range: std::ops::Range<usize>) -> Vec<Piece> {
        let mut out: Vec<Piece> = vec![];
        let mut open: Vec<usize> = vec![];
        let group = |what| Piece { text: String::new(), what, alone: true };
        let mut k = range.start;
        while k < range.end {
            while open.last() == Some(&k) {
                open.pop();
                out.push(group(What::Close(0)));
            }
            // A path, an item and the like that a macro variable stands for.
            if let Some(to) = t.whole_at(k)
                && to > k + 1
                && to <= range.end
                && open.last().is_none_or(|&end| to <= end)
            {
                open.push(to);
                out.push(group(What::Open(0)));
            }
            let start = t.start[k] as usize;
            let mut n = 1;
            let (text, what) = match t.kind[k] {
                GROUP | TYPE_GROUP => (String::new(), What::Open(0)),
                lex::END_GROUP => (String::new(), What::Close(0)),
                IDENT => {
                    let name = self.names.get(t.data[k]);
                    let raw = self.text.as_bytes().get(start..start + 2) == Some(b"r#") && !name.starts_with("r#");
                    // `$crate` has the number of the crate here.
                    let name = if name.starts_with("$crate") { "$crate" } else { name };
                    let word = name == "$crate" || WORDS.contains(&name);
                    if t.is_put_in(k) {
                        (if raw { format!("r#{name}") } else { name.to_string() }, What::Other)
                    } else if raw {
                        (format!("r#{name}"), What::Word(false))
                    } else {
                        (name.to_string(), What::Word(word))
                    }
                }
                c @ (b'(' | b'[' | b'{') => ((c as char).to_string(), What::Open(c)),
                c @ (b')' | b']' | b'}') => ((c as char).to_string(), What::Close(c)),
                c if c.is_ascii_punctuation() => {
                    let is = |s: &&&str| s.bytes().enumerate().all(|(j, c)| k + j < range.end && t.kind[k + j] == c && t.start[k + j] as usize == start + j);
                    let sign = SIGNS.iter().find(is).map_or((c as char).to_string(), |s| s.to_string());
                    n = sign.len();
                    (sign, What::Sign)
                }
                LIFETIME => (format!("'{}", self.names.get(t.data[k]).trim_start_matches('\'')), What::Other),
                _ if start >= self.text.len() => {
                    k += 1;
                    continue;
                }
                lex::DOC => (format!("#{}[doc = {}]", if t.data[k] == 1 { "!" } else { "" }, procs::raw(procs::doc_of(&self.text, t.start[k]))), What::Other),
                TEXT if procs::is_comment(&self.text, t.start[k]) => (procs::raw(procs::doc_of(&self.text, t.start[k])), What::Other),
                _ => (rules::text_of(&self.text, t.start[k]).to_string(), What::Other),
            };
            k += n;
            // What follows in the source is only next to it here if a macro did not put something else there.
            let joined = k < range.end && self.is_near(t, k - 1, start + text.len() - t.start[k - 1] as usize);
            let alone = !joined || matches!(what, What::Open(0) | What::Close(0));
            // `#[doc = "text"]` of a comment is all in one place.
            let alone = if out.last().is_some_and(|_| start != 0 && k < range.end && t.start[k] as usize == start) {
                text != "#" && text != "[" && !text.starts_with('r')
            } else {
                alone
            };
            out.push(Piece { text, what, alone });
        }
        out.extend(open.iter().map(|_| group(What::Close(0))));
        out
    }
}
