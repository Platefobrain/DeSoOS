// Simple kernel shell.
//
// The regular shell is /bin/sh (user space, started by init).  This
// shell remains as:
//   * a fallback – when there is no /bin/init or init keeps crashing (user::run_init),
//   * a text source for user space: the sysinfo syscall (read-only: mem,
//     lspci, cpus...) and sysctl (reboot, halt, sync, stress – with the SYSCTL handle);
//     disk writes and run (test programs) – only here.
// Input from the PS/2 keyboard and from the terminal (serial), output to serial
// and the screen (console.rs).
//
// Line editing: arrows ←/→, Home/End, Backspace/Delete, history ↑/↓,
// Tab = command name completion, Ctrl+C = abandon line, Ctrl+U = clear
// line, Ctrl+L = clear screen.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt::Write;

use crate::console::{self, Key};

/// Version from Cargo.toml (build.sh passes it in the DESO_VERSION variable).
pub const VERSION: &str = match option_env!("DESO_VERSION") {
    Some(v) => v,
    None => "dev",
};

/// The shown part of the line is never narrower than this (a narrow screen, a long prompt).
const MIN_LINE: usize = 24;
/// The longest line (characters); longer than the screen – the line scrolls sideways.
const LINE_MAX: usize = 4096;
const HISTORY_MAX: usize = 32;

// --- Line editor ---

#[derive(Debug, PartialEq, Eq)]
pub enum Edit {
    /// Nothing to draw.
    Nothing,
    /// A character was appended at the end – just print it.
    Echo(char),
    /// The line changed – redraw it from scratch.
    Redraw,
    /// Enter – line is ready.
    Submit(String),
    /// Ctrl+C.
    Cancel,
    /// Ctrl+L.
    ClearScreen,
    /// Tab with several matching commands – show the list.
    Candidates(Vec<&'static str>),
}

pub struct LineEditor {
    buf: Vec<char>,
    cursor: usize,
    history: Vec<String>,
    /// Position in history while browsing ↑/↓ (None = editing a new line).
    browsing: Option<usize>,
    draft: Vec<char>,
    prompt: String,
    prompt_width: usize,
    /// The first character shown (the line scrolls sideways when it is wider than the
    /// screen).
    scroll: usize,
    /// The terminal's width in columns (console::columns()).
    columns: usize,
}

impl LineEditor {
    pub fn new() -> Self {
        let mut ed = LineEditor {
            buf: Vec::new(),
            cursor: 0,
            history: Vec::new(),
            browsing: None,
            draft: Vec::new(),
            prompt: String::new(),
            prompt_width: 0,
            scroll: 0,
            columns: console::columns(),
        };
        ed.set_prompt("/");
        ed
    }

    /// Prompt with the current directory: "deso:/disk> ".
    pub fn set_prompt(&mut self, cwd: &str) {
        self.prompt = alloc::format!("\x1b[1;32mdeso\x1b[0m:\x1b[1;34m{}\x1b[0m> ", cwd);
        self.prompt_width = "deso:".len() + cwd.chars().count() + 2;
    }

    /// The terminal's width (the screen console's columns; tests set their own).
    #[allow(dead_code)]
    pub fn set_columns(&mut self, columns: usize) {
        self.columns = columns;
        self.fix_scroll();
    }

    /// How many characters of the line fit after the prompt, one column left for the cursor.
    pub fn view_width(&self) -> usize {
        self.columns.saturating_sub(self.prompt_width + 1).max(MIN_LINE)
    }

    /// Keeps the cursor inside the shown part, and as much of the line shown as fits.
    fn fix_scroll(&mut self) {
        let w = self.view_width();
        if self.cursor < self.scroll {
            self.scroll = self.cursor;
        } else if self.cursor > self.scroll + w {
            self.scroll = self.cursor - w;
        }
        self.scroll = self.scroll.min(self.buf.len().saturating_sub(w));
    }

    pub fn line(&self) -> String {
        self.buf.iter().collect()
    }

    #[allow(dead_code)]
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn history(&self) -> &[String] {
        &self.history
    }

    fn set_line(&mut self, chars: Vec<char>) {
        self.buf = chars;
        self.cursor = self.buf.len();
    }

    pub fn handle(&mut self, key: Key) -> Edit {
        let before = self.scroll;
        let e = self.handle_key(key);
        self.fix_scroll();
        // A character at the end can only be echoed when the line did not scroll.
        match e {
            Edit::Echo(_) if self.scroll != before => Edit::Redraw,
            e => e,
        }
    }

    fn handle_key(&mut self, key: Key) -> Edit {
        match key {
            Key::Char(c) => {
                if self.buf.len() >= LINE_MAX {
                    return Edit::Nothing;
                }
                self.buf.insert(self.cursor, c);
                self.cursor += 1;
                if self.cursor == self.buf.len() { Edit::Echo(c) } else { Edit::Redraw }
            }
            Key::Backspace => {
                if self.cursor == 0 {
                    return Edit::Nothing;
                }
                self.cursor -= 1;
                self.buf.remove(self.cursor);
                Edit::Redraw
            }
            Key::Delete => {
                if self.cursor == self.buf.len() {
                    return Edit::Nothing;
                }
                self.buf.remove(self.cursor);
                Edit::Redraw
            }
            Key::Left if self.cursor > 0 => {
                self.cursor -= 1;
                Edit::Redraw
            }
            Key::Right if self.cursor < self.buf.len() => {
                self.cursor += 1;
                Edit::Redraw
            }
            Key::Home | Key::Ctrl('a') => {
                self.cursor = 0;
                Edit::Redraw
            }
            Key::End | Key::Ctrl('e') => {
                self.cursor = self.buf.len();
                Edit::Redraw
            }
            Key::Up => {
                if self.history.is_empty() {
                    return Edit::Nothing;
                }
                let pos = match self.browsing {
                    None => {
                        self.draft = self.buf.clone();
                        self.history.len() - 1
                    }
                    Some(0) => return Edit::Nothing,
                    Some(p) => p - 1,
                };
                self.browsing = Some(pos);
                self.set_line(self.history[pos].chars().collect());
                Edit::Redraw
            }
            Key::Down => {
                let Some(pos) = self.browsing else {
                    return Edit::Nothing;
                };
                if pos + 1 < self.history.len() {
                    self.browsing = Some(pos + 1);
                    self.set_line(self.history[pos + 1].chars().collect());
                } else {
                    self.browsing = None;
                    let draft = core::mem::take(&mut self.draft);
                    self.set_line(draft);
                }
                Edit::Redraw
            }
            Key::Enter => {
                let line = self.line();
                let trimmed = line.trim();
                if !trimmed.is_empty() && self.history.last().map(|s| s.as_str()) != Some(trimmed) {
                    if self.history.len() == HISTORY_MAX {
                        self.history.remove(0);
                    }
                    self.history.push(String::from(trimmed));
                }
                self.reset();
                Edit::Submit(line)
            }
            Key::Ctrl('c') => {
                self.reset();
                Edit::Cancel
            }
            Key::Ctrl('u') => {
                self.buf.clear();
                self.cursor = 0;
                Edit::Redraw
            }
            Key::Ctrl('l') => Edit::ClearScreen,
            Key::Tab => self.complete(),
            _ => Edit::Nothing,
        }
    }

    fn reset(&mut self) {
        self.buf.clear();
        self.cursor = 0;
        self.scroll = 0;
        self.browsing = None;
        self.draft.clear();
    }

    /// Command name completion (first word only, cursor at the end).
    fn complete(&mut self) -> Edit {
        if self.cursor != self.buf.len() || self.buf.contains(&' ') {
            return Edit::Nothing;
        }
        let prefix = self.line();
        let matches: Vec<&'static str> =
            COMMANDS.iter().map(|c| c.name).filter(|n| n.starts_with(prefix.as_str())).collect();
        match matches.len() {
            0 => Edit::Nothing,
            1 => {
                let mut chars: Vec<char> = matches[0].chars().collect();
                chars.push(' ');
                self.set_line(chars);
                Edit::Redraw
            }
            _ => Edit::Candidates(matches),
        }
    }

    /// Draws prompt + line and positions the cursor.
    /// The prompt and the shown part of the line, the cursor in its place.
    pub fn render(&self, out: &mut dyn Write) {
        let end = (self.scroll + self.view_width()).min(self.buf.len());
        let shown: String = self.buf[self.scroll..end].iter().collect();
        let _ = write!(out, "\r{}{}\x1b[K", self.prompt, shown);
        let back = end - self.cursor;
        if back > 0 {
            let _ = write!(out, "\x1b[{}D", back);
        }
    }

    /// After Enter: a line wider than the window was shown scrolled – it is printed again
    /// whole (the terminal wraps it), so the screen keeps the command that ran.
    pub fn render_submitted(&self, line: &str, out: &mut dyn Write) {
        if line.chars().count() > self.view_width() {
            let _ = write!(out, "\r{}{}\x1b[K", self.prompt, line);
        }
    }
}

// --- Commands ---

struct Command {
    name: &'static str,
    usage: &'static str,
    help: &'static str,
    run: fn(args: &str, out: &mut dyn Write, ctx: &mut Context),
}

/// Shell data available to commands.
pub struct Context<'a> {
    pub history: &'a [String],
    /// Current directory (absolute path).
    pub cwd: &'a mut String,
    /// Lines that must reach the caller while a command still runs (`desofs check`'s
    /// progress from a program – its output otherwise comes only at the end).  None: into
    /// the command's output as usual (the kernel shell writes that to the screen at once).
    pub progress: Option<&'a mut dyn FnMut(&str)>,
}

static COMMANDS: &[Command] = &[
    Command { name: "help", usage: "help", help: "list commands", run: cmd_help },
    Command { name: "clear", usage: "clear", help: "clear the screen (also Ctrl+L)", run: cmd_clear },
    Command { name: "echo", usage: "echo <text>", help: "print text", run: cmd_echo },
    Command { name: "ver", usage: "ver", help: "system version", run: cmd_ver },
    Command { name: "uptime", usage: "uptime", help: "time since the timer started", run: cmd_uptime },
    Command { name: "mem", usage: "mem", help: "physical memory, kernel heap and image", run: cmd_mem },
    Command { name: "counters", usage: "counters", help: "kernel counters as numbers (leak checks)", run: cmd_counters },
    Command { name: "irq", usage: "irq", help: "interrupt counters per IRQ line", run: cmd_irq },
    Command { name: "sleep", usage: "sleep <ms>", help: "wait (the shell task sleeps)", run: cmd_sleep },
    Command { name: "ps", usage: "ps", help: "list tasks (id, state, CPU, CPU time)", run: cmd_ps },
    Command { name: "cpus", usage: "cpus", help: "processors: online, current task, timer ticks, IPIs", run: cmd_cpus },
    Command { name: "dcp", usage: "dcp [inspect <pid> | audit]", help: "permissions (DCP): who may do what, capabilities of a process, refusals", run: cmd_dcp },
    Command { name: "stress", usage: "stress [s]", help: "SMP stress test: processes, files, spinlocks (default 10 s)", run: cmd_stress },
    Command { name: "spawn", usage: "spawn <spin|tick>", help: "start a demo task: spin = busy loop, tick = wakes every 1 s", run: cmd_spawn },
    Command { name: "kill", usage: "kill <id>", help: "ask a task to end", run: cmd_kill },
    Command { name: "run", usage: "run <prog> [n] [&]", help: "run a ring 3 test program, n copies at once (no name: list)", run: cmd_run },
    Command { name: "keys", usage: "keys", help: "show raw key events (Esc ends)", run: cmd_keys },
    Command { name: "colors", usage: "colors", help: "show the 16 console colors", run: cmd_colors },
    Command { name: "history", usage: "history", help: "command history", run: cmd_history },
    Command { name: "lspci", usage: "lspci [-v]", help: "list PCI devices (-v: BARs, capabilities)", run: cmd_lspci },
    Command { name: "acpi", usage: "acpi", help: "ACPI tables (MCFG = PCIe ECAM)", run: cmd_acpi },
    Command { name: "iommu", usage: "iommu", help: "IOMMU (AMD-Vi): units, mode, how each PCI device is seen", run: cmd_iommu },
    Command { name: "screen", usage: "screen", help: "the screen for the GUI: size, what is shown, presents", run: cmd_screen },
    Command { name: "disk", usage: "disk [read|write]", help: "disks: list | read <n> <lba> | write <n> <lba> <text>", run: cmd_disk },
    Command { name: "ls", usage: "ls [path]", help: "list a directory", run: cmd_ls },
    Command { name: "cd", usage: "cd [path]", help: "change directory (no argument: /)", run: cmd_cd },
    Command { name: "pwd", usage: "pwd", help: "print current directory", run: cmd_pwd },
    Command { name: "cat", usage: "cat <file>", help: "print a file", run: cmd_cat },
    Command { name: "hexdump", usage: "hexdump <file>", help: "print a file in hex", run: cmd_hexdump },
    Command { name: "touch", usage: "touch <file>", help: "create an empty file", run: cmd_touch },
    Command { name: "write", usage: "write <file> <text>", help: "replace file content (same as echo text > file)", run: cmd_write },
    Command { name: "mkdir", usage: "mkdir <dir>", help: "create a directory", run: cmd_mkdir },
    Command { name: "rm", usage: "rm <path>", help: "remove a file or an empty directory", run: cmd_rm },
    Command { name: "cp", usage: "cp <src> <dst>", help: "copy a file (also between / and /disk)", run: cmd_cp },
    Command { name: "mv", usage: "mv <src> <dst>", help: "move/rename a file (copy + remove)", run: cmd_mv },
    Command { name: "stat", usage: "stat <path>", help: "file information", run: cmd_stat },
    Command { name: "mount", usage: "mount", help: "list mounted file systems", run: cmd_mount },
    Command { name: "df", usage: "df", help: "free space per file system", run: cmd_df },
    Command { name: "desofs", usage: "desofs info|format|mount|unmount|check|repair|snapshot <disk> | ramdisk <MiB>", help: "DeSoFS: info, format, mount (disk 0 at /disk, others at /desofs), unmount, check, repair, snapshot create|list|mount|delete|restore, ramdisk (a RAM disk to format)", run: cmd_desofs },
    Command { name: "sync", usage: "sync", help: "flush file system buffers to disk", run: cmd_sync },
    Command { name: "date", usage: "date", help: "date and time from the RTC (UTC), whether the clock is plausible, the last known good time (nettime compares the clock with NTP servers)", run: cmd_date },
    Command { name: "reboot", usage: "reboot", help: "restart the computer", run: cmd_reboot },
    Command { name: "halt", usage: "halt", help: "stop the CPU", run: cmd_halt },
];

fn cmd_help(_: &str, out: &mut dyn Write, _: &mut Context) {
    let _ = writeln!(out, "Commands:");
    for c in COMMANDS {
        let _ = writeln!(out, "  \x1b[1m{:<12}\x1b[0m {}", c.usage, c.help);
    }
    let _ = writeln!(out, "Keys: arrows, Home/End, Tab (complete), Up/Down (history), Ctrl+C, Ctrl+U, Ctrl+L");
    let _ = writeln!(out, "      Scroll back: Shift+Up/Down (1 line), Shift+PgUp/PgDn (1 screen), wheel");
}

fn cmd_clear(_: &str, out: &mut dyn Write, _: &mut Context) {
    let _ = write!(out, "\x1b[2J\x1b[H");
}

fn cmd_echo(args: &str, out: &mut dyn Write, _: &mut Context) {
    let _ = writeln!(out, "{}", split_args(args).join(" "));
}

fn cmd_ver(_: &str, out: &mut dyn Write, _: &mut Context) {
    let _ = writeln!(
        out,
        "DeSo OS v{} (x86_64, UEFI, ABI {}.{}){}",
        VERSION,
        crate::userspace::elf_loader::ABI_MAJOR,
        crate::userspace::elf_loader::ABI_MINOR,
        BUILD_TAG.filter(|t| !t.is_empty()).map(|t| alloc::format!(", build {}", t)).unwrap_or_default()
    );
}

fn cmd_uptime(_: &str, out: &mut dyn Write, _: &mut Context) {
    let ms = crate::time::uptime_ms();
    let _ = writeln!(
        out,
        "up {}.{:03} s ({} ticks, {} Hz, {} ms)",
        ms / 1000,
        ms % 1000,
        crate::time::ticks(),
        crate::time::HZ,
        ms
    );
}

fn cmd_mem(_: &str, out: &mut dyn Write, _: &mut Context) {
    mem_report(out);
}

/// `counters` (also `sysinfo counters`): one "name value" pair per line, for programs that
/// look for leaks (/bin/soak).  Free frames are counted after the task stack cache is
/// emptied, so stacks kept for reuse do not look like a leak.
fn cmd_counters(_: &str, out: &mut dyn Write, _: &mut Context) {
    let tasks = crate::sched::tasks();
    let dead = tasks.iter().filter(|t| t.state == crate::sched::State::Dead).count();
    let _ = writeln!(out, "frames_free {}", crate::sched::stack::free_frames_flushed());
    let _ = writeln!(out, "heap_used {}", crate::memory::heap_used_bytes());
    let _ = writeln!(out, "heap_mapped {}", crate::memory::heap_mapped_bytes());
    // Caches inside heap_used – they fill up to a limit and stay (not a leak).
    let _ = writeln!(out, "heap_console {}", crate::console::scrollback_bytes());
    // DeSoFS block caches (frames + index, all volumes; emptied at unmount).
    let _ = writeln!(out, "fs_cache_bytes {}", crate::fs::desofs::cache::used());
    // The random number generator: reseeds, output, switched-off hardware sources.
    let (rs, src) = crate::random::summary();
    let _ = writeln!(out, "rng_reseeds {}", rs.reseeds);
    let _ = writeln!(out, "rng_bytes_out {}", rs.bytes_out);
    let _ = writeln!(out, "rng_sources_disabled {}", src.iter().filter(|(_, st)| *st == "disabled").count());
    let _ = writeln!(out, "rng_trust_cpu {}", rs.policy.trust_cpu as u8);
    let _ = writeln!(out, "rng_trust_bootloader {}", rs.policy.trust_bootloader as u8);
    let _ = writeln!(out, "tasks {}", tasks.len());
    let _ = writeln!(out, "tasks_dead {}", dead);
    let _ = writeln!(out, "processes {}", crate::userspace::process::LIVE_PROCS.load(core::sync::atomic::Ordering::Relaxed));
    let _ = writeln!(out, "zombies {}", crate::userspace::procs::zombies().len());
    let _ = writeln!(out, "ipc_bytes {}", crate::userspace::kbuf::stats().0);
    // Self-test builds: every message waiting in a channel queue (soak: whose bytes these are).
    #[cfg(selftest)]
    for l in crate::userspace::channel::watch::report() {
        let _ = writeln!(out, "{}", l);
    }
    let _ = writeln!(out, "ramfs_bytes {}", crate::fs::ramfs::bytes_used());
    // Interruptible operations started without Ctrl+C (every entry taken – only kill stops them).
    let _ = writeln!(out, "interruptible_full {}", crate::console::INTERRUPTIBLE_FULL.load(core::sync::atomic::Ordering::Relaxed));
    // Memory of every process: heap (brk) + other areas, "mem_<pid>_<name> <bytes>".
    let mut procs: Vec<(u64, u64)> = Vec::new();
    crate::sched::for_each_process(|pid, p| {
        let (b, m) = p.mem.footprint();
        procs.push((pid, b + m));
    });
    for (pid, bytes) in procs {
        let name = tasks.iter().find(|t| t.id == pid).map(|t| t.name.as_str()).unwrap_or("?");
        let _ = writeln!(out, "mem_{}_{} {}", pid, name, bytes);
    }
}

/// `mem` (also the automatic stress test after boot).
pub fn mem_report(out: &mut dyn Write) {
    let free = crate::memory::free_frame_count();
    let _ = writeln!(out, "physical: {} free frames = {} MiB", free, free * 4 / 1024);
    let _ = writeln!(
        out,
        "heap:     {} KiB used, {} KiB mapped",
        crate::memory::heap_used_bytes() / 1024,
        crate::memory::heap_mapped_bytes() / 1024
    );
    let (used, max) = crate::sched::stack::used_slots();
    let _ = writeln!(out, "stacks:   {} of {} task stack slots used ({} tasks)", used, max, crate::sched::tasks().len());
    let k = crate::memory::kernel_layout();
    let _ = writeln!(
        out,
        "kernel:   {:#x} phys {:#x}, {} KiB, stack {} KiB",
        k.kernel_virt,
        k.kernel_phys,
        k.kernel_size / 1024,
        k.stack_size / 1024
    );
}

fn cmd_irq(_: &str, out: &mut dyn Write, _: &mut Context) {
    const NAMES: [&str; 16] = [
        "timer (PIT)", "keyboard", "cascade", "COM2", "COM1", "LPT2", "floppy", "LPT1",
        "RTC", "", "", "", "mouse", "FPU", "ATA 1", "ATA 2",
    ];
    use crate::arch::x86_64::irq;
    let _ = writeln!(out, "interrupt controller: {}", if irq::ioapic_mode() { "I/O APIC + Local APIC" } else { "8259 PIC" });
    for line in 0..16u8 {
        let n = irq::count(line);
        let masked = irq::is_masked(line);
        if n > 0 || !masked {
            let _ = writeln!(
                out,
                "IRQ{:<2} {:<12} {:>10}{}",
                line,
                NAMES[line as usize],
                n,
                if masked { "  (masked)" } else { "" }
            );
        }
    }
    // Keyboard – how many bytes came via interrupt, how many via polling.
    let (by_irq, by_poll) = crate::drivers::keyboard::delivery_stats();
    let _ = writeln!(out, "PS/2 keyboard bytes: {} via IRQ1, {} via polling", by_irq, by_poll);
    for v in crate::arch::x86_64::msi::MSI_BASE..crate::arch::x86_64::msi::MSI_BASE + crate::arch::x86_64::msi::MSI_VECTORS {
        let n = crate::arch::x86_64::msi::count(v as u8);
        if n > 0 {
            let _ = writeln!(out, "MSI vector {:#x} {:>10}", v, n);
        }
    }
}

fn cmd_sleep(args: &str, out: &mut dyn Write, _: &mut Context) {
    match args.trim().parse::<u64>() {
        Ok(ms) if ms <= 60_000 => {
            let before = crate::time::ticks();
            crate::time::sleep_ms(ms);
            let _ = writeln!(out, "slept {} ticks", crate::time::ticks() - before);
        }
        _ => {
            let _ = writeln!(out, "usage: sleep <ms>  (0..60000)");
        }
    }
}

// --- Tasks ---

fn cmd_ps(_: &str, out: &mut dyn Write, _: &mut Context) {
    use crate::sched;
    let list = sched::tasks();
    let up = crate::time::ticks().max(1);
    let _ = writeln!(out, "  ID  NAME          MODE    STATE    CPU   CPU ms   CPU%  SWITCHES");
    for t in &list {
        // CPU it runs on ("~n" – not running, last ran on CPU n).
        let cpu = match t.cpu {
            Some(c) => alloc::format!("{}", c),
            None => alloc::format!("~{}", t.last_cpu),
        };
        let _ = writeln!(
            out,
            "{:>4}  {:<12}  {:<6}  {:<8} {:>3} {:>7}  {:>4}%  {:>8}",
            t.id,
            t.name,
            if t.user { "user" } else { "kernel" },
            t.state.name(),
            cpu,
            t.cpu_ticks,
            t.cpu_ticks * 100 / up,
            t.switches
        );
    }
    let _ = writeln!(
        out,
        "{} tasks, {} context switches, uptime {} ms, {} ms quantum",
        list.len(),
        sched::total_switches(),
        up,
        sched::QUANTUM_TICKS
    );
}

/// Processors – state, current task, timer ticks, IPIs.
fn cmd_cpus(_: &str, out: &mut dyn Write, _: &mut Context) {
    cpus_report(out);
}

/// `cpus` (also the automatic stress test after boot).
pub fn cpus_report(out: &mut dyn Write) {
    use crate::arch::x86_64::{cpu::MAX_CPUS, lapic, smp};
    let _ = writeln!(
        out,
        "{} CPU(s) online, kernel: Big Kernel Lock, LAPIC timer {} ticks/ms",
        smp::online_count(),
        lapic::timer_ticks_per_ms()
    );
    let _ = writeln!(out, " CPU  APIC  TASK                  TIMER   IPI");
    for c in 0..MAX_CPUS {
        if !smp::online(c) {
            continue;
        }
        let task = match crate::sched::current_on(c) {
            Some((id, _, true)) => alloc::format!("idle ({})", id),
            Some((id, name, _)) => alloc::format!("{} {}", id, name),
            None => alloc::string::String::from("-"),
        };
        let (timer, ipi) = smp::counters(c);
        let timer = if c == 0 { alloc::format!("PIT {}", crate::time::ticks()) } else { alloc::format!("{}", timer) };
        let _ = writeln!(out, "{:>4}  {:>4}  {:<20}  {:>6}  {:>4}", c, smp::apic_id(c), task, timer, ipi);
    }
    // Lock metrics – how much waiting on the BKL (the goal is to bring this to zero).
    let (acq, cont, cyc) = crate::sched::bkl::stats();
    let _ = writeln!(
        out,
        "Big Kernel Lock: {} taken, {} had to wait ({}%), {} ms waiting in total (all CPUs added up)",
        acq,
        cont,
        if acq > 0 { cont * 100 / acq } else { 0 },
        cyc / 1000
    );
    // Time spent in the idle task (since boot; APs start roughly at the beginning).
    {
        let online: alloc::vec::Vec<usize> = (0..MAX_CPUS).filter(|&c| smp::online(c)).collect();
        let idle: u64 = online.iter().map(|&c| crate::sched::idle_us(c)).sum();
        let total = crate::time::uptime_ms() * 1000 * online.len() as u64;
        let _ = writeln!(
            out,
            "idle: {} ms of {} ms CPU time since boot ({}%)",
            idle / 1000,
            total / 1000,
            if total > 0 { idle * 100 / total } else { 0 }
        );
    }
    // Who takes the BKL – call sites sorted by time (waiting +
    // holding); these are the ones to remove first.
    let sites = crate::sched::bkl::site_stats();
    let lost = crate::sched::bkl::site_overflow();
    let _ = writeln!(
        out,
        "BKL by site (top {} of {}, by wait + hold time){}:",
        sites.len().min(8),
        sites.len(),
        if lost > 0 { alloc::format!(", {} takes not tracked", lost) } else { alloc::string::String::new() }
    );
    for e in sites.iter().take(8) {
        let name = if e.line == 0 {
            alloc::string::String::from(e.file)
        } else {
            alloc::format!("{}:{}", e.file.trim_start_matches("kernel/"), e.line)
        };
        let _ = writeln!(
            out,
            "  {:<38} {:>9} taken, {:>3}% waited, wait {:>7} ms, held {:>7} ms",
            name,
            e.taken,
            if e.taken > 0 { e.waited * 100 / e.taken } else { 0 },
            e.wait_us / 1000,
            e.held_us / 1000
        );
    }
    // Sleeping locks (KMutex) – waiting is sleeping, not spinning,
    // so it does not show in the BKL / scheduler lock, only in "idle".
    for e in crate::sched::sync::kmutex_stats() {
        let _ = writeln!(
            out,
            "sleeping lock {:<26} {:>9} taken, {:>3}% slept, {:>3}% spun, wait {:>7} ms, held {:>7} ms",
            e.name,
            e.acquires,
            if e.acquires > 0 { e.waited * 100 / e.acquires } else { 0 },
            if e.acquires > 0 { e.spun * 100 / e.acquires } else { 0 },
            e.wait_us / 1000,
            e.held_us / 1000
        );
    }
    for e in crate::sched::sync::krwlock_stats() {
        let _ = writeln!(
            out,
            "sleeping lock {:<26} {:>9} reads + {} writes, waited {} + {} ({} by spinning), wait {:>7} ms",
            e.name,
            e.reads,
            e.writes,
            e.read_waited,
            e.write_waited,
            e.spun,
            e.wait_us / 1000
        );
    }
    // Spinning reader–writer locks (ramfs tree).
    for e in crate::sched::spin::rwspin_stats() {
        let _ = writeln!(
            out,
            "spin rwlock {:<28} {:>9} reads + {} writes, waited {} + {}, wait {:>7} ms, held {:>6} ms",
            e.name,
            e.reads,
            e.writes,
            e.read_waited,
            e.write_waited,
            e.wait_us / 1000,
            e.held_us / 1000
        );
    }
    let (sacq, scont, sdl) = crate::sched::spin::stats();
    let _ = writeln!(out, "spinlocks: {} taken, {} had to wait, {} deadlock report(s)", sacq, scont, sdl);
    // TLB shootdown.
    let (req, ipis, full, wait_us, handled) = crate::arch::x86_64::tlb::stats();
    let _ = writeln!(
        out,
        "TLB shootdown: {} requests ({} full flush), {} IPIs, {} acks ({} while waiting with IF=0), {} us waiting for acks",
        req,
        full,
        ipis,
        handled,
        crate::arch::x86_64::tlb::polled(),
        wait_us
    );
    // Scheduler lock (per-CPU run queue decision).
    let (sa, sc, sw) = crate::sched::sched_lock_stats();
    let _ = writeln!(
        out,
        "scheduler lock: {} taken, {} had to wait ({}%), {} ms waiting in total",
        sa,
        sc,
        if sa > 0 { sc * 100 / sa } else { 0 },
        sw / 1000
    );
    // Who takes the scheduler lock (file:line).
    let (ssites, slost) = crate::sched::sched_lock_sites();
    let _ = writeln!(
        out,
        "scheduler lock by site (top {} of {}, by wait + hold time){}:",
        ssites.len().min(10),
        ssites.len(),
        if slost > 0 { alloc::format!(", {} takes not tracked", slost) } else { alloc::string::String::new() }
    );
    for e in ssites.iter().take(10) {
        let _ = writeln!(
            out,
            "  {:<26} {:>8} taken, {:>3}% waited, wait {:>7} ms, held {:>6} ms",
            e.file,
            e.taken,
            if e.taken > 0 { e.waited * 100 / e.taken } else { 0 },
            e.wait_us / 1000,
            e.held_us / 1000
        );
    }
    // Task switches outside the scheduler lock; waits for a task
    // that was still leaving another CPU (the on_cpu flag).
    let (wmax, wsite, wlong, wirq) = crate::sched::sched_wait_extremes();
    let _ = writeln!(
        out,
        "scheduler lock: longest wait {} us ({}), {} waits over 100 us, longest wait in an interrupt {} us",
        wmax, wsite, wlong, wirq
    );
    let (ph, ih, skip, grow, shrink, avg) = crate::sched::idle_poll_stats();
    let _ = writeln!(
        out,
        "idle: spins before hlt ({} up to {} us, now avg {} us): {} wake-ups while spinning ({} without IPI), {} halts, window {} x up / {} x down",
        if crate::sched::idle_adapt() { "adaptive" } else { "fixed" },
        crate::sched::idle_poll_us(),
        avg,
        ph,
        skip,
        ih,
        grow,
        shrink
    );
    // Limits – processes, kernel memory reserve, IPC buffers, ramfs.
    let (res, denied) = crate::memory::user_reserve_stats();
    let (kb, kb_denied) = crate::userspace::kbuf::stats();
    let _ = writeln!(
        out,
        "limits: {} of {} processes, kernel memory reserve {} MiB ({} user frame(s) refused), IPC buffers {} of {} KiB ({} refused), ramfs {} of {} KiB",
        crate::userspace::process::LIVE_PROCS.load(core::sync::atomic::Ordering::Relaxed),
        crate::userspace::process::MAX_PROCS,
        res * 4096 / (1024 * 1024),
        denied,
        kb / 1024,
        crate::userspace::kbuf::KBUF_MAX / 1024,
        kb_denied,
        crate::fs::ramfs::bytes_used() / 1024,
        crate::fs::ramfs::RAMFS_MAX / 1024
    );
    let (sw_n, ow_n, ow_us) = crate::sched::switch_stats();
    let _ = writeln!(
        out,
        "scheduler: {} task switches outside the lock, {} waited for a task still leaving another CPU ({} us in total)",
        sw_n, ow_n, ow_us
    );
    // Process memory – lazy pages.
    let (traps, pf_pages, copy_pages, calls) = crate::userspace::vm::stats();
    let _ = writeln!(
        out,
        "process memory: {} page faults -> {} pages ({}.{} per fault), {} pages via kernel copy, {} brk/mmap",
        traps,
        pf_pages,
        if traps > 0 { pf_pages / traps } else { 0 },
        if traps > 0 { pf_pages * 10 / traps % 10 } else { 0 },
        copy_pages,
        calls
    );
    // Syscalls without the BKL.
    let (fast, slow) = crate::userspace::syscalls::syscall_stats();
    let fast_all: u64 = fast.iter().sum();
    let _ = writeln!(
        out,
        "syscalls: {} without BKL (getpid {}, uptime {}, write {}, files {}, processes {}, sleep/yield {}), {} under BKL ({}% without)",
        fast_all,
        fast[0],
        fast[1],
        fast[2],
        fast[3],
        fast[4],
        fast[5],
        slow,
        if fast_all + slow > 0 { fast_all * 100 / (fast_all + slow) } else { 0 }
    );
    let _ = writeln!(
        out,
        "clock: {} ticks added for lost PIT interrupts (caught up from HPET), longest gap between timer interrupts {} us, {} gaps over 2 ms",
        crate::time::caught_up_ticks(),
        crate::time::tick_gaps().0,
        crate::time::tick_gaps().1
    );
    // The ticks against the HPET at the last update (both from one PIT interrupt) and the counters.
    let (no_adv, def_irqs, def_max, wrap, _) = crate::time::clock_counters();
    match crate::time::clock_snapshot() {
        Ok(Some(s)) => {
            let _ = writeln!(
                out,
                "clock: ticks minus HPET {} us at the last update ({} us ago); {} interrupts without a tick, {} cut by the limit (largest rest {} ticks), {} gaps that may have lost HPET wrap periods",
                crate::time::snapshot_error_us(&s),
                crate::time::snapshot_lag_us(&s),
                no_adv,
                def_irqs,
                def_max,
                wrap
            );
        }
        _ => {
            let _ = writeln!(out, "clock: the ticks are not compared with the HPET (one CPU or no HPET) - each PIT interrupt adds one tick");
        }
    }
    // Where CPU 0 was during each long gap (addr2line -e build/kernel.elf <address>).
    // "ints": other interrupts CPU 0 took during the gap (> 0: CPU 0 was alive,
    // only the PIT interrupt was missing; 0: stuck with IF = 0 or stopped by firmware).
    for (i, g) in crate::time::gap_log().iter().enumerate().take(8) {
        let _ = write!(out, "clock gap {}: from {} ms, {} us, {} other interrupts, ", i + 1, g.start_ms, g.us, g.ints);
        if g.rip == 0 {
            let _ = writeln!(out, "not probed");
            continue;
        }
        let mut stack = String::new();
        for a in g.stack.iter().filter(|&&a| a != 0) {
            let _ = write!(stack, " {:#x}", a);
        }
        let _ = writeln!(
            out,
            "CPU 0 at {:#x} ({}) IF={} stack:{}",
            g.rip,
            if g.cs & 3 == 3 { "user" } else { "kernel" },
            (g.rflags >> 9) & 1,
            if stack.is_empty() { String::from(" -") } else { stack }
        );
    }
    if let Some(m) = crate::acpi::madt() {
        if m.cpus.len() > smp::online_count() {
            let _ = writeln!(out, "MADT lists {} CPU(s); {} not started", m.cpus.len(), m.cpus.len() - smp::online_count());
        }
    }
}

/// Permissions (DCP, user/dcp.rs) – the emergency shell sees every process.
fn cmd_dcp(args: &str, out: &mut dyn Write, _: &mut Context) {
    match crate::userspace::dcp::dcp(args, None) {
        Some(text) => {
            let _ = write!(out, "{}", text);
        }
        None => {
            let _ = writeln!(out, "{}", crate::userspace::dcp::USAGE);
        }
    }
}

/// SMP stress test (user/stress.rs).
fn cmd_stress(args: &str, out: &mut dyn Write, _: &mut Context) {
    let secs = match args.trim() {
        "" => 10,
        a => match a.parse::<u64>() {
            Ok(s) if (1..=600).contains(&s) => s,
            _ => {
                let _ = writeln!(out, "usage: stress [seconds]  (1..600)");
                return;
            }
        },
    };
    crate::serial_println!("[STRESS] {} s on {} CPU(s)...", secs, crate::arch::x86_64::smp::online_count());
    match crate::userspace::stress::run(secs * 1000) {
        Ok(r) => {
            for (i, l) in r.lines().iter().enumerate() {
                let _ = writeln!(out, "{}{}", if i == 0 { "stress PASS: " } else { "" }, l);
            }
        }
        Err(e) => {
            let _ = writeln!(out, "stress FAIL: {}", e);
        }
    }
}

/// Demo: a loop that never yields the CPU – works only thanks to preemption.
fn demo_spin(_: usize) {
    let mut n: u64 = 0;
    while !crate::sched::should_exit() {
        for _ in 0..10_000 {
            n = core::hint::black_box(n.wrapping_add(1));
        }
    }
}

/// Demo: wakes up every second (sleeps – does not occupy the CPU).
fn demo_tick(_: usize) {
    while !crate::sched::should_exit() {
        crate::time::sleep_ms(1000);
    }
}

fn cmd_spawn(args: &str, out: &mut dyn Write, _: &mut Context) {
    let (name, entry): (&str, fn(usize)) = match args.trim() {
        "spin" => ("spin", demo_spin),
        "tick" => ("tick", demo_tick),
        _ => {
            let _ = writeln!(out, "usage: spawn <spin|tick>  (spin = busy loop, tick = sleeps 1 s in a loop)");
            return;
        }
    };
    match crate::sched::spawn(name, entry, 0) {
        Ok(id) => {
            let _ = writeln!(out, "started task {} '{}' (see 'ps', stop with 'kill {}')", id, name, id);
        }
        Err(e) => {
            let _ = writeln!(out, "spawn: {}", e);
        }
    }
}

fn cmd_kill(args: &str, out: &mut dyn Write, _: &mut Context) {
    let Ok(id) = args.trim().parse::<u64>() else {
        let _ = writeln!(out, "usage: kill <id>  (ids: see 'ps')");
        return;
    };
    if !crate::sched::request_exit(id) {
        let _ = writeln!(out, "kill: no such task or it cannot be stopped ({})", id);
        return;
    }
    // The task finishes on its own at the next opportunity – wait a moment.
    for _ in 0..100 {
        if crate::sched::task_info(id).is_none() {
            let _ = writeln!(out, "task {} ended", id);
            return;
        }
        crate::time::sleep_ms(10);
    }
    let _ = writeln!(out, "task {} was asked to end (it has not finished yet)", id);
}

/// Test program in ring 3.  `run <prog> [n] [&]`: n copies at once
/// (1..16); in the foreground the shell waits for all of them to finish (Ctrl+C =
/// kill), with `&` they run in the background.
fn cmd_run(args: &str, out: &mut dyn Write, ctx: &mut Context) {
    use crate::userspace;
    let first = args.split_whitespace().next().unwrap_or("").trim_end_matches('&');
    // ELF program – a path (with '/') or /bin/<name>; then the built-in
    // programs (asm).
    if !first.is_empty() {
        if let Some(path) = find_program(first, ctx.cwd) {
            run_elf(&path, args, out, ctx);
            return;
        }
        if first.contains('/') {
            let _ = writeln!(out, "run: {}: no such program file", first);
            return;
        }
    }
    let mut parts = args.split_whitespace();
    let first = parts.next().unwrap_or("");
    let mut background = first.ends_with('&');
    let name = first.trim_end_matches('&');
    let mut count = 1usize;
    for t in parts {
        if t.ends_with('&') {
            background = true;
        }
        let t = t.trim_end_matches('&');
        if t.is_empty() {
            continue;
        }
        match t.parse::<usize>() {
            Ok(n) if (1..=16).contains(&n) => count = n,
            _ => {
                let _ = writeln!(out, "usage: run <program> [n] [&]   (n = 1..16 copies at once)");
                return;
            }
        }
    }
    let Some(code) = userspace::programs::code(name) else {
        let bin = bin_programs();
        if !name.is_empty() {
            let programs = userspace::programs::LIST
                .iter()
                .map(|(n, _)| *n)
                .filter(|n| *n != "ret")
                .chain(bin.iter().map(|s| s.as_str()));
            match closest(name, programs) {
                Some(p) => {
                    let _ = writeln!(out, "run: unknown program '{}' - did you mean '{}'?", name, p);
                }
                None => {
                    let _ = writeln!(out, "run: unknown program '{}' ('run' lists the programs)", name);
                }
            }
            return;
        }
        let _ = writeln!(out, "usage: run <program|path> [args...] [&]   (ring 3, own address space)");
        let _ = writeln!(out, "ELF programs in /bin (run <name> [args...] [&]):");
        let _ = writeln!(out, "  {}", if bin.is_empty() { String::from("(none)") } else { bin.join("  ") });
        let _ = writeln!(out, "built-in test programs (run <name> [n] [&], n = 1..16 copies):");
        for (n, about) in userspace::programs::LIST {
            // Names taken by /bin (hello, cat) – the ELF program wins.
            if *n != "ret" && !bin.iter().any(|b| b == n) {
                let _ = writeln!(out, "  {:<10} {}", n, about);
            }
        }
        return;
    };
    // Initial value in the process data page (e.g. "xmm" fills the
    // registers with it) – different for every run and every copy.
    let base = crate::time::ticks() << 20;
    let mut ids = Vec::new();
    for i in 0..count {
        match userspace::spawn_process(name, code, base + ((i as u64) << 40)) {
            Ok(id) => ids.push(id),
            Err(e) => {
                let _ = writeln!(out, "run: {}", e);
                break;
            }
        }
    }
    if ids.is_empty() {
        return;
    }
    if background {
        report_background(&ids, name, out);
        return;
    }
    wait_foreground(&ids);
    if ids.len() > 1 {
        let ok = ids
            .iter()
            .filter(|id| matches!(userspace::exit_info(**id), Some(e) if e.kind == userspace::ExitKind::Breakpoint))
            .count();
        let _ = writeln!(out, "{} processes ended, {} with int3", ids.len(), ok);
    }
}

/// Path of the ELF program for `run <name>`: with '/' – relative to cwd,
/// otherwise /bin/<name>.  None if there is no such file.
fn find_program(name: &str, cwd: &str) -> Option<String> {
    let path = if name.contains('/') {
        crate::fs::normalize(cwd, name)
    } else {
        alloc::format!("/bin/{}", name)
    };
    match crate::fs::stat(&path) {
        Ok(m) if m.kind == crate::fs::FileType::File => Some(path),
        _ => None,
    }
}

/// File names in /bin.
fn bin_programs() -> Vec<String> {
    crate::fs::read_dir("/bin")
        .map(|v| v.into_iter().filter(|e| e.kind == crate::fs::FileType::File).map(|e| e.name).collect())
        .unwrap_or_default()
}

/// `run <path|name> [args...] [&]` for an ELF program.
fn run_elf(path: &str, args: &str, out: &mut dyn Write, ctx: &mut Context) {
    use crate::userspace;
    let mut words: Vec<&str> = args.split_whitespace().collect();
    let mut background = false;
    if let Some(last) = words.last_mut() {
        if last.ends_with('&') {
            background = true;
            *last = last.trim_end_matches('&');
            if last.is_empty() {
                words.pop();
            }
        }
    }
    // argv[0] = the name as it was typed.
    let name = path.rsplit('/').next().unwrap_or(path);
    let opts = userspace::SpawnOptions { foreground: !background, ..userspace::SpawnOptions::default() };
    let id = match userspace::exec(path, &words, ctx.cwd, &opts) {
        Ok(id) => id,
        Err(e) => {
            let _ = writeln!(out, "run: {}: {}", path, e);
            return;
        }
    };
    if background {
        report_background(&[id], name, out);
        return;
    }
    wait_foreground(&[id]);
}

fn report_background(ids: &[u64], name: &str, out: &mut dyn Write) {
    let list: Vec<String> = ids.iter().map(|i| alloc::format!("{}", i)).collect();
    let _ = writeln!(
        out,
        "{} '{}' started in the background: {} ('ps', 'kill <id>')",
        if ids.len() == 1 { "process" } else { "processes" },
        name,
        list.join(", ")
    );
}

/// Foreground: wait for all of them to finish.  The shell does not read the
/// keyboard then (the process may – read from fd 0); Ctrl+C kills the processes
/// already in the keyboard / serial interrupt (console::interrupt_foreground).
fn wait_foreground(ids: &[u64]) {
    crate::console::set_foreground(ids);
    while ids.iter().any(|id| crate::sched::task_info(*id).is_some()) {
        crate::time::sleep_ms(10);
    }
    crate::console::clear_foreground();
}

fn cmd_keys(_: &str, out: &mut dyn Write, _: &mut Context) {
    let _ = writeln!(out, "Press keys on the PS/2 keyboard (QEMU window). Esc ends.");
    loop {
        let e = crate::input::wait_event();
        let _ = writeln!(
            out,
            "{:<14} {:<8} mods={:#06x} ch={:?}",
            alloc::format!("{:?}", e.key),
            if e.pressed { "pressed" } else { "released" },
            e.mods.bits(),
            e.ch
        );
        if e.key == crate::input::KeyCode::Escape && e.pressed {
            break;
        }
    }
}

fn cmd_colors(_: &str, out: &mut dyn Write, _: &mut Context) {
    // On light backgrounds (7 and 8..15) black text, otherwise the number would be invisible.
    for i in 0..8 {
        let fg = if i == 7 { 30 } else { 97 };
        let _ = write!(out, "\x1b[{};{}m {:>2} \x1b[0m", fg, 40 + i, i);
    }
    let _ = writeln!(out);
    for i in 0..8 {
        let _ = write!(out, "\x1b[30;{}m {:>2} \x1b[0m", 100 + i, i + 8);
    }
    let _ = writeln!(out);
    for i in 0..8 {
        let _ = write!(out, "\x1b[{}m{:>4}\x1b[0m", 30 + i, i);
    }
    for i in 0..8 {
        let _ = write!(out, "\x1b[{}m{:>4}\x1b[0m", 90 + i, i + 8);
    }
    let _ = writeln!(out);
}

fn cmd_history(_: &str, out: &mut dyn Write, ctx: &mut Context) {
    for (i, line) in ctx.history.iter().enumerate() {
        let _ = writeln!(out, "{:>3}  {}", i + 1, line);
    }
}

fn cmd_lspci(args: &str, out: &mut dyn Write, _: &mut Context) {
    use crate::drivers::pci;
    let verbose = args.trim() == "-v";
    for (i, d) in pci::devices().iter().enumerate() {
        let _ = write!(
            out,
            "{} {:04x}:{:04x} {} (class {:02x}:{:02x}:{:02x} rev {:02x})",
            d.address, d.vendor, d.device, d.class_name(), d.class, d.subclass, d.prog_if, d.revision
        );
        if d.interrupt_pin != 0 && d.interrupt_line != 0xFF {
            let _ = write!(out, " IRQ {}", d.interrupt_line);
        }
        // Who handles the device.
        match pci::owner(i) {
            pci::OWNER_KERNEL => {
                let _ = write!(out, " [kernel driver]");
            }
            pci::OWNER_USER => {
                let _ = write!(out, " [user-space service]");
            }
            pci::OWNER_FAILED => {
                let _ = write!(out, " [failed - DMA stop not confirmed, unusable until restart]");
            }
            _ => {}
        }
        let _ = writeln!(out);
        if verbose {
            for (i, bar) in d.bars.iter().enumerate() {
                if let Some(s) = pci::describe_bar(bar) {
                    let _ = writeln!(out, "    BAR{}: {}", i, s);
                }
            }
            let caps = d.capabilities();
            if !caps.is_empty() {
                let _ = write!(out, "    caps:");
                for (off, id) in caps {
                    let _ = write!(out, " {:02x}@{:02x}", id, off);
                }
                let _ = writeln!(out);
            }
        }
    }
}

fn cmd_iommu(_: &str, out: &mut dyn Write, _: &mut Context) {
    let _ = write!(out, "{}", crate::iommu::describe());
}

fn cmd_screen(_: &str, out: &mut dyn Write, _: &mut Context) {
    let _ = write!(out, "{}", crate::screen::describe());
}

fn cmd_acpi(_: &str, out: &mut dyn Write, _: &mut Context) {
    let _ = write!(out, "{}", crate::acpi::describe());
    let ecam = crate::drivers::pci::ecam_base();
    if ecam != 0 {
        let _ = writeln!(out, "PCI config space: ECAM at {:#x}", ecam);
    } else {
        let _ = writeln!(out, "PCI config space: ports 0xCF8/0xCFC");
    }
}

fn hexdump(out: &mut dyn Write, base: u64, data: &[u8]) {
    for (i, line) in data.chunks(16).enumerate() {
        let _ = write!(out, "{:08x}  ", base + (i * 16) as u64);
        for (j, b) in line.iter().enumerate() {
            let _ = write!(out, "{:02x}{}", b, if j == 7 { "  " } else { " " });
        }
        let _ = write!(out, " |");
        for b in line {
            let c = if (0x20..0x7F).contains(b) { *b as char } else { '.' };
            let _ = write!(out, "{}", c);
        }
        let _ = writeln!(out, "|");
    }
}

fn cmd_disk(args: &str, out: &mut dyn Write, _: &mut Context) {
    use crate::block::{self, SECTOR_SIZE};
    let mut parts = args.split_whitespace();
    match parts.next() {
        None => {
            if block::count() == 0 {
                let _ = writeln!(out, "no disks");
            }
            for i in 0..block::count() {
                let _ = block::with_device(i, |d| {
                    let _ = writeln!(
                        out,
                        "{}: {} - {} MiB{} - {}",
                        i,
                        d.name(),
                        d.sector_count() * SECTOR_SIZE as u64 / (1024 * 1024),
                        if d.read_only() { " (read-only)" } else { "" },
                        d.description()
                    );
                });
            }
        }
        Some("read") => {
            let n = parts.next().and_then(|s| s.parse::<usize>().ok());
            let lba = parts.next().and_then(|s| s.parse::<u64>().ok());
            let (Some(n), Some(lba)) = (n, lba) else {
                let _ = writeln!(out, "usage: disk read <disk> <lba>");
                return;
            };
            let mut buf = [0u8; SECTOR_SIZE];
            match block::read(n, lba, &mut buf) {
                Ok(()) => hexdump(out, lba * SECTOR_SIZE as u64, &buf),
                Err(e) => {
                    let _ = writeln!(out, "error: {}", e);
                }
            }
        }
        Some("write") => {
            let n = parts.next().and_then(|s| s.parse::<usize>().ok());
            let lba = parts.next().and_then(|s| s.parse::<u64>().ok());
            let text: alloc::vec::Vec<&str> = parts.collect();
            let (Some(n), Some(lba)) = (n, lba) else {
                let _ = writeln!(out, "usage: disk write <disk> <lba> <text>");
                return;
            };
            let text = text.join(" ");
            let mut buf = [0u8; SECTOR_SIZE];
            let len = text.len().min(SECTOR_SIZE);
            buf[..len].copy_from_slice(&text.as_bytes()[..len]);
            let result = block::write(n, lba, &buf).and_then(|_| block::flush(n));
            match result {
                Ok(()) => {
                    let _ = writeln!(out, "wrote {} bytes to sector {} (rest zero-filled)", len, lba);
                }
                Err(e) => {
                    let _ = writeln!(out, "error: {}", e);
                }
            }
        }
        Some(_) => {
            let _ = writeln!(out, "usage: disk | disk read <disk> <lba> | disk write <disk> <lba> <text>");
        }
    }
}

// --- Files ---

fn human_size(n: u64) -> String {
    if n < 1024 {
        alloc::format!("{} B", n)
    } else if n < 1024 * 1024 {
        alloc::format!("{}.{} KiB", n / 1024, n % 1024 * 10 / 1024)
    } else {
        alloc::format!("{}.{} MiB", n / (1024 * 1024), n % (1024 * 1024) * 10 / (1024 * 1024))
    }
}

/// Splits arguments into words; "..." and '...' allow spaces in names,
/// and \ before a character takes it literally.
pub fn split_args(args: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut in_word = false;
    let mut chars = args.chars();
    while let Some(c) = chars.next() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => cur.push(c),
            (None, '"') | (None, '\'') => {
                quote = Some(c);
                in_word = true;
            }
            (None, '\\') => {
                if let Some(n) = chars.next() {
                    cur.push(n);
                    in_word = true;
                }
            }
            (None, c) if c.is_whitespace() => {
                if in_word {
                    out.push(core::mem::take(&mut cur));
                    in_word = false;
                }
            }
            (None, c) => {
                cur.push(c);
                in_word = true;
            }
        }
    }
    if in_word {
        out.push(cur);
    }
    out
}

/// Position of '>' outside quotes.
fn find_redirect(line: &str) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (i, c) in line.char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '"') | (None, '\'') => quote = Some(c),
            (None, '>') => return Some(i),
            _ => {}
        }
    }
    None
}

fn path_arg(ctx: &Context, arg: &str) -> String {
    crate::fs::normalize(ctx.cwd, arg)
}

fn cmd_ls(args: &str, out: &mut dyn Write, ctx: &mut Context) {
    use crate::fs::{self, FileType};
    let words = split_args(args);
    let path = path_arg(ctx, words.first().map(|s| s.as_str()).unwrap_or("."));
    match fs::stat(&path) {
        Ok(m) if m.kind == FileType::File => {
            let _ = writeln!(out, "{:>10}  {}", m.size, path);
            return;
        }
        Err(e) => {
            let _ = writeln!(out, "ls: {}: {}", path, e);
            return;
        }
        _ => {}
    }
    // The directory in parts (a cursor): one part = sorted as usual; a larger directory
    // is shown part by part in the file system's order, never held in memory whole.
    const PART: usize = 1024;
    let show = |out: &mut dyn Write, e: &fs::DirEntry| {
        let date = e.modified.map(|d| alloc::format!("{}", d)).unwrap_or_else(|| String::from("-                  "));
        let _ = match e.kind {
            FileType::Directory => writeln!(out, "{:>10}  {}  \x1b[1;34m{}/\x1b[0m", "<DIR>", date, e.name),
            FileType::File => writeln!(out, "{:>10}  {}  {}", e.size, date, e.name),
        };
    };
    let (mut part, mut next) = match fs::read_dir_at(&path, 0, PART) {
        Ok(r) => r,
        Err(e) => {
            let _ = writeln!(out, "ls: {}: {}", path, e);
            return;
        }
    };
    if next.is_none() {
        part.sort_by(|a, b| a.1.name.chars().flat_map(char::to_lowercase).cmp(b.1.name.chars().flat_map(char::to_lowercase)));
    } else {
        let _ = writeln!(out, "(large directory - in the file system's order)");
    }
    let (mut files, mut dirs, mut bytes) = (0usize, 0usize, 0u64);
    loop {
        for (_, e) in &part {
            show(out, e);
            if e.kind == FileType::File { files += 1 } else { dirs += 1 }
            bytes += e.size;
        }
        let Some(c) = next else { break };
        match fs::read_dir_at(&path, c, PART) {
            Ok((p, n)) => {
                part = p;
                next = n;
            }
            Err(e) => {
                let _ = writeln!(out, "ls: {}: {}", path, e);
                return;
            }
        }
    }
    let _ = writeln!(out, "{} file(s), {} dir(s), {}", files, dirs, human_size(bytes));
}

fn cmd_cd(args: &str, out: &mut dyn Write, ctx: &mut Context) {
    let words = split_args(args);
    let target = match words.first() {
        None => String::from("/"),
        Some(w) => path_arg(ctx, w),
    };
    match crate::fs::stat(&target) {
        Ok(m) if m.kind == crate::fs::FileType::Directory => *ctx.cwd = target,
        Ok(_) => {
            let _ = writeln!(out, "cd: {}: not a directory", target);
        }
        Err(e) => {
            let _ = writeln!(out, "cd: {}: {}", target, e);
        }
    }
}

fn cmd_pwd(_: &str, out: &mut dyn Write, ctx: &mut Context) {
    let _ = writeln!(out, "{}", ctx.cwd);
}

fn cmd_cat(args: &str, out: &mut dyn Write, ctx: &mut Context) {
    let words = split_args(args);
    if words.is_empty() {
        let _ = writeln!(out, "usage: cat <file>");
        return;
    }
    for name in &words {
        let path = path_arg(ctx, name);
        match crate::fs::read_file(&path) {
            Ok(data) => {
                let text = String::from_utf8_lossy(&data);
                let _ = write!(out, "{}", text);
                if !text.is_empty() && !text.ends_with('\n') {
                    let _ = writeln!(out);
                }
            }
            Err(e) => {
                let _ = writeln!(out, "cat: {}: {}", path, e);
            }
        }
    }
}

fn cmd_hexdump(args: &str, out: &mut dyn Write, ctx: &mut Context) {
    let words = split_args(args);
    let path = path_arg(ctx, words.first().map(|s| s.as_str()).unwrap_or(""));
    match crate::fs::read_file(&path) {
        Ok(data) => hexdump(out, 0, &data[..data.len().min(4096)]),
        Err(e) => {
            let _ = writeln!(out, "hexdump: {}: {}", path, e);
        }
    }
}

fn cmd_touch(args: &str, out: &mut dyn Write, ctx: &mut Context) {
    for name in &split_args(args) {
        let path = path_arg(ctx, name);
        match crate::fs::stat(&path) {
            Ok(_) => {}
            Err(crate::fs::FsError::NotFound) => {
                if let Err(e) = crate::fs::create(&path).and_then(|_| crate::fs::sync_all()) {
                    let _ = writeln!(out, "touch: {}: {}", path, e);
                }
            }
            Err(e) => {
                let _ = writeln!(out, "touch: {}: {}", path, e);
            }
        }
    }
}

fn cmd_write(args: &str, out: &mut dyn Write, ctx: &mut Context) {
    let words = split_args(args);
    let name = words.first().cloned().unwrap_or_default();
    let text = words[words.len().min(1)..].join(" ");
    if name.is_empty() {
        let _ = writeln!(out, "usage: write <file> <text>");
        return;
    }
    let path = path_arg(ctx, &name);
    let mut data = text;
    data.push('\n');
    if let Err(e) = crate::fs::write_file(&path, data.as_bytes()) {
        let _ = writeln!(out, "write: {}: {}", path, e);
    }
}

fn cmd_mkdir(args: &str, out: &mut dyn Write, ctx: &mut Context) {
    for name in &split_args(args) {
        let path = path_arg(ctx, name);
        if let Err(e) = crate::fs::mkdir(&path).and_then(|_| crate::fs::sync_all()) {
            let _ = writeln!(out, "mkdir: {}: {}", path, e);
        }
    }
}

fn cmd_rm(args: &str, out: &mut dyn Write, ctx: &mut Context) {
    for name in &split_args(args) {
        let path = path_arg(ctx, name);
        if path == *ctx.cwd || ctx.cwd.starts_with(&alloc::format!("{}/", path)) {
            let _ = writeln!(out, "rm: {}: is the current directory", path);
            continue;
        }
        if let Err(e) = crate::fs::remove(&path).and_then(|_| crate::fs::sync_all()) {
            let _ = writeln!(out, "rm: {}: {}", path, e);
        }
    }
}

/// Copy target: if `dst` is a directory, the file lands in it under the same name.
fn copy_target(src: &str, dst: &str) -> String {
    match crate::fs::stat(dst) {
        Ok(m) if m.kind == crate::fs::FileType::Directory => {
            let (_, name) = crate::fs::split_parent(src);
            crate::fs::normalize(dst, name)
        }
        _ => String::from(dst),
    }
}

fn cmd_cp(args: &str, out: &mut dyn Write, ctx: &mut Context) {
    let parts = split_args(args);
    if parts.len() != 2 {
        let _ = writeln!(out, "usage: cp <src> <dst>");
        return;
    }
    let src = path_arg(ctx, &parts[0]);
    let dst = copy_target(&src, &path_arg(ctx, &parts[1]));
    let result = crate::fs::read_file(&src).and_then(|data| crate::fs::write_file(&dst, &data).map(|_| data.len()));
    match result {
        Ok(n) => {
            let _ = writeln!(out, "{} -> {} ({})", src, dst, human_size(n as u64));
        }
        Err(e) => {
            let _ = writeln!(out, "cp: {}", e);
        }
    }
}

fn cmd_mv(args: &str, out: &mut dyn Write, ctx: &mut Context) {
    let parts = split_args(args);
    if parts.len() != 2 {
        let _ = writeln!(out, "usage: mv <src> <dst>");
        return;
    }
    let src = path_arg(ctx, &parts[0]);
    let dst = copy_target(&src, &path_arg(ctx, &parts[1]));
    if src == dst {
        return;
    }
    // One atomic step where the file system can (DeSoFS); otherwise copy + remove.
    match crate::fs::rename(&src, &dst) {
        Ok(()) => return,
        Err(crate::fs::FsError::Unsupported) => {}
        Err(e) => {
            let _ = writeln!(out, "mv: {}", e);
            return;
        }
    }
    match crate::fs::stat(&src) {
        Ok(m) if m.kind == crate::fs::FileType::Directory => {
            let _ = writeln!(out, "mv: moving directories is not supported here (only within DeSoFS)");
            return;
        }
        Err(e) => {
            let _ = writeln!(out, "mv: {}: {}", src, e);
            return;
        }
        _ => {}
    }
    let result = crate::fs::read_file(&src)
        .and_then(|data| crate::fs::write_file(&dst, &data))
        .and_then(|_| crate::fs::remove(&src))
        .and_then(|_| crate::fs::sync_all());
    if let Err(e) = result {
        let _ = writeln!(out, "mv: {}", e);
    }
}

fn cmd_stat(args: &str, out: &mut dyn Write, ctx: &mut Context) {
    let words = split_args(args);
    let path = path_arg(ctx, words.first().map(|s| s.as_str()).unwrap_or("."));
    match crate::fs::stat(&path) {
        Ok(m) => {
            let _ = writeln!(out, "path:     {}", path);
            let _ = writeln!(out, "type:     {:?}", m.kind);
            let _ = writeln!(out, "size:     {} ({})", m.size, human_size(m.size));
            if let Some(d) = m.modified {
                let _ = writeln!(out, "modified: {}", d);
            }
        }
        Err(e) => {
            let _ = writeln!(out, "stat: {}: {}", path, e);
        }
    }
}

fn cmd_mount(_: &str, out: &mut dyn Write, _: &mut Context) {
    for (path, kind, source) in crate::fs::mount_list() {
        let _ = writeln!(out, "{:<8} {:<6} {}", path, kind, source);
    }
}

fn cmd_df(_: &str, out: &mut dyn Write, _: &mut Context) {
    let _ = writeln!(out, "{:<8} {:>12} {:>12} {:>12}", "mount", "size", "used", "free");
    for (path, _, _) in crate::fs::mount_list() {
        if let Some(st) = crate::fs::mount_stats(&path) {
            let _ = writeln!(
                out,
                "{:<8} {:>12} {:>12} {:>12}",
                path,
                human_size(st.total_bytes),
                human_size(st.total_bytes - st.free_bytes),
                human_size(st.free_bytes)
            );
        }
    }
}

/// Before formatting disk `disk`: leaves any directory on it and unmounts every file
/// system on it.  false (and a message) when one cannot be unmounted – the caller then
/// must not touch the disk.
fn leave_disk(disk: usize, out: &mut dyn Write, ctx: &mut Context, what: &str) -> bool {
    match crate::fs::unmount_disk(disk) {
        Ok(gone) => {
            // Only after a successful unmount: a refusal leaves the directory as it was.
            for p in &gone {
                if under(ctx.cwd, p) {
                    *ctx.cwd = String::from("/");
                }
            }
            true
        }
        Err(e) => {
            let _ = writeln!(out, "{}: {}", what, e);
            false
        }
    }
}

/// `path` is `mount` or lies below it (by whole path components: /disk2 is not under /disk).
fn under(path: &str, mount: &str) -> bool {
    path == mount || path.len() > mount.len() && path.starts_with(mount) && path.as_bytes()[mount.len()] == b'/'
}

/// `desofs info | format | mount | unmount | check | repair` – the DeSoFS tool.
fn cmd_desofs(args: &str, out: &mut dyn Write, ctx: &mut Context) {
    let mut parts = args.split_whitespace();
    let sub = parts.next().unwrap_or("");
    if sub == "snapshot" {
        let words: alloc::vec::Vec<&str> = parts.collect();
        cmd_snapshot(&words, out, ctx);
        return;
    }
    let disk = parts.next().and_then(|s| s.parse::<usize>().ok());
    match (sub, disk) {
        ("ramdisk", Some(mib)) => match crate::block::create_ram_disk(mib as u64) {
            Ok(disk) => {
                let name = crate::block::with_device(disk, |d| String::from(d.name())).unwrap_or_default();
                let _ = writeln!(out, "disk {} ({}): RAM disk, {} MiB - 'desofs format {} yes', then 'desofs mount {}' (at /desofs); gone at power-off", disk, name, mib, disk, disk);
            }
            Err(e) => {
                let _ = writeln!(out, "desofs ramdisk: {}", e);
            }
        },
        ("info", Some(disk)) => {
            // A disk held by check, repair or format is half-way through something: no answer
            // from it until that is done.
            if crate::block::is_claimed(disk) {
                let _ = writeln!(out, "disk {}: the disk is being checked, repaired or formatted - try again when it is done", disk);
                return;
            }
            let r = crate::fs::desofs::probe(disk);
            use crate::fs::desofs::State;
            match &r.state {
                State::Refused(why) => {
                    let _ = writeln!(out, "disk {}: not mountable as DeSoFS: {}", disk, why);
                    return;
                }
                State::ReadWrite => {
                    let _ = writeln!(out, "disk {}: DeSoFS, read-write", disk);
                }
                State::ReadOnly(why) => {
                    let _ = writeln!(out, "disk {}: DeSoFS, read-only: {}", disk, why);
                }
            }
            let u = &r.uuid;
            let _ = writeln!(out, "  label {:?}, uuid {:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-..., {} blocks ({} KiB)", r.label, u[0], u[1], u[2], u[3], u[4], u[5], r.total_blocks, r.total_blocks * 4);
            let slot = |s: u8| if s == 1 { "A" } else { "B" };
            let _ = writeln!(out, "  superblock {} generation {}, next commit to {}", slot(r.slot), r.generation, slot(r.next_slot));
            let counted = match r.used_counted {
                Some(n) => alloc::format!("counted {}", n),
                None => String::from("not counted"),
            };
            let _ = writeln!(out, "  {} nodes, {} snapshots, {} blocks used ({}), maps {} B", r.nodes, r.snapshots, r.used_stored, counted, r.map_bytes);
            for w in &r.warnings {
                let _ = writeln!(out, "  warning: {}", w);
            }
            // write_atomic's unfinished temporary files: a read-write mount removes them.
            if let Ok((n, w)) = on_volume(disk, |v| crate::fs::desofs::temp::scan(v).map_err(|e| alloc::format!("{}", e))) {
                let _ = writeln!(out, "  unfinished temporary files (.~<16 hex>.dsotmp): {}", n);
                if w.too_deep > 0 {
                    let _ = writeln!(out, "  {} subtrees deeper than {} levels not walked - temporary files in them stay until they are moved up", w.too_deep, crate::fs::desofs::temp::WALK_DEPTH);
                }
            }
            if let Some((removed, left, batches, ms)) = crate::fs::desofs::temp::last(disk) {
                let _ = writeln!(out, "  the last read-write mount removed {} of them in {} batches ({} ms), {} left", removed, batches, ms, left);
            }
            let deep = crate::fs::desofs::temp::last_too_deep(disk);
            if deep > 0 {
                let _ = writeln!(out, "  the last mount skipped {} subtrees deeper than {} levels", deep, crate::fs::desofs::temp::WALK_DEPTH);
            }
            // The name and node cache of the mounted volume (only while mounted).
            let mut nc = None;
            crate::fs::with_mounted_desofs(disk, &mut |v| {
                if !v.is_view() {
                    nc = Some((v.nc.held(), v.nc.counts(), v.nc.stats));
                }
            });
            if let Some((held, (nodes, names), st)) = nc {
                if held {
                    let _ = writeln!(
                        out,
                        "  name and node cache: {} / {} nodes, {} / {} names; hits {} nodes, {} names; misses {} nodes, {} names; {} bad, {} removed by changes",
                        nodes,
                        crate::fs::desofs::ncache::NODE_SLOTS,
                        names,
                        crate::fs::desofs::ncache::NAME_SLOTS,
                        st.node_hits,
                        st.name_hits,
                        st.node_misses,
                        st.name_misses,
                        st.bad,
                        st.inval
                    );
                } else if st.off > 0 {
                    let _ = writeln!(out, "  name and node cache: off (no budget or memory at the first lookup)");
                } else {
                    let _ = writeln!(out, "  name and node cache: not used yet");
                }
            }
            if r.snapshots > 0 {
                if let Ok((_, list)) = crate::fs::desofs::snapshot_usage(disk, false) {
                    let names: alloc::vec::Vec<String> = list.iter().map(|s| alloc::format!("{} (generation {})", s.name, s.created_gen)).collect();
                    let _ = writeln!(out, "  snapshots: {}", names.join(", "));
                }
            }
        }
        ("format", Some(disk)) => {
            let name = crate::block::with_device(disk, |d| String::from(d.name())).unwrap_or_default();
            if parts.next() != Some("yes") {
                let _ = writeln!(out, "This ERASES everything on disk {} ({}) and makes it a DeSoFS volume.", disk, name);
                let _ = writeln!(out, "To continue type: desofs format {} yes", disk);
                return;
            }
            // Whatever is mounted from that disk goes first – and if it cannot be unmounted
            // (its buffers cannot be written), nothing is formatted.
            if !leave_disk(disk, out, ctx, "desofs format") {
                return;
            }
            let p = crate::fs::desofs::format::Params { uuid: crate::fs::desofs::format::random_uuid(), time: crate::drivers::rtc::now().to_unix(), label: "DESOFS" };
            let r = crate::fs::desofs::format::format(disk, &p);
            // Format 1 holds at most 64 GiB (until 1.0) – a larger disk is said so, not silently cut.
            if let Ok(blocks) = r {
                let dev_blocks = crate::block::with_device(disk, |d| d.sector_count()).unwrap_or(0) / 8;
                if blocks == crate::fs::desofs::layout::MAX_BLOCKS_V1 && dev_blocks > blocks {
                    let _ = writeln!(out, "formatted 64 GiB of {} GiB (format 1 limit) - the rest of the disk is not used", dev_blocks * 4 / (1024 * 1024));
                }
            }
            match r {
                Ok(blocks) if disk == crate::fs::system_disk() => {
                    let _ = writeln!(out, "disk {} ({}): DeSoFS, {} blocks ({} KiB)", disk, name, blocks, blocks * 4);
                    let _ = match crate::fs::mount_disk(disk, "/disk") {
                        crate::fs::DiskMount::DeSoFs(None) => writeln!(out, "mounted at /disk (from now on also at every start)"),
                        r => writeln!(out, "mount /disk: {:?}", r),
                    };
                }
                Ok(blocks) => {
                    let _ = writeln!(out, "disk {} ({}): DeSoFS, {} blocks ({} KiB) - 'desofs mount {}' to use it", disk, name, blocks, blocks * 4, disk);
                }
                Err(e) => {
                    let _ = writeln!(out, "desofs format: {}", e);
                }
            }
        }
        ("mount", Some(disk)) => {
            // The system volume is /disk (mounted at every start); other disks /desofs until reboot.
            let at = if disk == crate::fs::system_disk() { "/disk" } else { "/desofs" };
            // Already mounted (this disk anywhere, or another one at the same place): say so
            // plainly instead of "mount point busy".
            if let Some(p) = crate::fs::mounts_of_disk(disk).first() {
                let _ = writeln!(out, "desofs mount: disk {} is already mounted at {}", disk, p);
                return;
            }
            if crate::fs::mount_list().iter().any(|(p, _, _)| p == at) {
                let _ = writeln!(out, "desofs mount: {} is already in use by another disk - 'desofs unmount' first", at);
                return;
            }
            match crate::fs::desofs::vol::Volume::mount(disk) {
                Ok(mut v) => {
                    crate::fs::desofs::temp::after_mount(disk, &mut v);
                    let ro = v.read_only_reason().map(String::from);
                    let _ = crate::fs::mkdir(at);
                    match crate::fs::mount(at, alloc::boxed::Box::new(crate::fs::Locked::new(v))) {
                        Ok(()) => {
                            let _ = match ro {
                                None => writeln!(out, "disk {} mounted at {} (DeSoFS, read-write)", disk, at),
                                Some(w) => writeln!(out, "disk {} mounted at {} read-only: {}", disk, at, w),
                            };
                        }
                        Err(e) => {
                            let _ = writeln!(out, "desofs mount: {}", e);
                        }
                    }
                }
                Err(e) => {
                    let _ = writeln!(out, "desofs mount: {}", e);
                }
            }
        }
        ("unmount", _) => {
            // Every DeSoFS mount (/disk and / or /desofs).
            let paths: alloc::vec::Vec<String> = crate::fs::mount_list().into_iter().filter(|(_, kind, _)| *kind == "desofs").map(|(p, _, _)| p).collect();
            if paths.is_empty() {
                let _ = writeln!(out, "desofs unmount: no DeSoFS volume is mounted");
            }
            for p in paths {
                let _ = match crate::fs::unmount(&p) {
                    Ok(()) => {
                        // A USB stick's partition: its write registration goes now, and it
                        // is not mounted again by itself until the stick is replugged.
                        crate::block::usbdisk::unmounted_by_user(&p);
                        if under(ctx.cwd, &p) {
                            *ctx.cwd = String::from("/");
                        }
                        writeln!(out, "{} unmounted", p)
                    }
                    Err(e) => writeln!(out, "desofs unmount {}: {} - nothing changed", p, e),
                };
            }
        }
        ("check", Some(disk)) => {
            use crate::fs::desofs::check::Level;
            // Ctrl+C stops the check (not the process running it); kill too.  Without a free
            // entry Ctrl+C is not available – said at once, kill still works.
            let me = crate::sched::current_id();
            let stop = crate::console::interruptible_begin(me);
            let mut seen = (0u64, 0u64);
            let r = {
                let mut emit = |line: &str| match ctx.progress.as_mut() {
                    Some(p) => p(line),
                    None => {
                        let _ = out.write_str(line);
                    }
                };
                if stop.is_none() {
                    emit(&alloc::format!("desofs check {}: Ctrl+C is not available now (too many interruptible operations) - stop it with 'kill {}'\n", disk, me));
                }
                let mut last = 0;
                crate::fs::desofs::check::check(disk, &mut |done, total| {
                    seen = (done, total);
                    if total > 0 {
                        let pct = (done * 100 / total).min(100);
                        if pct >= last + 10 {
                            last = pct - pct % 10;
                            emit(&alloc::format!("  ... {} %\n", last));
                        }
                    }
                    !(crate::sched::should_exit() || stop.as_ref().map(|s| s.stopped()).unwrap_or(false))
                })
            };
            drop(stop);
            match r {
                Ok(rep) => {
                    let _ = writeln!(out, "desofs check {}", disk);
                    for (level, text) in &rep.lines {
                        let _ = match level {
                            Level::Error => writeln!(out, "  ERROR {}", text),
                            Level::Warning => writeln!(out, "  WARNING {}", text),
                            Level::Info => writeln!(out, "  {}", text),
                        };
                    }
                }
                Err(e) if e == crate::fs::desofs::check::STOPPED => {
                    let _ = if seen.1 == 0 {
                        writeln!(out, "desofs check {}: stopped while walking the trees - nothing was changed", disk)
                    } else {
                        writeln!(out, "desofs check {}: stopped after {} of {} blocks - nothing was changed", disk, seen.0, seen.1)
                    };
                }
                Err(e) => {
                    let _ = writeln!(out, "desofs check: {}", e);
                }
            }
        }
        ("repair", Some(disk)) => {
            let apply = parts.next() == Some("yes");
            let me = crate::sched::current_id();
            let stop = crate::console::interruptible_begin(me);
            if stop.is_none() {
                let _ = writeln!(out, "desofs repair {}: Ctrl+C is not available now (too many interruptible operations) - stop it with 'kill {}'", disk, me);
            }
            let r = crate::fs::desofs::check::repair(disk, apply, &mut |_, _| !(crate::sched::should_exit() || stop.as_ref().map(|s| s.stopped()).unwrap_or(false)));
            drop(stop);
            match r {
                Ok(msg) if apply => {
                    let _ = writeln!(out, "desofs repair: {}", msg);
                }
                Ok(plan) => {
                    let _ = writeln!(out, "desofs repair: {}", plan);
                    let _ = writeln!(out, "{}", COPY_FIRST);
                    let _ = writeln!(out, "To continue type: desofs repair {} yes", disk);
                }
                Err(e) if e == crate::fs::desofs::check::STOPPED => {
                    let _ = writeln!(out, "desofs repair {}: stopped while checking - nothing was changed", disk);
                }
                Err(e) => {
                    let _ = writeln!(out, "desofs repair: {}", e);
                }
            }
        }
        _ => {
            let _ = writeln!(out, "usage: desofs info <disk> | format <disk> [yes] | mount <disk> | unmount | check <disk> | repair <disk> [yes] | snapshot ... | ramdisk <MiB>   (disk numbers: 'disk')");
        }
    }
}

fn cmd_sync(_: &str, out: &mut dyn Write, _: &mut Context) {
    if let Err(e) = crate::fs::sync_all() {
        let _ = writeln!(out, "sync: {}", e);
    }
}

fn cmd_date(_: &str, out: &mut dyn Write, _: &mut Context) {
    use crate::drivers::rtc;
    let (secs, verdict) = rtc::time_status();
    let _ = writeln!(out, "{} UTC", rtc::DateTime::from_unix(secs));
    let build = rtc::DateTime::from_unix(rtc::BUILD_EPOCH);
    match verdict {
        Ok(()) if rtc::synced() => {
            let _ = writeln!(out, "clock plausible (authenticated time from the time service, NTS)");
        }
        Ok(()) => {
            let _ = writeln!(out, "clock plausible (not earlier than the build date {} UTC - 24 h, from {})", build, rtc::BUILD_EPOCH_SOURCE);
        }
        Err(e) => {
            let _ = writeln!(out, "clock NOT plausible: {} (build date {} UTC, from {}) - TLS refuses to connect", e.as_str(), build, rtc::BUILD_EPOCH_SOURCE);
        }
    }
    let _ = writeln!(out, "{}", crate::time::lkg::describe());
    let _ = writeln!(out, "clock {}", crate::time::lkg::describe_sync());
}

/// Before a restart or the end: no new change to a file or a disk, everything written, every disk
/// told that the power goes – in this order, so nothing a program was told is saved gets lost.
fn close_down() {
    #[cfg(not(install_mutant = "openhalt"))]
    {
        crate::fs::close();
        crate::block::close();
    }
    for (path, r) in crate::fs::sync_each() {
        if let Err(e) = r {
            crate::serial_println!("{}: NOT EVERYTHING WAS WRITTEN: {} - the last changes there may be lost", path, e);
        }
    }
    #[cfg(selftest)]
    crate::tests::install_closed();
    #[cfg(not(install_mutant = "noshutdown"))]
    crate::block::shut_down();
}

fn cmd_reboot(_: &str, _: &mut dyn Write, _: &mut Context) {
    close_down();
    crate::arch::x86_64::interrupts::disable();
    crate::arch::x86_64::smp::stop_others();
    crate::serial_println!("Rebooting...");
    crate::arch::x86_64::reset::restart();
}

fn cmd_halt(_: &str, _: &mut dyn Write, _: &mut Context) {
    close_down();
    crate::arch::x86_64::interrupts::disable();
    // INSTALL TEST: on the CPU it asks for – CPU 0 has the clock.
    #[cfg(selftest)]
    while crate::tests::install_halt_cpu().is_some_and(|c| c != crate::arch::x86_64::cpu::id()) {
        crate::arch::x86_64::interrupts::enable();
        crate::time::sleep_ms(1);
        crate::arch::x86_64::interrupts::disable();
    }
    // All of them, or those left would report a clock that stands still.
    crate::arch::x86_64::smp::stop_others();
    crate::serial_println!("System halted. You can switch the computer off.");
    loop {
        unsafe { core::arch::asm!("cli", "hlt") };
    }
}

/// Edit distance (Damerau-Levenshtein, with transposition of adjacent letters).
fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut d = alloc::vec![alloc::vec![0usize; b.len() + 1]; a.len() + 1];
    for i in 0..=a.len() {
        d[i][0] = i;
    }
    for j in 0..=b.len() {
        d[0][j] = j;
    }
    for i in 1..=a.len() {
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            d[i][j] = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + cost);
            if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                d[i][j] = d[i][j].min(d[i - 2][j - 2] + 1);
            }
        }
    }
    d[a.len()][b.len()]
}

/// Closest known command for a typo (e.g. "dsofs" -> "desofs").
/// Closest name (typo: at most 2 edits and fewer than the length).
fn closest<'a>(name: &str, candidates: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    candidates
        .map(|c| (edit_distance(name, c), c))
        .filter(|(d, _)| *d <= 2 && *d < name.chars().count())
        .min_by_key(|(d, _)| *d)
        .map(|(_, n)| n)
}

fn suggest(name: &str) -> Option<&'static str> {
    closest(name, COMMANDS.iter().map(|c| c.name))
}

/// Executes a line.  `false` = unknown command.
pub fn execute(line: &str, out: &mut dyn Write, ctx: &mut Context) -> bool {
    let line = line.trim();
    if line.is_empty() {
        return true;
    }
    // Output redirection: "command > file" (replace) or "command >> file" (append).
    if let Some(pos) = find_redirect(line) {
        let append = line[pos..].starts_with(">>");
        let target_words = split_args(&line[pos + if append { 2 } else { 1 }..]);
        let target = target_words.first().map(|s| s.as_str()).unwrap_or("");
        let command = line[..pos].trim();
        if target.is_empty() || command.is_empty() {
            let _ = writeln!(out, "syntax: <command> > <file>  or  <command> >> <file>");
            return true;
        }
        let path = crate::fs::normalize(ctx.cwd, target);
        let mut captured = String::new();
        let known = execute(command, &mut captured, ctx);
        let result = if append {
            crate::fs::append_file(&path, captured.as_bytes())
        } else {
            crate::fs::write_file(&path, captured.as_bytes())
        };
        if let Err(e) = result {
            let _ = writeln!(out, "{}: {}", path, e);
        }
        return known;
    }
    let (name, args) = match line.find(' ') {
        Some(i) => (&line[..i], line[i + 1..].trim_start()),
        None => (line, ""),
    };
    match COMMANDS.iter().find(|c| c.name == name) {
        Some(c) => {
            (c.run)(args, out, ctx);
            true
        }
        None => {
            match suggest(name) {
                Some(s) => {
                    let _ = writeln!(out, "unknown command: {} - did you mean '{}'? (type 'help')", name, s);
                }
                None => {
                    let _ = writeln!(out, "unknown command: {} (type 'help')", name);
                }
            }
            false
        }
    }
}

/// Read-only commands for user space (sysinfo syscall) –
/// they replace the kcmd bridge.  Arguments: only `lspci -v`; `disk` only lists
/// (sector read / write, run – only in the kernel fallback shell).  `columns` is not a
/// command: the terminal width the line editors draw for (console::columns()).
/// A build's own name (`DESO_BUILD_TAG`, up to 8 letters / digits – build.sh checks it):
/// shown by `ver`; tests/make-usb-test.sh tells two builds apart with it.
pub const BUILD_TAG: Option<&str> = option_env!("DESO_BUILD_TAG");

pub const SYSINFO_TOPICS: &[&str] = &["ver", "uptime", "date", "mem", "counters", "irq", "cpus", "lspci", "acpi", "iommu", "screen", "disk", "mount", "df", "columns", "dma"];

pub fn sysinfo(line: &str) -> Option<String> {
    let line = line.trim();
    let mut words = line.split_whitespace();
    let name = words.next()?;
    let args: Vec<&str> = words.collect();
    if !SYSINFO_TOPICS.contains(&name) {
        return None;
    }
    let args_ok = match name {
        "lspci" => args.is_empty() || args == ["-v"],
        _ => args.is_empty(),
    };
    if !args_ok {
        return None;
    }
    if name == "dma" {
        return Some(crate::iommu::dma_report());
    }
    if name == "columns" {
        return Some(alloc::format!("{}\n", console::columns()));
    }
    Some(run_to_string(line))
}

const SNAPSHOT_USAGE: &str = "usage: desofs snapshot create <disk> <name> | list <disk> | mount <disk> <name> | delete <disk> <name> [yes] | restore <disk> <name> [yes]";

/// Runs `f` on the volume of `disk`: the one mounted in the VFS (under its lock), or – when
/// the disk is not mounted – a volume mounted just for this.
fn on_volume<T>(disk: usize, f: impl FnOnce(&mut crate::fs::desofs::vol::Volume) -> Result<T, String>) -> Result<T, String> {
    let mut f = Some(f);
    let mut res: Option<Result<T, String>> = None;
    if crate::fs::with_mounted_desofs(disk, &mut |v| {
        if let Some(f) = f.take() {
            res = Some(f(v));
        }
    }) {
        return res.unwrap_or_else(|| Err(String::from("internal: no result")));
    }
    let mut v = crate::fs::desofs::vol::Volume::mount(disk)?;
    (f.take().unwrap())(&mut v)
}

/// The same for a change: an unmounted volume is held alone from the first look to the last write.
fn change_volume(disk: usize, what: &str, f: impl FnOnce(&mut crate::fs::desofs::vol::Volume) -> Result<(), String>) -> Result<(), String> {
    let mut f = Some(f);
    let mut res = Ok(());
    if crate::fs::with_mounted_desofs(disk, &mut |v| {
        if let Some(f) = f.take() {
            res = f(v);
        }
    }) {
        return res;
    }
    f.take().map_or(Ok(()), |f| crate::fs::desofs::alone(disk, what, f))
}

/// Said before a repair or a restore begins.
const COPY_FIRST: &str = "Copy important files first, if the volume still mounts: 'desofs mount', then cp to a stick's /disk.";

/// `desofs snapshot create | list | mount | delete | restore`.
fn cmd_snapshot(w: &[&str], out: &mut dyn Write, _ctx: &mut Context) {
    use crate::fs::desofs::vol::{valid_snapshot_name, Volume};
    let disk = w.get(1).and_then(|d| d.parse::<usize>().ok());
    let (Some(disk), Some(&sub)) = (disk, w.first()) else {
        let _ = writeln!(out, "{}", SNAPSHOT_USAGE);
        return;
    };
    let name = w.get(2).copied().unwrap_or("");
    let yes = w.get(3) == Some(&"yes");
    let args_ok = match sub {
        "list" => w.len() == 2,
        "create" | "mount" => w.len() == 3,
        "delete" | "restore" => w.len() == 3 || (w.len() == 4 && yes),
        _ => false,
    };
    if !args_ok {
        let _ = writeln!(out, "{}", SNAPSHOT_USAGE);
        return;
    }
    let mounted = !crate::fs::mounts_of_disk(disk).is_empty();
    let r: Result<(), String> = match sub {
        "list" => on_volume(disk, |_| crate::fs::desofs::snapshot_usage(disk, true)).map(|(gn, list)| {
            if list.is_empty() {
                let _ = writeln!(out, "disk {}: no snapshots (generation {}; up to {})", disk, gn, crate::fs::desofs::vol::MAX_SNAPSHOTS);
                return;
            }
            let _ = writeln!(out, "disk {}: {} snapshot(s) of {} at most, generation {} now", disk, list.len(), crate::fs::desofs::vol::MAX_SNAPSHOTS, gn);
            let _ = writeln!(out, "  {:<24} {:>10}  {}", "NAME", "GENERATION", "ONLY IN IT (back after 'delete' + 2 commits)");
            for s in &list {
                let only = s.only.unwrap_or(0);
                let _ = writeln!(out, "  {:<24} {:>10}  {} blocks ({} KiB)", s.name, s.created_gen, only, only * 4);
            }
        }),
        "create" => valid_snapshot_name(name).and_then(|_| change_volume(disk, "create", |v| v.snapshot_create(name).map(|_| ()))).map(|_| {
            let _ = writeln!(out, "disk {}: snapshot {} created", disk, name);
        }),
        "mount" => {
            let at = alloc::format!("/snap/{}", name);
            if crate::fs::mount_list().iter().any(|(p, _, _)| *p == at) {
                Err(alloc::format!("{} is already mounted", at))
            } else {
                Volume::mount_snapshot(disk, name).and_then(|v| {
                    let _ = crate::fs::mkdir("/snap");
                    let _ = crate::fs::mkdir(&at);
                    crate::fs::mount(&at, alloc::boxed::Box::new(crate::fs::Locked::new(v))).map_err(|e| alloc::format!("{}: {}", at, e))?;
                    let _ = writeln!(out, "snapshot {} of disk {} mounted at {} (read-only)", name, disk, at);
                    Ok(())
                })
            }
        }
        "delete" if !yes => crate::fs::desofs::snapshot_usage(disk, true).and_then(|(_, list)| {
            let s = list.iter().find(|s| s.name == name).ok_or_else(|| alloc::format!("disk {} has no snapshot named {}", disk, name))?;
            let only = s.only.unwrap_or(0);
            let _ = writeln!(out, "This deletes snapshot {} of disk {}; {} blocks ({} KiB) only it holds come back.", name, disk, only, only * 4);
            let _ = writeln!(out, "To continue type: desofs snapshot delete {} {} yes", disk, name);
            Ok(())
        }),
        "delete" => change_volume(disk, "delete", |v| v.snapshot_delete(name)).map(|_| {
            let _ = writeln!(out, "disk {}: snapshot {} deleted", disk, name);
        }),
        "restore" if mounted || crate::fs::desofs::is_mounted(disk) => {
            Err(String::from("the disk is mounted - 'desofs unmount' first (restore changes every file at once)"))
        }
        "restore" if !yes => crate::fs::desofs::snapshot_usage(disk, false).and_then(|(_, list)| {
            let s = list.iter().find(|s| s.name == name).ok_or_else(|| alloc::format!("disk {} has no snapshot named {}", disk, name))?;
            let _ = writeln!(out, "This brings every file of disk {} back to snapshot {} (generation {}); changes made since are lost. Snapshots stay.", disk, name, s.created_gen);
            let _ = writeln!(out, "{}", COPY_FIRST);
            let _ = writeln!(out, "To continue type: desofs snapshot restore {} {} yes", disk, name);
            Ok(())
        }),
        _ => crate::fs::desofs::restore(disk, name).map(|_| {
            let _ = writeln!(out, "disk {}: back to snapshot {} - 'desofs mount {}' to use it", disk, name, disk);
        }),
    };
    if let Err(e) = r {
        let _ = writeln!(out, "desofs snapshot {}: {}", sub, e);
    }
}

/// System actions (sysctl syscall – only with the SYSCTL handle, which
/// the kernel gives to init, and init to the shell).  1 reboot, 2 halt, 3 sync, 4 stress
/// `arg` seconds (0 = default 10, at most 600); 5–10 `desofs` info / format / mount /
/// unmount / check / repair, `arg` = disk number (bits 0–31), plus `SYSCTL_YES` for format
/// and repair (without it they only say what they would do and write nothing – checked
/// here, not in the shell).  unmount takes no argument.
pub const SYSCTL_REBOOT: u64 = 1;
pub const SYSCTL_HALT: u64 = 2;
pub const SYSCTL_SYNC: u64 = 3;
pub const SYSCTL_STRESS: u64 = 4;
pub const SYSCTL_DESOFS_INFO: u64 = 5;
pub const SYSCTL_DESOFS_FORMAT: u64 = 6;
pub const SYSCTL_DESOFS_MOUNT: u64 = 7;
pub const SYSCTL_DESOFS_UNMOUNT: u64 = 8;
pub const SYSCTL_DESOFS_CHECK: u64 = 9;
pub const SYSCTL_DESOFS_REPAIR: u64 = 10;
/// Snapshots (11–15): create, list, mount, delete, restore; the name (1–24 bytes, checked)
/// comes as a pointer and a length – every other action must pass none.
pub const SYSCTL_SNAPSHOT_CREATE: u64 = 11;
pub const SYSCTL_SNAPSHOT_LIST: u64 = 12;
pub const SYSCTL_SNAPSHOT_MOUNT: u64 = 13;
pub const SYSCTL_SNAPSHOT_DELETE: u64 = 14;
pub const SYSCTL_SNAPSHOT_RESTORE: u64 = 15;
/// A RAM disk (`desofs ramdisk <MiB>`): `arg` = size in MiB.
pub const SYSCTL_RAMDISK: u64 = 16;
/// A/B start (17–19, kernel/bootab.rs – not through `sysctl` below): BOOT_OK – only init, the
/// trial slot started well; BOOT_UPDATE_BEGIN – the other slot is about to be written (the
/// text says which); BOOT_UPDATE_END – `arg` = that slot (1 A, 2 B), written and checked: it
/// is tried at the next start.
pub const SYSCTL_BOOT_OK: u64 = 17;
pub const SYSCTL_BOOT_UPDATE_BEGIN: u64 = 18;
pub const SYSCTL_BOOT_UPDATE_END: u64 = 19;
/// Installation (20–23, kernel/install.rs – not through `sysctl` below, only for the sealed
/// /bin/desoinstall): CHECK – `arg` 0 = the internal disks, otherwise a disk number + 1 = may DeSo
/// OS go there (nothing changed); BEGIN – that disk's two partitions held, invalidated, formatted;
/// END – the files are there, the boot state written.  REPAIR_CHECK instead of CHECK: BEGIN and END are
/// a repair of the start – "DeSo boot" alone is made anew.
pub const SYSCTL_INSTALL_CHECK: u64 = 20;
pub const SYSCTL_INSTALL_BEGIN: u64 = 21;
pub const SYSCTL_INSTALL_END: u64 = 22;
pub const SYSCTL_INSTALL_REPAIR_CHECK: u64 = 23;
/// The highest action number.
#[cfg_attr(not(selftest), allow(dead_code))]
pub const SYSCTL_LAST: u64 = SYSCTL_INSTALL_REPAIR_CHECK;
pub const SYSCTL_YES: u64 = 1 << 32;

/// Whether action `op` takes a snapshot name.
pub fn sysctl_takes_name(op: u64) -> bool {
    matches!(op, SYSCTL_SNAPSHOT_CREATE | SYSCTL_SNAPSHOT_MOUNT | SYSCTL_SNAPSHOT_DELETE | SYSCTL_SNAPSHOT_RESTORE)
}
/// Most text one sysctl action returns; more is cut with a line that says so.
pub const SYSCTL_OUT_MAX: usize = 64 * 1024;

/// `cwd`: the caller's current directory – moved to "/" when an unmount takes its mount
/// away (and only then).
pub fn sysctl(op: u64, arg: u64, name: Option<&str>, cwd: &mut String, progress: &mut dyn FnMut(&str)) -> Option<String> {
    let disk = arg & 0xFFFF_FFFF;
    let yes = arg & SYSCTL_YES != 0;
    // A name exactly for the actions that take one, and only a valid one.
    match name {
        Some(n) if !sysctl_takes_name(op) || crate::fs::desofs::vol::valid_snapshot_name(n).is_err() => return None,
        None if sysctl_takes_name(op) => return None,
        _ => {}
    }
    let line = match op {
        SYSCTL_REBOOT => String::from("reboot"),
        SYSCTL_HALT => String::from("halt"),
        SYSCTL_SYNC => String::from("sync"),
        SYSCTL_STRESS if arg <= 600 => {
            if arg == 0 { String::from("stress") } else { alloc::format!("stress {}", arg) }
        }
        SYSCTL_DESOFS_UNMOUNT if arg == 0 => String::from("desofs unmount"),
        SYSCTL_DESOFS_INFO..=SYSCTL_DESOFS_REPAIR if arg & !(0xFFFF_FFFF | SYSCTL_YES) == 0 => {
            let (sub, may_confirm) = match op {
                SYSCTL_DESOFS_INFO => ("info", false),
                SYSCTL_DESOFS_FORMAT => ("format", true),
                SYSCTL_DESOFS_MOUNT => ("mount", false),
                SYSCTL_DESOFS_CHECK => ("check", false),
                SYSCTL_DESOFS_REPAIR => ("repair", true),
                _ => return None,
            };
            if yes && !may_confirm {
                return None;
            }
            alloc::format!("desofs {} {}{}", sub, disk, if yes { " yes" } else { "" })
        }
        SYSCTL_RAMDISK if (1..=crate::block::RAM_DISK_MAX_MIB).contains(&arg) => alloc::format!("desofs ramdisk {}", arg),
        SYSCTL_SNAPSHOT_LIST if arg >> 32 == 0 => alloc::format!("desofs snapshot list {}", disk),
        SYSCTL_SNAPSHOT_CREATE..=SYSCTL_SNAPSHOT_RESTORE if arg & !(0xFFFF_FFFF | SYSCTL_YES) == 0 => {
            let (sub, may_confirm) = match op {
                SYSCTL_SNAPSHOT_CREATE => ("create", false),
                SYSCTL_SNAPSHOT_MOUNT => ("mount", false),
                SYSCTL_SNAPSHOT_DELETE => ("delete", true),
                SYSCTL_SNAPSHOT_RESTORE => ("restore", true),
                _ => return None,
            };
            if yes && !may_confirm {
                return None;
            }
            alloc::format!("desofs snapshot {} {} {}{}", sub, disk, name?, if yes { " yes" } else { "" })
        }
        _ => return None,
    };
    let mut out = Capped::new(SYSCTL_OUT_MAX);
    execute(&line, &mut out, &mut Context { history: &[], cwd, progress: Some(progress) });
    Some(out.finish())
}

/// Text output with a limit: what does not fit is counted, not kept, and `finish` ends the
/// text with "... output truncated: N bytes more" (never a silent cut).
pub struct Capped {
    text: String,
    max: usize,
    dropped: usize,
}

impl Capped {
    pub fn new(max: usize) -> Self {
        Capped { text: String::new(), max, dropped: 0 }
    }

    /// Room kept for the truncation line ("... output truncated: N bytes more" is at
    /// most ~55 bytes), so the whole text never exceeds `max`.
    const TAIL: usize = 64;

    pub fn finish(mut self) -> String {
        if self.dropped > 0 {
            let mut keep = self.max.saturating_sub(Self::TAIL + 1).min(self.text.len());
            while keep > 0 && !self.text.is_char_boundary(keep) {
                keep -= 1;
            }
            self.dropped += self.text.len() - keep;
            self.text.truncate(keep);
            if !self.text.ends_with('\n') {
                self.text.push('\n');
            }
            let _ = writeln!(self.text, "... output truncated: {} bytes more", self.dropped);
        }
        self.text
    }
}

impl Write for Capped {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        let room = self.max - self.text.len();
        if self.dropped > 0 || s.len() > room {
            // Cut at a character boundary.
            let mut k = if self.dropped > 0 { 0 } else { room };
            while k > 0 && !s.is_char_boundary(k) {
                k -= 1;
            }
            self.text.push_str(&s[..k]);
            self.dropped += s.len() - k;
        } else {
            self.text.push_str(s);
        }
        Ok(())
    }
}

fn run_to_string(line: &str) -> String {
    let mut out = String::new();
    let mut cwd = String::from("/");
    execute(line, &mut out, &mut Context { history: &[], cwd: &mut cwd, progress: None });
    out
}

// --- Shell loop ---

pub fn run() -> ! {
    let mut out = console::writer();
    let _ = writeln!(out);
    let _ = writeln!(out, "\x1b[1;36mDeSo OS v{}\x1b[0m - type 'help' for commands", VERSION);

    let mut editor = LineEditor::new();
    let mut cwd = String::from("/");
    console::set_kernel_shell(crate::sched::current_id());
    loop {
        editor.set_prompt(&cwd);
        editor.render(&mut out);
        loop {
            // Line to redraw in case a message from another task arrives
            // while waiting (e.g. a background process finished).
            let mut snapshot = String::new();
            editor.render(&mut snapshot);
            console::wait_with_line(Some(snapshot));
            let key = console::wait_key();
            console::set_input_line(None);
            match editor.handle(key) {
                Edit::Nothing => {}
                Edit::Echo(c) => {
                    let _ = write!(out, "{}", c);
                }
                Edit::Redraw => editor.render(&mut out),
                Edit::Cancel => {
                    let _ = writeln!(out, "^C");
                    break;
                }
                Edit::ClearScreen => {
                    let _ = write!(out, "\x1b[2J\x1b[H");
                    editor.render(&mut out);
                }
                Edit::Candidates(list) => {
                    let _ = writeln!(out);
                    for name in list {
                        let _ = write!(out, "{}  ", name);
                    }
                    let _ = writeln!(out);
                    editor.render(&mut out);
                }
                Edit::Submit(line) => {
                    editor.render_submitted(&line, &mut out);
                    let _ = writeln!(out);
                    let history = editor.history().to_vec();
                    execute(&line, &mut out, &mut Context { history: &history, cwd: &mut cwd, progress: None });
                    break;
                }
            }
        }
    }
}

// --- TEST (only builds with --cfg selftest) ---

#[cfg(selftest)]
macro_rules! check {
    ($cond:expr, $($msg:tt)*) => {
        if !$cond {
            crate::serial_println!("[CON TEST] FAIL: {}", format_args!($($msg)*));
            return;
        }
    };
}

#[cfg(selftest)]
pub fn self_test() {
    use crate::console::SerialDecoder;
    use crate::drivers::{fbcon, font, serial};
    use crate::serial_println;

    serial_println!("[CON TEST] Starting console + shell tests...");
    crate::selftest::begin();

    // 1-5: framebuffer console (if present).
    let fb_ok = console::fb_size().is_some();
    if fb_ok {
        // 1. Geometry and write-combining.
        let r = console::with_framebuffer(|fb| (fb.cols, fb.rows, fb.size_pixels()));
        let (cols, rows, (w, h)) = r.unwrap();
        check!(cols == w / font::WIDTH && rows == h / font::HEIGHT, "grid {}x{} for {}x{}", cols, rows, w, h);
        let fb_addr = crate::console::fb_address();
        if crate::memory::pat_supported() {
            let pat = crate::memory::read_pat();
            check!((pat >> 8) & 0xFF == crate::memory::PAT_WC, "PAT PA1 = {:#x}", (pat >> 8) & 0xFF);
            let flags = crate::memory::page_flags(crate::memory::phys_to_virt(fb_addr));
            check!(flags.is_some(), "framebuffer page not in direct map");
            let flags = flags.unwrap();
            check!(
                flags & crate::memory::WRITE_THROUGH != 0 && flags & crate::memory::CACHE_DISABLE == 0,
                "framebuffer page flags {:#x} (want PWT=1 PCD=0 -> WC)", flags
            );
        }
        serial_println!("[CON TEST] 1/10 framebuffer {}x{} chars, write-combining PASS", cols, rows);

        // 2. Glyph drawing: pixels of cell (0,0) = glyph 'A'.
        let bad = console::with_framebuffer(|fb| {
            fb.write_bytes(b"\x1b[2J\x1b[HA");
            let fg = fb.native_color(fbcon::DEFAULT_FG);
            let bg = fb.native_color(fbcon::DEFAULT_BG);
            let g = font::glyph('A');
            for y in 0..font::HEIGHT {
                for x in 0..font::WIDTH {
                    let want = if g[y] & (0x80 >> x) != 0 { fg } else { bg };
                    if fb.read_pixel(x, y) != want {
                        return Some((x, y));
                    }
                }
            }
            None
        })
        .unwrap();
        check!(bad.is_none(), "pixel {:?} of glyph 'A' wrong", bad);
        serial_println!("[CON TEST] 2/10 glyph 'A' pixels in framebuffer PASS");

        // 3. ANSI: color, cursor left, clear to end of line, position.
        let r = console::with_framebuffer(|fb| {
            fb.write_bytes(b"\x1b[2J\x1b[Hab\x1b[31mc\x1b[0m");
            let c = fb.cell(2, 0);
            let colored = c.ch == 'c' && c.fg == 1;
            fb.write_bytes(b"\x1b[2D\x1b[K");
            let cleared = fb.cell(0, 0).ch == 'a' && fb.cell(1, 0).ch == ' ' && fb.cell(2, 0).ch == ' ';
            fb.write_bytes(b"\x1b[3;5H");
            (colored, cleared, fb.x, fb.y)
        })
        .unwrap();
        check!(r.0, "SGR 31 not applied");
        check!(r.1, "ESC[2D ESC[K wrong");
        check!(r.2 == 4 && r.3 == 2, "ESC[3;5H -> ({}, {})", r.2, r.3);
        serial_println!("[CON TEST] 3/10 ANSI colors, cursor, clear-to-EOL PASS");

        // 4. Wrapping and scrolling.
        let r = console::with_framebuffer(|fb| {
            fb.write_bytes(b"\x1b[2J\x1b[H");
            // rows lines + '\n' -> one scroll, "L1" stays at the top.
            for i in 0..fb.rows {
                let s = alloc::format!("L{}\n", i);
                fb.write_bytes(s.as_bytes());
            }
            let top = (fb.cell(0, 0).ch, fb.cell(1, 0).ch, fb.cell(2, 0).ch);
            fb.write_bytes(b"\x1b[2J\x1b[H");
            for _ in 0..fb.cols + 3 {
                fb.write_bytes(b"x");
            }
            (top, fb.y, fb.x, fb.cell(fb.cols - 1, 0).ch)
        })
        .unwrap();
        check!(r.0 == ('L', '1', ' '), "after scroll top row = {:?}", r.0);
        check!(r.1 == 1 && r.2 == 3 && r.3 == 'x', "wrap -> y={} x={}", r.1, r.2);
        serial_println!("[CON TEST] 4/10 line wrap + scroll PASS");

        // 5. UTF-8 and Polish glyphs.
        let r = console::with_framebuffer(|fb| {
            fb.write_bytes("\x1b[2J\x1b[Hżółć€".as_bytes());
            [fb.cell(0, 0).ch, fb.cell(1, 0).ch, fb.cell(4, 0).ch]
        })
        .unwrap();
        check!(r == ['ż', 'ó', '€'], "cells {:?}", r);
        check!(font::glyph('ż') != font::glyph('?') && font::glyph('ą') != font::glyph('a'), "missing Polish glyphs");
        // A kernel line on the screen starts with the time since the timer started (the serial
        // copy does not: the tests read it).
        console::with_framebuffer(|fb| fb.write_bytes(b"\x1b[2J\x1b[H"));
        serial_println!("[CON TEST] stamp probe");
        let row = console::with_framebuffer(|fb| (0..fb.cols.min(60)).map(|c| fb.cell(c, 0).ch).collect::<alloc::string::String>()).unwrap();
        let stamp_ok = row.strip_prefix('[').and_then(|r| r.split_once("] [CON TEST] stamp probe")).is_some_and(|(t, _)| {
            t.split_once('.').is_some_and(|(s, f)| !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()) && f.len() == 3 && f.bytes().all(|c| c.is_ascii_digit()))
        });
        check!(stamp_ok, "screen line without a time stamp: {:?}", row.trim_end());
        console::with_framebuffer(|fb| fb.write_bytes(b"\x1b[2J\x1b[H"));
        serial_println!("[CON TEST] 5/10 UTF-8 + Polish glyphs, time stamp on kernel lines PASS");
    } else {
        serial_println!("[CON TEST] 1-5/10 skipped (no framebuffer)");
    }

    // 6. Interrupt-driven serial RX (UART loopback).
    // Without a serial port (laptop) there is simply no reception.
    if !serial::present() {
        serial_println!("[CON TEST] 6/10 no COM1 port - serial RX skipped PASS");
    } else {
        check!(serial::rx_interrupts_enabled(), "COM1 RX interrupt not enabled");
        while serial::read_byte().is_some() {}
        let before = crate::arch::x86_64::irq::count(4);
        serial::loopback(true);
        for &b in b"x\x1b[A" {
            serial::send_raw(b);
        }
        let deadline = crate::time::ticks() + 50;
        let mut got = Vec::new();
        while got.len() < 4 && crate::time::ticks() < deadline {
            while let Some(b) = serial::read_byte() {
                got.push(b);
            }
            crate::arch::x86_64::interrupts::enable_and_hlt();
        }
        serial::loopback(false);
        check!(got == b"x\x1b[A", "loopback received {:?}", got);
        check!(crate::arch::x86_64::irq::count(4) > before, "IRQ4 not delivered");
        serial_println!("[CON TEST] 6/10 COM1 RX via IRQ4 (UART loopback) PASS");
    }

    // 7. Terminal decoder.
    let mut d = SerialDecoder::new();
    let mut keys = Vec::new();
    for &b in "a\r\n\x7f\x1b[D\x1b[3~\x03ż\x1b[1~".as_bytes() {
        if let Some(k) = d.feed(b) {
            keys.push(k);
        }
    }
    check!(
        keys == [Key::Char('a'), Key::Enter, Key::Backspace, Key::Left, Key::Delete, Key::Ctrl('c'), Key::Char('ż'), Key::Home],
        "decoded {:?}", keys
    );
    serial_println!("[CON TEST] 7/10 terminal decoder (UTF-8, ESC sequences, CR LF) PASS");

    // 8. Line editor.
    let mut ed = LineEditor::new();
    for k in [Key::Char('h'), Key::Char('e'), Key::Char('l'), Key::Char('o'), Key::Left, Key::Char('l')] {
        ed.handle(k);
    }
    check!(ed.line() == "hello" && ed.cursor() == 4, "insert: {:?} @{}", ed.line(), ed.cursor());
    ed.handle(Key::Home);
    ed.handle(Key::Delete);
    check!(ed.handle(Key::End) == Edit::Redraw, "End");
    check!(ed.handle(Key::Char('!')) == Edit::Echo('!'), "echo at end");
    check!(ed.handle(Key::Enter) == Edit::Submit(String::from("ello!")), "submit");
    ed.handle(Key::Char('x'));
    ed.handle(Key::Up);
    check!(ed.line() == "ello!", "history up: {:?}", ed.line());
    ed.handle(Key::Down);
    check!(ed.line() == "x", "history down restores draft: {:?}", ed.line());
    ed.handle(Key::Ctrl('u'));
    for c in "upt".chars() {
        ed.handle(Key::Char(c));
    }
    ed.handle(Key::Tab);
    check!(ed.line() == "uptime ", "tab: {:?}", ed.line());
    ed.handle(Key::Ctrl('c'));
    ed.handle(Key::Char('h'));
    check!(matches!(ed.handle(Key::Tab), Edit::Candidates(ref v) if v.contains(&"help") && v.contains(&"history")), "tab candidates");
    // A line longer than the screen scrolls sideways: the end is shown while typing, the
    // start after Home; nothing is lost; at most LINE_MAX characters.
    ed.handle(Key::Ctrl('c'));
    ed.set_columns(80);
    let long: String = (0..200).map(|i| (b'a' + (i % 26) as u8) as char).collect();
    let w = ed.view_width();
    let mut echoed = 0;
    for c in long.chars() {
        if ed.handle(Key::Char(c)) == Edit::Echo(c) {
            echoed += 1;
        }
    }
    let mut r = String::new();
    ed.render(&mut r);
    check!(ed.line() == long && echoed == w && r.ends_with(&alloc::format!("{}\x1b[K", &long[200 - w..])), "long line: {} chars, {} echoed, {:?}", ed.line().len(), echoed, r);
    ed.handle(Key::Home);
    let mut r = String::new();
    ed.render(&mut r);
    check!(r.ends_with(&alloc::format!("{}\x1b[K\x1b[{}D", &long[..w], w)), "long line after Home: {:?}", r);
    for _ in 0..w + 5 {
        ed.handle(Key::Right);
    }
    let mut r = String::new();
    ed.render(&mut r);
    check!(ed.cursor() == w + 5 && r.contains(&long[5..w + 5]) && !r.contains(&long[..w]), "long line moved right: {:?}", r);
    // After Enter the whole line is printed again; a short one is not.
    let mut r = String::new();
    ed.render_submitted(&long, &mut r);
    check!(r.ends_with(&alloc::format!("> {}\x1b[K", long)), "long line after Enter: {:?}", r);
    let mut r = String::new();
    ed.render_submitted("ls", &mut r);
    check!(r.is_empty(), "short line after Enter: {:?}", r);
    // A wider screen shows more: the same 200 characters fit in 240 columns.
    ed.set_columns(240);
    check!(ed.view_width() == 240 - 9, "view width at 240 columns: {}", ed.view_width());
    ed.handle(Key::Home);
    let mut r = String::new();
    ed.render(&mut r);
    check!(r.ends_with(&alloc::format!("{}\x1b[K\x1b[200D", long)), "long line at 240 columns: {:?}", r);
    ed.set_columns(80);
    ed.handle(Key::End);
    for _ in 0..5000 {
        ed.handle(Key::Char('x'));
    }
    check!(ed.line().len() == LINE_MAX, "line limit: {}", ed.line().len());
    check!(matches!(ed.handle(Key::Enter), Edit::Submit(ref l) if l.len() == LINE_MAX), "long line submitted");
    serial_println!("[CON TEST] 8/10 line editor (insert, Home/Del, history, Tab, a line longer than the screen scrolls sideways and is shown whole after Enter, the screen's width, up to 4096 characters) PASS");

    // 9. Commands (output into a buffer).
    let mut cwd = String::from("/");
    let mut ctx = Context { history: &[], cwd: &mut cwd, progress: None };
    let ctx = &mut ctx;
    let mut s = String::new();
    check!(execute("echo  hi there", &mut s, ctx) && s == "hi there\n", "echo -> {:?}", s);
    s.clear();
    check!(execute("uptime", &mut s, ctx) && s.contains("ticks"), "uptime -> {:?}", s);
    s.clear();
    check!(execute("mem", &mut s, ctx) && s.contains("MiB"), "mem -> {:?}", s);
    s.clear();
    check!(execute("irq", &mut s, ctx) && s.contains("IRQ0"), "irq -> {:?}", s);
    s.clear();
    check!(!execute("nosuch", &mut s, ctx) && s.contains("unknown"), "unknown -> {:?}", s);
    s.clear();
    check!(!execute("dsofs info 0", &mut s, ctx) && s.contains("did you mean 'desofs'"), "suggest -> {:?}", s);
    s.clear();
    check!(execute("run see", &mut s, ctx) && s.contains("did you mean 'sse'"), "run suggest -> {:?}", s);
    check!(
        console::compose_async("msg", Some("\rP> ab")) == "\r\x1b[Kmsg\n\rP> ab"
            && console::compose_async("msg", None) == "msg\n",
        "async message + prompt redraw"
    );
    s.clear();
    check!(execute("help", &mut s, ctx) && s.contains("reboot"), "help");
    serial_println!("[CON TEST] 9/10 commands (echo, uptime, mem, irq, help, unknown) PASS");

    // 10. Scrollback: lines that scrolled off the top can be viewed.
    if fb_ok {
        let r = console::with_framebuffer(|fb| {
            fb.write_bytes(b"\x1b[2J\x1b[H");
            let h0 = fb.history_len();
            let rows = fb.rows;
            for i in 0..rows + 5 {
                fb.write_bytes(alloc::format!("S{}\n", i).as_bytes());
            }
            let pushed = fb.history_len() - h0;
            let line = |fb: &crate::drivers::fbcon::FbConsole, row: usize| -> alloc::string::String {
                (0..4).map(|c| fb.visible_cell(c, row).ch).collect::<alloc::string::String>()
            };
            let live_top = line(fb, 0);
            let v6 = fb.scroll_view(6);
            let back_top = line(fb, 0);
            let back_row6 = line(fb, 6);
            let v3 = fb.scroll_view(-3);
            let mid_top = line(fb, 0);
            let vmax = fb.scroll_view(1_000_000);
            fb.write_bytes(b"");
            let after = (fb.view_offset(), line(fb, 0));
            (pushed, live_top, v6, back_top, back_row6, v3, mid_top, vmax, fb.history_len(), after)
        })
        .unwrap();
        check!(r.0 == 6, "{} lines went to history (expected 6)", r.0);
        check!(r.1 == "S6  ", "live top = {:?}", r.1);
        check!(r.2 == 6 && r.3 == "S0  " && r.4 == "S6  ", "6 back: top {:?}, row 6 {:?}", r.3, r.4);
        check!(r.5 == 3 && r.6 == "S3  ", "3 back: top {:?}", r.6);
        check!(r.7 == r.8 && r.8 <= crate::drivers::fbcon::SCROLLBACK_LINES, "clamp {} vs {}", r.7, r.8);
        check!(r.9.0 == 0 && r.9.1 == "S6  ", "output did not return to live view: {:?}", r.9);
        console::with_framebuffer(|fb| fb.write_bytes(b"\x1b[2J\x1b[H"));
        serial_println!("[CON TEST] 10/10 scrollback ({} lines kept, Shift+PgUp/PgDn) PASS", r.8);
    } else {
        serial_println!("[CON TEST] 10/10 skipped (no framebuffer)");
    }

    serial_println!("[CON TEST] =================================");
    crate::selftest::pass();
    serial_println!("[CON TEST] CONSOLE + SHELL TESTS PASSED");
    serial_println!("[CON TEST] =================================");
}
