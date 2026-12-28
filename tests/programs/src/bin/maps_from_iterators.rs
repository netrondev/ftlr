//! Maps from iterators.

mod case_1 {
    use std::collections::BTreeMap;
    pub fn main() {
        let n: BTreeMap<i32, char> = [(3, 'x'), (1, 'y')].into_iter().collect();
        println!("{}", n.len());
        println!("{:?}", n.iter().next());
        println!("{}", n.len());
        println!("{:?}", n);
    }
}

mod case_2 {
    use std::collections::BTreeMap;
    pub fn main() {
        let c: Vec<i32> = (0..4).map(|i| i * 3).collect();
        println!("{}", c.len());
        let n: BTreeMap<i32, char> = [(3, 'x'), (1, 'y')].into_iter().collect();
        println!("{} {:?}", n.len(), n);
    }
}

fn main() {
    case_1::main();
    case_2::main();
}
