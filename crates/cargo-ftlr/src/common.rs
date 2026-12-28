//! Not a test: `ftlr` compiles this into its library image, so that what most programs need of the
//! standard library is ready.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};

static COUNT: AtomicUsize = AtomicUsize::new(0);
static ONCE: OnceLock<String> = OnceLock::new();

fn words(text: &str) -> Vec<String> {
    let mut all: Vec<String> = text.split_whitespace().map(|w| w.trim().to_lowercase()).filter(|w| !w.is_empty()).collect();
    all.sort();
    all.dedup();
    all.extend(text.lines().map(String::from));
    all.extend(text.split(',').map(|s| s.to_string()));
    all.sort_by(|a, b| b.cmp(a));
    all.retain(|w| w.len() > 1);
    all
}

fn numbers(n: usize) -> Result<u64, std::num::ParseIntError> {
    let mut v: Vec<u32> = (0..n as u32).collect();
    v.push(3);
    v.sort_unstable();
    v.iter_mut().for_each(|x| *x += 1);
    let mut w: Vec<usize> = v.iter().map(|&x| x as usize).rev().collect();
    w.extend_from_slice(&[1, 2, 3]);
    w.insert(1, 5);
    w.swap(0, 1);
    w.truncate(9);
    let sum: usize = w.iter().sum::<usize>() + w.iter().copied().max().unwrap_or(0) + w.iter().position(|&x| x == 3).unwrap_or(0);
    let long: Vec<u64> = w.iter().map(|&x| x as u64).collect();
    let bytes: Vec<u8> = long.iter().flat_map(|x| x.to_le_bytes()).collect();
    println!("{:?} {:?} {:?} {:x} {:>8} {:<5} {:08.3} {:?}", v, long, bytes, sum, sum, n as i32, 1.5f64, w.first());
    "12".parse::<u64>().and_then(|x| Ok(x + "7".parse::<u32>()? as u64 + "9".parse::<usize>()? as u64))
}

fn maps(all: &[String]) {
    let mut m: HashMap<String, usize> = HashMap::new();
    let mut s: HashSet<String> = HashSet::with_capacity(4);
    let mut b: BTreeMap<String, String> = BTreeMap::new();
    let mut t: BTreeSet<usize> = BTreeSet::new();
    let mut q: VecDeque<usize> = VecDeque::new();
    for (k, w) in all.iter().enumerate() {
        *m.entry(w.clone()).or_insert(0) += 1;
        s.insert(w.clone());
        b.insert(w.clone(), format!("{k}-{w}"));
        t.insert(k);
        q.push_back(k);
    }
    m.remove("x");
    q.pop_front();
    println!("{:?} {} {:?} {:?} {:?} {}", m.get("a"), s.contains("a"), b, t, q, m.contains_key("b"));
    for (k, v) in &m {
        println!("{k} {v}");
    }
    let small: HashMap<u32, u32> = (0..9).map(|x| (x, x)).collect();
    println!("{}", small.values().sum::<u32>());
}

fn files(path: &Path) -> std::io::Result<()> {
    let mut to: PathBuf = path.join("a").with_extension("txt");
    to.push("b");
    std::fs::write(&to, b"text")?;
    let text = std::fs::read_to_string(&to)?;
    let mut data = vec![];
    std::fs::File::open(&to)?.read_to_end(&mut data)?;
    for line in BufReader::new(std::fs::File::open(&to)?).lines() {
        println!("{}", line?);
    }
    let mut out = BufWriter::new(std::fs::File::create(&to)?);
    writeln!(out, "{} {}", text, data.len())?;
    out.flush()?;
    for e in std::fs::read_dir(path)? {
        let e = e?;
        println!("{} {:?} {}", e.path().display(), e.file_name(), e.metadata()?.len());
    }
    let mut line = String::new();
    std::io::stdin().lock().read_line(&mut line)?;
    std::io::stdout().lock().write_all(line.as_bytes())?;
    eprintln!("{}", String::from_utf8_lossy(&data));
    Err(std::io::Error::new(std::io::ErrorKind::Other, "other"))
}

fn threads() {
    let all: Arc<Mutex<Vec<usize>>> = Arc::new(Mutex::new(vec![]));
    let stop = Arc::new(AtomicBool::new(false));
    let list: Vec<_> = (0..4)
        .map(|k| {
            let (all, stop) = (all.clone(), stop.clone());
            std::thread::spawn(move || {
                all.lock().unwrap().push(k);
                stop.store(true, Ordering::SeqCst);
                COUNT.fetch_add(1, Ordering::Relaxed);
            })
        })
        .collect();
    list.into_iter().for_each(|t| t.join().unwrap());
    let shared = RwLock::new(String::new());
    shared.write().unwrap().push_str("x");
    println!("{:?} {}", all.lock().unwrap(), shared.read().unwrap());
    let (to, from) = std::sync::mpsc::channel::<usize>();
    to.send(1).unwrap();
    println!("{:?}", from.recv());
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let text = args.join(" ");
    let all = words(&text);
    maps(&all);
    match numbers(args.len()) {
        Ok(n) => println!("{n}"),
        Err(e) => eprintln!("{e} {e:?}"),
    }
    if let Err(e) = files(Path::new(&text)) {
        eprintln!("{e} {e:?}");
    }
    threads();
    let any: Box<dyn std::error::Error> = text.clone().into();
    let shared: Rc<str> = Rc::from(text.as_str());
    let start = std::time::Instant::now();
    let mut chars: Vec<char> = text.chars().rev().collect();
    chars.sort();
    let back: String = chars.iter().collect();
    println!("{any} {shared} {:?} {back:?} {}", start.elapsed(), ONCE.get_or_init(|| text.replace("a", "b")));
    println!("{:?} {:?}", std::env::var("HOME"), std::env::var_os("HOME").map(PathBuf::from));
    if text.starts_with("a") || text.contains("b") || text.find('c').is_some() {
        std::process::exit(1);
    }
}
