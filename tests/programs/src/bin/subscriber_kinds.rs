//! Static and shared trait objects in one enum.

trait Sub: 'static {
    fn a(&self) -> u8 {
        1
    }
    fn m(&self, _: &Metadata<'_>) -> bool {
        true
    }
}
struct Metadata<'a>(&'a u8);
struct N;
impl Sub for N {}
#[derive(Clone)]
enum Kind {
    G(&'static (dyn Sub + Send + Sync)),
    S(std::sync::Arc<dyn Sub + Send + Sync>),
}
impl std::fmt::Debug for Kind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Kind::G(s) => {
                let a = format!("{:p}", s);
                f.debug_tuple("G").field(&a.starts_with("0x")).finish()
            }
            Kind::S(s) => {
                let a = format!("{:p}", s);
                f.debug_tuple("S").field(&(a.len() > 2)).finish()
            }
        }
    }
}
fn main() {
    println!("{:?} {:?}", Kind::G(&N), Kind::S(std::sync::Arc::new(N)));
    println!("{}", N.m(&Metadata(&1)) as u8 + N.a());
}
