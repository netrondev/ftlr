//! `{:p}` for trait objects.

trait Sub {
    fn a(&self) -> u8 {
        1
    }
}
struct N;
impl Sub for N {}
enum Kind {
    G(&'static dyn Sub),
    S(std::sync::Arc<dyn Sub + Send + Sync>),
}
fn show(k: &Kind) -> bool {
    match k {
        Kind::S(s) => {
            format!("{:p}", s).len() > 3
                && format!("{:?}", format_args!("{:p}", s)).starts_with("0x")
        }
        Kind::G(s) => format!("{:p}", s).len() > 2,
    }
}
fn main() {
    println!(
        "{} {}",
        show(&Kind::G(&N)),
        show(&Kind::S(std::sync::Arc::new(N)))
    );
    if let Kind::G(s) = Kind::G(&N) {
        println!("{}", s.a());
    }
}
