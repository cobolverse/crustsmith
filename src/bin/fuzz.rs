//! End-to-end fuzz: generate -> structural check -> GnuCOBOL compile -> run.
//!
//! On the first failure the program is minimized (statements removed while the
//! failure persists) and the smallest reproducer is written to <work>/<pid>.min.cbl.
//!
//! Usage:
//!   crustsmith-fuzz [N] [start] [--gnucobol <root>] [--std <dialect>] [--known-bugs]
//!   crustsmith-fuzz --minimize <file.cbl> [--gnucobol <root>] [--std <dialect>]
//!
//! N defaults to 100, start to 1. The GnuCOBOL install root (the directory
//! containing bin/cobc.exe) is taken from --gnucobol or $GNUCOBOL_ROOT; if
//! neither is set, `cobc` must be on PATH. --std is forwarded to cobc as
//! -std=<dialect> (e.g. cobol2002, cobol2014, ibm-mfe, default).

use crustsmith::exec::run_with_timeout;
use crustsmith::reduce::minimize;
use crustsmith::{check_program, Cobsmith, Dialect};
use rand::{Rng, SeedableRng};
use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

/// Which stage a program failed at, so minimization preserves the failure mode.
#[derive(Clone, Copy, PartialEq, Debug)]
enum FailMode {
    Compile,
    Run,
}

struct Harness {
    cobc: PathBuf,
    env: HashMap<OsString, OsString>,
    work: PathBuf,
    std_flag: Option<String>,
}

impl Harness {
    fn new(root: Option<String>, std_flag: Option<String>) -> Harness {
        let (cobc, env) = match &root {
            Some(r) => {
                let bin = Path::new(r).join("bin").join("cobc.exe");
                if !bin.exists() {
                    eprintln!("no cobc.exe under {}", r);
                    std::process::exit(2);
                }
                let mut env: HashMap<OsString, OsString> = std::env::vars_os().collect();
                // Windows env keys are case-insensitive; collapse to one PATH.
                let path_key = env
                    .keys()
                    .find(|k| k.to_string_lossy().to_uppercase() == "PATH")
                    .cloned()
                    .unwrap_or_else(|| OsString::from("Path"));
                let old = env.remove(&path_key).unwrap_or_default();
                let mut new_path = Path::new(r).join("bin").to_string_lossy().to_string();
                if !old.is_empty() {
                    new_path.push(';');
                    new_path.push_str(&old.to_string_lossy());
                }
                env.insert(path_key, OsString::from(new_path));
                env.insert("COB_CONFIG_DIR".into(), OsString::from(format!("{}/share/gnucobol/config", r)));
                env.insert("COB_COPY_DIR".into(), OsString::from(format!("{}/share/gnucobol/copy", r)));
                env.insert("COB_LIBRARY_PATH".into(), OsString::from(format!("{}/lib", r)));
                (bin, env)
            }
            None => (
                PathBuf::from("cobc"),
                std::env::vars_os().collect::<HashMap<_, _>>(),
            ),
        };
        let work = std::env::temp_dir().join(format!("crustfuzz-{}", std::process::id()));
        std::fs::create_dir_all(&work).expect("cannot create work dir");
        Harness { cobc, env, work, std_flag }
    }

    fn compile(&self, tag: &str, text: &str) -> Result<(), String> {
        let cbl = self.work.join(format!("{}.cbl", tag));
        std::fs::write(&cbl, text).expect("write cbl");
        let exe = self.work.join(format!("{}.exe", tag));
        let mut c = Command::new(&self.cobc);
        c.arg("-x");
        if let Some(s) = &self.std_flag {
            c.arg(format!("-std={}", s));
        }
        c.arg("-o").arg(&exe).arg(&cbl);
        c.env_clear();
        for (k, v) in &self.env {
            c.env(k, v);
        }
        c.current_dir(&self.work);
        let out = run_with_timeout(&mut c, Duration::from_secs(120))
            .map_err(|e| format!("cannot run cobc: {}", e))?;
        if out.timed_out() {
            return Err("compile timed out".to_string());
        }
        if !out.success() {
            return Err(format!("{}{}", out.stdout_text(), out.stderr_text()));
        }
        Ok(())
    }

    fn run(&self, tag: &str) -> Result<(), String> {
        let exe = self.work.join(format!("{}.exe", tag));
        let mut r = Command::new(&exe);
        r.env_clear();
        for (k, v) in &self.env {
            r.env(k, v);
        }
        r.current_dir(&self.work);
        match run_with_timeout(&mut r, Duration::from_secs(15)) {
            Ok(out) if out.success() => Ok(()),
            Ok(out) => Err(format!("{}: {}", out.describe(), out.stderr_text())),
            Err(e) => Err(format!("cannot run program: {}", e)),
        }
    }

    /// Structural check + compile + run. Ok(()) if fully clean.
    fn verify(&self, tag: &str, text: &str) -> Result<(), (FailMode, String)> {
        if let Some(err) = check_program(text) {
            return Err((FailMode::Compile, format!("structural: {}", err)));
        }
        if let Err(e) = self.compile(tag, text) {
            return Err((FailMode::Compile, e));
        }
        if let Err(e) = self.run(tag) {
            return Err((FailMode::Run, e));
        }
        Ok(())
    }
}

/// Does `text` still fail in the same way as `mode`?
fn fails_like(h: &Harness, tag: &str, text: &str, mode: FailMode) -> bool {
    match h.verify(tag, text) {
        Ok(()) => false,
        Err((m, _)) => match mode {
            FailMode::Compile => m == FailMode::Compile,
            FailMode::Run => m == FailMode::Run,
        },
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut n: usize = 100;
    let mut start: u64 = 1;
    let mut gnucobol_root: Option<String> = None;
    let mut std_flag: Option<String> = None;
    let mut known_bugs = false;
    let mut minimize_file: Option<String> = None;
    let mut nums: Vec<usize> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--gnucobol" => {
                gnucobol_root = Some(args[i + 1].clone());
                i += 2;
            }
            "--known-bugs" => {
                known_bugs = true;
                i += 1;
            }
            "--std" => {
                std_flag = Some(args[i + 1].clone());
                i += 2;
            }
            "--minimize" => {
                minimize_file = Some(args[i + 1].clone());
                i += 2;
            }
            _ => {
                if let Ok(v) = args[i].parse::<usize>() {
                    nums.push(v);
                }
                i += 1;
            }
        }
    }
    if let Some(v) = nums.first() {
        n = *v;
    }
    if let Some(v) = nums.get(1) {
        start = *v as u64;
    }
    if gnucobol_root.is_none() {
        gnucobol_root = std::env::var("GNUCOBOL_ROOT").ok();
    }

    let dialect = Dialect::from_std(std_flag.as_deref());
    let h = Harness::new(gnucobol_root, std_flag);

    // ---- minimize mode ----
    if let Some(f) = minimize_file {
        let text = std::fs::read_to_string(&f).expect("cannot read input .cbl");
        let tag = "minbase";
        let mode = match h.verify(tag, &text) {
            Ok(()) => {
                println!("program does NOT fail; nothing to minimize.");
                return;
            }
            Err((m, d)) => {
                println!("input fails at {:?}: {}", m, d.trim());
                m
            }
        };
        println!("minimizing... (this compiles many candidate programs)");
        let mut k = 0u64;
        let small = minimize(&text, 400, |cand| {
            k += 1;
            fails_like(&h, &format!("min{}", k), cand, mode)
        });
        let out_path = Path::new(&f).with_extension("min.cbl");
        std::fs::write(&out_path, &small).expect("write min.cbl");
        let before = text.lines().count();
        let after = small.lines().count();
        println!("wrote {} ({} -> {} lines)", out_path.display(), before, after);
        return;
    }

    // ---- fuzz mode ----
    let mut ok = 0usize;
    let mut cfail = 0usize;
    let mut rfail = 0usize;
    let mut minimized_done = false;
    for idx in 0..n {
        let seed = start + idx as u64;
        let mut rng = rand::rngs::StdRng::seed_from_u64(seed ^ 0x5EED_1234_5678_9ABC);
        let stmts = rng.random_range(20..80) as i32;
        let tables = rng.random_bool(0.8);
        let files = rng.random_bool(0.85);
        let mut gen = Cobsmith::new(seed, stmts, tables, files, true, true, true, true)
            .with_dialect(dialect)
            .with_known_bugs(known_bugs);
        let tail = gen.rand_tail();
        let pid = format!("COBRAND-{:08}-{}", seed, tail);
        let text = gen.generate(&pid, &format!("crustsmith fuzz seed={} stmts={} files={}", seed, stmts, files));
        match h.verify(&format!("p{}", seed), &text) {
            Ok(()) => {
                ok += 1;
            }
            Err((mode, detail)) => {
                if mode == FailMode::Compile {
                    cfail += 1;
                } else {
                    rfail += 1;
                }
                eprintln!("seed {} FAIL ({:?}): {}", seed, mode, detail.trim());
                if !minimized_done {
                    eprintln!("minimizing seed {}...", seed);
                    let mut k = 0u64;
                    let small = minimize(&text, 400, |cand| {
                        k += 1;
                        fails_like(&h, &format!("min{}", k), cand, mode)
                    });
                    let min_path = h.work.join(format!("{}.min.cbl", pid));
                    std::fs::write(&min_path, &small).expect("write min.cbl");
                    eprintln!("  minimal reproducer: {} ({} lines)", min_path.display(), small.lines().count());
                    minimized_done = true;
                }
            }
        }
    }
    println!("{} seeds: {} ok, {} compile-fail, {} run-fail", n, ok, cfail, rfail);
    println!("work dir: {}", h.work.display());
    if cfail + rfail > 0 {
        std::process::exit(1);
    }
}
