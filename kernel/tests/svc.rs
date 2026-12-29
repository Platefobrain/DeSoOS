// Self-tests of user-space services – waiting on many handles, devices,
// interrupts, DMA, the service manager (only in builds with --cfg selftest).  The tests
// run in programs from /bin (real syscalls from ring 3); the kernel checks
// the exit code and the output.

use alloc::string::String;
use alloc::vec::Vec;

use crate::userspace::*;
use crate::{sched, serial_println};
use crate::time::ticks;

macro_rules! check {
    ($cond:expr, $($msg:tt)*) => {
        if !$cond {
            serial_println!("[SVC TEST] FAIL: {}", format_args!($($msg)*));
            return;
        }
    };
}

fn wait_for(ms: u64, cond: impl Fn() -> bool) -> bool {
    let end = ticks() + ms;
    while !cond() {
        if ticks() > end {
            return false;
        }
        crate::time::sleep_ms(1);
    }
    true
}

/// A program from /bin with captured output; (how it terminated, output).
fn run(path: &str, args: &[&str], ms: u64, hw_root: bool) -> Option<(ExitKind, String)> {
    run_ex(path, args, ms, hw_root, false)
}

/// Like `run`; `sysctl` – also the SYSCTL handle (slot 4), like the real init.
fn run_ex(path: &str, args: &[&str], ms: u64, hw_root: bool, sysctl: bool) -> Option<(ExitKind, String)> {
    let opts = SpawnOptions { stdin: Some(alloc::vec::Vec::new()), capture: true, hw_root, sysctl, ..SpawnOptions::default() };
    let id = exec(path, args, "/", &opts).ok()?;
    if !wait_for(ms, || sched::task_info(id).is_none()) {
        let _ = sched::request_exit(id);
        return None;
    }
    let kind = exit_info(id)?.kind;
    Some((kind, String::from_utf8_lossy(&captured_output(id).unwrap_or_default()).into_owned()))
}

pub fn self_test() {
    serial_println!("[SVC TEST] Starting user-space service tests (wait_many, devices, interrupts, DMA, edud service, service manager, measurement)...");
    crate::selftest::begin();
    let frames0 = crate::selftest::settled_free_frames();

    // 1. wait_many – list errors, timeout, channels and pipes (read /
    // write / close), wakeup from a child, a server with 4 clients, full
    // queue, kill of a process waiting in wait_many.
    // Children of waittest pause 20 ms between leaving their status and ending (procs::gone).
    crate::userspace::procs::EXIT_PAUSE_MS.store(20, core::sync::atomic::Ordering::SeqCst);
    let r = run("/bin/waittest", &["waittest"], 60_000, false);
    crate::userspace::procs::EXIT_PAUSE_MS.store(0, core::sync::atomic::Ordering::SeqCst);
    check!(r.is_some(), "waittest did not finish");
    let (kind, out) = r.unwrap();
    check!(kind == ExitKind::Exit(0) && out.contains("checks OK"), "waittest: {:?} {:?}", kind, out.trim());
    serial_println!("[SVC TEST] 1/7 wait_many: errors, timeout, channels + pipes, wake-up, 4-client server, full queue, kill while waiting: {} PASS", out.trim());

    // 2. HW_ROOT (kernel-only, no copy right), dev_claim –
    // refused for kernel devices / disks / graphics / bridges, ERROR_BUSY; dev_map
    // of the `edu` registers (UC, NX), rights, claim held by the mapping,
    // kill of a process with a mapped device.
    use crate::drivers::pci;
    let edu = pci::index_of(pci::Address { bus: 0, device: 6, function: 0 });
    check!(edu.is_some(), "no edu device at 00:06.0 (QEMU needs -device edu,addr=06)");
    let virtio = pci::devices().iter().position(|d| d.vendor == 0x1af4 && d.class == 0x01);
    check!(virtio.map(pci::owner) == Some(pci::OWNER_KERNEL), "virtio-blk must be owned by the kernel driver");
    let r = run("/bin/devtest", &["devtest"], 30_000, true);
    check!(r.is_some(), "devtest did not finish");
    let (kind, out) = r.unwrap();
    check!(kind == ExitKind::Exit(0) && out.contains("checks OK"), "devtest: {:?} {:?}", kind, out.trim());
    check!(pci::owner(edu.unwrap()) == pci::OWNER_FREE, "edu still claimed after devtest");
    serial_println!("[SVC TEST] 2/7 devices: HW_ROOT only from the kernel, dev_claim refuses kernel/disk/display/bridge devices, ERROR_BUSY, edu registers via dev_map (UC, NX), claim held by the mapping, released on kill: {} PASS", out.trim());

    // 3. Interrupts – irq_bind (rights, ERROR_BUSY), an edu interrupt wakes
    // wait_many, counter, 10 interrupts = one wakeup with a counter, factorial
    // completed by an interrupt, a list with a channel, vector released (20 times),
    // kill of a process with a bound interrupt.
    let vectors0 = crate::arch::x86_64::msi::free_count();
    let r = run("/bin/irqtest", &["irqtest"], 30_000, true);
    check!(r.is_some(), "irqtest did not finish");
    let (kind, out) = r.unwrap();
    check!(kind == ExitKind::Exit(0) && out.contains("checks OK"), "irqtest: {:?} {:?}", kind, out.trim());
    check!(pci::owner(edu.unwrap()) == pci::OWNER_FREE, "edu still claimed after irqtest");
    let vectors1 = crate::arch::x86_64::msi::free_count();
    check!(vectors1 == vectors0, "MSI vectors leaked ({} free before, {} after)", vectors0, vectors1);
    let d = &pci::devices()[edu.unwrap()];
    check!(d.command() & pci::CMD_BUS_MASTER == 0, "edu bus mastering still on after the service ended");
    serial_println!("[SVC TEST] 3/7 interrupts: irq_bind rights + ERROR_BUSY, edu MSI wakes wait_many, counter, coalescing, factorial by interrupt, mixed list, vectors freed ({} free), bus mastering off after kill: {} PASS", vectors1, out.trim());

    // 4. DMA – dma_alloc (rights, sizes, 28-bit bus, 16 MiB limit
    // per device), dma_phys, edu reads and writes the service buffer, end
    // of transfer by interrupt, kill of a process with a DMA buffer.
    let free0 = crate::selftest::settled_free_frames();
    let r = run("/bin/dmatest", &["dmatest"], 30_000, true);
    check!(r.is_some(), "dmatest did not finish");
    let (kind, out) = r.unwrap();
    check!(kind == ExitKind::Exit(0) && out.contains("checks OK"), "dmatest: {:?} {:?}", kind, out.trim());
    check!(pci::owner(edu.unwrap()) == pci::OWNER_FREE, "edu still claimed after dmatest");
    check!(d.command() & pci::CMD_BUS_MASTER == 0, "edu bus mastering still on after dmatest");
    let free1 = crate::selftest::settled_free_frames();
    check!(free1 >= free0, "DMA buffers not returned ({} free frames before, {} after)", free0, free1);
    serial_println!("[SVC TEST] 4/7 DMA: dma_alloc rights / sizes / 28-bit bus / 16 MiB per device, dma_phys, edu reads and writes the service buffer, interrupts, buffers and bus mastering released after kill: {} PASS", out.trim());

    // 5. The edud service – a user-space edu driver (registers, interrupts,
    // DMA), clients via channels, 4 clients at once, service kill and restart,
    // exiting on its own once nobody can call it anymore.
    let free0 = crate::selftest::settled_free_frames();
    let vectors0 = crate::arch::x86_64::msi::free_count();
    let r = run("/bin/edutest", &["edutest"], 60_000, true);
    check!(r.is_some(), "edutest did not finish");
    let (kind, out) = r.unwrap();
    check!(kind == ExitKind::Exit(0) && out.contains("checks OK"), "edutest: {:?} {:?}", kind, out.trim());
    check!(pci::owner(edu.unwrap()) == pci::OWNER_FREE, "edu still claimed after edutest");
    check!(d.command() & pci::CMD_BUS_MASTER == 0, "edu bus mastering still on after edutest");
    check!(crate::arch::x86_64::msi::free_count() == vectors0, "MSI vectors leaked by edud");
    let free1 = crate::selftest::settled_free_frames();
    check!(free1 >= free0, "frames leaked by edud ({} -> {})", free0, free1);
    serial_println!("[SVC TEST] 5/7 edud service: user-space edu driver (MMIO, IRQ, DMA) over channels, 4 clients, kill + restart, exits when unreachable, nothing leaked: {} PASS", out.trim());

    // 6. Service manager in init – the real /bin/init in test mode
    // (`init test /bin/svctest`): init itself starts edud and echod, restarts
    // them after a crash / kill, connects clients by name, `services` via the shell,
    // 5 crashes -> broken; after the test init shuts the services down and exits with
    // svctest's code.  Then: edu is free, vectors and frames are back.
    // Services come from /etc/services manifests: a broken one (an unknown grant) is
    // refused with its line, the others start.
    // Bad manifests, each refused with its reason while the others start: an unknown
    // grant, a key given twice, a name already used, a device the kernel itself drives
    // (dev_claim -> ERROR_ACCESS_DENIED: "not started" once, no retrying), and two roles at once
    // (a disk service and a network client – roles are disjoint).
    // Supervision: svctest checks start / stop, the heartbeat (a hung echo and a hung netd
    // come back by themselves, a slow one does not), the reply rules and no second instance; here
    // init's own lines: the start and stop order by role, the heartbeat summary (every service
    // with a heartbeat answered, no reply channel left open, misses only where svctest made
    // them), and init's handles at the end not above the start.
    const BAD: [(&str, &[u8]); 5] = [
        ("/tmp/services-test/zz-bad.svc", b"name bad\nprogram /bin/echod\ngrant root\nfiles none\n"),
        ("/tmp/services-test/zz-dup.svc", b"name dup\nprogram /bin/echod\nfiles none\nfiles all\n"),
        ("/tmp/services-test/zz-name.svc", b"name echo\nprogram /bin/echod\nfiles none\n"),
        ("/tmp/services-test/zz-kern.svc", b"name kern\nprogram /bin/echod\ndevice pci 00:04.0\nfiles none\n"),
        ("/tmp/services-test/zz-roles.svc", b"name roles\nprogram /bin/echod\ngrant blk\ngrant net\nfiles none\n"),
    ];
    // /etc/services is sealed: the self-test init also reads this directory.
    check!(crate::fs::write_file("/etc/services/zz-x.svc", b"name x\n").is_err(), "/etc/services takes a new manifest");
    let _ = crate::fs::mkdir("/tmp/services-test");
    for (path, text) in BAD {
        check!(crate::fs::write_file(path, text).is_ok(), "write {}", path);
    }
    let free0 = crate::selftest::settled_free_frames();
    let vectors0 = crate::arch::x86_64::msi::free_count();
    let r = run_ex("/bin/init", &["init", "test", "/bin/svctest"], 400_000, true, true);
    for (path, _) in BAD {
        let _ = crate::fs::remove(path);
    }
    let _ = crate::fs::remove("/tmp/services-test");
    check!(r.is_some(), "init test /bin/svctest did not finish");
    let (kind, out) = r.unwrap();
    // svctest also prints other lines (the hung netd's time) – its result is the one with "checks OK".
    let line = out.lines().find(|l| l.starts_with("svctest:") && l.contains("checks OK")).unwrap_or("").trim();
    check!(kind == ExitKind::Exit(0) && !line.is_empty(), "svctest via init: {:?} {:?}", kind, out.trim());
    check!(out.contains("init: service edu started") && out.contains("init: service echo started"), "init did not report service start: {:?}", out.trim());
    check!(out.contains("zz-bad.svc: bad manifest (line 3: unknown grant") && !out.contains("service bad started"), "a manifest with an unknown grant must be refused: {:?}", out.trim());
    check!(out.contains("zz-dup.svc: bad manifest (line 4: key given twice)") && !out.contains("service dup started"), "a manifest with a key given twice must be refused: {:?}", out.trim());
    check!(out.contains("zz-name.svc: bad manifest (service name echo already used)"), "a second service named echo must be refused: {:?}", out.trim());
    check!(
        out.matches("service kern: cannot claim device 00:04.0: ERROR_ACCESS_DENIED - not started").count() == 1,
        "a device the kernel drives must be refused once, without retrying: {:?}",
        out.trim()
    );
    check!(out.contains("zz-roles.svc: bad manifest (line 0: roles: grant net, network device class and grant blk exclude each other)") && !out.contains("service roles started"), "a manifest with two roles must be refused: {:?}", out.trim());
    // The order by role: start – disk services first, network cards before their clients;
    // stop – network clients first, disk services last.  Names from today's manifests.
    let order = |prefix: &str| -> Vec<String> {
        out.lines().find_map(|l| l.trim().strip_prefix(prefix)).map(|t| t.split(", ").map(String::from).collect()).unwrap_or_default()
    };
    let start = order("init: starting services: ");
    let stop = order("init: stopping services: ");
    let pos = |v: &[String], n: &str| v.iter().position(|x| x == n);
    let usb_first = start.iter().take_while(|n| n.starts_with("usb")).count();
    check!(usb_first > 0 && start.iter().skip(usb_first).all(|n| !n.starts_with("usb")) && pos(&start, "echo") < pos(&start, "net0"), "start order by role: {:?}", start);
    let usb_last = stop.iter().rev().take_while(|n| n.starts_with("usb")).count();
    check!(usb_last > 0 && stop.iter().rev().skip(usb_last).all(|n| !n.starts_with("usb")) && pos(&stop, "net0") < pos(&stop, "echo"), "stop order by role (network cards and others in table order from the end, disk services last): {:?}", stop);
    // The heartbeat summary after every service stopped.
    for svc in ["echo", "edu", "net0", "usb0"] {
        let head = alloc::format!("init: heartbeat {}: ", svc);
        let hb = out.lines().map(|l| l.trim()).find(|l| l.starts_with(&head)).unwrap_or("");
        let rest = hb.strip_prefix(head.as_str()).unwrap_or("");
        // "N pings, slowest M ms, misses K, open 0|1"
        let num = |key: &str| -> Option<u64> { rest.split(key).nth(1)?.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok() };
        let pings: Option<u64> = rest.split(' ').next().and_then(|t| t.parse().ok());
        check!(pings.is_some_and(|p| p >= 1) && num("open ") == Some(0), "heartbeat of {}: {:?}", svc, hb);
        if svc == "edu" || svc == "usb0" {
            check!(num("misses ") == Some(0), "{} missed heartbeat questions: {:?}", svc, hb);
        } else {
            // echo and net0 were made to hang by svctest.
            check!(num("misses ").is_some_and(|m| m >= 3), "{} hung by svctest but too few misses: {:?}", svc, hb);
        }
    }
    check!(out.contains("init: service echo not answering for 6 s (supervision time) - killed") && out.contains("init: service net0 not answering for 30 s (supervision time) - killed"), "init did not report the hung services: {:?}", out.trim());
    check!(out.contains("init: service echo stopped (exited in ") && out.contains("init: service echo stopped (killed after 3 s), heartbeat open 0"), "echo stopped by request / killed after 3 s: {:?}", out.trim());
    let handles = out.lines().find_map(|l| l.trim().strip_prefix("init: handles ")).unwrap_or("");
    let hn: Vec<u64> = handles.split(|c: char| !c.is_ascii_digit()).filter_map(|t| t.parse().ok()).collect();
    check!(hn.len() == 2 && hn[1] <= hn[0], "init's handles at the end above the start: {:?}", handles);
    check!(pci::owner(edu.unwrap()) == pci::OWNER_FREE, "edu still claimed after init stopped its services");
    check!(d.command() & pci::CMD_BUS_MASTER == 0, "edu bus mastering still on after init stopped edud");
    check!(crate::arch::x86_64::msi::free_count() == vectors0, "MSI vectors leaked by init services");
    let free1 = crate::selftest::settled_free_frames();
    check!(free1 >= free0, "frames leaked by init services ({} -> {})", free0, free1);
    serial_println!("[SVC TEST] 6/7 service manager in init: edud + echod started by init, restart with backoff after crash / kill, connect by name, 'services' via sh, broken after 5 failures in 10 min, services start / stop (svc 1.1), heartbeat (a hung echo and a hung netd come back by themselves, a slow one not, late / wrong answers and bad pulses), never two instances, start and stop order by role, services stopped cleanly, sysinfo / SYSCTL, services from manifests (files none = no file access and no file or directory handed over, 5 bad manifests refused with their reason, a refused device not retried): {} PASS", line);

    // 7. Measurement – the same work in the kernel and in user space on edu:
    // interrupt -> driver woken up, factorial completed by an interrupt; in user
    // space also through the service (client -> edud -> device -> reply) and
    // the service restart time.  Result: a [RESULT-SVC] line (test.sh shows it).
    let free0 = crate::selftest::settled_free_frames();
    let vectors0 = crate::arch::x86_64::msi::free_count();
    let kb = kernel_edu_bench(pci::Address { bus: 0, device: 6, function: 0 });
    check!(kb.is_ok(), "kernel edu driver: {:?}", kb.err());
    let (irq_k, fact_k) = kb.unwrap_or((0, 0));
    check!(pci::owner(edu.unwrap()) == pci::OWNER_FREE, "edu still claimed after the kernel measurement");
    check!(crate::arch::x86_64::msi::free_count() == vectors0, "MSI vector leaked by the kernel measurement");
    let r = run("/bin/svcbench", &["svcbench"], 60_000, true);
    check!(r.is_some(), "svcbench did not finish");
    let (kind, out) = r.unwrap();
    let res = out.lines().find(|l| l.starts_with("svcbench-result ")).unwrap_or("");
    check!(kind == ExitKind::Exit(0) && !res.is_empty(), "svcbench: {:?} {:?}", kind, out.trim());
    let field = |k: &str| -> u64 {
        res.split(' ').find_map(|kv| kv.strip_prefix(k).and_then(|v| v.strip_prefix('='))).and_then(|v| v.parse().ok()).unwrap_or(0)
    };
    let (irq_u, fact_u, ping_s, fact_s, restart) =
        (field("irq_user_ns"), field("fact_user_ns"), field("ping_svc_ns"), field("fact_svc_ns"), field("restart_us"));
    check!(irq_u > 0 && fact_u > 0 && ping_s > 0 && fact_s > 0 && restart > 0, "svcbench result incomplete: {:?}", res);
    check!(pci::owner(edu.unwrap()) == pci::OWNER_FREE, "edu still claimed after svcbench");
    check!(d.command() & pci::CMD_BUS_MASTER == 0, "edu bus mastering still on after svcbench");
    check!(crate::arch::x86_64::msi::free_count() == vectors0, "MSI vectors leaked by svcbench");
    let free1 = crate::selftest::settled_free_frames();
    check!(free1 >= free0, "frames leaked by the measurement ({} -> {})", free0, free1);
    let us = |ns: u64| alloc::format!("{}.{}", ns / 1000, ns % 1000 / 100);
    serial_println!(
        "[SVC TEST] 7/7 measurement on edu: interrupt -> woken driver: kernel {} us, user space {} us; 12! by interrupt: kernel {} us, user space {} us, client via edud {} us; PING via edud {} us; edud restart {} us PASS",
        us(irq_k), us(irq_u), us(fact_k), us(fact_u), us(fact_s), us(ping_s), restart
    );
    serial_println!(
        "[RESULT-SVC] ver={} irq_kernel_ns={} irq_user_ns={} fact_kernel_ns={} fact_user_ns={} fact_svc_ns={} ping_svc_ns={} restart_us={}",
        crate::shell::VERSION, irq_k, irq_u, fact_k, fact_u, fact_s, ping_s, restart
    );

    crate::sched::reap();
    check!(
        wait_for(2_000, || {
            crate::sched::reap();
            crate::sched::stack::free_frames_flushed() >= frames0
        }),
        "frames leaked ({} -> {})",
        frames0,
        crate::sched::stack::free_frames_flushed()
    );
    crate::selftest::pass();
}

// ------------------------------------------------------------
// edu handled by the kernel – the baseline for the service measurement.
// The same sequence as in /bin/svcbench: register write, the driver (here a kernel
// task) sleeps on a queue, the MSI handler wakes it, it checks the status, acknowledges.
// ------------------------------------------------------------

static KEDU_IRQS: core::sync::atomic::AtomicU64 = core::sync::atomic::AtomicU64::new(0);
static KEDU_WAIT: crate::sched::sync::WaitQueue = crate::sched::sync::WaitQueue::new();

fn kedu_irq(_vector: u8) {
    KEDU_IRQS.fetch_add(1, core::sync::atomic::Ordering::SeqCst);
    KEDU_WAIT.wake_all();
}

/// Repeats `round` for at least 200 ms; ns per round.
// Time by HPET, not by the PIT tick: the tick comes only to CPU 0, and a CPU 0 waiting for the
// BKL with interrupts off stops it – a 200 ms run or a 1 s limit counted in ticks then never
// ends (a hang on TCG).
fn timed_kernel(mut round: impl FnMut() -> bool) -> Result<u64, &'static str> {
    use crate::arch::x86_64::clock;
    let t0 = clock::stamp();
    let mut n = 0u64;
    loop {
        if !round() {
            return Err("interrupt lost (1 s timeout)");
        }
        n += 1;
        let e = clock::elapsed_us(t0);
        if e >= 200_000 {
            return Ok(e * 1000 / n);
        }
    }
}

/// (ns interrupt -> driver woken up, ns factorial via interrupt).
fn kernel_edu_bench(addr: crate::drivers::pci::Address) -> Result<(u64, u64), &'static str> {
    use core::ptr::{read_volatile, write_volatile};
    use core::sync::atomic::Ordering::SeqCst;
    use crate::arch::x86_64::msi;
    use crate::drivers::pci::Bar;
    let claim = crate::userspace::device::DevClaim::claim(addr).map_err(|_| "claim edu")?;
    let d = claim.dev();
    let Some(&Bar::Memory { base, .. }) = d.bars.first() else { return Err("edu BAR0") };
    let m = crate::memory::map_mmio(base, 0x1000).ok_or("map edu registers")?;
    let rd = |r: u64| unsafe { read_volatile((m + r) as *const u32) };
    let wr = |r: u64, v: u32| unsafe { write_volatile((m + r) as *mut u32, v) };
    let vector = msi::alloc(kedu_irq).ok_or("no free MSI vector")?;
    KEDU_IRQS.store(0, SeqCst);
    d.set_bus_master(true);
    let result = (|| {
        d.enable_msi(vector).map_err(|_| "enable MSI")?;
        let wait_bit = |bit: u32| -> bool {
            // The 1 s limit by HPET (see timed_kernel); each wait at most 10 ms of ticks.
            let start = crate::arch::x86_64::clock::stamp();
            while rd(0x24) & bit == 0 {
                if crate::arch::x86_64::clock::elapsed_us(start) >= 1_000_000 {
                    return false;
                }
                if KEDU_WAIT.wait_until(|| KEDU_IRQS.load(SeqCst) > 0, Some(10)) {
                    KEDU_IRQS.swap(0, SeqCst);
                }
            }
            wr(0x64, bit);
            true
        };
        let irq = timed_kernel(|| {
            wr(0x60, 0x100);
            wait_bit(0x100)
        })?;
        wr(0x20, 0x80);
        let fact = timed_kernel(|| {
            wr(0x08, 12);
            wait_bit(0x1) && rd(0x08) == 479_001_600
        })?;
        wr(0x20, 0);
        Ok((irq, fact))
    })();
    d.disable_msi();
    let _ = d.command();
    msi::free(vector);
    d.set_bus_master(false);
    drop(claim);
    result
}
