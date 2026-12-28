// User-space shell (ring 3).  Started by init.
//
//   deso:/disk$ ls /bin
//   deso:/$ primes 100 > /disk/p.txt &
//
// * Line editing: ←/→, Home/End, Backspace/Delete, history ↑/↓, Tab =
//   command name completion, Ctrl+C = drop the line, Ctrl+U = clear,
//   Ctrl+L = clear the screen, Ctrl+D on an empty line = exit.
// * Words as in a normal shell: spaces split, "..." and '...' group.
// * Redirections: > file, >> file, < file; & at the end = background.
// * Pipelines `a | b | c` (programs from /bin; of the built-ins echo, pwd,
//   help, history).
// * Built-in commands: cd, pwd, echo, exit, help, history, clear, wait;
//   sync, reboot, halt, stress, desofs – the sysctl syscall, only when the shell got the
//   SYSCTL handle from init (slot 4; it is not passed on to programs – only to /bin/desoupdate
//   and /bin/desoinstall).
// * Other names: the program /bin/<name> or a path (containing '/'), and if there is none –
//   information from the kernel (sysinfo syscall, read-only: mem, lspci,
//   cpus, disk...).  Writing to disk and run – only in the kernel's emergency shell.
// * Programs from the disk: a name found nowhere above is looked up in /disk/bin –
//   copy a program there (`cp /usb1/prog /disk/bin/prog`) and type its name.  It never hides a
//   name of the system: a built-in, a /bin program, an information command or a kernel-only
//   command always wins.  It gets what a /bin program typed by hand gets (stdio and the
//   program channel) – no SYSCTL, no SETTIME, no administration channel (only /bin/netconfig
//   and /bin/services).
// * Programs from packages (desopkg): a name found nowhere above – not even in /disk/bin –
//   is a program of the current package generation (/disk/pkg/gen/<n>, the highest valid one –
//   user/lib/pkgstate.rs, the same rule as desopkg).  It never hides a system name or a
//   /disk/bin program; it gets its full path in argv[0] (its data is in ../share/).  The
//   generation is read again only when the newest gen/ file changes; a program that disappeared
//   meanwhile (an update and its clean-up) – ERROR_NOT_FOUND from exec – is looked up again, up
//   to 3 times; other errors are reported at once.
// * Ctrl+C while a program runs ends the program (not the shell) – the kernel knows
//   the foreground process (spawn with SPAWN_FOREGROUND).
#![no_std]
#![no_main]

extern crate alloc;

#[macro_use]
#[allow(unused_imports)]
extern crate desolib;
#[allow(unused_imports)]
use desolib as deso;

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use deso::{
    ERROR_NO_CHILD, ERROR_NOT_FOUND, ERROR_BUFFER_TOO_SMALL, ERROR_OUT_OF_MEMORY, Key, O_APPEND, O_CREATE, O_READ, O_TRUNC, O_WRITE, SPAWN_FOREGROUND, WAIT_ANY, WNOHANG,
    close, describe_status, fds, open, readkey, sleep_ms, spawn, strerror, wait, write,
};

entry!(main);

/// The terminal width when the kernel does not say (sysinfo "columns").
const DEFAULT_COLUMNS: usize = 80;
/// The shown part of the line is never narrower than this (a narrow screen, a long prompt).
const MIN_LINE: usize = 24;
/// The longest line (characters); longer than the screen – the line scrolls sideways.
const LINE_MAX: usize = 4096;
const HISTORY_MAX: usize = 32;

// The names the system keeps for itself – the built-ins, the sysctl and information commands,
// the kernel-only commands – one list shared with /bin/desopkg (user/lib/cmdnames.rs).
#[path = "../lib/cmdnames.rs"]
mod cmdnames;
// Programs from packages: the current generation, read exactly as desopkg reads it.
#[path = "../../common/desocrypto/mod.rs"]
mod desocrypto;
#[path = "../../common/elf.rs"]
mod elf;
#[path = "../lib/pkgfmt.rs"]
mod pkgfmt;
#[path = "../lib/pkgstate.rs"]
mod pkgstate;
use cmdnames::{BUILTINS, INFO_COMMANDS, KERNEL_ONLY, SYSCTL_BUILTINS};

// ------------------------------------------------------------
// Output
// ------------------------------------------------------------

fn out(s: &str) {
    write(1, s.as_bytes());
}

// ------------------------------------------------------------
// Line editor
// ------------------------------------------------------------

enum Edit {
    Nothing,
    Echo(char),
    Redraw,
    Submit(String),
    Cancel,
    ClearScreen,
    Candidates(Vec<String>),
    Eof,
}

struct LineEditor {
    buf: Vec<char>,
    cursor: usize,
    history: Vec<String>,
    browsing: Option<usize>,
    draft: Vec<char>,
    prompt: String,
    prompt_width: usize,
    /// The first character shown (the line scrolls sideways when it is wider than the
    /// screen).
    scroll: usize,
    /// The terminal's width in columns (the kernel's screen console, sysinfo "columns").
    columns: usize,
}

impl LineEditor {
    fn new() -> Self {
        LineEditor {
            buf: Vec::new(),
            cursor: 0,
            history: Vec::new(),
            browsing: None,
            draft: Vec::new(),
            prompt: String::new(),
            prompt_width: 0,
            scroll: 0,
            columns: terminal_columns(),
        }
    }

    /// "deso:/disk$ " – '$' distinguishes the process shell from the kernel shell ('>').
    fn set_prompt(&mut self, cwd: &str) {
        self.prompt = format!("\x1b[1;32mdeso\x1b[0m:\x1b[1;34m{}\x1b[0m$ ", cwd);
        self.prompt_width = "deso:".len() + cwd.chars().count() + 2;
    }

    /// How many characters of the line fit after the prompt, one column left for the cursor.
    fn view_width(&self) -> usize {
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

    fn line(&self) -> String {
        self.buf.iter().collect()
    }

    fn set_line(&mut self, chars: Vec<char>) {
        self.buf = chars;
        self.cursor = self.buf.len();
    }

    fn reset(&mut self) {
        self.buf.clear();
        self.cursor = 0;
        self.scroll = 0;
        self.browsing = None;
        self.draft.clear();
    }

    fn handle(&mut self, key: Key) -> Edit {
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
            Key::Ctrl('d') if self.buf.is_empty() => Edit::Eof,
            Key::Eof => Edit::Eof,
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

    /// Completion of the first word: built-in commands, /bin, kernel.
    fn complete(&mut self) -> Edit {
        if self.cursor != self.buf.len() || self.buf.contains(&' ') {
            return Edit::Nothing;
        }
        let prefix = self.line();
        let mut matches: Vec<String> =
            command_names().into_iter().filter(|n| n.starts_with(prefix.as_str())).collect();
        matches.sort();
        matches.dedup();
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

    /// The prompt and the shown part of the line, the cursor in its place.
    fn render(&self) -> String {
        let end = (self.scroll + self.view_width()).min(self.buf.len());
        let shown: String = self.buf[self.scroll..end].iter().collect();
        let mut s = format!("\r{}{}\x1b[K", self.prompt, shown);
        let back = end - self.cursor;
        if back > 0 {
            s.push_str(&format!("\x1b[{}D", back));
        }
        s
    }

    /// After Enter: a line wider than the window was shown scrolled – it is printed again
    /// whole (the terminal wraps it), so the screen keeps the command that ran.
    fn render_submitted(&self, line: &str) -> String {
        if line.chars().count() > self.view_width() {
            format!("\r{}{}\x1b[K", self.prompt, line)
        } else {
            String::new()
        }
    }
}

/// The screen console's width from the kernel (80 when it does not say).
fn terminal_columns() -> usize {
    let mut buf = [0u8; 16];
    match deso::sysinfo("columns", &mut buf) {
        Ok(n) => core::str::from_utf8(&buf[..n]).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(DEFAULT_COLUMNS),
        Err(_) => DEFAULT_COLUMNS,
    }
}

// ------------------------------------------------------------
// Words and redirections
// ------------------------------------------------------------

struct Word {
    text: String,
    /// A word (or part of one) in quotes – it is not an operator.
    quoted: bool,
}

fn split_words(line: &str) -> Result<Vec<Word>, &'static str> {
    let mut words = Vec::new();
    let mut cur = String::new();
    let mut in_word = false;
    let mut quoted = false;
    let mut quote: Option<char> = None;
    for c in line.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => cur.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                in_word = true;
                quoted = true;
            }
            // '|' outside quotes – a separate word (pipe operator).
            None if c == '|' => {
                if in_word {
                    words.push(Word { text: core::mem::take(&mut cur), quoted });
                    in_word = false;
                    quoted = false;
                }
                words.push(Word { text: String::from("|"), quoted: false });
            }
            None if c == ' ' || c == '\t' => {
                if in_word {
                    words.push(Word { text: core::mem::take(&mut cur), quoted });
                    in_word = false;
                    quoted = false;
                }
            }
            None => {
                cur.push(c);
                in_word = true;
            }
        }
    }
    if quote.is_some() {
        return Err("missing closing quote");
    }
    if in_word {
        words.push(Word { text: cur, quoted });
    }
    Ok(words)
}

struct Command {
    args: Vec<String>,
    stdin: Option<String>,
    stdout: Option<(String, bool)>, // (file, append)
    background: bool,
}

/// A line: a single command or a pipeline `a | b | c` (& only at the end).
fn parse(line: &str) -> Result<Option<Vec<Command>>, &'static str> {
    let words = split_words(line)?;
    let segments: Vec<&[Word]> = words.split(|w| !w.quoted && w.text == "|").collect();
    if segments.len() == 1 {
        return Ok(parse_words(segments[0])?.map(|c| vec![c]));
    }
    let mut cmds = Vec::new();
    for (i, seg) in segments.iter().enumerate() {
        let cmd = parse_words(seg)?.ok_or("missing command around |")?;
        if cmd.background && i + 1 < segments.len() {
            return Err("& only at the end of a pipeline");
        }
        cmds.push(cmd);
    }
    Ok(Some(cmds))
}

fn parse_words(words: &[Word]) -> Result<Option<Command>, &'static str> {
    let mut cmd = Command { args: Vec::new(), stdin: None, stdout: None, background: false };
    let mut i = 0;
    while i < words.len() {
        let w = &words[i];
        let t = w.text.as_str();
        if !w.quoted {
            if t == "&" && i == words.len() - 1 {
                cmd.background = true;
                i += 1;
                continue;
            }
            // > file, >> file, < file (also glued: >file).
            let op = if t.starts_with(">>") { Some((2, true)) } else if t.starts_with('>') { Some((1, false)) } else { None };
            if let Some((len, append)) = op {
                let target = if t.len() > len { String::from(&t[len..]) } else {
                    i += 1;
                    words.get(i).map(|w| w.text.clone()).ok_or("missing file name after >")?
                };
                cmd.stdout = Some((target, append));
                i += 1;
                continue;
            }
            if let Some(rest) = t.strip_prefix('<') {
                let target = if !rest.is_empty() { String::from(rest) } else {
                    i += 1;
                    words.get(i).map(|w| w.text.clone()).ok_or("missing file name after <")?
                };
                cmd.stdin = Some(target);
                i += 1;
                continue;
            }
            if i == words.len() - 1 && t.len() > 1 && t.ends_with('&') {
                cmd.args.push(String::from(&t[..t.len() - 1]));
                cmd.background = true;
                i += 1;
                continue;
            }
        }
        cmd.args.push(w.text.clone());
        i += 1;
    }
    if cmd.args.is_empty() {
        if cmd.stdin.is_some() || cmd.stdout.is_some() || cmd.background {
            return Err("missing command");
        }
        return Ok(None);
    }
    Ok(Some(cmd))
}

// ------------------------------------------------------------
// Helpers
// ------------------------------------------------------------

/// File names in /bin.
fn bin_programs() -> Vec<String> {
    dir_programs("/bin")
}

/// Programs from the disk: /disk/bin names that hide nothing of the system.
fn disk_programs() -> Vec<String> {
    dir_programs(DISK_BIN).into_iter().filter(|n| !system_name(n)).collect()
}

fn dir_programs(dir: &str) -> Vec<String> {
    let mut buf = vec![0u8; 4096];
    loop {
        let n = deso::readdir(dir, &mut buf);
        if n == ERROR_BUFFER_TOO_SMALL && buf.len() < 64 * 1024 {
            buf.resize(buf.len() * 2, 0);
            continue;
        }
        if n < 0 {
            return Vec::new();
        }
        let text = core::str::from_utf8(&buf[..n as usize]).unwrap_or("");
        return text
            .lines()
            .filter_map(|l| {
                let mut parts = l.splitn(3, '\t');
                let kind = parts.next()?;
                let _size = parts.next()?;
                let name = parts.next()?;
                if kind == "f" { Some(String::from(name)) } else { None }
            })
            .collect();
    }
}

fn command_names() -> Vec<String> {
    let mut names: Vec<String> = BUILTINS.iter().map(|(n, _)| String::from(*n)).collect();
    names.extend(bin_programs());
    names.extend(INFO_COMMANDS.iter().map(|n| String::from(*n)));
    for n in disk_programs() {
        if !names.contains(&n) {
            names.push(n);
        }
    }
    for n in package_programs() {
        if !names.contains(&n) {
            names.push(n);
        }
    }
    names
}

/// The current generation's programs (program, full path) – cached until the newest gen/ file
/// (its number and size) changes.
static mut PKG_CACHE: (Option<(u64, u64)>, Vec<(String, String)>) = (None, Vec::new());

fn pkg_map() -> Vec<(String, String)> {
    let stamp = pkgstate::newest_generation_stamp();
    let cache = unsafe { &mut *core::ptr::addr_of_mut!(PKG_CACHE) };
    if stamp.is_none() {
        cache.0 = None;
        cache.1.clear();
        return Vec::new();
    }
    if cache.0 != stamp {
        let map = pkgstate::generations(&system_name).current.map(|c| c.programs()).unwrap_or_default();
        *cache = (stamp, map);
    }
    cache.1.clone()
}

/// Forgets the cached generation (a program of it was not found).
fn pkg_forget() {
    unsafe { (*core::ptr::addr_of_mut!(PKG_CACHE)).0 = None };
}

/// Package programs that hide nothing: not a system name, not in /disk/bin.
fn package_programs() -> Vec<String> {
    pkg_map().into_iter().map(|(n, _)| n).filter(|n| !system_name(n) && deso::stat(&format!("{}/{}", DISK_BIN, n)).is_err()).collect()
}

/// Where package programs live: such a path gets itself as argv[0].
const PKG_ROOT: &str = "/disk/pkg/";

/// Self-test image only (PKG TEST): every try to start a package
/// program is logged in /tmp/sh-pause-log; while /tmp/sh-pause exists the first try waits
/// (marked by /tmp/sh-paused) – the test runs an update and its gc in the meantime.
#[cfg(selftest)]
fn pause_before_package(path: &str, tries: u32) {
    if !path.starts_with(PKG_ROOT) {
        return;
    }
    let fd = deso::open("/tmp/sh-pause-log", O_WRITE | O_CREATE | O_APPEND);
    if fd >= 0 {
        let _ = deso::write(fd as u64, alloc::format!("try {} {}\n", tries, path).as_bytes());
        deso::close(fd as u64);
    }
    if tries == 0 && deso::stat("/tmp/sh-pause").is_ok() {
        let fd = deso::open("/tmp/sh-paused", O_WRITE | O_CREATE | O_TRUNC);
        if fd >= 0 {
            deso::close(fd as u64);
        }
        while deso::stat("/tmp/sh-pause").is_ok() {
            deso::sleep_ms(20);
        }
        let _ = deso::unlink("/tmp/sh-paused");
    }
}

fn edit_distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            let cost = if ca == *cb { 0 } else { 1 };
            cur.push((prev[j] + cost).min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()]
}

fn suggest(name: &str) -> Option<String> {
    // Old names of the permission commands.
    if matches!(name, "caps" | "secinfo") {
        return Some(String::from("dcp"));
    }
    command_names()
        .into_iter()
        .map(|n| (edit_distance(name, &n), n))
        .filter(|(d, _)| *d <= 2)
        .min_by_key(|(d, _)| *d)
        .map(|(_, n)| n)
}

/// Where programs copied to the disk live.
const DISK_BIN: &str = "/disk/bin";

/// A name the system already uses – a /disk/bin program of that name is never run by name
/// (user/lib/cmdnames.rs; /bin asked live).
fn system_name(name: &str) -> bool {
    cmdnames::system_name(name, &|n| matches!(deso::stat(&format!("/bin/{}", n)), Ok(_)))
}

/// Program path: with '/' – as given (the kernel resolves it relative to cwd),
/// otherwise /bin/<name>, if it exists, otherwise /disk/bin/<name> – but only for a name the
/// system does not use (a program on the disk never hides one of the system's).
fn find_program(name: &str) -> Option<String> {
    if name.contains('/') {
        return Some(String::from(name));
    }
    if name.is_empty() || name == "." || name == ".." {
        return None;
    }
    let path = format!("/bin/{}", name);
    if let Ok(s) = deso::stat(&path) {
        return if s.is_dir { None } else { Some(path) };
    }
    if system_name(name) {
        return None;
    }
    let path = format!("{}/{}", DISK_BIN, name);
    match deso::stat(&path) {
        Ok(s) if !s.is_dir => Some(path),
        Ok(_) => None,
        Err(_) => pkg_map().into_iter().find(|(n, _)| n == name).map(|(_, p)| p),
    }
}

/// Opens the redirection files; returns (input fd, output fd) – 0/1 without
/// redirection.  The files are closed by `close_redirects`.
fn open_redirects(cmd: &Command) -> Result<(u64, u64), String> {
    let mut fin = 0u64;
    if let Some(path) = &cmd.stdin {
        let fd = open(path, O_READ);
        if fd < 0 {
            return Err(format!("{}: {}", path, strerror(fd)));
        }
        fin = fd as u64;
    }
    let mut fout = 1u64;
    if let Some((path, append)) = &cmd.stdout {
        let flags = O_WRITE | O_CREATE | if *append { O_APPEND } else { O_TRUNC };
        let fd = open(path, flags);
        if fd < 0 {
            if fin != 0 {
                close(fin);
            }
            return Err(format!("{}: {}", path, strerror(fd)));
        }
        fout = fd as u64;
    }
    Ok((fin, fout))
}

fn close_redirects(fin: u64, fout: u64) {
    if fin != 0 {
        close(fin);
    }
    if fout != 1 {
        close(fout);
    }
}

// ------------------------------------------------------------
// Shell
// ------------------------------------------------------------

/// A shell started by init has a channel to the service manager in slot 3 –
/// programs get the program channel (slot 5) in their slot 3, netconfig and services the
/// shell's own (network administration; `services start` / `stop`).
static SVC_SLOT: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// The program channel in slot 5 (from init) – what programs get in slot 3.
static PROG_SLOT: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);
/// `desofs` words -> (sysctl action, argument, snapshot name); None – not a valid command line.
fn desofs_action(words: &[String]) -> Option<(u64, u64, Option<String>)> {
    let w: Vec<&str> = words.iter().map(|s| s.as_str()).collect();
    let disk = |s: &str| s.parse::<u32>().ok().map(u64::from);
    let named = |op: u64, d: &str, n: &str, yes: bool| -> Option<(u64, u64, Option<String>)> {
        Some((op, disk(d)? | if yes { deso::SYSCTL_YES } else { 0 }, Some(String::from(n))))
    };
    match w.as_slice() {
        ["snapshot", "list", d] => return Some((deso::SYSCTL_SNAPSHOT_LIST, disk(d)?, None)),
        ["snapshot", "create", d, n] => return named(deso::SYSCTL_SNAPSHOT_CREATE, d, n, false),
        ["snapshot", "mount", d, n] => return named(deso::SYSCTL_SNAPSHOT_MOUNT, d, n, false),
        ["snapshot", "delete", d, n] => return named(deso::SYSCTL_SNAPSHOT_DELETE, d, n, false),
        ["snapshot", "delete", d, n, "yes"] => return named(deso::SYSCTL_SNAPSHOT_DELETE, d, n, true),
        ["snapshot", "restore", d, n] => return named(deso::SYSCTL_SNAPSHOT_RESTORE, d, n, false),
        ["snapshot", "restore", d, n, "yes"] => return named(deso::SYSCTL_SNAPSHOT_RESTORE, d, n, true),
        ["snapshot", ..] => return None,
        _ => {}
    }
    Some(match w.as_slice() {
        ["unmount"] => (deso::SYSCTL_DESOFS_UNMOUNT, 0),
        ["ramdisk", m] => (deso::SYSCTL_RAMDISK, m.parse::<u64>().ok().filter(|m| (1..=1024).contains(m))?),
        ["info", d] => (deso::SYSCTL_DESOFS_INFO, disk(d)?),
        ["mount", d] => (deso::SYSCTL_DESOFS_MOUNT, disk(d)?),
        ["check", d] => (deso::SYSCTL_DESOFS_CHECK, disk(d)?),
        ["format", d] => (deso::SYSCTL_DESOFS_FORMAT, disk(d)?),
        ["format", d, "yes"] => (deso::SYSCTL_DESOFS_FORMAT, disk(d)? | deso::SYSCTL_YES),
        ["repair", d] => (deso::SYSCTL_DESOFS_REPAIR, disk(d)?),
        ["repair", d, "yes"] => (deso::SYSCTL_DESOFS_REPAIR, disk(d)? | deso::SYSCTL_YES),
        _ => return None,
    })
    .map(|(op, arg)| (op, arg, None))
}

/// The SYSCTL handle in slot 4 (from init) – shell only, children do not get it.
static SYSCTL_SLOT: core::sync::atomic::AtomicBool = core::sync::atomic::AtomicBool::new(false);

fn spawn_child(path: &str, args: &[&str], flags: u64, fin: u64, fout: u64) -> i64 {
    // A sandboxed program gets only its stdio – no service channel either.
    if flags & deso::SPAWN_NO_FILES != 0 {
        return deso::spawn_ex(path, args, &[(fin, 0), (fout, 1), (2, 2)], flags);
    }
    // The kernel update (A/B start) and the installation only for /bin/desoupdate and
    // /bin/desoinstall themselves: the SYSCTL handle in their slot 4 – no other program gets it
    // (not a copy on /disk, not a path ending in the name).
    if (path == "/bin/desoupdate" || path == "/bin/desoinstall") && SYSCTL_SLOT.load(core::sync::atomic::Ordering::Relaxed) {
        return deso::spawn_ex(path, args, &[(fin, 0), (fout, 1), (2, 2), (deso::SYSCTL, deso::SYSCTL)], flags);
    }
    if SVC_SLOT.load(core::sync::atomic::Ordering::Relaxed) {
        // Network administration only for /bin/netconfig itself, starting and stopping services
        // only for /bin/services itself – not for any file of that name (a copy on /disk or a
        // path ending in "netconfig" gets the program channel).
        let admin = path == "/bin/netconfig" || path == "/bin/services";
        let svc = if !admin && PROG_SLOT.load(core::sync::atomic::Ordering::Relaxed) { deso::PROG_SVC } else { deso::SVC };
        deso::spawn_ex(path, args, &[(fin, 0), (fout, 1), (2, 2), (svc, deso::SVC)], flags)
    } else {
        spawn(path, args, flags, fds(fin, fout, 2))
    }
}

struct Shell {
    editor: LineEditor,
    cwd: String,
    background: Vec<(u64, String)>,
    exit: Option<i32>,
}

impl Shell {
    fn refresh_cwd(&mut self) {
        let mut buf = [0u8; 256];
        self.cwd = String::from(deso::getcwd(&mut buf));
    }

    /// Finished background programs (reported before the prompt, as in bash).
    fn reap_background(&mut self) {
        loop {
            match wait(WAIT_ANY, WNOHANG) {
                Ok((0, _)) | Err(_) => return,
                Ok((pid, status)) => self.report_done(pid, status),
            }
        }
    }

    fn report_done(&mut self, pid: u64, status: u64) {
        if let Some(i) = self.background.iter().position(|(p, _)| *p == pid) {
            let (_, name) = self.background.remove(i);
            if status & deso::STATUS_SIGNALED == 0 && status != 0 {
                println!("[{}] {} exited (code {})", pid, name, status);
            } else {
                println!("[{}] {} {}", pid, name, describe_status(status));
            }
        }
    }

    fn run_line(&mut self, line: &str) {
        let mut cmds = match parse(line) {
            Ok(Some(cmds)) => cmds,
            Ok(None) => return,
            Err(e) => {
                eprintln!("sh: {}", e);
                return;
            }
        };
        if cmds.len() > 1 {
            self.pipeline(&cmds);
            return;
        }
        let mut cmd = cmds.remove(0);
        // `nofiles prog args` – run prog in the file sandbox: it cannot open any
        // path, only use the handles the shell gives it (stdio and redirections).
        // `nofiles --net prog` – plus network connections, `--listen` – plus
        // servers, `--udp` – plus UDP sockets (combinable): the program gets a narrowed service channel from init that opens
        // only network connections (no other services, no DNS / DHCP settings).
        // `nofiles --dir <dir> prog` – plus one directory (read and write),
        // `--dir-ro <dir>` – read only: a directory handle; relative paths of the
        // program work inside it, nothing outside.
        if cmd.args[0] == "nofiles" {
            cmd.args.remove(0);
            let mut net = None;
            let (mut listen, mut udp) = (false, false);
            let mut dir: Option<(String, bool)> = None;
            loop {
                match cmd.args.first().map(|a| a.as_str()) {
                    Some("--net") => net = Some("net"),
                    Some("--listen") => listen = true,
                    Some("--udp") => udp = true,
                    Some(o @ ("--dir" | "--dir-ro")) => {
                        let rw = o == "--dir";
                        if cmd.args.len() < 2 {
                            eprintln!("sh: nofiles {}: which directory?", o);
                            return;
                        }
                        dir = Some((cmd.args[1].clone(), rw));
                        cmd.args.remove(0);
                    }
                    _ => break,
                }
                cmd.args.remove(0);
            }
            let tokens: Option<String> = if net.is_some() || listen || udp {
                let mut t = String::from("net");
                if listen {
                    t.push_str(" listen");
                }
                if udp {
                    t.push_str(" udp");
                }
                Some(t)
            } else {
                None
            };
            let Some(name) = cmd.args.first().cloned() else {
                eprintln!("usage: nofiles [--net] [--listen] [--udp] [--dir <dir> | --dir-ro <dir>] <program> [args]   (e.g. nofiles cat < file, nofiles --dir /notes cat todo.txt, nofiles --listen netweb 8080 < page.html)");
                return;
            };
            let dirh = match &dir {
                None => None,
                Some((d, rw)) => {
                    let r = deso::dir_open(d, if *rw { O_READ | O_WRITE } else { O_READ });
                    if r < 0 {
                        eprintln!("sh: nofiles: {}: {}", d, strerror(r));
                        return;
                    }
                    Some(r as u64)
                }
            };
            let svc = match tokens.as_deref() {
                None => None,
                Some(tokens) => {
                    if !SVC_SLOT.load(core::sync::atomic::Ordering::Relaxed) {
                        eprintln!("sh: nofiles ({}): no service manager (start the shell from init)", tokens);
                        return;
                    }
                    match deso::svc_narrow(tokens) {
                        Ok(h) => Some(h),
                        Err(e) => {
                            eprintln!("sh: nofiles: init refused a network channel: {}", strerror(e));
                            return;
                        }
                    }
                }
            };
            match find_program(&name) {
                Some(path) => self.external_svc(&path, &cmd, true, svc, dirh),
                None => eprintln!("sh: nofiles: {}: no such program in /bin or /disk/bin", name),
            }
            if let Some(h) = svc {
                close(h);
            }
            if let Some(h) = dirh {
                close(h);
            }
            return;
        }
        let name = cmd.args[0].clone();
        if BUILTINS.iter().any(|(n, _)| *n == name) {
            self.builtin(&cmd);
            return;
        }
        if let Some(path) = find_program(&name) {
            self.external(&path, &cmd, false);
            return;
        }
        // Information from the kernel (sysinfo), or a command that now exists only in the kernel.
        if INFO_COMMANDS.contains(&name.as_str()) {
            self.info(&cmd);
            return;
        }
        if KERNEL_ONLY.contains(&name.as_str()) {
            eprintln!("sh: {}: only in the kernel emergency shell", name);
            return;
        }
        match suggest(&name) {
            Some(s) => eprintln!("sh: {}: command not found - did you mean '{}'? (type 'help')", name, s),
            None => eprintln!("sh: {}: command not found (type 'help')", name),
        }
    }

    fn external(&mut self, path: &str, cmd: &Command, nofiles: bool) {
        self.external_svc(path, cmd, nofiles, None, None)
    }

    /// `svc`: a narrowed service channel for slot 3 (sandboxed network programs);
    /// `dir`: a directory handle for slot 4 (`nofiles --dir`).
    fn external_svc(&mut self, path: &str, cmd: &Command, nofiles: bool, svc: Option<u64>, dir: Option<u64>) {
        let (fin, fout) = match open_redirects(cmd) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("sh: {}", e);
                return;
            }
        };
        let flags = if cmd.background { 0 } else { SPAWN_FOREGROUND } | if nofiles { deso::SPAWN_NO_FILES } else { 0 };
        let mut path = String::from(path);
        let mut tries = 0;
        let pid = loop {
            let mut args: Vec<&str> = cmd.args.iter().map(|s| s.as_str()).collect();
            // A package program gets its full path (its data is in ../share/).
            if path.starts_with(PKG_ROOT) {
                args[0] = path.as_str();
            }
            #[cfg(selftest)]
            pause_before_package(&path, tries);
            let pid = if svc.is_some() || dir.is_some() {
                let mut map: Vec<(u64, u64)> = alloc::vec![(fin, 0), (fout, 1), (2, 2)];
                if let Some(h) = svc {
                    map.push((h, deso::SVC));
                }
                if let Some(h) = dir {
                    map.push((h, 4));
                }
                deso::spawn_ex(&path, &args, &map, flags)
            } else {
                spawn_child(&path, &args, flags, fin, fout)
            };
            // An update with its clean-up may have removed the program between the lookup and
            // exec: the generation is read again, at most 3 tries in all; other errors at once.
            if pid == ERROR_NOT_FOUND && path.starts_with(PKG_ROOT) && tries < 2 {
                tries += 1;
                pkg_forget();
                match find_program(&cmd.args[0]) {
                    Some(p) => {
                        path = p;
                        continue;
                    }
                    None => break pid,
                }
            }
            break pid;
        };
        close_redirects(fin, fout);
        if pid < 0 {
            eprintln!("sh: {}: {}", cmd.args[0], strerror(pid));
            return;
        }
        let pid = pid as u64;
        if cmd.background {
            println!("[{}] {} started in the background ('ps', 'kill {}', 'wait')", pid, cmd.args[0], pid);
            self.background.push((pid, cmd.args[0].clone()));
            return;
        }
        match wait(pid, 0) {
            Ok((_, status)) => {
                if status == deso::STATUS_SIGNALED | 9 {
                    // Ctrl+C (or kill from elsewhere) – as in a normal shell.
                    out("^C\n");
                }
            }
            Err(e) => eprintln!("sh: wait: {}", strerror(e)),
        }
    }

    /// Pipeline `a | b | c`.  First all pipes and programs (each
    /// gets its end as 0 / 1; explicit < > take precedence), then
    /// the shell closes its copies of the ends – the reader sees end of data when
    /// the writer finishes – and a built-in (echo, pwd, help, history) writes itself
    /// into its pipe.  Finally it waits for all programs.
    fn pipeline(&mut self, cmds: &[Command]) {
        const PIPE_BUILTINS: &[&str] = &["echo", "pwd", "help", "history"];
        // Check the names before creating anything.
        let mut paths: Vec<Option<String>> = Vec::new();
        for c in cmds {
            let name = c.args[0].as_str();
            if PIPE_BUILTINS.contains(&name) {
                paths.push(None);
            } else if BUILTINS.iter().any(|(n, _)| *n == name) {
                eprintln!("sh: {}: not supported in a pipeline", name);
                return;
            } else if let Some(p) = find_program(name) {
                paths.push(Some(p));
            } else {
                eprintln!("sh: {}: command not found (type 'help')", name);
                return;
            }
        }
        let n = cmds.len();
        let mut pipes: Vec<(u64, u64)> = Vec::new();
        for _ in 1..n {
            match deso::pipe() {
                Ok(p) => pipes.push(p),
                Err(e) => {
                    eprintln!("sh: pipe: {}", strerror(e));
                    for (r, w) in pipes {
                        close(r);
                        close(w);
                    }
                    return;
                }
            }
        }
        let background = cmds[n - 1].background;
        let flags = if background { 0 } else { SPAWN_FOREGROUND };
        let mut pids: Vec<(u64, String)> = Vec::new();
        let mut redirects: Vec<(u64, u64)> = Vec::new();
        let mut builtins: Vec<(usize, u64)> = Vec::new();
        for (i, c) in cmds.iter().enumerate() {
            let mut fin = if i == 0 { 0 } else { pipes[i - 1].0 };
            let mut fout = if i == n - 1 { 1 } else { pipes[i].1 };
            match open_redirects(c) {
                Ok((rin, rout)) => {
                    if rin != 0 {
                        fin = rin;
                    }
                    if rout != 1 {
                        fout = rout;
                    }
                    redirects.push((rin, rout));
                }
                Err(e) => {
                    eprintln!("sh: {}", e);
                    continue;
                }
            }
            match &paths[i] {
                None => builtins.push((i, fout)),
                Some(path) => {
                    let mut args: Vec<&str> = c.args.iter().map(|s| s.as_str()).collect();
                    if path.starts_with(PKG_ROOT) {
                        args[0] = path.as_str();
                    }
                    let pid = spawn_child(path, &args, flags, fin, fout);
                    if pid < 0 {
                        eprintln!("sh: {}: {}", c.args[0], strerror(pid));
                    } else {
                        pids.push((pid as u64, c.args[0].clone()));
                    }
                }
            }
        }
        // The shell's copies of the ends – closed (except the built-in's output).
        for (r, w) in &pipes {
            close(*r);
            if !builtins.iter().any(|(_, fout)| fout == w) {
                close(*w);
            }
        }
        for (i, fout) in &builtins {
            self.print_builtin(&cmds[*i], *fout);
            if pipes.iter().any(|(_, w)| w == fout) {
                close(*fout);
            }
        }
        for (rin, rout) in redirects {
            close_redirects(rin, rout);
        }
        if background {
            let names: Vec<&str> = cmds.iter().map(|c| c.args[0].as_str()).collect();
            let label = names.join(" | ");
            if let Some((last, _)) = pids.last() {
                println!("[{}] {} started in the background ('ps', 'wait')", last, label);
            }
            for (pid, name) in pids {
                self.background.push((pid, name));
            }
            return;
        }
        let mut interrupted = false;
        for (pid, _) in pids {
            if let Ok((_, status)) = wait(pid, 0) {
                interrupted |= status == deso::STATUS_SIGNALED | 9;
            }
        }
        if interrupted {
            out("^C\n");
        }
    }

    /// Built-in commands that only write (also in a pipeline).
    fn print_builtin(&self, cmd: &Command, fout: u64) {
        let mut o = deso::Out::new(fout);
        use core::fmt::Write;
        match cmd.args[0].as_str() {
            "pwd" => {
                let _ = writeln!(o, "{}", self.cwd);
            }
            "echo" => {
                let _ = writeln!(o, "{}", cmd.args[1..].join(" "));
            }
            "help" => {
                let _ = writeln!(o, "Shell commands:");
                for (_, usage) in BUILTINS {
                    let _ = writeln!(o, "  {}", usage);
                }
                let mut bin = bin_programs();
                bin.sort();
                let _ = writeln!(o, "Programs in /bin:");
                let _ = writeln!(o, "  {}", bin.join("  "));
                let mut disk = disk_programs();
                if !disk.is_empty() {
                    disk.sort();
                    let _ = writeln!(o, "Programs from the disk ({}; never instead of a system name):", DISK_BIN);
                    let _ = writeln!(o, "  {}", disk.join("  "));
                }
                let mut pkg = package_programs();
                if !pkg.is_empty() {
                    pkg.sort();
                    let _ = writeln!(o, "Programs from packages (desopkg list; never instead of a system name or /disk/bin):");
                    let _ = writeln!(o, "  {}", pkg.join("  "));
                }
                let _ = writeln!(o, "System information (read-only, from the kernel):");
                let _ = writeln!(o, "  {}   (lspci -v: details)", INFO_COMMANDS.join("  "));
                let _ = writeln!(o, "File sandbox: nofiles <program> [args] - no file access by path, only < > redirections");
                let _ = writeln!(o, "  nofiles --net <program> - plus network connections; --listen - plus servers; --udp - plus UDP sockets (no other services)");
                let _ = writeln!(o, "Only in the kernel emergency shell: disk read/write, run");
                let _ = writeln!(o, "Syntax: cmd args  > file  >> file  < file  a | b  &   (\"quotes\" group words)");
            }
            "history" => {
                for (i, h) in self.editor.history.iter().enumerate() {
                    let _ = writeln!(o, "{:>3}  {}", i + 1, h);
                }
            }
            _ => {}
        }
    }

    /// Information from the kernel (sysinfo) – with output redirection.
    fn info(&mut self, cmd: &Command) {
        let line = cmd.args.join(" ");
        let (fin, fout) = match open_redirects(cmd) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("sh: {}", e);
                return;
            }
        };
        let mut buf = vec![0u8; 16 * 1024];
        let r = loop {
            match deso::sysinfo(&line, &mut buf) {
                Err(ERROR_BUFFER_TOO_SMALL) if buf.len() < 1024 * 1024 => buf.resize(buf.len() * 4, 0),
                r => break r,
            }
        };
        match r {
            Ok(n) => {
                write(fout, &buf[..n]);
            }
            Err(ERROR_NOT_FOUND) if cmd.args[0] == "disk" && cmd.args.len() > 1 => {
                eprintln!("disk: only the list here; read / write only in the kernel emergency shell")
            }
            Err(ERROR_NOT_FOUND) => eprintln!("{}: unsupported arguments", cmd.args[0]),
            Err(e) => eprintln!("{}: {}", cmd.args[0], strerror(e)),
        }
        close_redirects(fin, fout);
    }

    /// sync / reboot / halt / stress / desofs via sysctl (SYSCTL handle from init).
    fn sysctl(&mut self, cmd: &Command, fout: u64) {
        let name = cmd.args[0].as_str();
        if !SYSCTL_SLOT.load(core::sync::atomic::Ordering::Relaxed) {
            eprintln!("{}: not allowed - this shell has no system control handle (only the shell started by init has it)", name);
            return;
        }
        let mut snap_name: Option<String> = None;
        let (op, arg) = match name {
            "sync" => (deso::SYSCTL_SYNC, 0),
            "reboot" => (deso::SYSCTL_REBOOT, 0),
            "halt" => (deso::SYSCTL_HALT, 0),
            "desofs" => match desofs_action(&cmd.args[1..]) {
                Some((op, arg, n)) => {
                    snap_name = n;
                    (op, arg)
                }
                None if cmd.args.get(1).map(|s| s.as_str()) == Some("snapshot") => {
                    eprintln!("usage: desofs snapshot create <disk> <name> | list <disk> | mount <disk> <name> | delete <disk> <name> [yes] | restore <disk> <name> [yes]");
                    return;
                }
                None => {
                    eprintln!("usage: desofs info <disk> | format <disk> [yes] | mount <disk> | unmount | check <disk> | repair <disk> [yes] | snapshot ... | ramdisk <MiB>   (disk numbers: 'disk')");
                    return;
                }
            },
            _ => match cmd.args.get(1).map(|a| a.parse::<u64>()) {
                None => (deso::SYSCTL_STRESS, 0),
                Some(Ok(s)) if (1..=600).contains(&s) => (deso::SYSCTL_STRESS, s),
                _ => {
                    eprintln!("usage: stress [seconds]  (1..600)");
                    return;
                }
            },
        };
        let r = match &snap_name {
            Some(n) => deso::sysctl_name(deso::SYSCTL, op, arg, fout, n),
            None => deso::sysctl(deso::SYSCTL, op, arg, fout),
        };
        if r == deso::ERROR_INVALID_ARGUMENT && snap_name.is_some() {
            eprintln!("desofs: a snapshot name has 1-24 bytes, no '/', spaces or control characters, and is not '.' or '..'");
        } else if r < 0 {
            eprintln!("{}: {}", name, strerror(r));
        }
        // An unmount may have moved this shell out of the disk (to "/").
        self.refresh_cwd();
    }

    /// `kill <pid | service>...` – a program: the kernel allows only the shell's
    /// own descendants; a service (a name): through init, which restarts it.
    fn kill(&mut self, cmd: &Command) {
        if cmd.args.len() < 2 {
            eprintln!("usage: kill <pid | service>...   (pids: 'ps', services: 'services')");
            return;
        }
        for a in cmd.args.iter().skip(1) {
            if let Ok(pid) = a.parse::<u64>() {
                let r = deso::kill(pid);
                if r < 0 {
                    let why = if r == deso::ERROR_ACCESS_DENIED { " (not started from this shell - a service? use its name)" } else { "" };
                    eprintln!("kill: {}: {}{}", pid, strerror(r), why);
                }
            } else if SVC_SLOT.load(core::sync::atomic::Ordering::Relaxed) {
                let mut buf = [0u8; 128];
                match deso::svc_kill(a, &mut buf) {
                    Ok(t) if t.starts_with("killed") => {}
                    Ok(t) => eprintln!("kill: {}: {}", a, t),
                    Err(e) => eprintln!("kill: {}: {}", a, strerror(e)),
                }
            } else {
                eprintln!("kill: {}: not a number (services need the shell started by init)", a);
            }
        }
    }

    fn builtin(&mut self, cmd: &Command) {
        let name = cmd.args[0].as_str();
        let (fin, fout) = match open_redirects(cmd) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("sh: {}", e);
                return;
            }
        };
        let mut o = deso::Out::new(fout);
        use core::fmt::Write;
        match name {
            "cd" => {
                let target = cmd.args.get(1).map(|s| s.as_str()).unwrap_or("/");
                let r = deso::chdir(target);
                if r < 0 {
                    eprintln!("cd: {}: {}", target, strerror(r));
                }
                self.refresh_cwd();
            }
            "pwd" | "echo" | "help" | "history" => {
                drop(o);
                self.print_builtin(cmd, fout);
                close_redirects(fin, fout);
                return;
            }
            "exit" => {
                let code = cmd.args.get(1).and_then(|s| s.parse::<i32>().ok()).unwrap_or(0);
                self.exit = Some(code);
            }
            "clear" => {
                let _ = write!(o, "\x1b[2J\x1b[H");
            }
            n if SYSCTL_BUILTINS.contains(&n) => {
                drop(o);
                self.sysctl(cmd, fout);
                close_redirects(fin, fout);
                return;
            }
            "kill" => {
                drop(o);
                self.kill(cmd);
                close_redirects(fin, fout);
                return;
            }
            "wait" => {
                drop(o);
                loop {
                    match wait(WAIT_ANY, 0) {
                        Ok((pid, status)) => self.report_done(pid, status),
                        Err(ERROR_NO_CHILD) => break,
                        Err(e) => {
                            eprintln!("wait: {}", strerror(e));
                            break;
                        }
                    }
                }
                close_redirects(fin, fout);
                return;
            }
            _ => {}
        }
        drop(o);
        close_redirects(fin, fout);
    }

    fn read_and_run(&mut self) {
        self.editor.set_prompt(&self.cwd);
        out(&self.editor.render());
        loop {
            let snapshot = self.editor.render();
            let key = match readkey(&snapshot) {
                Ok(k) => k,
                // The kernel heap is nearly full (the call is refused at its gate): wait a
                // moment and ask again – the shell must not end because of it.
                Err(e) if e == ERROR_OUT_OF_MEMORY => {
                    sleep_ms(10);
                    continue;
                }
                Err(_) => Key::Eof,
            };
            match self.editor.handle(key) {
                Edit::Nothing => {}
                Edit::Echo(c) => {
                    let mut b = [0u8; 4];
                    out(c.encode_utf8(&mut b));
                }
                Edit::Redraw => out(&self.editor.render()),
                Edit::Cancel => {
                    out("^C\n");
                    return;
                }
                Edit::Eof => {
                    out("\n");
                    self.exit = Some(0);
                    return;
                }
                Edit::ClearScreen => {
                    out("\x1b[2J\x1b[H");
                    out(&self.editor.render());
                }
                Edit::Candidates(list) => {
                    out("\n");
                    out(&list.join("  "));
                    out("\n");
                    out(&self.editor.render());
                }
                Edit::Submit(line) => {
                    out(&self.editor.render_submitted(&line));
                    out("\n");
                    self.run_line(&line);
                    return;
                }
            }
        }
    }
}

fn main(args: deso::Args) -> i32 {
    // Slot 3 is checked at startup – later a redirection file could take it.
    if deso::handle_info(deso::SVC).map(|(k, _)| k) == Ok(deso::KIND_CHANNEL) {
        SVC_SLOT.store(true, core::sync::atomic::Ordering::Relaxed);
    }
    if deso::handle_info(deso::PROG_SVC).map(|(k, _)| k) == Ok(deso::KIND_CHANNEL) {
        PROG_SLOT.store(true, core::sync::atomic::Ordering::Relaxed);
    }
    if deso::handle_info(deso::SYSCTL).map(|(k, _)| k) == Ok(deso::KIND_SYSCTL) {
        SYSCTL_SLOT.store(true, core::sync::atomic::Ordering::Relaxed);
    }
    let mut sh = Shell { editor: LineEditor::new(), cwd: String::from("/"), background: Vec::new(), exit: None };
    sh.refresh_cwd();
    // sh -c "command": one line and exit (scripts, tests).
    if args.get(1) == Some("-c") {
        let line: Vec<&str> = args.iter().skip(2).collect();
        sh.run_line(&line.join(" "));
        return sh.exit.unwrap_or(0);
    }
    println!("\x1b[1;36mDeSo OS\x1b[0m user-space shell (pid {}) - type 'help'", deso::getpid());
    while sh.exit.is_none() {
        sh.reap_background();
        sh.read_and_run();
    }
    sh.exit.unwrap_or(0)
}
