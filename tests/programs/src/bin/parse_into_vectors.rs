//! `parse` whose type comes from the function around it.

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
        "1".parse().unwrap(),
        "2".parse().unwrap(),
        "3".parse().unwrap(),
    ]
}
fn main() {
    println!("{:?}", d());
}
