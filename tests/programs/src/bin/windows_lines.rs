//! The lines of this file end as on Windows, which no text sees.
fn main() {
    let text = "one
two \
    three";
    println!(
        "{:?} {:?} {:?}",
        text,
        r"a
b",
        b"c
d"
    );
    println!(
        "{} {}",
        line!(),
        stringify!(a
        b)
    );
}
