//! Reading and writing files.

use std::fs;
use std::io::{self, BufRead, Read, Write};
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let p = std::env::temp_dir().join(format!("ftlr-test-{}", std::process::id()));
    {
        let mut f = io::BufWriter::new(fs::File::create(&p)?);
        for i in 0..2000 {
            writeln!(f, "line {i} {}", i * i)?;
        }
    }
    let mut n = 0;
    let mut sum = 0u64;
    for l in io::BufReader::new(fs::File::open(&p)?).lines() {
        let l = l?;
        n += 1;
        sum += l.rsplit(' ').next().unwrap().parse::<u64>()?;
    }
    println!("{n} {sum}");
    let mut s = String::new();
    fs::File::open(&p)?.read_to_string(&mut s)?;
    println!("{}", s.lines().filter(|l| l.contains("77")).count());
    println!("{}", fs::metadata(&p)?.len());
    fs::remove_file(&p)?;
    println!("{:?}", fs::read(&p).map_err(|e| e.kind()));
    println!("{:?}", std::path::Path::new("/a/b.tar.gz").extension());
    let out = std::process::Command::new("echo").arg("child").output()?;
    println!("{:?}", String::from_utf8(out.stdout)?);
    let start = std::time::Instant::now();
    std::thread::sleep(std::time::Duration::from_millis(5));
    println!("{}", start.elapsed().as_millis() >= 5);
    let mut names: Vec<String> = fs::read_dir("/usr/include/linux")?
        .take(400)
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    println!("{}", names.len());
    println!("{:?}", std::env::args().skip(1).collect::<Vec<_>>());
    println!("{:?}", std::env::var("NOT_THERE"));
    io::stdout().flush()?;
    Err("the end".into())
}
