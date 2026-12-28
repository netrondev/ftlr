//! `cfg` in the arguments of `vec!`.

#[derive(Debug)]
struct U(i32);
impl std::str::FromStr for U {
    type Err = String;
    fn from_str(s: &str) -> Result<U, String> {
        s.parse()
            .map(U)
            .map_err(|e: std::num::ParseIntError| e.to_string())
    }
}
fn d() -> Vec<U> {
    vec![
        #[cfg(unix)]
        "1".parse().unwrap(),
        #[cfg(windows)]
        "7".parse().unwrap(),
        "2".parse().unwrap(),
        "3".parse().unwrap(),
    ]
}
fn main() {
    println!("{:?}", d());
    println!(
        "{:?}",
        [
            #[cfg(windows)]
            1,
            #[cfg(unix)]
            2,
            3
        ]
    );
}
