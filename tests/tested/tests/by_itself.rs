fn main() {
    println!("test by_itself with {} arguments ... ok", std::env::args().count() - 1);
    assert_eq!(tested::half(2), Some(1));
}
