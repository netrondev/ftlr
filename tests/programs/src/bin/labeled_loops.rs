//! `break` and `continue` with labels.

fn main() {
    let mut n = 0;
    'a: loop {
        n += 1;
        if n > 3 {
            break;
        }
        for i in 0..5 {
            if i == 2 {
                println!("c {n}");
                continue 'a;
            }
        }
        println!("no");
    }
    let mut k = 0;
    'b: while k < 3 {
        k += 1;
        for i in 0..3 {
            if i == 1 {
                continue 'b;
            }
            println!("{k} {i}");
        }
        println!("no");
    }
    'c: for x in 0..3 {
        for y in (0..3).rev() {
            if x == y {
                continue 'c;
            }
            println!("{x} {y}");
        }
        println!("no");
    }
}
