// services – the services started by init (the service manager).
//   services               the list: asks init over the channel in slot 3 ("list") and prints
//                            name  state  pid  restarts  program
//                          ("heartbeat off" after a service init does not ask – there "running"
//                          only means its process lives), then how the kernel protects the DMA
//                          of the services' devices (sysinfo "dma"):
//                            DMA of services: isolated by the IOMMU (mode auto)
//                              03:00.0 Ethernet controller: DMA isolated
//   services start NAME    start a stopped or broken service (its failure counters from zero)
//   services stop NAME     stop a service (not restarted until `services start`); waits for init's
//                          answer up to 45 s (a disk service is synced first)
// start / stop need the shell's own channel – the shell gives it to /bin/services (svc 1.1).
#![no_std]
#![no_main]

#[macro_use]
#[allow(unused_imports)]
extern crate desolib;
#[allow(unused_imports)]
use desolib as deso;

use deso::*;

entry!(main);

fn main(args: Args) -> i32 {
    if handle_info(SVC).map(|(k, _)| k) != Ok(KIND_CHANNEL) {
        eprintln!("services: no service manager channel (slot 3) - run from the shell started by init");
        return 1;
    }
    match (args.get(1), args.get(2), args.get(3)) {
        (None, _, _) => {}
        (Some(verb @ ("start" | "stop")), Some(name), None) => {
            let mut buf = [0u8; 256];
            let r = if verb == "start" { svc_start(name, &mut buf) } else { svc_stop(name, &mut buf) };
            return match r {
                Ok(t) => {
                    println!("{}", t);
                    let ok = t.starts_with("started") || t.starts_with("stopped");
                    if !ok && t == "unknown request" {
                        eprintln!("services: this service manager has no start / stop (svc 1.0)");
                    }
                    if ok { 0 } else { 1 }
                }
                Err(e) => {
                    eprintln!("services: {} {}: {}", verb, name, strerror(e));
                    1
                }
            };
        }
        _ => {
            eprintln!("usage: services [start NAME | stop NAME]");
            return 2;
        }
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
        // "name state pid N restarts N (program)[ heartbeat off]"; state may contain a space
        // ("no device").
        let (line, no_hb) = match line.strip_suffix(" heartbeat off") {
            Some(l) => (l, true),
            None => (line, false),
        };
        let Some((head, prog)) = line.rsplit_once(" (") else { continue };
        let prog = prog.trim_end_matches(')');
        let Some((head, restarts)) = head.rsplit_once(" restarts ") else { continue };
        let Some((head, pid)) = head.rsplit_once(" pid ") else { continue };
        let Some((name, state)) = head.split_once(' ') else { continue };
        let pid = if pid == "0" { "-" } else { pid };
        println!("{:<8} {:<11} {:>5} {:>8}  {}{}", name, state, pid, restarts, prog, if no_hb { "  (heartbeat off)" } else { "" });
    }
    let mut dma = [0u8; 2048];
    if let Ok(n) = sysinfo("dma", &mut dma) {
        print!("{}", core::str::from_utf8(&dma[..n]).unwrap_or(""));
    }
    0
}
