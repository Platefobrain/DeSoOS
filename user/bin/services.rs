// services – state of the services started by init (service manager).
// Asks init over the channel in slot 3 ("list") and prints the reply:
//   name  state  pid  restarts  program
// then how the kernel protects the DMA of the services' devices (sysinfo "dma"):
//   DMA of services: isolated by the IOMMU (mode auto)
//     03:00.0 Ethernet controller: DMA isolated
#![no_std]
#![no_main]

#[macro_use]
#[allow(unused_imports)]
extern crate libdeso;
#[allow(unused_imports)]
use libdeso as deso;

use deso::*;

entry!(main);

fn main(_args: Args) -> i32 {
    if handle_info(SVC).map(|(k, _)| k) != Ok(KIND_CHANNEL) {
        eprintln!("services: no service manager channel (slot 3) - run from the shell started by init");
        return 1;
    }
    let mut buf = [0u8; 2048];
    let n = match svc_list(&mut buf) {
        Ok(n) => n,
        Err(e) => {
            eprintln!("services: {}", strerror(e));
            return 1;
        }
    };
    let text = core::str::from_utf8(&buf[..n]).unwrap_or("");
    println!("{:<8} {:<11} {:>5} {:>8}  {}", "SERVICE", "STATE", "PID", "RESTARTS", "PROGRAM");
    for line in text.lines() {
        // "name state pid N restarts N (program)"; state may contain a space ("no device").
        let Some((head, prog)) = line.rsplit_once(" (") else { continue };
        let prog = prog.trim_end_matches(')');
        let Some((head, restarts)) = head.rsplit_once(" restarts ") else { continue };
        let Some((head, pid)) = head.rsplit_once(" pid ") else { continue };
        let Some((name, state)) = head.split_once(' ') else { continue };
        let pid = if pid == "0" { "-" } else { pid };
        println!("{:<8} {:<11} {:>5} {:>8}  {}", name, state, pid, restarts, prog);
    }
    let mut dma = [0u8; 2048];
    if let Ok(n) = sysinfo("dma", &mut dma) {
        print!("{}", core::str::from_utf8(&dma[..n]).unwrap_or(""));
    }
    0
}
