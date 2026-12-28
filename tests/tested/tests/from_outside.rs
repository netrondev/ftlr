use tested::half;

mod inner {
    #[test]
    fn all_of_them() {
        assert!((0..100).filter(|n| n % 2 == 0).all(|n| super::half(n) == Some(n / 2)));
    }
}

#[test]
fn has_its_files() {
    assert!(std::fs::read_to_string("Cargo.toml").unwrap().contains(env!("CARGO_PKG_NAME")));
}
