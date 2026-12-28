//! Numbers as arguments of types.

mod case_1 {
    struct F<const X: u32>;
    struct G<const X: i128>;
    trait W {
        fn w() -> u8;
    }
    impl W for F<{ (0xffff_ffff_u32 << 4) + 1 }> {
        fn w() -> u8 {
            2
        }
    }
    pub fn main() {
        println!("{}", F::<0xffff_fff1>::w());
    }
}

mod case_2 {
    struct F<const X: u32>;
    struct G<const X: i128>;
    trait W {
        fn w() -> u8;
    }
    impl W for G<{ -1 << 100 }> {
        fn w() -> u8 {
            3
        }
    }
    pub fn main() {
        println!("{}", G::<{ -1 << 100 }>::w());
    }
}

mod case_3 {
    struct F<const X: u32>;
    struct G<const X: i128>;
    trait W {
        fn w() -> u8;
    }
    impl W for G<-7> {
        fn w() -> u8 {
            3
        }
    }
    pub fn main() {
        println!("{}", G::<-7>::w());
    }
}

mod case_4 {
    struct F<const X: u32>;
    struct G<const X: i128>;
    trait W {
        fn w() -> u8;
    }
    impl<const X: i128> G<X> {
        fn v() -> i128 {
            X
        }
    }
    pub fn main() {
        println!("{} {}", G::<-7>::v(), G::<{ -1 << 100 }>::v());
    }
}

mod case_5 {
    struct H<const X: i32>;
    impl<const X: i32> H<X> {
        fn v() -> i32 {
            X
        }
    }
    trait W {
        fn w() -> u8;
    }
    impl W for H<-7> {
        fn w() -> u8 {
            3
        }
    }
    impl W for H<{ 3 - 5 }> {
        fn w() -> u8 {
            4
        }
    }
    pub fn main() {
        println!(
            "{} {} {} {}",
            H::<-7>::v(),
            H::<{ 3 - 5 }>::v(),
            H::<-7>::w(),
            H::<-2>::w()
        );
    }
}

mod case_6 {
    struct F<const X: u128>;
    trait W {
        fn w() -> u8;
    }
    impl W for F<5> {
        fn w() -> u8 {
            1
        }
    }
    impl W for F<{ 1 << 100 }> {
        fn w() -> u8 {
            2
        }
    }
    pub fn main() {
        println!("{} {}", F::<5>::w(), F::<{ 1 << 100 }>::w());
    }
}

mod case_7 {
    struct F<const X: u128>;
    trait W {
        fn w() -> u8;
    }
    impl W for F<5> {
        fn w() -> u8 {
            1
        }
    }
    impl W for F<{ 5 | 8 }> {
        fn w() -> u8 {
            2
        }
    }
    pub fn main() {
        println!("{} {}", F::<5>::w(), F::<{ 5 | 8 }>::w());
    }
}

mod case_8 {
    struct F<const X: u128>;
    trait W {
        fn w() -> u8;
    }
    impl W for F<5> {
        fn w() -> u8 {
            1
        }
    }
    impl W for F<0x10000000000000000000000000> {
        fn w() -> u8 {
            2
        }
    }
    pub fn main() {
        println!("{} {}", F::<5>::w(), F::<0x10000000000000000000000000>::w());
    }
}

mod case_9 {
    struct F<const X: u128>;
    trait W {
        fn w() -> u8;
    }
    impl W for F<5> {
        fn w() -> u8 {
            1
        }
    }
    impl W for F<{ 1 << 100 }> {
        fn w() -> u8 {
            2
        }
    }
    pub fn main() {
        println!("{} {}", <F<5> as W>::w(), <F<{ 1 << 100 }> as W>::w());
    }
}

mod case_10 {
    struct F<const X: u128>;
    trait W {
        fn w() -> u8;
    }
    impl W for F<5> {
        fn w() -> u8 {
            1
        }
    }
    impl W for F<{ 1 << 100 }> {
        fn w() -> u8 {
            2
        }
    }
    fn g<T: W>() -> u8 {
        T::w()
    }
    pub fn main() {
        println!("{} {}", g::<F<5>>(), g::<F<{ 1 << 100 }>>());
    }
}

mod case_11 {
    struct F<const X: u128>;
    impl<const X: u128> F<X> {
        fn v() -> u128 {
            X
        }
    }
    trait W {
        fn w() -> u128;
    }
    impl W for F<{ 1 << 100 }> {
        fn w() -> u128 {
            Self::v()
        }
    }
    pub fn main() {
        println!("{} {}", F::<{ 1 << 100 }>::v(), F::<{ 1 << 100 }>::w());
    }
}

mod case_12 {
    struct F<const X: u128>;
    trait W {
        fn w() -> u8;
    }
    impl W for F<5> {
        fn w() -> u8 {
            1
        }
    }
    impl W for F<{ (1 << 100) + 0 }> {
        fn w() -> u8 {
            2
        }
    }
    pub fn main() {
        println!("{}", F::<5>::w());
    }
}

mod case_13 {
    struct F<const X: u128>;
    trait W {
        fn w() -> u8;
    }
    impl W for F<{ (1 << 100) + 0 }> {
        fn w() -> u8 {
            2
        }
    }
    impl W for F<5> {
        fn w() -> u8 {
            1
        }
    }
    pub fn main() {
        println!("{}", F::<5>::w());
    }
}

mod case_14 {
    struct F<const X: u128>;
    trait W {
        fn w() -> u8;
    }
    impl W for F<{ u128::MAX }> {
        fn w() -> u8 {
            2
        }
    }
    impl W for F<5> {
        fn w() -> u8 {
            1
        }
    }
    pub fn main() {
        println!("{}", F::<5>::w());
    }
}

mod case_15 {
    struct F<const X: u32>;
    trait W {
        fn w() -> u8;
    }
    impl W for F<{ (0xffff_ffff_u32 << 4) + 1 }> {
        fn w() -> u8 {
            2
        }
    }
    impl W for F<5> {
        fn w() -> u8 {
            1
        }
    }
    struct G<const X: i128>;
    impl W for G<{ -1 << 100 }> {
        fn w() -> u8 {
            3
        }
    }
    impl W for G<{ 1 << 100 }> {
        fn w() -> u8 {
            4
        }
    }
    impl W for G<-7> {
        fn w() -> u8 {
            5
        }
    }
    pub fn main() {
        println!(
            "{} {} {:?}",
            F::<5>::w(),
            F::<0xffff_fff1>::w(),
            [
                G::<{ 1 << 100 }>::w(),
                G::<{ -1 << 100 }>::w(),
                G::<-7>::w()
            ]
        );
    }
}

mod case_16 {
    struct H<const X: i32>;
    impl<const X: i32> H<X> {
        const V: i32 = X;
        fn v() -> i32 {
            X
        }
    }
    struct B<const X: i8>;
    struct Z<const X: bool, const C: char>;
    struct Q<const N: u8>;
    trait W {
        fn w() -> u8;
    }
    const K: i32 = -9;
    const fn neg(x: i32) -> i32 {
        -x * 2
    }
    impl W for H<-7> {
        fn w() -> u8 {
            3
        }
    }
    impl W for H<{ 3 - 5 }> {
        fn w() -> u8 {
            4
        }
    }
    impl W for H<K> {
        fn w() -> u8 {
            5
        }
    }
    impl W for H<{ neg(11) }> {
        fn w() -> u8 {
            6
        }
    }
    impl W for H<{ i32::MIN }> {
        fn w() -> u8 {
            7
        }
    }
    impl W for H<{ !0 << 4 }> {
        fn w() -> u8 {
            8
        }
    }
    impl W for H<{ -17 >> 2 }> {
        fn w() -> u8 {
            9
        }
    }
    impl W for H<{ 200u8 as i8 as i32 }> {
        fn w() -> u8 {
            10
        }
    }
    impl W for B<-128> {
        fn w() -> u8 {
            1
        }
    }
    impl W for B<{ i8::MAX }> {
        fn w() -> u8 {
            2
        }
    }
    impl W for B<{ -1 }> {
        fn w() -> u8 {
            3
        }
    }
    impl W for B<{ if K < 0 { -3 } else { 3 } }> {
        fn w() -> u8 {
            4
        }
    }
    impl W for Z<true, 'x'> {
        fn w() -> u8 {
            1
        }
    }
    impl W for Z<{ !true }, 'x'> {
        fn w() -> u8 {
            2
        }
    }
    impl W for Z<{ K > 0 }, 'y'> {
        fn w() -> u8 {
            3
        }
    }
    impl W for Q<{ 200u8 << 1 }> {
        fn w() -> u8 {
            1
        }
    }
    impl W for Q<{ (200u8 << 1) >> 1 }> {
        fn w() -> u8 {
            2
        }
    }
    impl W for Q<{ !1 }> {
        fn w() -> u8 {
            3
        }
    }
    impl W for Q<{ K as u8 }> {
        fn w() -> u8 {
            4
        }
    }
    pub fn main() {
        println!(
            "{} {} {} {} {} {} {} {}",
            H::<-7>::w(),
            H::<-2>::w(),
            H::<-9>::w(),
            H::<-22>::w(),
            H::<{ -2147483648 }>::w(),
            H::<-16>::w(),
            H::<-5>::w(),
            H::<-56>::w()
        );
        println!(
            "{} {} {}",
            H::<-7>::v(),
            H::<{ neg(4) }>::V,
            H::<{ K - 1 }>::v()
        );
        println!(
            "{} {} {} {}",
            B::<-128>::w(),
            B::<127>::w(),
            B::<-1>::w(),
            B::<-3>::w()
        );
        println!(
            "{} {} {}",
            <Z<true, 'x'>>::w(),
            <Z<false, 'x'>>::w(),
            <Z<false, 'y'>>::w()
        );
        println!(
            "{} {} {} {}",
            Q::<144>::w(),
            Q::<72>::w(),
            Q::<254>::w(),
            Q::<247>::w()
        );
        println!("{}", std::any::type_name::<H<-7>>().len() > 3);
    }
}

mod case_17 {
    const A: u128 = 0x0a000000_00000000_00000000_00000005;
    const B: u128 = B0::new().radix(16).build();
    struct B0 {
        r: u8,
    }
    impl B0 {
        const fn new() -> B0 {
            B0 { r: 10 }
        }
        const fn radix(mut self, r: u8) -> B0 {
            self.r = r;
            self
        }
        const fn build(self) -> u128 {
            (self.r as u128) << 104 | 7
        }
    }
    struct F<const X: u128>;
    impl<const X: u128> F<X> {
        const R: u32 = (X >> 104) as u32 & 0xff;
        fn go(&self) -> (u128, u32) {
            (X, Self::R)
        }
    }
    fn f<const X: u128>() -> u32 {
        ((X >> 104) & 0xff) as u32 + g::<X, { u128::MAX }>()
    }
    fn g<const X: u128, const Y: u128>() -> u32 {
        (X as u32) + (Y >> 127) as u32
    }
    fn i<const N: i128>() -> i128 {
        N
    }
    fn s<const N: i64>() -> i64 {
        N
    }
    fn t<const N: i8>() -> i8 {
        N
    }
    trait W {
        fn w() -> &'static str;
    }
    impl W for F<5> {
        fn w() -> &'static str {
            "five"
        }
    }
    impl W for F<{ 5 | 1 << 100 }> {
        fn w() -> &'static str {
            "big"
        }
    }
    pub fn main() {
        println!(
            "{:x?} {:x?} {:x?}",
            F::<A>.go(),
            F::<B>.go(),
            F::<{ u64::MAX as u128 }>.go()
        );
        println!("{} {}", f::<A>(), f::<B>());
        println!(
            "{} {} {} {}",
            i::<-1>(),
            i::<{ -(1 << 90) }>(),
            s::<-5>(),
            t::<-7>()
        );
        println!("{} {}", F::<5>::w(), F::<{ 5 | 1 << 100 }>::w());
    }
}

fn main() {
    case_1::main();
    case_2::main();
    case_3::main();
    case_4::main();
    case_5::main();
    case_6::main();
    case_7::main();
    case_8::main();
    case_9::main();
    case_10::main();
    case_11::main();
    case_12::main();
    case_13::main();
    case_14::main();
    case_15::main();
    case_16::main();
    case_17::main();
}
