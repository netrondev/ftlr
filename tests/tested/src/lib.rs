//! Tests of every kind, some of which fail, for `crates/cargo-ftlr/tests/tested.rs`.

/// ```
/// assert_eq!(tested::half(4), Some(2));
/// ```
pub fn half(n: u32) -> Option<u32> {
    n.is_multiple_of(2).then_some(n / 2)
}

macro_rules! tests_of {
    ($($name:ident: $n:expr => $half:expr;)*) => {
        $(
            #[test]
            fn $name() {
                assert_eq!(super::half($n), $half);
            }
        )*
    };
}

mod r#ref {
    tests_of! { r#in: 2 => Some(1); odd: 3 => None; wrong: 4 => Some(1); }
}

#[cfg_attr(test, test)]
fn only_a_test_here() {
    // Not the function itself, but another of that name.
    fn only_a_test_here() -> u32 {
        8
    }
    assert_eq!(half(only_a_test_here()), Some(4));
}

#[cfg(test)]
mod tests {
    use super::half;

    #[test]
    #[should_panic]
    fn panics() {
        half(1).unwrap();
    }
    #[test]
    #[should_panic(expected = "\"one\" and\ttwo")]
    fn panics_with_a_text() {
        panic!("it was \"one\" and\ttwo");
    }
    #[test]
    #[should_panic = "another text"]
    fn panics_with_the_wrong_text() {
        panic!("this text");
    }
    #[test]
    #[should_panic]
    fn does_not_panic() {}
    #[test]
    #[ignore = "it says \"why\""]
    fn is_ignored() {
        panic!();
    }
    #[test]
    #[cfg_attr(test, ignore)]
    fn is_ignored_here() {
        panic!();
    }
    #[cfg_attr(all(), test, should_panic(expected = "both"))]
    fn has_both_in_one() {
        panic!("both");
    }
    #[test]
    fn gives_a_result() -> Result<(), String> {
        half(1).map(|_| ()).ok_or("nothing".into())
    }
    #[test]
    fn gives_a_code() -> std::process::ExitCode {
        std::process::ExitCode::SUCCESS
    }
    #[::core::prelude::v1::test]
    fn has_a_long_name() {
        println!("this is shown only if it fails");
    }
    #[test]
    fn panics_in_a_thread() {
        let r = std::thread::spawn(|| half(1).unwrap()).join();
        assert!(r.is_err());
    }
    #[cfg(any())]
    #[test]
    fn is_not_there() {}
}
