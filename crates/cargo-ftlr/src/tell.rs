//! Errors in the form that cargo asks rustc for, which editors read, too.

use std::sync::OnceLock;

#[derive(Default)]
struct Form {
    json: bool,
    colors: bool,
}

static FORM: OnceLock<Form> = OnceLock::new();

/// Takes over what the arguments for rustc say about errors.
pub fn as_asked(args: &[String]) {
    let has = |what: &str| args.iter().any(|a| a.contains(what));
    let json = has("--error-format=json") || args.windows(2).any(|w| w[0] == "--error-format" && w[1] == "json");
    let _ = FORM.set(Form { json, colors: has("diagnostic-rendered-ansi") });
}

/// A place at the start of a message: `src/main.rs:3: ..` or `src/main.rs:3:7: ..`
struct Place<'a> {
    file: &'a str,
    line: usize,
    column: usize,
    /// The line itself.
    text: String,
}

fn place(message: &str) -> Option<(Place<'_>, &str)> {
    let end = message.lines().next()?.find(": ")?;
    let mut parts = message[..end].rsplitn(3, ':');
    let (last, before) = (parts.next()?.parse().ok()?, parts.next()?);
    let (file, line, column) = match (before.parse(), parts.next()) {
        (Ok(line), Some(file)) => (file, line, last),
        (_, None) => (before, last, 1),
        (_, Some(_)) => (&message[..end - last.to_string().len() - 1], last, 1),
    };
    let text = std::fs::read_to_string(file).ok()?.lines().nth(line - 1)?.to_string();
    Some((Place { file, line, column, text }, &message[end + 2..]))
}

fn quoted(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out += "\\\"",
            '\\' => out += "\\\\",
            '\n' => out += "\\n",
            '\t' => out += "\\t",
            c if (c as u32) < 32 => out += &format!("\\u{:04x}", c as u32),
            c => out.push(c),
        }
    }
    out + "\""
}

/// A message of the level `error` or `note`.
fn one(level: &str, message: &str, form: &Form) -> String {
    let message = message.trim_end();
    let (at, what) = match place(message) {
        Some((p, what)) => (Some(p), what),
        None => (None, message),
    };
    let (color, blue, bold, off) = match (form.colors, level) {
        (false, _) => ("", "", "", ""),
        (_, "error") => ("\x1b[1m\x1b[91m", "\x1b[1m\x1b[94m", "\x1b[1m", "\x1b[0m"),
        _ => ("\x1b[1m\x1b[92m", "\x1b[1m\x1b[94m", "\x1b[1m", "\x1b[0m"),
    };
    let mut shown = format!("{color}{level}{off}{bold}: {what}{off}\n");
    if let Some(p) = &at {
        let (number, column) = (p.line.to_string(), if p.column > 1 { format!(":{}", p.column) } else { String::new() });
        let space = " ".repeat(number.len());
        shown += &format!("{space}{blue}-->{off} {}:{number}{column}\n", p.file);
        shown += &format!("{space} {blue}|{off}\n{blue}{number} |{off} {}\n", p.text.trim_end().replace('\t', "    "));
        let before: usize = p.text.chars().take(p.column - 1).map(|c| if c == '\t' { 4 } else { 1 }).sum();
        shown += &match p.column {
            1 => format!("{space} {blue}|{off}\n"),
            _ => format!("{space} {blue}|{off} {}{color}^{off}\n", " ".repeat(before)),
        };
    }
    if !form.json {
        return shown;
    }
    let spans = at.map_or(String::new(), |p| {
        // Without a column it is all of the line.
        let length = p.text.chars().count();
        let first = if p.column > 1 { p.column } else { length - p.text.trim_start().chars().count() + 1 };
        let last = if p.column > 1 { p.column + 1 } else { length + 1 };
        format!(
            "{{\"file_name\":{},\"byte_start\":0,\"byte_end\":0,\"line_start\":{l},\"line_end\":{l},\"column_start\":{first},\"column_end\":{last},\
             \"is_primary\":true,\"text\":[{{\"text\":{},\"highlight_start\":{first},\"highlight_end\":{last}}}],\"label\":null,\
             \"suggested_replacement\":null,\"suggestion_applicability\":null,\"expansion\":null}}",
            quoted(p.file),
            quoted(&p.text),
            l = p.line
        )
    });
    format!(
        "{{\"$message_type\":\"diagnostic\",\"message\":{},\"code\":null,\"level\":\"{level}\",\"spans\":[{spans}],\"children\":[],\"rendered\":{}}}\n",
        quoted(what),
        quoted(&(shown + "\n"))
    )
}

/// Passes on what the compiler wrote, where each message begins with `error: ` or `note: `.
pub fn messages(text: &str) {
    let form = FORM.get_or_init(Form::default);
    let mut all: Vec<(&str, String)> = vec![];
    let mut other = String::new();
    for l in text.lines() {
        if let Some((level, m)) = ["error", "note"].iter().find_map(|n| Some((*n, l.strip_prefix(n)?.strip_prefix(": ")?))) {
            all.push((level, m.to_string()));
        } else if let Some(last) = all.last_mut() {
            last.1 += "\n";
            last.1 += l;
        } else {
            other += l;
            other.push('\n');
        }
    }
    let told: String = all.iter().map(|(level, m)| one(level, m, form)).collect();
    // In one piece, as others write there, too.
    eprint!("{other}{told}");
}

pub fn error(message: &str) {
    eprint!("{}", one("error", message, FORM.get_or_init(Form::default)));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_places() {
        let own = file!();
        // The tests of a package run in its directory.
        let own = own.strip_prefix("crates/cargo-ftlr/").unwrap_or(own);
        let (p, what) = place(&format!("{own}:1:5: some: thing")).map(|(p, w)| ((p.file.to_string(), p.line, p.column), w.to_string())).unwrap();
        assert_eq!((p, &*what), ((own.to_string(), 1, 5), "some: thing"));
        let (p, what) = place(&format!("{own}:3: `x`")).map(|(p, w)| ((p.file.to_string(), p.line, p.column), w.to_string())).unwrap();
        assert_eq!((p, &*what), ((own.to_string(), 3, 1), "`x`"));
        for no in ["no place", "linking failed: 3", "not/there.rs:1: x", ""] {
            assert!(place(no).is_none(), "{no}");
        }
    }
    #[test]
    fn writes_json() {
        let m = one("error", "a \"b\"\n\tc", &Form { json: true, colors: false });
        assert_eq!(
            m,
            "{\"$message_type\":\"diagnostic\",\"message\":\"a \\\"b\\\"\\n\\tc\",\"code\":null,\"level\":\"error\",\"spans\":[],\"children\":[],\
             \"rendered\":\"error: a \\\"b\\\"\\n\\tc\\n\\n\"}\n"
        );
    }
}
