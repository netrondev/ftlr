//! What a repetition takes may belong to the next round, or to what follows it.
macro_rules! erase {
    ($v:vis trait $t_name:ident => $e:ident {
        $(fn $f:ident(&self $(, $p:ident: $t:ty $(,)?)*) $(-> $r:ty)?;)*
        $(impl $impl_name:path { $(fn $g:ident(&self $(, $q:ident: $u:ty $(,)?)*) $(-> $s:ty)?;)* })*
    }) => {
        println!("{}", stringify!($t_name $e $($f [$($p: $t);*] $($r)?),* | $($impl_name { $($g [$($q: $u);*] $($s)?)* })*));
    };
}
macro_rules! last { ($($a:literal),* $(,)?) => { stringify!($($a)*) }; }
macro_rules! many { ($($($k:ident)? = $v:tt $(,)?),+) => { stringify!($([$($k)? $v])*) }; }
macro_rules! opts { ($($a:ident $(+ $b:ident $(+)?)*)+) => { stringify!($($a [$($b)*])*) }; }
macro_rules! no { ($a:ident $(, $b:ident $(,)?)* ;) => { 1 }; ($($t:tt)*) => { 2 }; }
fn main() {
    erase! {
        pub trait Object => DynObject {
            fn repr(&self) -> Repr;
            fn call(&self, state: &mut State<'_, '_>, args: &[Value]) -> Result<Value, Error>;
            fn method(&self, state: &mut State<'_, '_>, method: &str, args: &[Value],) -> Result<Value, Error>;
            fn none(&self);
            impl fmt::Debug { fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result; }
        }
    }
    println!("{} {}", last!(1, 2, 3), last!(1, 2, 3,));
    println!("{}", many!(a = 1, = 2, b = 3));
    println!("{}", opts!(a + b + + c d + e));
    println!("{} {} {}", no!(a, b, c;), no!(a, b,, c;), no!(a, b, c));
}
