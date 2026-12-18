// Sound self-tests – the HD Audio controller and the /bin/audiod user-space service (only in
// builds with --cfg selftest).  QEMU: `-device intel-hda` with `-device hda-output` and a
// wav audio backend – test.sh (tests/audio-wav.py checks the tone in the recording); also the
// audio phase alone: tests/audio-mutants.sh, and test.sh once more with `intel-hda,msi=off` – a
// controller without MSI, so audiod polls.  The test runs the real init (`init test /bin/audiotest`);
// the kernel then checks that the controller and everything audiod held came back.

use alloc::string::String;

use crate::userspace::*;
use crate::sched::{self, TaskId};
use crate::serial_println;
use crate::drivers::pci;

macro_rules! check {
    ($cond:expr, $($msg:tt)*) => {
        if !$cond {
            serial_println!("[AUDIO TEST] FAIL: {}", format_args!($($msg)*));
            return;
        }
    };
}

fn wait_exit(id: TaskId, ms: u64) -> Option<(ExitKind, String)> {
    let end = crate::time::ticks() + ms;
    while sched::task_info(id).is_some() {
        if crate::time::ticks() > end {
            let _ = sched::request_exit(id);
            return None;
        }
        crate::time::sleep_ms(5);
    }
    let kind = exit_info(id)?.kind;
    Some((kind, String::from_utf8_lossy(&captured_output(id).unwrap_or_default()).into_owned()))
}

fn run_init(program: &str, ms: u64) -> Option<(ExitKind, String)> {
    let opts = SpawnOptions { stdin: Some(alloc::vec::Vec::new()), capture: true, hw_root: true, sysctl: true, input: true, blk: true, ..SpawnOptions::default() };
    let id = exec("/bin/init", &["init", "test", program], "/", &opts).ok()?;
    wait_exit(id, ms)
}

pub fn self_test() {
    serial_println!("[AUDIO TEST] Starting sound tests (HD Audio driver in the audiod service)...");
    crate::selftest::begin();
    let hda = pci::devices().iter().position(|d| d.class == 0x04 && d.subclass == 0x03);
    check!(hda.is_some(), "no HD Audio controller (QEMU needs -device intel-hda -device hda-output)");
    let hda = hda.unwrap();
    let dev = &pci::devices()[hda];
    check!(pci::owner(hda) == pci::OWNER_FREE, "HD Audio controller {} must not be owned by a kernel driver", dev.address);
    // The full run has MSI (intel-hda,msi=on); the audio phase may run without it (msi=off) –
    // then audiod must poll, with no interrupts at all.
    let msi = dev.find_capability(pci::CAP_MSI).is_some();
    check!(msi || crate::selftest::audio(), "HD Audio controller {} has no MSI (QEMU: intel-hda,msi=on)", dev.address);
    let (mode, hello_end, check_end) = if msi { ("MSI", ", MSI", "(MSI) - OK") } else { ("polling", ", no MSI - polling", " 0 interrupts (polling) - OK") };

    // 1. init finds the controller by class and starts audio0; audiod resets it, starts the
    // command rings, finds the codec's analog output, checks its own BDL check and its jack
    // logic (which outputs play with headphones plugged in, announcements in the RIRB, a jack that
    // does not answer), runs one
    // stream with MSI; then audiotest drives "audio 1.0": refusals, volume, `tone`, `play`, a
    // program that goes while it plays, `kill audio0` while it plays (the new audiod reports and
    // resets the stream the old one left running), 16 bad messages.
    // The audio start (tests/audio-mutants.sh) runs this test first thing after boot: the same
    // init run once beforehand (all services, the boot stick, files in /tmp, programs from the
    // shell, audiod killed and restarted – kernel structures used for the first time) so that the
    // leak check below compares two settled states, as in the full run.  Its result is only shown.
    if crate::selftest::audio() {
        // Only shown (a failure here explains what the counted run then sees).
        let warm = run_init("/bin/audiotest", 120_000);
        let wline = warm.as_ref().and_then(|(_, o)| o.lines().find(|l| l.starts_with("audiotest:")).map(String::from));
        serial_println!("[AUDIO TEST] warm-up run: {:?} {}", warm.as_ref().map(|w| w.0), wline.as_deref().unwrap_or("(no audiotest line)"));
        let end = crate::time::ticks() + 5_000;
        while crate::block::ublk::count() != 0 && crate::time::ticks() < end {
            crate::time::sleep_ms(5);
        }
    }
    let vectors0 = crate::arch::x86_64::msi::free_count();
    let free0 = crate::selftest::settled_free_frames();
    // The heap returns pages lazily (as in the stress test) – its growth is not a leak.
    let heap0 = crate::memory::heap::mapped_bytes() as u64;
    let r = run_init("/bin/audiotest", 120_000);
    check!(r.is_some(), "init test /bin/audiotest did not finish");
    let (kind, out) = r.unwrap();
    let line = out.lines().find(|l| l.starts_with("audiotest:")).unwrap_or("").trim();
    check!(kind == ExitKind::Exit(0) && line.contains("checks OK"), "audiotest: {:?} {:?}", kind, out.trim());
    check!(line.contains(if msi { "checks OK (MSI)" } else { "checks OK (polling)" }), "audiotest saw the wrong interrupt mode (want {}): {:?}", mode, line);
    check!(out.contains("= sound controller") && out.contains("init: service audio0 started"), "init did not start audio0: {:?}", out.trim());
    let count = |p: &str, end: &str| out.lines().filter(|l| l.starts_with(p) && l.trim_end().ends_with(end)).count();
    let hello = count("audio0: HD Audio ", hello_end);
    let outputs = count("audio0: output ", ")");
    let bdl = count("audio0: BDL check: 9 bad lists refused", "accepted");
    let checks = count("audio0: stream check: ", check_end);
    let jack = count("audio0: jack check: 13 cases", "OK");
    check!(hello == 2 && outputs >= 2 && bdl == 2 && jack == 2 && checks == 2, "audiod (twice: started, then restarted after kill): {} starts with {}, {} outputs, {} BDL checks, {} jack checks, {} stream checks ({}): {:?}", hello, mode, outputs, bdl, jack, checks, check_end, out.trim());
    check!(out.lines().any(|l| l.starts_with("audio0: ") && l.contains("stream(s) left running by the previous driver - stopped, controller reset")), "the restarted audiod did not report (and reset) the stream the killed one left running: {:?}", out.trim());
    check!(!out.lines().any(|l| l.starts_with("audio0: ") && (l.contains("FIFO error") || l.contains("descriptor error"))), "a stream error: {:?}", out.trim());
    serial_println!(
        "[AUDIO TEST] 1/2 init finds the controller by class and starts audio0 (audiod): reset, CORB/RIRB, the codec's analog output, its BDL check (9 bad lists refused), its jack check (13 cases), one stream with {}; \"audio 1.0\": refusals, reserved bytes, volume, tone, play (and broken files refused), a program gone while playing, killed while playing - the new audiod resets the stream left running; {} PASS",
        mode,
        line
    );

    // 2. After init stopped the services: the controller is free, bus mastering off, the MSI
    // vector and every DMA buffer (rings, BDL, stream data) returned.
    check!(pci::owner(hda) == pci::OWNER_FREE, "HD Audio controller still claimed after audiod ended");
    check!(dev.command() & pci::CMD_BUS_MASTER == 0, "HD Audio controller bus mastering still on after audiod ended");
    check!(crate::arch::x86_64::msi::free_count() == vectors0, "MSI vectors leaked by audiod");
    // init also ran usb0 – its USB disks go away a moment after usbd exits.
    let end = crate::time::ticks() + 5_000;
    while crate::block::ublk::count() != 0 && crate::time::ticks() < end {
        crate::time::sleep_ms(5);
    }
    let free1 = crate::selftest::settled_free_frames();
    let heap = (crate::memory::heap::mapped_bytes() as u64).saturating_sub(heap0) / 4096;
    check!(free1 + heap >= free0, "frames leaked by audiod ({} -> {}, heap +{} pages)", free0, free1, heap);
    serial_println!("[AUDIO TEST] 2/2 after audiod: controller free, bus mastering off, MSI vector and DMA buffers returned (frames {} -> {}, heap +{} pages) PASS", free0, free1, heap);

    serial_println!("[AUDIO TEST] All sound tests passed!");
    crate::selftest::pass();
}
