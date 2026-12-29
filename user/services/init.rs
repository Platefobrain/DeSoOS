// init – the first process.  The kernel starts only /bin/init; init
// starts the shell (/bin/sh) and:
//   * reaps finished processes (wait) – including orphans, which the kernel
//     hands over to it when their parent exits,
//   * when the shell exits (exit, kill, error), starts it again.
// Init does not read the keyboard and cannot be killed from user space (kill -> ERROR_NOT_PERMITTED).
//
// Service manager (variant A – inside init; variant B, a separate /bin/svcmgr,
// is described in docs/ARCHITECTURE.md for later).
//   * Services come from manifests, /etc/services/*.svc (read once, at init's start –
//     a file changed later has no effect; every boot writes them anew from the image).  A manifest says exactly what
//     a service gets; nothing else is given:
//         name       usb                 service name (usb0, usb1… with `instances`)
//         title      xHCI USB controller what the device is (messages only)
//         program    /bin/usbd
//         device     class 0c0330        every device of a PCI class (dev_find) …
//         device     pci 00:06.0         … or one PCI device, or no line – no device
//         instances  4                   at most this many devices of the class (default 1)
//         grant      input               the INPUT handle (slot 5: keyboard / mouse events)
//         grant      blk                 the BLK handle (slot 6: USB disk registration)
//         grant      settime             the SETTIME handle (slot 7: setting the wall clock –
//                                        the time service)
//         grant      net                 a service channel narrowed to network connections and
//                                        UDP (slot 3, like a program's svc channel; not with
//                                        a device, which is slot 3 too)
//         grant      roots               the trusted CA store, /etc/certs/roots, opened for
//                                        reading (slot 8) – certificates without file access
//         grant      screen              a copy of the SCREEN handle (slot 9: drawing the GUI
//                                        on the screen – the window service); the first copy
//                                        that draws owns the screen until it ends
//         tests      off                 not started by `init test` (the kernel self-tests):
//                                        a service that talks to servers outside the machine
//                                        on its own (the time service)
//         tests      gui                 started by `init test` only as `init testgui` (the
//                                        window service – it owns the screen, SCREEN TEST must
//                                        not find it there)
//         files      none                no file access at all (SPAWN_NO_FILES) | all
//         heartbeat  30                  the heartbeat limit in seconds (6-600, default 30) or
//                                        `off` – see "Supervision" below
//     An unknown key or grant, a missing name / program / files line: the manifest is
//     refused ("bad manifest") and the service is not started.  Roles are disjoint: at most
//     one of `grant net`, `device class 020000` and `grant blk` (a network client, a network
//     card, a disk service) – more is a bad manifest.
//   * A service gets: 1 console, 3 device (dev_claim from HW_ROOT – init's slot 3),
//     4 connection channel, and the grants of its manifest.
//   * Supervision (the rules are in user/lib/supervise.rs, tested on the host by tests/svchost.rs):
//     restart after a failure with a delay of 100 ms, 1, 2, 4, 8, 16, 30 s by the streak (60 s
//     of real healthy running sets it back to 0); 5 failures with less than 10 min between the
//     first and the fifth -> "broken" (no more restarts until `services start`).  A failure is
//     an end init did not ask for – an exit, a kill from outside, or a kill by init after the
//     heartbeat.  No device (ERROR_NO_DEVICE) -> "no device", no restarts.
//   * Heartbeat: every limit/3 of supervision time init sends "ping N" (with one handle, a
//     reply channel of its own for each question) on the service's connection channel; desolib
//     `listen_recv` answers "pong N".  Only "pong N" with the current N and no handle, on that
//     channel, is an answer; anything else is a miss.  3 misses in a row -> "not answering":
//     init kills the service and it is restarted by the rules above.  The supervision clock
//     adds at most 500 ms per turn of the loop, so time when init itself got no CPU does not
//     count; misses count only after the first answer or after a start period of 2x limit.
//     `heartbeat off`: the process is supervised only for ending ("running" = it lives).
//   * `services stop`: init sends "stop" on the connection channel and closes it (a disk
//     service is synced first), waits 3 s for the service to end, then kills it; a PID that
//     does not end 5 s after the kill is reported and the service stays "stopping".  A new
//     process of a service starts only after `wait` gave the old PID back – never two.
//     Stop order by role: network clients, then network cards and the others, then the disk
//     services; the start order is the reverse, except that network cards start before their
//     clients.
//   * The `svc` channel: the shell and its programs hold a send-only end in slot 3
//     (SEND | DUP).  A request = a message with one handle (the client's channel
//     end): "connect <name>" – init forwards the handle to the service's connection
//     channel; "list" – init replies with the service list and closes the handle;
//     "start <name>" / "stop <name>" / "kill <name>" (the shell's own channel only).
//     Unknown / non-running service – handle closed (client: ERROR_CLOSED).
//   * Init waits on the svc channel (wait_many, 100 ms) and reaps children (WNOHANG).
//
// USB xHCI controllers (usb.svc: class 0C0330) give usb0, usb1, … and network cards
// (net.svc: class 020000) net0, net1; a card netd has no driver for ends with exit
// code 78 and is not restarted ("no driver").
//
// The kernel gives init an INPUT handle (slot 5), a BLK handle (slot 6: USB disk
// registration) and a SETTIME handle (slot 7: the wall clock) – init passes them only to
// services whose manifest grants them.  In test mode the test program also gets SETTIME in
// slot 7 when init has it (the kernel's NTS TEST starts init with it; nothing else does).
//
// The kernel gives init the SCREEN root (slot 8): init never draws with it; a service whose
// manifest says `grant screen` gets a copy in slot 9 (the kernel's SCREEN TEST gives one to
// the test program in test mode too).
//
// The kernel gives init a SYSCTL handle (slot 4: reboot, halt, sync, stress);
// init passes it only to the shell.
//
// `init testgui <program>` – the same, and the services marked `tests gui` (the window service)
// start too; the program gets no SCREEN copy (GUI TEST).
//
// `init test <program>` (kernel self-tests): runs <program> instead of the shell
// (with the svc channel in slot 3), and when it finishes – stops the services in the stop
// order (as `services stop` does, without blocking its loop) and exits with the program's exit
// code.
#![no_std]
#![no_main]

#[macro_use]
#[allow(unused_imports)]
extern crate desolib;
#[allow(unused_imports)]
use desolib as deso;

use deso::*;

#[allow(dead_code)]
mod supervise {
    include!("../lib/supervise.rs");
}
use supervise::*;

entry!(main);

const SHELL: &str = "/bin/sh";

/// Grants a manifest can give (bits of `Def::grants`).
const G_INPUT: u8 = 1;
const G_BLK: u8 = 2;
const G_SETTIME: u8 = 4;
const G_NETWORK: u8 = 8;
const G_ROOTS: u8 = 16;
const G_SCREEN: u8 = 32;
/// `tests` of a manifest: started by `init test` too / never / only by `init testgui`.
const TESTS_ON: u8 = 0;
const TESTS_OFF: u8 = 1;
const TESTS_GUI: u8 = 2;
/// The trusted CA store (`grant roots`) and its slot.
const ROOTS_PATH: &str = "/etc/certs/roots";
const ROOTS_SLOT: u64 = 8;

/// A short text kept in place (no heap in init).
#[derive(Clone, Copy)]
struct Text<const N: usize> {
    b: [u8; N],
    n: u8,
}

impl<const N: usize> Text<N> {
    const EMPTY: Self = Text { b: [0; N], n: 0 };
    fn from(s: &str) -> Option<Self> {
        if s.is_empty() || s.len() > N {
            return None;
        }
        let mut t = Self::EMPTY;
        t.b[..s.len()].copy_from_slice(s.as_bytes());
        t.n = s.len() as u8;
        Some(t)
    }
    fn as_str(&self) -> &str {
        core::str::from_utf8(&self.b[..self.n as usize]).unwrap_or("")
    }
}

/// One service instance, from a manifest.
#[derive(Clone, Copy)]
struct Def {
    name: Text<16>,
    path: Text<48>,
    title: Text<32>,
    /// PCI device (bus, dev, fn) or none.
    dev: Option<(u64, u64, u64)>,
    grants: u8,
    /// `files all` – otherwise the service is started without file access.
    files: bool,
    /// `tests off` – not started in test mode; `tests gui` – only in `init testgui`.
    tests: u8,
    /// Heartbeat limit in ms of supervision time; 0 = `heartbeat off`.
    hb_ms: u64,
    /// The role (stop / start order) – from the grants and the device class, never the name.
    role: Role,
}

impl Def {
    const EMPTY: Def = Def { name: Text::EMPTY, path: Text::EMPTY, title: Text::EMPTY, dev: None, grants: 0, files: false, tests: TESTS_ON, hb_ms: HB_DEFAULT_S * 1000, role: Role::Other };
    fn name(&self) -> &str {
        self.name.as_str()
    }
    fn path(&self) -> &str {
        self.path.as_str()
    }
}

/// Where the manifests are.
const MANIFESTS: &str = "/etc/services";
/// At most this many service instances.
const MAX_SERVICES: usize = 16;
/// Exit code of a service that has no driver for its device – not restarted.
const EXIT_NO_DRIVER: u64 = 78;
/// The PCI class of network cards (the network-card role).
const NET_CLASS: u64 = 0x020000;

/// A/B start: init confirms the start (SYSCTL_BOOT_OK) once every service it started has run
/// this long without a restart and answers its heartbeat (a right answer at most two periods
/// old, `Beat::fresh`) – a slot whose services do not come up, or hang, is never confirmed, and
/// the start after it goes back to the old slot (docs/ARCHITECTURE.md, "A/B start").
const BOOT_OK_STABLE_MS: u64 = 10_000;
/// An error that may pass (no memory, no pipe, a disk error) does not cost the start its
/// confirmation: init asks again, no sooner than this after the last attempt …
const BOOT_OK_RETRY_MS: u64 = 10_000;
/// … and at most this many times in all.  Any other refusal is final.
const BOOT_OK_TRIES: u32 = 5;

/// Asks the kernel to confirm this start; its answer is printed unless the start was not an
/// A/B one (then there is nothing to confirm and nothing to say).  true = settled (confirmed,
/// nothing to confirm, or a final refusal); false = an error that may pass.
fn boot_ok() -> bool {
    if handle_info(SYSCTL).map(|(k, _)| k) != Ok(KIND_SYSCTL) {
        return true;
    }
    let (r, w) = match pipe() {
        Ok(p) => p,
        Err(e) => {
            println!("init: boot ok: no pipe ({})", strerror(e));
            return false;
        }
    };
    let rc = sysctl(SYSCTL, SYSCTL_BOOT_OK, 0, w);
    close(w);
    let mut text = [0u8; 256];
    let mut n = 0;
    while n < text.len() {
        let k = read(r, &mut text[n..]);
        if k <= 0 {
            break;
        }
        n += k as usize;
    }
    close(r);
    let t = core::str::from_utf8(&text[..n]).unwrap_or("").trim_end();
    if rc == 0 && t.contains("not an A/B start") {
        return true;
    }
    println!("init: {} ({})", if t.is_empty() { "boot ok" } else { t }, if rc == 0 { "OK" } else { strerror(rc) });
    !matches!(rc, ERROR_OUT_OF_MEMORY | ERROR_IO)
}

enum Device {
    None,
    Pci(u64, u64, u64),
    Class(u64),
}

/// A parsed manifest.
struct Manifest {
    def: Def,
    device: Device,
    instances: u64,
}

fn hex(s: &str) -> Option<u64> {
    u64::from_str_radix(s, 16).ok()
}

/// Parses a manifest; Err((line, what is wrong)).
fn parse_manifest(text: &str) -> Result<Manifest, (usize, &'static str)> {
    let mut m = Manifest { def: Def::EMPTY, device: Device::None, instances: 1 };
    let (mut has_name, mut has_files) = (false, false);
    // Keys allowed once (bit per key).
    let mut seen = 0u32;
    const ONCE: [&str; 8] = ["name", "title", "program", "device", "instances", "files", "tests", "heartbeat"];
    for (i, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let err = |what| Err((i + 1, what));
        let (key, rest) = line.split_once(char::is_whitespace).map_or((line, ""), |(k, r)| (k, r.trim()));
        if let Some(k) = ONCE.iter().position(|&o| o == key) {
            if seen & (1 << k) != 0 {
                return err("key given twice");
            }
            seen |= 1 << k;
        }
        match key {
            "name" => match Text::from(rest) {
                Some(t) if rest.len() <= 14 && rest.bytes().all(|c| c.is_ascii_alphanumeric()) => {
                    m.def.name = t;
                    has_name = true;
                }
                _ => return err("name: 1-14 letters or digits"),
            },
            "title" => m.def.title = Text::from(rest).ok_or((i + 1, "title: 1-32 characters"))?,
            "program" => match Text::from(rest) {
                Some(t) if rest.starts_with('/') => m.def.path = t,
                _ => return err("program: an absolute path of at most 48 characters"),
            },
            "device" => {
                m.device = match rest.split_once(char::is_whitespace).map(|(a, b)| (a, b.trim())) {
                    Some(("class", c)) if c.len() == 6 => Device::Class(hex(c).ok_or((i + 1, "device class: 6 hex digits"))?),
                    Some(("pci", a)) => {
                        // bb:dd.f
                        let p = a.split_once(':').and_then(|(b, df)| df.split_once('.').map(|(d, f)| (b, d, f)));
                        match p.and_then(|(b, d, f)| Some((hex(b)?, hex(d)?, hex(f)?))) {
                            Some((b, d, f)) if b < 256 && d < 32 && f < 8 => Device::Pci(b, d, f),
                            _ => return err("device pci: bus:device.function, e.g. 00:06.0"),
                        }
                    }
                    _ => return err("device: class <6 hex digits> or pci <bb:dd.f>"),
                }
            }
            "instances" => match rest.parse::<u64>() {
                Ok(n) if (1..=8).contains(&n) => m.instances = n,
                _ => return err("instances: 1-8"),
            },
            "grant" => {
                let g = match rest {
                    "input" => G_INPUT,
                    "blk" => G_BLK,
                    "settime" => G_SETTIME,
                    "net" => G_NETWORK,
                    "roots" => G_ROOTS,
                    "screen" => G_SCREEN,
                    _ => return err("unknown grant (known: input, blk, settime, net, roots, screen)"),
                };
                if m.def.grants & g != 0 {
                    return err("grant given twice");
                }
                m.def.grants |= g;
            }
            "files" => match rest {
                "none" => (m.def.files, has_files) = (false, true),
                "all" => (m.def.files, has_files) = (true, true),
                _ => return err("files: none or all"),
            },
            "heartbeat" => match rest {
                "off" => m.def.hb_ms = 0,
                _ => match rest.parse::<u64>() {
                    Ok(s) if (HB_MIN_S..=HB_MAX_S).contains(&s) => m.def.hb_ms = s * 1000,
                    _ => return err("heartbeat: 6-600 (seconds) or off"),
                },
            },
            "tests" => match rest {
                "off" => m.def.tests = TESTS_OFF,
                "gui" => m.def.tests = TESTS_GUI,
                _ => return err("tests: off or gui"),
            },
            _ => return err("unknown key"),
        }
    }
    if !has_name {
        return Err((0, "no name"));
    }
    if m.def.path.n == 0 {
        return Err((0, "no program"));
    }
    if !has_files {
        return Err((0, "no files line (none or all)"));
    }
    if m.instances > 1 && !matches!(m.device, Device::Class(_)) {
        return Err((0, "instances need a device class"));
    }
    if m.def.grants & G_NETWORK != 0 && !matches!(m.device, Device::None) {
        return Err((0, "grant net and a device both use slot 3"));
    }
    match role_of(m.def.grants & G_NETWORK != 0, matches!(m.device, Device::Class(NET_CLASS)), m.def.grants & G_BLK != 0) {
        Ok(r) => m.def.role = r,
        Err(()) => return Err((0, "roles: grant net, network device class and grant blk exclude each other")),
    }
    Ok(m)
}

/// Service table from the manifests in /etc/services (in name order): one entry per
/// service, or per device of its class.
fn service_table(defs: &mut [Def; MAX_SERVICES]) -> usize {
    let n = add_services(MANIFESTS, defs, 0);
    // Self-test image only: SVC TEST's bad manifests (/etc/services is sealed).
    #[cfg(selftest)]
    let n = if stat("/tmp/services-test").is_ok() { add_services("/tmp/services-test", defs, n) } else { n };
    n
}

/// The manifests of one directory after the `n` services already there.
fn add_services(dir: &str, defs: &mut [Def; MAX_SERVICES], mut n: usize) -> usize {
    static mut LIST: [u8; 4096] = [0; 4096];
    let list = unsafe { &mut *core::ptr::addr_of_mut!(LIST) };
    let len = readdir(dir, list);
    if len < 0 {
        println!("init: {}: {} - no services", dir, strerror(len));
        return n;
    }
    let text = core::str::from_utf8(&list[..len as usize]).unwrap_or("");
    for line in text.lines() {
        let file = line.rsplit('\t').next().unwrap_or("");
        if !line.starts_with('f') || !file.ends_with(".svc") {
            continue;
        }
        let mut path = [0u8; 80];
        let p = {
            let mut o = Out2::new(&mut path);
            let _ = core::fmt::write(&mut o, format_args!("{}/{}", dir, file));
            o.len
        };
        let path = core::str::from_utf8(&path[..p]).unwrap_or("");
        let mut buf = [0u8; 2048];
        let fd = open(path, O_READ);
        let r = if fd >= 0 { read(fd as u64, &mut buf) } else { fd };
        if fd >= 0 {
            close(fd as u64);
        }
        if r < 0 || r as usize == buf.len() {
            println!("init: {}: cannot read ({}) - not started", path, if r < 0 { strerror(r) } else { "too long" });
            continue;
        }
        let m = match parse_manifest(core::str::from_utf8(&buf[..r as usize]).unwrap_or("")) {
            Ok(m) => m,
            Err((line, what)) => {
                println!("init: {}: bad manifest (line {}: {}) - not started", path, line, what);
                continue;
            }
        };
        // Names must be unique – also against the instances of class services (usb0…).
        let taken = |defs: &[Def], name: &str| defs.iter().any(|d| d.name() == name);
        match m.device {
            Device::None | Device::Pci(..) => {
                if taken(&defs[..n], m.def.name()) {
                    println!("init: {}: bad manifest (service name {} already used) - not started", path, m.def.name());
                    continue;
                }
                if n == MAX_SERVICES {
                    println!("init: {}: more than {} services - not started", path, MAX_SERVICES);
                    continue;
                }
                defs[n] = m.def;
                if let Device::Pci(b, d, f) = m.device {
                    defs[n].dev = Some((b, d, f));
                }
                n += 1;
            }
            Device::Class(class) => {
                // All its devices first: the whole manifest fits or none of it is started
                // (no device silently left without its driver).
                let found = (0..m.instances).take_while(|&i| dev_find(HW_ROOT, class, i) >= 0).count();
                if n + found > MAX_SERVICES {
                    println!("init: {}: {} devices would exceed {} services - not started", path, found, MAX_SERVICES);
                    continue;
                }
                let more = dev_find(HW_ROOT, class, m.instances);
                if more >= 0 {
                    println!("init: {}: more than {} devices of class {:06x} - only the first {} get a service", path, m.instances, class, m.instances);
                }
                let first = n;
                let mut clash = false;
                for i in 0..found as u64 {
                    let bdf = dev_find(HW_ROOT, class, i);
                    if bdf < 0 {
                        break;
                    }
                    let b = bdf as u64;
                    let dev = (b >> 8, (b >> 3) & 31, b & 7);
                    let mut d = m.def;
                    let mut nm = [0u8; 16];
                    let k = {
                        let mut o = Out2::new(&mut nm);
                        let _ = core::fmt::write(&mut o, format_args!("{}{}", m.def.name(), i));
                        o.len
                    };
                    d.name = Text::from(core::str::from_utf8(&nm[..k]).unwrap_or("")).unwrap_or(m.def.name);
                    if taken(&defs[..n], d.name()) {
                        clash = true;
                        break;
                    }
                    d.dev = Some(dev);
                    let title = if d.title.n > 0 { d.title.as_str() } else { "device" };
                    println!("init: {} = {} {:02x}:{:02x}.{}", d.name(), title, dev.0, dev.1, dev.2);
                    defs[n] = d;
                    n += 1;
                }
                if clash {
                    n = first;
                    println!("init: {}: bad manifest (a service name it makes is already used) - not started", path);
                }
            }
        }
    }
    n
}

/// One service instance at run time.
struct Svc {
    pid: u64,
    /// Init's end of the connection channel (0 = none).
    listen: u64,
    /// State, failures, stopping (supervise.rs).
    life: Life,
    /// The heartbeat (supervise.rs) and the reply channel of the question in flight.
    beat: Beat,
    hb_reply: Option<u64>,
    /// The `stop` client waiting for the end of the stopping.
    stop_reply: Option<u64>,
    /// The end of `init test` began stopping this one.
    end_begun: bool,
}

impl Svc {
    const fn new() -> Svc {
        Svc { pid: 0, listen: 0, life: Life::new(), beat: Beat::new(0), hb_reply: None, stop_reply: None, end_begun: false }
    }
}

/// What init keeps for the supervision: the clock and the number of the last question.
struct Sup {
    clock: Clock,
    /// Numbers of heartbeat questions – they only grow while init lives, so an answer of an
    /// old instance can never match a question of a new one.
    qid: u64,
}

fn start_service(d: &Def, s: &mut Svc, narrowed: &mut Narrowed, sup: &Sup) {
    // Never two instances: only with no PID alive (the old one given back by `wait`).
    if !s.life.may_spawn() || s.pid != 0 {
        return;
    }
    let mut dev = 0u64;
    if let Some((b, dv, f)) = d.dev {
        let h = dev_claim(HW_ROOT, bdf(b, dv, f));
        if h == ERROR_NO_DEVICE {
            s.life.st = St::NoDevice;
            s.life.next_start = None;
            println!("init: service {}: no device {:02x}:{:02x}.{} - not started", d.name(), b, dv, f);
            return;
        }
        if h == ERROR_BUSY {
            // The device is still held (the kernel's second fence) – try again shortly.
            s.life.next_start = Some(uptime_ms() + 100);
            return;
        }
        if h < 0 {
            // Anything else (refused, invalid address...) will not go away by retrying.
            s.life.st = St::Broken;
            s.life.next_start = None;
            println!("init: service {}: cannot claim device {:02x}:{:02x}.{}: {} - not started", d.name(), b, dv, f, error_name(h));
            return;
        }
        dev = h as u64;
    }
    let Ok((listen, listen_srv)) = channel_create() else {
        if dev != 0 {
            close(dev);
        }
        s.life.next_start = Some(uptime_ms() + 1000);
        return;
    };
    let mut map = [(1u64, 1u64), (listen_srv, 4), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0), (0, 0)];
    let mut n = 2;
    if dev != 0 {
        map[n] = (dev, 3);
        n += 1;
    }
    // `grant net`: a service channel of its own that may only open network connections and
    // UDP sockets (served like a narrowed one; forgotten when the service's end closes).
    let mut net_cli = 0u64;
    if d.grants & G_NETWORK != 0 {
        if let (Some(k), Ok((srv, cli_any))) = (narrowed.ch.iter().position(|c| c.0 == 0), channel_create()) {
            let cli = handle_dup(cli_any, R_SEND | R_DUP);
            close(cli_any);
            if cli >= 0 {
                narrowed.ch[k] = (srv, G_NET | G_UDP);
                net_cli = cli as u64;
                map[n] = (net_cli, 3);
                n += 1;
            } else {
                close(srv);
            }
        }
    }
    // `grant settime`: a copy of the SETTIME handle (slot 7) – the wall clock.
    if d.grants & G_SETTIME != 0 && handle_info(SETTIME).map(|(k, _)| k) == Ok(KIND_SETTIME) {
        map[n] = (SETTIME, 7);
        n += 1;
    }
    // `grant roots`: the CA store opened for reading (slot 8).
    let mut roots = 0u64;
    if d.grants & G_ROOTS != 0 {
        let fd = open(ROOTS_PATH, O_READ);
        if fd >= 0 {
            roots = fd as u64;
            map[n] = (roots, ROOTS_SLOT);
            n += 1;
        }
    }
    // `grant input`: a copy of the INPUT handle (slot 5) – keyboard / mouse events to the
    // kernel.  Each copy is a separate source (the service exiting releases its keys).
    if d.grants & G_INPUT != 0 && handle_info(INPUT).map(|(k, _)| k) == Ok(KIND_INPUT) {
        map[n] = (INPUT, 5);
        n += 1;
    }
    // `grant blk`: a copy of the BLK handle (slot 6) – USB flash drives as kernel disks.
    if d.grants & G_BLK != 0 && handle_info(BLK).map(|(k, _)| k) == Ok(KIND_BLK) {
        map[n] = (BLK, 6);
        n += 1;
    }
    // `grant screen`: a copy of the SCREEN root (slot 9) – the GUI on the screen.  The copy is
    // the service's own: when it ends, the console comes back (a restart gets a new copy).
    if d.grants & G_SCREEN != 0 && handle_info(SCREEN).map(|(k, _)| k) == Ok(KIND_SCREEN) {
        map[n] = (SCREEN, GUI_SCREEN);
        n += 1;
    }
    // `files none`: no file access at all – only the handles above.
    let flags = if d.files { 0 } else { SPAWN_NO_FILES };
    let pid = spawn_ex(d.path(), &[d.name()], &map[..n], flags);
    if dev != 0 {
        close(dev);
    }
    if net_cli != 0 {
        close(net_cli);
    }
    if roots != 0 {
        close(roots);
    }
    close(listen_srv);
    if pid <= 0 {
        close(listen);
        println!("init: service {}: cannot start {}: {}", d.name(), d.path(), strerror(pid));
        s.life.st = St::Broken;
        s.life.next_start = None;
        return;
    }
    s.pid = pid as u64;
    s.listen = listen;
    s.life.spawned();
    s.beat.limit = d.hb_ms;
    s.beat.start(sup.clock.now);
    if s.life.restarts == 0 {
        println!("init: service {} started (pid {})", d.name(), pid);
    } else {
        println!("init: service {} restarted (pid {}, restart {})", d.name(), pid, s.life.restarts);
        if d.grants & G_INPUT != 0 {
            // What the user sees – the USB keyboard will come back after enumeration.
            println!("init: {}: USB keyboard and disks back in a moment", d.name());
        }
    }
}

/// No heartbeat question in flight any more, its channel closed.  The question is cleared
/// first and only then the channel closed – closing by init is never a miss.
fn hb_off(s: &mut Svc) {
    s.beat.off();
    if let Some(h) = s.hb_reply.take() {
        close(h);
    }
}

/// Sends a short answer and closes the client's handle (sending may fail – the client gave up
/// and closed its end; the handle is closed all the same).
fn answer(h: u64, args: core::fmt::Arguments) {
    let mut out = [0u8; 128];
    let mut line = Out2::new(&mut out);
    let _ = core::fmt::write(&mut line, args);
    let n = line.len;
    chan_send(h, &out[..n], CHAN_NONBLOCK);
    close(h);
}

/// Why an instance ended, for the log.
fn why_text(why: Why, status: u64) -> &'static str {
    match why {
        Why::Exited => describe_status(status),
        Why::Killed => "killed",
        Why::NotAnswering => "not answering",
    }
}

/// `wait` gave a service's PID back – the one place a failure is written (supervise.rs).
fn service_ended(d: &Def, s: &mut Svc, status: u64) {
    if s.listen != 0 {
        close(s.listen);
        s.listen = 0;
    }
    hb_off(s);
    let pid = s.pid;
    s.pid = 0;
    let was = s.life.st;
    let why = s.life.why;
    let now = uptime_ms();
    match s.life.ended(now, status == EXIT_NO_DRIVER) {
        LifeDo::Stopped { killed } => {
            let ms = now.saturating_sub(s.life.stop_since);
            if killed {
                println!("init: service {} stopped (killed after {} s), heartbeat open 0", d.name(), STOP_GRACE_MS / 1000);
            } else {
                println!("init: service {} stopped (exited in {} ms), heartbeat open 0", d.name(), ms);
            }
            if let Some(h) = s.stop_reply.take() {
                if killed {
                    answer(h, format_args!("stopped {} (killed after {} s)", d.name(), STOP_GRACE_MS / 1000));
                } else {
                    answer(h, format_args!("stopped {} (exited in {} ms)", d.name(), ms));
                }
            }
        }
        LifeDo::NoDriver => println!("init: service {}: no driver for this device - not restarting", d.name()),
        LifeDo::Broken => {
            println!(
                "init: service {} {} - {} failures in 10 min, not restarting (services start {} brings it back)",
                d.name(),
                why_text(why, status),
                FAIL_LIMIT,
                d.name()
            );
            if d.grants & G_INPUT != 0 {
                // A clear message – without it a laptop without PS/2 "just" loses its keyboard.
                println!("init: USB controller {} disabled after {} failures - its USB keyboard and disks are unavailable until `services start {}` or a reboot (PS/2 still works)", d.name(), FAIL_LIMIT, d.name());
            }
        }
        LifeDo::Restart(delay) => println!("init: service {} {} - restart in {} ms", d.name(), why_text(why, status), delay),
        _ => {
            if was == St::Stopping {
                println!("init: service {} ended at last (pid {}) - stopped", d.name(), pid);
            }
        }
    }
}

/// The heartbeat of one service, steps 3–5 of a turn: replies first, then the times.
fn heartbeat(d: &Def, s: &mut Svc, sup: &mut Sup) {
    // Mutant (tests/reliability-mutants.sh): no heartbeat at all.
    if cfg!(reliab_mutant = "noheartbeat") {
        return;
    }
    if s.beat.limit == 0 || s.life.st != St::Running || s.listen == 0 {
        return;
    }
    let clock = sup.clock.now;
    // Step 3: what came on the reply channel of the question in flight.
    if let Some(h) = s.hb_reply {
        let mut msg = [0u8; 64];
        let mut hs = [0u64; MSG_HANDLES];
        let mut info = RecvInfo::default();
        let r = chan_recv_h(h, &mut msg, &mut hs, CHAN_NONBLOCK, &mut info);
        let act = if r >= 0 {
            // Every handle that came with it is closed – an answer with one is no answer.
            for &x in &hs[..info.handles as usize] {
                close(x);
            }
            Some(s.beat.reply(&msg[..r as usize], info.handles, clock))
        } else if r == ERROR_MESSAGE_TOO_LARGE {
            let mut big = [0u8; MSG_MAX];
            let mut many = [0u64; MSG_HANDLES];
            if chan_recv_h(h, &mut big, &mut many, CHAN_NONBLOCK, &mut info) >= 0 {
                for &x in &many[..info.handles as usize] {
                    close(x);
                }
            }
            Some(s.beat.reply(b"", 1, clock))
        } else if r == ERROR_CLOSED {
            Some(s.beat.closed())
        } else {
            None
        };
        if let Some(a) = act {
            s.hb_reply = None;
            close(h);
            if a == BeatDo::Dead {
                not_answering(d, s);
                return;
            }
        }
    }
    // Steps 4–5: a question past its time is a miss; then a new question when it is time.
    loop {
        match s.beat.due(clock) {
            BeatDo::Nothing => break,
            BeatDo::Missed => {
                if let Some(h) = s.hb_reply.take() {
                    close(h);
                }
            }
            BeatDo::Dead => {
                if let Some(h) = s.hb_reply.take() {
                    close(h);
                }
                not_answering(d, s);
                return;
            }
            BeatDo::Ask => {
                let Ok((mine, theirs)) = channel_create() else { break };
                sup.qid += 1;
                let mut text = [0u8; 32];
                let mut o = Out2::new(&mut text);
                let _ = core::fmt::write(&mut o, format_args!("ping {}", sup.qid));
                let n = o.len;
                if chan_send_h(s.listen, &text[..n], &[theirs], CHAN_NONBLOCK) == 0 {
                    s.hb_reply = Some(mine);
                    s.beat.sent(sup.qid, clock);
                } else {
                    // A full connection channel: both ends are still ours – closed, a miss.
                    close(mine);
                    close(theirs);
                    if s.beat.send_failed(clock) == BeatDo::Dead {
                        not_answering(d, s);
                        return;
                    }
                }
            }
        }
    }
}

/// 3 misses in a row: the service is killed (state Restarting until `wait` gives the PID back;
/// the failure is written then, once).
fn not_answering(d: &Def, s: &mut Svc) {
    println!("init: service {} not answering for {} s (supervision time) - killed", d.name(), s.beat.limit / 1000);
    hb_off(s);
    if s.life.kill(Why::NotAnswering) {
        kill(s.pid);
    }
}

/// `services stop` and the end of `init test`: stopping begins (or there is nothing to stop).
fn begin_stop(d: &Def, s: &mut Svc) -> StopAns {
    let a = s.life.stop(uptime_ms());
    if a != StopAns::Begin {
        return a;
    }
    hb_off(s);
    // A disk service: its disks synced while it still runs (the kernel call cannot be cut
    // short – the USB request limits bound it; the time is in the log).
    if d.role == Role::Disk && handle_info(SYSCTL).map(|(k, _)| k) == Ok(KIND_SYSCTL) {
        let t0 = uptime_ms();
        let r = sysctl(SYSCTL, SYSCTL_SYNC, 0, 1);
        let ms = uptime_ms().saturating_sub(t0);
        println!("init: sync before stopping {}: {} in {} ms", d.name(), if r == 0 { "OK" } else { strerror(r) }, ms);
        if ms > 30_000 {
            println!("init: sync took {} s - longer than the 30 s expected", ms / 1000);
        }
    }
    // "stop" – the service ends by itself; then the channel closes.  (Only a closed channel,
    // as when init itself ends, does not stop a service – a disk service then waits for the
    // kernel to unmount its disks first.)
    if s.listen != 0 {
        chan_send(s.listen, b"stop", CHAN_NONBLOCK);
        close(s.listen);
        s.listen = 0;
    }
    // The 3 s grace counts from here (after the sync).
    s.life.stop_since = uptime_ms();
    StopAns::Begin
}

/// Every turn: the stop grace and the kill grace of a stopping service.
fn stop_tick(d: &Def, s: &mut Svc) {
    match s.life.tick(uptime_ms()) {
        LifeDo::Kill => {
            println!("init: service {} did not stop in {} s - killed", d.name(), STOP_GRACE_MS / 1000);
            kill(s.pid);
        }
        LifeDo::StopFailed => {
            println!("init: service {} did not end {} s after kill (pid {})", d.name(), KILL_GRACE_MS / 1000, s.pid);
            if let Some(h) = s.stop_reply.take() {
                answer(h, format_args!("stop {} failed: pid {} did not end after kill", d.name(), s.pid));
            }
        }
        _ => {}
    }
}

fn state_name(s: St) -> &'static str {
    match s {
        St::Running => "running",
        St::Restarting => "restarting",
        St::Stopping => "stopping",
        St::NoDevice => "no device",
        St::NoDriver => "no driver",
        St::Broken => "broken",
        St::Stopped => "stopped",
    }
}

/// Handles init holds now (a leak check at the end of `init test`).
fn count_handles() -> usize {
    (0..64u64).filter(|&h| handle_info(h).is_ok()).count()
}

/// What a service channel may do.  The shell's own channel: everything.  The
/// program channel (slot 5 of the shell, for the programs it starts): everything
/// but network administration – only netconfig gets the shell's own channel.
/// A narrowed one (sandboxed programs, `svc_narrow`): network connections only.
const G_ALL: u8 = 0xFF;
const G_NET: u8 = 1;
const G_LISTEN: u8 = 2;
/// Services other than the network ones.
const G_OTHER: u8 = 4;
/// Network administration (addresses, DNS servers, DHCP).
const G_NETADMIN: u8 = 8;
/// Ending a service ("kill <name>"; init restarts it by its rules).  Programs
/// cannot kill services themselves – the kernel lets a process end only its own
/// descendants, and services are init's children.
const G_SVCADMIN: u8 = 16;
/// UDP sockets (datagrams are easy to flood with – sandboxes get them only when asked).
const G_UDP: u8 = 32;
const G_PROGRAMS: u8 = G_NET | G_LISTEN | G_OTHER | G_UDP;
/// Narrowed channels at once.
const NARROW_MAX: usize = 12;

/// Narrowed service channels: (init's receiving end, grants); handle 0 = free.
struct Narrowed {
    ch: [(u64, u8); NARROW_MAX],
}

impl Narrowed {
    const fn new() -> Narrowed {
        Narrowed { ch: [(0, 0); NARROW_MAX] }
    }
}

/// The text init hands to a network service with a client connection: the
/// service name and what this client may do ("admin" – DNS server, DHCP;
/// "listen" – servers; "udp" – UDP sockets; "client" – TCP connections only).
fn net_kind(name: &str, grants: u8, out: &mut [u8; 64]) -> usize {
    let mut n = 0;
    let mut put = |b: &[u8], out: &mut [u8; 64]| {
        let k = b.len().min(64 - n);
        out[n..n + k].copy_from_slice(&b[..k]);
        n += k;
    };
    put(name.as_bytes(), out);
    put(if grants & G_NETADMIN != 0 { b" admin" } else { b" client" }, out);
    if grants & G_LISTEN != 0 {
        put(b" listen", out);
    }
    if grants & G_UDP != 0 {
        put(b" udp", out);
    }
    n
}

/// Serves the queued requests; true when nobody holds the sending end any more.
fn serve_svc(svc: u64, grants: u8, defs: &[Def], svcs: &mut [Svc], narrowed: &mut Narrowed, sup: &Sup) -> bool {
    let mut msg = [0u8; 128];
    let mut hs = [0u64; 1];
    let mut info = RecvInfo::default();
    loop {
        let r = chan_recv_h(svc, &mut msg, &mut hs, CHAN_NONBLOCK, &mut info);
        if r < 0 {
            if r == ERROR_MESSAGE_TOO_LARGE {
                // Too long / with too many handles – dequeue and reject.
                let mut big = [0u8; MSG_MAX];
                let mut many = [0u64; MSG_HANDLES];
                if chan_recv_h(svc, &mut big, &mut many, CHAN_NONBLOCK, &mut info) >= 0 {
                    for &h in &many[..info.handles as usize] {
                        close(h);
                    }
                }
                continue;
            }
            return r == ERROR_CLOSED;
        }
        if info.handles != 1 {
            continue;
        }
        let h = hs[0];
        let text = core::str::from_utf8(&msg[..r as usize]).unwrap_or("");
        if let Some(name) = text.strip_prefix("connect ") {
            let found = defs.iter().position(|d| d.name() == name);
            let net = name.starts_with("net");
            let allowed = grants & if net { G_NET } else { G_OTHER } != 0;
            match found {
                Some(i) if allowed && svcs[i].life.st == St::Running && svcs[i].listen != 0 => {
                    let mut kind = [0u8; 64];
                    let msg: &[u8] = if net {
                        let n = net_kind(name, grants, &mut kind);
                        &kind[..n]
                    } else {
                        name.as_bytes()
                    };
                    // The client's handle is passed on; on error it comes back to us and we close it.
                    if chan_send_h(svcs[i].listen, msg, &[h], CHAN_NONBLOCK) != 0 {
                        close(h);
                    }
                }
                _ => {
                    close(h);
                }
            }
        } else if let Some(tokens) = text.strip_prefix("narrow ") {
            // A new service channel with fewer rights; never more than this one has.
            let mut want = 0u8;
            for t in tokens.split_whitespace() {
                match t {
                    "net" => want |= G_NET,
                    "listen" => want |= G_NET | G_LISTEN,
                    "udp" => want |= G_NET | G_UDP,
                    _ => {}
                }
            }
            let want = want & grants;
            let slot = narrowed.ch.iter().position(|c| c.0 == 0);
            match (want != 0, slot, channel_create()) {
                (true, Some(k), Ok((srv, cli_any))) => {
                    let cli = handle_dup(cli_any, R_SEND | R_DUP | R_TRANSFER);
                    close(cli_any);
                    if cli >= 0 && chan_send_h(h, b"narrowed", &[cli as u64], CHAN_NONBLOCK) == 0 {
                        narrowed.ch[k] = (srv, want);
                    } else {
                        close(srv);
                        if cli >= 0 {
                            close(cli as u64);
                        }
                    }
                }
                (_, _, Ok((a, b))) => {
                    close(a);
                    close(b);
                }
                _ => {}
            }
            close(h);
        } else if let Some(name) = text.strip_prefix("start ") {
            let name = name.trim();
            match defs.iter().position(|d| d.name() == name) {
                _ if grants & G_SVCADMIN == 0 => answer(h, format_args!("not allowed")),
                None => answer(h, format_args!("no such service")),
                Some(i) => match svcs[i].life.start() {
                    StartAns::Start => {
                        println!("init: service {} started by request", name);
                        start_service(&defs[i], &mut svcs[i], narrowed, sup);
                        match svcs[i].life.st {
                            St::Running => answer(h, format_args!("started {} (pid {})", name, svcs[i].pid)),
                            St::Restarting => answer(h, format_args!("started {} (waiting for its device)", name)),
                            st => answer(h, format_args!("cannot start {}: {}", name, state_name(st))),
                        }
                    }
                    StartAns::AlreadyRunning => answer(h, format_args!("already running")),
                    StartAns::Stopping => answer(h, format_args!("stopping")),
                    StartAns::NoDevice => answer(h, format_args!("no device")),
                    StartAns::NoDriver => answer(h, format_args!("no driver")),
                },
            }
        } else if let Some(name) = text.strip_prefix("stop ") {
            let name = name.trim();
            match defs.iter().position(|d| d.name() == name) {
                _ if grants & G_SVCADMIN == 0 => answer(h, format_args!("not allowed")),
                None => answer(h, format_args!("no such service")),
                Some(i) => match begin_stop(&defs[i], &mut svcs[i]) {
                    StopAns::Begin => {
                        println!("init: stopping service {} by request", name);
                        // The answer comes when it has ended (service_ended) or failed (stop_tick).
                        svcs[i].stop_reply = Some(h);
                    }
                    StopAns::StoppedNow => {
                        println!("init: service {} stopped (exited in 0 ms), heartbeat open 0", name);
                        answer(h, format_args!("stopped {} (exited in 0 ms)", name));
                    }
                    StopAns::Stopping => answer(h, format_args!("stopping")),
                    StopAns::NotRunning => answer(h, format_args!("not running")),
                },
            }
        } else if let Some(name) = text.strip_prefix("kill ") {
            let reply = match defs.iter().position(|d| d.name() == name.trim()) {
                _ if grants & G_SVCADMIN == 0 => Reply::Denied,
                None => Reply::Unknown,
                Some(i) if svcs[i].pid == 0 || svcs[i].life.st != St::Running => Reply::NotRunning,
                Some(i) => {
                    // Like a kill by the heartbeat: Restarting until `wait` gives the PID back,
                    // the failure written then.
                    let pid = svcs[i].pid;
                    hb_off(&mut svcs[i]);
                    if svcs[i].life.kill(Why::Killed) && kill(pid) == 0 { Reply::Killed(pid) } else { Reply::NotRunning }
                }
            };
            let mut out = [0u8; 64];
            let mut line = Out2::new(&mut out);
            let _ = match reply {
                Reply::Killed(pid) => core::fmt::write(&mut line, format_args!("killed {} (pid {})", name.trim(), pid)),
                Reply::Denied => core::fmt::write(&mut line, format_args!("not allowed")),
                Reply::Unknown => core::fmt::write(&mut line, format_args!("no such service")),
                Reply::NotRunning => core::fmt::write(&mut line, format_args!("not running")),
            };
            let n = line.len;
            chan_send(h, &out[..n], CHAN_NONBLOCK);
            close(h);
        } else if text == "list" {
            let mut out = [0u8; 1024];
            let mut n = 0;
            for (d, s) in defs.iter().zip(svcs.iter()) {
                let mut line = Out2::new(&mut out[n..]);
                // A service without a heartbeat is marked: there "running" only means the process lives.
                let _ = core::fmt::write(
                    &mut line,
                    format_args!(
                        "{} {} pid {} restarts {} ({}){}\n",
                        d.name(),
                        state_name(s.life.st),
                        s.pid,
                        s.life.restarts,
                        d.path(),
                        if d.hb_ms == 0 { " heartbeat off" } else { "" }
                    ),
                );
                n += line.len;
            }
            chan_send(h, &out[..n], CHAN_NONBLOCK);
            close(h);
        } else if text == "version" {
            // The service manager's protocol version (docs/abi/SERVICES.md); a manager from
            // before it closed the reply channel without an answer - clients take that as 1.0.
            chan_send(h, SVC_PROTOCOL.as_bytes(), CHAN_NONBLOCK);
            close(h);
        } else {
            // An unknown request (or a known one with extra words): refused with an answer, the
            // service channel stays as it was.
            chan_send(h, b"unknown request", CHAN_NONBLOCK);
            close(h);
        }
    }
}

/// `version` (docs/abi/SERVICES.md): the protocol and its major.minor.
const SVC_PROTOCOL: &str = "svc 1.1";

/// Answer to "kill <name>".
enum Reply {
    Killed(u64),
    Denied,
    Unknown,
    NotRunning,
}

/// Writes formatted text into a buffer (no allocation).
struct Out2<'a> {
    buf: &'a mut [u8],
    len: usize,
}

impl<'a> Out2<'a> {
    fn new(buf: &'a mut [u8]) -> Self {
        Out2 { buf, len: 0 }
    }
}

impl core::fmt::Write for Out2<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let b = s.as_bytes();
        let n = b.len().min(self.buf.len() - self.len);
        self.buf[self.len..self.len + n].copy_from_slice(&b[..n]);
        self.len += n;
        Ok(())
    }
}

/// Shell (or test program) with the svc channel in slot 3, SYSCTL in slot 4
/// and the program channel (for the programs it starts) in slot 5.
fn start_shell(path: &str, test: bool, gui_test: bool, extra: Option<&str>, svc_client: u64, prog_client: u64) -> u64 {
    loop {
        let name = path.rsplit('/').next().unwrap_or(path);
        // The shell also gets the SYSCTL handle (slot 4) – reboot, halt, sync, stress.
        let mut map = [(0, 0), (1, 1), (2, 2), (svc_client, 3), (prog_client, 5), (0, 0), (0, 0), (0, 0)];
        let mut n = 4;
        if prog_client != 0 {
            n += 1;
        }
        if handle_info(SYSCTL).map(|(k, _)| k) == Ok(KIND_SYSCTL) {
            map[n] = (SYSCTL, 4);
            n += 1;
        }
        // Test mode: SETTIME too, when init has it (only the kernel's NTS TEST and USB DISK TEST
        // 3/3 give it to `init test`; the shell never gets it).
        if test && handle_info(SETTIME).map(|(k, _)| k) == Ok(KIND_SETTIME) {
            map[n] = (SETTIME, 7);
            n += 1;
        }
        // Test mode: a SCREEN copy in slot 9, when init has the root (the kernel's SCREEN TEST);
        // not in testgui – there the window service owns the screen.
        if test && !gui_test && handle_info(SCREEN).map(|(k, _)| k) == Ok(KIND_SCREEN) {
            map[n] = (SCREEN, GUI_SCREEN);
            n += 1;
        }
        // Test mode – one argument for the program (`init test /bin/x arg`).
        let pid = match extra {
            Some(a) => spawn_ex(path, &[name, a], &map[..n], 0),
            None => spawn_ex(path, &[name], &map[..n], 0),
        };
        if pid > 0 {
            return pid as u64;
        }
        eprintln!("init: cannot start {}: {} - retrying in 1 s", path, strerror(pid));
        sleep_ms(1000);
    }
}

fn main(args: Args) -> i32 {
    // `init test P` / `init testgui P` (the kernel self-tests): P instead of the shell; testgui
    // also starts the services marked `tests gui` (the window service) and gives P no SCREEN.
    let mode = args.get(1);
    let gui_test = mode == Some("testgui");
    let test = if mode == Some("test") || gui_test { args.get(2) } else { None };
    let shell_path = test.unwrap_or(SHELL);
    let test_arg = if test.is_some() { args.get(3) } else { None };
    println!("init: started (pid {}), starting {}", getpid(), shell_path);

    // svc channel: init receives, clients (the shell and its programs) only send.
    let (svc, svc_any) = channel_create().unwrap_or((0, 0));
    let svc_client = handle_dup(svc_any, R_SEND | R_DUP) as u64;
    close(svc_any);
    // The program channel: what the shell hands to the programs it starts.
    let (psvc, psvc_any) = channel_create().unwrap_or((0, 0));
    let prog_client = if psvc_any != 0 { handle_dup(psvc_any, R_SEND | R_DUP) as u64 } else { 0 };
    close(psvc_any);

    let mut table = [Def::EMPTY; MAX_SERVICES];
    let nsvc = service_table(&mut table);
    let defs = &table[..nsvc];
    let mut svcs_all = [const { Svc::new() }; MAX_SERVICES];
    let svcs = &mut svcs_all[..nsvc];
    let mut narrowed = Narrowed::new();
    let mut sup = Sup { clock: Clock::new(uptime_ms()), qid: 0 };
    let mut roles = [Role::Other; MAX_SERVICES];
    for (r, d) in roles.iter_mut().zip(defs.iter()) {
        *r = d.role;
    }
    let roles = &roles[..nsvc];
    // Start in the start order (disk services first, network cards before their clients).
    let mut order = [0usize; MAX_SERVICES];
    let n = start_order(roles, &mut order);
    let mut names = [0u8; 256];
    let mut list = Out2::new(&mut names);
    for &i in &order[..n] {
        let (d, s) = (&defs[i], &mut svcs[i]);
        // `tests off`: not in test mode (the kernel self-tests); `tests gui`: only in testgui.
        if test.is_some() && (d.tests == TESTS_OFF || (d.tests == TESTS_GUI && !gui_test)) {
            s.life.st = St::Stopped;
            s.life.next_start = None;
            continue;
        }
        let sep = if list.len > 0 { ", " } else { "" };
        let _ = core::fmt::write(&mut list, format_args!("{}{}", sep, d.name()));
    }
    let ln = list.len;
    println!("init: starting services: {}", core::str::from_utf8(&names[..ln]).unwrap_or(""));
    for &i in &order[..n] {
        if svcs[i].life.st != St::Stopped {
            start_service(&defs[i], &mut svcs[i], &mut narrowed, &sup);
        }
    }

    let mut shell = start_shell(shell_path, test.is_some(), gui_test, test_arg, svc_client, prog_client);
    let mut started_at = uptime_ms();
    let mut orphans = 0u64;
    let handles_start = count_handles();
    // The end of `init test`: the program's exit code, the stop order and how far it got.
    let mut ending: Option<i32> = None;
    let mut stop_list = [0usize; MAX_SERVICES];
    let mut nstop = 0;
    let mut stop_at = 0;
    let mut boot_ok_done = false;
    let mut boot_ok_tries = 0u32;
    let mut boot_ok_next = 0u64;
    let mut stable_since: Option<u64> = None;
    loop {
        // Services waiting for a restart (not while `init test` is ending).
        let now = uptime_ms();
        // A/B start: every started service running (none restarting) for BOOT_OK_STABLE_MS, at
        // least one of them, and each answering now – looked at again before every attempt.
        if !boot_ok_done && ending.is_none() {
            if svcs.iter().all(|s| matches!(s.life.st, St::Running | St::Stopped | St::NoDevice | St::NoDriver)) {
                let since = *stable_since.get_or_insert(now);
                let running = || svcs.iter().filter(|s| s.life.st == St::Running);
                // Mutant (tests/update-test.sh --mutants): "running" is enough.
                let answering = cfg!(boot_mutant = "hungok") || (running().count() > 0 && running().all(|s| s.beat.fresh(sup.clock.now)));
                if now.saturating_sub(since) >= BOOT_OK_STABLE_MS && answering && now >= boot_ok_next {
                    boot_ok_tries += 1;
                    // Mutant (tests/update-test.sh --mutants): one attempt, whatever its result.
                    if boot_ok() || cfg!(boot_mutant = "okonce") {
                        boot_ok_done = true;
                    } else if boot_ok_tries == BOOT_OK_TRIES {
                        boot_ok_done = true;
                        // "may": a write that reached the disk and then reported an error counts.
                        println!("init: boot ok failed {} times - this start may not be confirmed and the next one may go back to the old kernel", BOOT_OK_TRIES);
                    } else {
                        boot_ok_next = uptime_ms() + BOOT_OK_RETRY_MS;
                    }
                }
            } else {
                stable_since = None;
            }
        }
        let mut timeout = 100;
        for (d, s) in defs.iter().zip(svcs.iter_mut()) {
            if let (true, Some(at)) = (s.life.may_spawn() && ending.is_none(), s.life.next_start) {
                if now >= at {
                    start_service(d, s, &mut narrowed, &sup);
                } else {
                    timeout = timeout.min(at - now);
                }
            }
        }
        // The shell's service channel, the program channel and the narrowed ones.
        let mut list = [(svc, W_READABLE); 2 + NARROW_MAX];
        let mut which = [usize::MAX; 2 + NARROW_MAX];
        list[1] = (psvc, W_READABLE);
        let mut k = 2;
        for (i, c) in narrowed.ch.iter().enumerate() {
            if c.0 != 0 {
                list[k] = (c.0, W_READABLE);
                which[k] = i;
                k += 1;
            }
        }
        let ready = wait_many(&list[..k], timeout.max(1)).unwrap_or(0);
        // Self-test image only: the kernel's INIT RESTART TEST makes init panic, to see the
        // kernel clean user space up before the next init.
        #[cfg(selftest)]
        if stat("/tmp/init-panic").is_ok() {
            let _ = unlink("/tmp/init-panic");
            panic!("init: a panic on purpose (self-test)");
        }
        if ready & 1 != 0 {
            serve_svc(svc, G_ALL, defs, svcs, &mut narrowed, &sup);
        }
        if ready & 2 != 0 {
            serve_svc(psvc, G_PROGRAMS, defs, svcs, &mut narrowed, &sup);
        }
        for e in 2..k {
            if ready & (1 << e) != 0 {
                let i = which[e];
                let (ch, grants) = narrowed.ch[i];
                // Nobody holds the other end any more: forget the channel.
                if serve_svc(ch, grants, defs, svcs, &mut narrowed, &sup) {
                    close(ch);
                    narrowed.ch[i] = (0, 0);
                }
            }
        }
        // Finished children: shell, services, orphans.
        loop {
            let Ok((pid, status)) = wait(WAIT_ANY, WNOHANG) else { break };
            if pid == 0 {
                break;
            }
            if pid == shell && ending.is_none() {
                if test.is_some() {
                    // Orphans still waiting – counted in the report (a service's PID goes to
                    // its own end, never lost here).
                    while let Ok((p, st)) = wait(WAIT_ANY, WNOHANG) {
                        if p == 0 {
                            break;
                        }
                        if let Some(i) = svcs.iter().position(|s| s.pid == p) {
                            service_ended(&defs[i], &mut svcs[i], st);
                        } else {
                            orphans += 1;
                        }
                    }
                    println!("init: test program ended, {} orphans reaped", orphans);
                    // Test mode: end of the program = end of init, after the services are
                    // stopped in the stop order (as `services stop` does, the loop goes on).
                    ending = Some(if status & STATUS_SIGNALED != 0 { 100 } else { status as i32 });
                    nstop = stop_order(roles, &mut stop_list);
                    #[cfg(reliab_mutant = "stoporder")]
                    {
                        // Mutant (tests/reliability-mutants.sh): the table order instead.
                        for (j, v) in stop_list[..nstop].iter_mut().enumerate() {
                            *v = j;
                        }
                    }
                    let mut names = [0u8; 256];
                    let mut l = Out2::new(&mut names);
                    for &i in &stop_list[..nstop] {
                        let sep = if l.len > 0 { ", " } else { "" };
        let _ = core::fmt::write(&mut l, format_args!("{}{}", sep, defs[i].name()));
                    }
                    let ln = l.len;
                    println!("init: stopping services: {}", core::str::from_utf8(&names[..ln]).unwrap_or(""));
                    continue;
                }
                // A shell that dies immediately after start (e.g. a corrupted file)
                // must not hog the CPU in a loop.
                if uptime_ms().saturating_sub(started_at) < 1000 {
                    sleep_ms(1000);
                }
                println!("init: shell {} {} - starting a new one", pid, describe_status(status));
                shell = start_shell(shell_path, test.is_some(), gui_test, test_arg, svc_client, prog_client);
                started_at = uptime_ms();
                continue;
            }
            if let Some(i) = svcs.iter().position(|s| s.pid == pid && pid != 0) {
                service_ended(&defs[i], &mut svcs[i], status);
            } else {
                // Orphan handed over by the kernel – already reaped.
                orphans += 1;
            }
        }
        // The supervision clock, then every service: heartbeat (replies before times), the
        // streak's healthy time (uptime), the stop and kill graces.
        sup.clock.advance(uptime_ms());
        let now = uptime_ms();
        for (d, s) in defs.iter().zip(svcs.iter_mut()) {
            heartbeat(d, s, &mut sup);
            s.life.fails.health(now, s.life.st == St::Running && s.beat.misses == 0);
            stop_tick(d, s);
        }
        // The end of `init test`: one service after another (the next begins when the previous
        // is stopped, or stuck 5 s after its kill); init ends when all are done.
        if let Some(code) = ending {
            while stop_at < nstop {
                let i = stop_list[stop_at];
                if !svcs[i].end_begun {
                    svcs[i].end_begun = true;
                    if begin_stop(&defs[i], &mut svcs[i]) == StopAns::StoppedNow {
                        println!("init: service {} stopped (exited in 0 ms), heartbeat open 0", defs[i].name());
                    }
                }
                if !svcs[i].life.done_for_end() {
                    break;
                }
                stop_at += 1;
            }
            if stop_at == nstop {
                let mut left = [0u8; 256];
                let mut l = Out2::new(&mut left);
                for (d, s) in defs.iter().zip(svcs.iter()) {
                    if s.life.st == St::Stopping {
                        let sep = if l.len > 0 { ", " } else { "" };
                        let _ = core::fmt::write(&mut l, format_args!("{}{} (pid {})", sep, d.name(), s.pid));
                    }
                }
                let ln = l.len;
                if ln > 0 {
                    println!("init: services still ending: {}", core::str::from_utf8(&left[..ln]).unwrap_or(""));
                }
                for (d, s) in defs.iter().zip(svcs.iter()) {
                    if d.hb_ms == 0 {
                        println!("init: heartbeat {}: off", d.name());
                    } else {
                        println!(
                            "init: heartbeat {}: {} pings, slowest {} ms, misses {}, open {}",
                            d.name(),
                            s.beat.pings,
                            s.beat.slowest,
                            s.beat.missed_total,
                            s.hb_reply.is_some() as u8
                        );
                    }
                }
                println!("init: handles {} at the start, {} at the end", handles_start, count_handles());
                return code;
            }
        }
    }
}
