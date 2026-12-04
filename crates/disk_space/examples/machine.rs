//! `cargo run -p disk_space --example machine`: memory per program, the biggest installed
//! programs and the startup items, as the Disk space page shows them. Reads only.
//! With `-- prompt` it prints the "Opinión de Claude" prompt instead (pipe it to `claude -p`).

use std::sync::atomic::AtomicBool;

use disk_space::{human_size, system};

fn main() {
    if std::env::args().nth(1).as_deref() == Some("prompt") {
        let (memory, programs_memory) = system::memory();
        let report = disk_space::advice::MachineReport { memory, programs_memory, installed: system::installed_programs(&AtomicBool::new(false)), startup: system::startup_items(), ..Default::default() };
        print!("{}", disk_space::advice::machine_prompt(&report, "Windows"));
        return;
    }
    let (mem, programs) = system::memory();
    if let Some((total, avail)) = mem {
        println!("RAM {} total, {} libre", human_size(total), human_size(avail));
    }
    for p in programs.iter().take(8) {
        println!("{:>9}  {} (×{})", human_size(p.bytes), p.name, p.processes);
    }
    println!("--- instalados");
    for p in system::installed_programs(&AtomicBool::new(false)).iter().take(8) {
        println!("{:>9}  {}  {}", p.bytes.map(human_size).unwrap_or_default(), p.drive().unwrap_or_default(), p.name);
    }
    println!("--- arranque");
    for s in system::startup_items() {
        println!("{}  {:?}  {}", if s.enabled { "on " } else { "off" }, s.place, s.name);
    }
}
