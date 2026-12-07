//! `sqp` — sq-qplane command line.
//!
//! sqp gen-surface D ROUNDS z|x NOISE P      Stim-dialect circuit on stdout
//! sqp gen-rep D ROUNDS NOISE P              (NOISE: none | cc | phenom | circuit)
//! sqp dem FILE                              decomposed detector error model
//! sqp single-fault FILE                     decode every single fault with UF
//! sqp sample-dets FILE SHOTS SEED OUTPREFIX writes OUTPREFIX.dets.b8 / .obs.b8
//! sqp sample-meas FILE SHOTS SEED OUT       frame-sampled measurements, b8
//! sqp sample-meas-tableau FILE SHOTS SEED OUT   same with the tableau simulator
//! sqp decode FILE DETS.b8 SHOTS             UF predictions, one 0/1 line per shot
//! sqp ler FILE SHOTS SEED                   memory experiment (JSON)
//! sqp stabilizers FILE                      final stabilizer generators of a unitary Clifford circuit
//! sqp sv FILE                               final state (JSON [[re,im],...]); FILE .qasm or Stim dialect
//! sqp mem sv|tableau|frame N                peak RSS for one workload (JSON)
//! sqp bench                                 simple timing table

use ir::Circuit;
use qec::{Basis, Noise};
use std::time::Instant;

fn die(msg: &str) -> ! {
    eprintln!("error: {}", msg);
    std::process::exit(2)
}

fn arg<T: std::str::FromStr>(a: &[String], i: usize, name: &str) -> T {
    a.get(i).and_then(|s| s.parse().ok()).unwrap_or_else(|| die(&format!("missing/invalid argument {}", name)))
}

fn noise_of(kind: &str, p: f64) -> Noise {
    match kind {
        "none" => Noise::None,
        "cc" => Noise::CodeCapacity { p },
        "phenom" => Noise::Phenomenological { p },
        "circuit" => Noise::uniform_circuit(p),
        _ => die("noise must be none|cc|phenom|circuit"),
    }
}

fn load(path: &str) -> Circuit {
    let text = std::fs::read_to_string(path).unwrap_or_else(|e| die(&format!("{}: {}", path, e)));
    if path.ends_with(".qasm") {
        qasm3::parse(&text).unwrap_or_else(|e| die(&e.to_string())).circuit
    } else {
        Circuit::parse(&text).unwrap_or_else(|e| die(&e.to_string()))
    }
}

/// Peak resident set size of this process in bytes.
fn peak_rss() -> u64 {
    #[cfg(target_os = "linux")]
    {
        if let Ok(s) = std::fs::read_to_string("/proc/self/status") {
            for line in s.lines() {
                if let Some(v) = line.strip_prefix("VmHWM:") {
                    let kb: u64 = v.trim().trim_end_matches("kB").trim().parse().unwrap_or(0);
                    return kb * 1024;
                }
            }
        }
        0
    }
    #[cfg(target_os = "macos")]
    {
        #[repr(C)]
        struct RUsage {
            times: [i64; 4],
            fields: [i64; 14],
        }
        extern "C" {
            fn getrusage(who: i32, usage: *mut RUsage) -> i32;
        }
        let mut u = RUsage { times: [0; 4], fields: [0; 14] };
        unsafe {
            getrusage(0, &mut u);
        }
        u.fields[0] as u64 // ru_maxrss, bytes on macOS
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    {
        0
    }
}

fn write_b8(path: &str, t: &stabilizer::BitTable) {
    std::fs::write(path, t.to_b8_shot_major()).unwrap_or_else(|e| die(&e.to_string()));
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let cmd = a.get(1).map(|s| s.as_str()).unwrap_or("help");
    match cmd {
        "gen-surface" => {
            let d: usize = arg(&a, 2, "D");
            let r: usize = arg(&a, 3, "ROUNDS");
            let basis = if a.get(4).map(|s| s.as_str()) == Some("x") { Basis::X } else { Basis::Z };
            let noise = noise_of(a.get(5).map(|s| s.as_str()).unwrap_or("none"), a.get(6).and_then(|s| s.parse().ok()).unwrap_or(0.0));
            print!("{}", qec::rotated_surface_code_memory(d, r, basis, &noise).unwrap_or_else(|e| die(&e)));
        }
        "gen-rep" => {
            let d: usize = arg(&a, 2, "D");
            let r: usize = arg(&a, 3, "ROUNDS");
            let noise = noise_of(a.get(4).map(|s| s.as_str()).unwrap_or("none"), a.get(5).and_then(|s| s.parse().ok()).unwrap_or(0.0));
            print!("{}", qec::repetition_code_memory(d, r, &noise).unwrap_or_else(|e| die(&e)));
        }
        "dem" => {
            let c = load(&a[2]);
            let dem = stabilizer::extract_dem(&c, Default::default()).unwrap_or_else(|e| die(&e));
            print!("{}", dem.to_text(true));
        }
        "single-fault" => {
            let c = load(&a[2]);
            let dem = stabilizer::extract_dem(&c, Default::default()).unwrap_or_else(|e| die(&e));
            let mut uf = uf_decoder::UnionFindDecoder::from_dem(&dem).unwrap_or_else(|e| die(&e));
            let mut fails = 0;
            for e in &dem.errors {
                let (pred, corr) = uf.decode_with_correction(&e.dets);
                if pred != e.obs {
                    fails += 1;
                    let ce: Vec<String> = corr
                        .iter()
                        .map(|&k| {
                            let ed = &uf.graph().edges[k as usize];
                            format!("({},{},p={:.2e},L{})", ed.u, if ed.v == uf_decoder::BOUNDARY { -1 } else { ed.v as i64 }, ed.p, ed.obs)
                        })
                        .collect();
                    println!("FAIL dets={:?} obs={} comps={:?} -> pred={} correction={}", e.dets, e.obs, e.components, pred, ce.join(" "));
                }
            }
            println!("{} mechanisms, {} mis-corrected", dem.errors.len(), fails);
        }
        "sample-dets" => {
            let c = load(&a[2]);
            let shots: usize = arg(&a, 3, "SHOTS");
            let seed: u64 = arg(&a, 4, "SEED");
            let s = stabilizer::sample_detectors(&c, shots, seed).unwrap_or_else(|e| die(&e));
            write_b8(&format!("{}.dets.b8", a[5]), &s.detectors);
            write_b8(&format!("{}.obs.b8", a[5]), &s.observables);
        }
        "sample-meas" | "sample-meas-tableau" => {
            let c = load(&a[2]);
            let shots: usize = arg(&a, 3, "SHOTS");
            let seed: u64 = arg(&a, 4, "SEED");
            let t = if cmd == "sample-meas" {
                stabilizer::sample_measurements(&c, shots, seed).unwrap_or_else(|e| die(&e))
            } else {
                let recs = stabilizer::sim::sample_measurements(&c, shots, seed).unwrap_or_else(|e| die(&e));
                let mut t = stabilizer::BitTable::new(c.num_measurements(), shots);
                for (s, r) in recs.iter().enumerate() {
                    for (m, &b) in r.iter().enumerate() {
                        t.set(m, s, b);
                    }
                }
                t
            };
            write_b8(&a[5], &t);
        }
        "decode" => {
            let c = load(&a[2]);
            let data = std::fs::read(&a[3]).unwrap_or_else(|e| die(&e.to_string()));
            let shots: usize = arg(&a, 4, "SHOTS");
            let dem = stabilizer::extract_dem(&c, Default::default()).unwrap_or_else(|e| die(&e));
            let mut uf = uf_decoder::UnionFindDecoder::from_dem(&dem).unwrap_or_else(|e| die(&e));
            let preds = uf.decode_b8(&data, shots);
            let mut out = String::with_capacity(shots * 2);
            for p in preds {
                out.push_str(&format!("{:b}\n", p));
            }
            print!("{}", out);
        }
        "ler" => {
            let c = load(&a[2]);
            let shots: usize = arg(&a, 3, "SHOTS");
            let seed: u64 = arg(&a, 4, "SEED");
            let t = Instant::now();
            let r = qec::run_memory_experiment(&c, shots, seed, false).unwrap_or_else(|e| die(&e));
            println!(
                "{{\"shots\":{},\"errors\":{},\"ler\":{},\"stderr\":{},\"detectors\":{},\"edges\":{},\"seconds\":{:.3}}}",
                r.shots, r.logical_errors, r.logical_error_rate, r.std_error, r.num_detectors, r.num_edges, t.elapsed().as_secs_f64()
            );
        }
        "stabilizers" => {
            let c = load(&a[2]);
            let mut sim = stabilizer::TableauSimulator::new(c.num_qubits(), 0);
            sim.run(&c).unwrap_or_else(|e| die(&e));
            for s in sim.tab.stabilizers() {
                println!("{}", s);
            }
        }
        "sv" => {
            let c = load(&a[2]);
            let n = a.get(3).and_then(|s| s.parse().ok());
            let sv = statevector::simulate_unitary(&c, n).unwrap_or_else(|e| die(&e));
            let parts: Vec<String> = sv.amplitudes().iter().map(|z| format!("[{:e},{:e}]", z.re, z.im)).collect();
            println!("[{}]", parts.join(","));
        }
        "mem" => {
            let what = a.get(2).map(|s| s.as_str()).unwrap_or("sv");
            let n: usize = arg(&a, 3, "N");
            let base = peak_rss();
            let t = Instant::now();
            let heap = match what {
                "sv" => {
                    let mut sv = statevector::StateVector::new(n).unwrap_or_else(|e| die(&e));
                    let h = statevector::matrix(ir::Op::H, &[]).unwrap();
                    for q in 0..n {
                        sv.apply1(q, &h);
                    }
                    for q in 0..n.saturating_sub(1) {
                        sv.apply_gate(ir::Op::CX, &[], &[q, q + 1]).unwrap();
                    }
                    sv.heap_bytes()
                }
                "tableau" => {
                    let mut t = stabilizer::Tableau::new(n);
                    let mut rng = ir::Rng::new(1);
                    for q in 0..n {
                        t.h(q);
                    }
                    for q in 0..n.saturating_sub(1) {
                        t.cx(q, q + 1);
                    }
                    let _ = t.measure_z(0, &mut rng);
                    t.heap_bytes()
                }
                "frame" => {
                    // surface code distance n, n rounds, 10k shots, sample + DEM + UF
                    let c = qec::rotated_surface_code_memory(n, n, Basis::Z, &Noise::uniform_circuit(0.001)).unwrap();
                    let r = qec::run_memory_experiment(&c, 10_000, 1, false).unwrap();
                    r.num_edges
                }
                _ => die("mem sv|tableau|frame N"),
            };
            println!(
                "{{\"path\":\"{}\",\"n\":{},\"peak_rss_bytes\":{},\"baseline_rss_bytes\":{},\"engine_heap_bytes\":{},\"seconds\":{:.3},\"os\":\"{}\"}}",
                what,
                n,
                peak_rss(),
                base,
                heap,
                t.elapsed().as_secs_f64(),
                std::env::consts::OS
            );
        }
        "bench" => bench(),
        _ => {
            eprintln!("{}", include_str!("main.rs").lines().take(16).collect::<Vec<_>>().join("\n"));
        }
    }
}

fn time<F: FnMut()>(label: &str, reps: usize, mut f: F) {
    let t = Instant::now();
    for _ in 0..reps {
        f();
    }
    let dt = t.elapsed().as_secs_f64() / reps as f64;
    println!("| {:<52} | {:>12.3} ms |", label, dt * 1e3);
}

fn bench() {
    println!("| workload | time |\n|---|---|");
    for n in [16, 20, 22] {
        time(&format!("statevector {n}q: H on all + CX chain"), 3, || {
            let mut sv = statevector::StateVector::new(n).unwrap();
            let h = statevector::matrix(ir::Op::H, &[]).unwrap();
            for q in 0..n {
                sv.apply1(q, &h);
            }
            for q in 0..n - 1 {
                sv.apply_gate(ir::Op::CX, &[], &[q, q + 1]).unwrap();
            }
        });
    }
    for n in [100, 1000] {
        time(&format!("tableau {n}q: GHZ + measure all"), 3, || {
            let mut t = stabilizer::Tableau::new(n);
            let mut rng = ir::Rng::new(1);
            t.h(0);
            for q in 0..n - 1 {
                t.cx(q, q + 1);
            }
            for q in 0..n {
                t.measure_z(q, &mut rng);
            }
        });
    }
    for d in [3, 5, 7] {
        let c = qec::rotated_surface_code_memory(d, d, Basis::Z, &Noise::uniform_circuit(0.001)).unwrap();
        time(&format!("DEM extraction surface d={d} r={d}"), 3, || {
            stabilizer::extract_dem(&c, Default::default()).unwrap();
        });
        time(&format!("frame sample 10k shots surface d={d} r={d}"), 1, || {
            stabilizer::sample_detectors(&c, 10_000, 1).unwrap();
        });
        let dem = stabilizer::extract_dem(&c, Default::default()).unwrap();
        let s = stabilizer::sample_detectors(&c, 10_000, 1).unwrap();
        let fired = qec::fired_lists(&s);
        let mut uf = uf_decoder::UnionFindDecoder::from_dem(&dem).unwrap();
        time(&format!("UF decode 10k shots surface d={d} r={d} p=0.001"), 1, || {
            for f in &fired {
                uf.decode(f);
            }
        });
    }
}
