//! Text with tags, replaced by a closure.

fn r(mut doc: &str, tag: &str, mut f: impl FnMut(&str, &mut String)) -> String {
    let mut out = String::with_capacity(doc.len());
    let tag_start = format!(r"\{tag}{{");
    while let Some(offset) = doc.find(&tag_start) {
        out.push_str(&doc[..offset]);
        let start = offset + tag_start.len();
        let Some(end) = doc[start..].find('}').map(|i| start + i) else {
            unreachable!("found {tag_start} without closing }}")
        };
        let name = &doc[start..end];
        f(name, &mut out);
        doc = &doc[end + 1..];
    }
    out.push_str(doc);
    out
}
fn main() {
    println!(
        "{}",
        r(
            r"a \flag{file} bb \flag{regexp} cc \flag{x} d",
            "flag",
            |n, o| {
                o.push_str("--");
                o.push_str(n);
            }
        )
    );
}
