//! Widths and precisions that are arguments.

fn main() {
    let w = 7;
    println!("{:>w$}|", 1);
    println!("{:>1$}|", 1, 5);
    println!("{:.*}|", 2, 1.23456);
    println!("{:>1$} {:.*}|", 5, 2, 1.23456);
    println!("{:.p$} {:>1$.2$}", 1.5, 8, 3, p = 1);
    println!("{:?}", format_args!("{} {}", 1, "b"));
}
