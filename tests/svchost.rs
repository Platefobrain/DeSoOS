// SVC HOST TEST – the service manager's rules (user/lib/supervise.rs: the very file init
// includes) compiled for the build host and checked case by case, on made-up clocks:
//   1/11  restart delays by the streak (100 ms, 1, 2, 4, 8, 16, 30 s, then 30 s) and the
//         streak back to 0 after 60 s of real healthy running (59 999 ms no, 60 000 ms yes; a
//         miss in the middle starts the count again)
//   2/11  the window: a crash loop is broken at the 5th failure, a hang every 2 min is broken,
//         one failure an hour never; 4 + 11 min quiet + 1 not; edges 599 999 / 600 000 /
//         600 001 ms; healthy running does not clear the window
//   3/11  the supervision clock: a 20 s stop of init adds at most 500 ms
//   4/11  a right answer: exactly "pong N", the current N, no handle (each of the four broken
//         on its own is no answer); "ping N" numbers 1-20 digits
//   5/11  the heartbeat: 3 misses in a row make a service "not answering", an answer resets
//         them, an old number is a miss and the next question still works, a service that never
//         answers is "not answering" at exactly 3x limit (not at 3x limit - 1 ms), an answer
//         ends the start period at once, an answer read in the same turn its time runs out is an
//         answer, closing by init (stop) never adds a miss
//   6/11  states: a kill (heartbeat or `kill`) gives Restarting with the PID alive and no delay,
//         `start` answers already running; the failure is written once, when `wait` gives the
//         PID back (a double kill too); no start while a PID is alive – every state × event
//   7/11  stop: Begin, kill after 3 s, stopped (killed); a PID that does not end 5 s after the
//         kill – stop failed, state stays Stopping, start answers stopping, a later end gives
//         Stopped without a second answer; stop while waiting for a delay – stopped at once;
//         a stop or the end of `init test` writes no failure (streak and window apart)
//   8/11  the end of `init test`: the next service begins after stopped or after a stuck stop
//   9/11  roles and order: disjoint roles (each of the 3 pairs refused), the stop and start
//         lists for today's manifests, start = stop reversed except network cards before their
//         clients, the name never changes a role
//  10/11  requests while a service is stopping: connect refused, start and stop answer
//         stopping, kill finds nothing to kill, the state stays Stopping
//  11/11  is tests/svchost.sh: broken copies must each fail
//
//   SUPERVISE=<file> rustc --edition=2024 tests/svchost.rs     (tests/svchost.sh does it)

include!(env!("SUPERVISE"));

struct Part {
    k: u32,
    what: &'static str,
    bad: Vec<String>,
}

impl Part {
    fn new(k: u32, what: &'static str) -> Self {
        Part { k, what, bad: Vec::new() }
    }
    fn check(&mut self, ok: bool, why: impl Into<String>) {
        if !ok {
            self.bad.push(why.into());
        }
    }
    fn end(self, fails: &mut u32) {
        if self.bad.is_empty() {
            println!("[SVC HOST TEST] {}/11 {} PASS", self.k, self.what);
        } else {
            for b in &self.bad {
                println!("[SVC HOST TEST] {}/11 {}: {}", self.k, self.what, b);
            }
            println!("[SVC HOST TEST] {}/11 {} FAIL", self.k, self.what);
            *fails += 1;
        }
    }
}

const MIN: u64 = 60_000;

/// A heartbeat service at limit `l` answering (or not) on the supervision clock; returns the
/// clock at which it became "not answering", if it did by `until`.
fn run_beat(l: u64, answer: impl Fn(u64) -> bool, until: u64) -> Option<u64> {
    let mut b = Beat::new(l);
    b.start(0);
    let mut qid = 0;
    let mut t = 0;
    while t <= until {
        // Step 3: a reply waiting from an earlier turn.
        if let Some((g, sent)) = b.in_flight {
            if answer(sent) && t > sent {
                let txt = format!("pong {}", g);
                b.reply(txt.as_bytes(), 0, t);
            }
        }
        // Steps 4-5.
        loop {
            match b.due(t) {
                BeatDo::Dead => return Some(t),
                BeatDo::Missed => continue,
                BeatDo::Ask => {
                    qid += 1;
                    b.sent(qid, t);
                }
                BeatDo::Nothing => break,
            }
        }
        t += 1;
    }
    None
}

fn main() {
    let mut fails = 0;

    // 1/11
    let mut p = Part::new(1, "restart delays by the streak and the 60 s healthy reset");
    let want = [100, 1000, 2000, 4000, 8000, 16000, 30000, 30000, 30000];
    let mut f = Failures::new();
    for (i, &w) in want.iter().enumerate() {
        // One failure an hour: never broken, the delay only grows.
        let v = f.record(i as u64 * 3_600_000);
        p.check(v == Verdict::Restart(w), format!("failure {} gave {:?}, want {} ms", i + 1, v, w));
    }
    let mut f = Failures::new();
    f.record(0);
    f.record(1000);
    p.check(f.streak == 2, "streak after two failures");
    f.health(10_000, true);
    f.health(10_000 + 59_999, true);
    p.check(f.streak == 2, "streak reset after 59 999 ms");
    f.health(10_000 + 60_000, true);
    p.check(f.streak == 0, "streak not reset after 60 000 ms");
    let mut f = Failures::new();
    f.record(0);
    f.health(1000, true);
    f.health(40_000, false); // a miss in the middle
    f.health(41_000, true);
    f.health(1000 + 60_000, true);
    p.check(f.streak == 1, "a miss in the middle did not restart the count");
    f.health(41_000 + 60_000, true);
    p.check(f.streak == 0, "streak not reset 60 s after the miss");
    p.end(&mut fails);

    // 2/11
    let mut p = Part::new(2, "the window: broken at 5 failures in less than 10 min");
    let mut f = Failures::new();
    let mut t = 0;
    let mut v = Verdict::Restart(0);
    for i in 0..5 {
        v = f.record(t);
        if i < 4 {
            p.check(matches!(v, Verdict::Restart(_)), format!("crash loop broken too early at {}", i + 1));
            if let Verdict::Restart(d) = v {
                t += d;
            }
        }
    }
    p.check(v == Verdict::Broken, "crash loop not broken at the 5th failure");
    // A hang every 2 min: the streak resets each time (delay back to 100 ms), the window does not.
    let mut f = Failures::new();
    let mut last = Verdict::Restart(0);
    for i in 0..5u64 {
        let at = i * 2 * MIN;
        last = f.record(at);
        if i < 4 {
            p.check(last == Verdict::Restart(100), format!("hang every 2 min: failure {} gave {:?}", i + 1, last));
        }
        f.health(at + 1, true);
        f.health(at + 1 + 61_000, true);
    }
    p.check(last == Verdict::Broken, "hang every 2 min not broken at the 5th (8 min)");
    // 4 failures, 11 min quiet, 1 more: not broken.
    let mut f = Failures::new();
    for i in 0..4 {
        f.record(i * 1000);
    }
    p.check(f.record(3000 + 11 * MIN) != Verdict::Broken, "4 + 11 min + 1 was broken");
    for (gap, want_broken) in [(599_999u64, true), (600_000, false), (600_001, false)] {
        let mut f = Failures::new();
        for i in 0..4 {
            f.record(i);
        }
        let v = f.record(gap);
        p.check((v == Verdict::Broken) == want_broken, format!("t5 - t1 = {} ms gave {:?}", gap, v));
    }
    p.end(&mut fails);

    // 3/11
    let mut p = Part::new(3, "the supervision clock adds at most 500 ms per turn");
    let mut c = Clock::new(1000);
    c.advance(1100);
    p.check(c.now == 100, "100 ms turn");
    c.advance(21_100);
    p.check(c.now == 600, format!("20 s stop added {} ms", c.now - 100));
    c.advance(21_000); // a clock that went back adds nothing
    p.check(c.now == 600, "a step back added time");
    p.end(&mut fails);

    // 4/11
    let mut p = Part::new(4, "a right answer: exactly pong N, current N, no handle");
    p.check(pong_ok(b"pong 15", 15, 0), "pong 15 refused");
    p.check(!pong_ok(b"pong 15 ", 15, 0), "trailing space accepted");
    p.check(!pong_ok(b"pong 15\n", 15, 0), "newline accepted");
    p.check(!pong_ok(b"pong", 15, 0), "no number accepted");
    p.check(!pong_ok(b"PONG 15", 15, 0), "PONG accepted");
    p.check(!pong_ok(b"pong 14", 15, 0), "old number accepted");
    p.check(!pong_ok(b"pong 15", 15, 1), "an answer with a handle accepted");
    p.check(parse_gen(b"0") == Some(0) && parse_gen(b"18446744073709551615") == Some(u64::MAX), "number edges");
    p.check(parse_gen(b"") == None && parse_gen(b"x") == None && parse_gen(b"123456789012345678901") == None && parse_gen(b"18446744073709551616") == None, "bad numbers accepted");
    p.end(&mut fails);

    // 5/11
    let mut p = Part::new(5, "the heartbeat: misses, numbers, start period, turn order");
    let l = 6000;
    // Never answers: exactly 3x limit.
    let dead = run_beat(l, |_| false, 10 * l);
    p.check(dead == Some(3 * l), format!("never answering: dead at {:?}, want {}", dead, 3 * l));
    // Always answers: never dead.
    p.check(run_beat(l, |_| true, 20 * l).is_none(), "an answering service was declared dead");
    // Answers until 30 s, then hangs: dead 3 questions later (one period each).
    let hang = 5 * l;
    let d = run_beat(l, |sent| sent < hang, 20 * l).unwrap_or(0);
    p.check(d > hang && d <= hang + 4 * (l / 3), format!("hang at {} declared at {}", hang, d));
    // An old number is a miss; the next question still works.
    let mut b = Beat::new(l);
    b.start(0);
    b.answered = true;
    b.sent(10, 2000);
    p.check(b.due(4000) == BeatDo::Missed, "question 10 not missed at its time");
    p.check(b.due(4000) == BeatDo::Ask, "no new question after the miss");
    b.sent(11, 4000);
    p.check(b.reply(b"pong 10", 0, 4500) == BeatDo::Missed && b.misses == 2, "the late pong 10 counted for question 11");
    b.sent(12, 5000);
    p.check(b.reply(b"pong 12", 0, 5100) == BeatDo::Nothing && b.misses == 0, "pong 12 not taken after a late answer");
    // The order of a turn: an answer waiting when the time runs out counts.
    let mut b = Beat::new(l);
    b.start(0);
    b.answered = true;
    b.sent(20, 2000);
    let r = b.reply(b"pong 20", 0, 4000); // step 3 at exactly sent + period
    p.check(r == BeatDo::Nothing && b.misses == 0 && b.due(4000) != BeatDo::Missed, "an answer in the turn its time ran out was a miss");
    // An answer after step 4 closed the question: nothing to answer any more (a miss stays).
    let mut b = Beat::new(l);
    b.start(0);
    b.answered = true;
    b.sent(21, 2000);
    p.check(b.due(4000) == BeatDo::Missed, "no miss at the time");
    p.check(b.reply(b"pong 21", 0, 4100) == BeatDo::Nothing && b.misses == 1, "an answer after the miss undid it");
    // An answer ends the start period at once: a miss right after counts.
    let mut b = Beat::new(l);
    b.start(0);
    b.sent(1, 2000);
    b.reply(b"pong 1", 0, 2001);
    b.sent(2, 4000);
    p.check(b.due(6000) == BeatDo::Missed && b.misses == 1, "the first answer did not end the start period");
    // In the start period misses do not count.
    let mut b = Beat::new(l);
    b.start(0);
    b.sent(1, 2000);
    p.check(b.due(4000) == BeatDo::Missed && b.misses == 0, "a miss in the start period counted");
    // Closing by init (stop) with a question in flight and its time in the same turn: no miss.
    let mut b = Beat::new(l);
    b.start(0);
    b.answered = true;
    b.sent(30, 2000);
    b.off();
    p.check(b.due(4000) != BeatDo::Missed && b.misses == 0 && b.in_flight.is_none(), "stop added a miss");
    p.check(b.closed() == BeatDo::Nothing, "closed after off counted");
    // The service closing the channel without an answer is a miss.
    let mut b = Beat::new(l);
    b.start(0);
    b.answered = true;
    b.sent(31, 2000);
    p.check(b.closed() == BeatDo::Missed && b.misses == 1, "closed without an answer was not a miss");
    // Fresh (init confirms an A/B start): only with a right answer at most two periods old and no
    // miss since; one answer long ago is not enough, a new instance starts without one.
    let mut b = Beat::new(l);
    b.start(0);
    p.check(!b.fresh(0) && !b.fresh(2000), "fresh without any answer");
    b.sent(1, 2000);
    p.check(b.due(4000) == BeatDo::Missed && b.misses == 0 && !b.fresh(4000), "fresh after an uncounted miss of the start period");
    b.sent(2, 4000);
    b.reply(b"pong 2", 0, 4100);
    p.check(b.fresh(4100) && b.fresh(4100 + 2 * (l / 3)), "not fresh right after a right answer");
    p.check(!b.fresh(4101 + 2 * (l / 3)), "fresh with an answer older than two periods");
    b.sent(3, 6000);
    p.check(b.due(8000) == BeatDo::Missed && !b.fresh(8000), "fresh with a missed question");
    b.sent(4, 8000);
    b.reply(b"pong 4", 0, 8100);
    b.start(8200);
    p.check(!b.fresh(8200), "a new instance is fresh by the old one's answer");
    // heartbeat off: never asks.
    let mut b = Beat::new(0);
    b.start(0);
    p.check(b.fresh(1_000_000), "heartbeat off not fresh");
    p.check(b.due(1_000_000) == BeatDo::Nothing, "heartbeat off asked");
    p.end(&mut fails);

    // 6/11
    let mut p = Part::new(6, "states: kill, one failure per end, never two instances");
    let mut s = Life::new();
    p.check(s.may_spawn(), "a new service may not start");
    s.spawned();
    p.check(s.kill(Why::NotAnswering), "kill refused");
    p.check(s.st == St::Restarting && s.pid_alive && s.next_start.is_none(), "after kill: not Restarting (a)");
    p.check(s.fails.streak == 0 && s.fails.in_window(0) == 0, "kill wrote a failure");
    p.check(s.start() == StartAns::AlreadyRunning, "start during Restarting (a)");
    p.check(!s.may_spawn(), "a start allowed with the old PID alive");
    p.check(!s.kill(Why::Killed), "a second kill was accepted");
    let r = s.ended(1000, false);
    p.check(r == LifeDo::Restart(100) && s.fails.streak == 1 && s.fails.in_window(1000) == 1, format!("ended: {:?}, streak {}", r, s.fails.streak));
    p.check(s.may_spawn(), "no start after the PID came back");
    // Every state × event: a start is possible only with no PID alive.
    let states = [St::Running, St::Restarting, St::Stopping, St::Stopped, St::Broken, St::NoDevice, St::NoDriver];
    for &st in &states {
        for alive in [false, true] {
            for ev in 0..5 {
                let mut s = Life::new();
                s.st = st;
                s.pid_alive = alive;
                s.next_start = if st == St::Restarting && !alive { Some(0) } else { None };
                match ev {
                    0 => {
                        s.start();
                    }
                    1 => {
                        s.stop(0);
                    }
                    2 => {
                        s.kill(Why::Killed);
                    }
                    3 => {
                        s.tick(1_000_000);
                    }
                    _ => {
                        if alive {
                            s.ended(0, false);
                        }
                    }
                }
                if s.pid_alive && s.may_spawn() {
                    p.check(false, format!("{:?} alive={} event {}: start allowed with a PID alive", st, alive, ev));
                }
            }
        }
    }
    p.end(&mut fails);

    // 7/11
    let mut p = Part::new(7, "stop: grace, kill, a PID that does not end, no failure written");
    let mut s = Life::new();
    s.spawned();
    p.check(s.stop(0) == StopAns::Begin && s.st == St::Stopping, "stop did not begin");
    p.check(s.tick(2999) == LifeDo::Nothing, "killed before 3 s");
    p.check(s.tick(3000) == LifeDo::Kill, "not killed at 3 s");
    p.check(s.tick(3001) == LifeDo::Nothing, "killed twice");
    let r = s.ended(3100, false);
    p.check(r == LifeDo::Stopped { killed: true } && s.st == St::Stopped, format!("end after kill: {:?}", r));
    p.check(s.fails.streak == 0 && s.fails.in_window(3100) == 0, "a stop wrote a failure");
    // Ends by itself within the grace.
    let mut s = Life::new();
    s.spawned();
    s.stop(0);
    p.check(s.ended(500, false) == LifeDo::Stopped { killed: false }, "a service that ended by itself reported killed");
    // A PID that does not end 5 s after the kill.
    let mut s = Life::new();
    s.spawned();
    s.stop(0);
    s.tick(3000);
    p.check(s.tick(7999) == LifeDo::Nothing, "stop failed before 5 s");
    p.check(s.tick(8000) == LifeDo::StopFailed && s.st == St::Stopping, "no stop failed at 5 s, or the state changed");
    p.check(s.tick(9000) == LifeDo::Nothing, "stop failed reported twice");
    p.check(s.start() == StartAns::Stopping && !s.may_spawn(), "start allowed while the old PID lives");
    p.check(s.ended(20_000, false) == LifeDo::Nothing && s.st == St::Stopped, "a late end gave a second answer");
    p.check(s.fails.in_window(20_000) == 0, "a stuck stop wrote a failure");
    // Stop while waiting for a delay.
    let mut s = Life::new();
    s.spawned();
    s.kill(Why::Killed);
    s.ended(0, false);
    p.check(s.stop(10) == StopAns::StoppedNow && s.st == St::Stopped && !s.may_spawn(), "stop during a delay");
    p.check(s.start() == StartAns::Start && s.fails.streak == 0, "start of a stopped service did not clear the counters");
    p.check(s.stop(0) == StopAns::StoppedNow, "stop right after start (no PID yet)");
    p.end(&mut fails);

    // 8/11
    let mut p = Part::new(8, "the end of init test goes on after stopped or a stuck stop");
    let mut s = Life::new();
    s.spawned();
    p.check(!s.done_for_end(), "a running service counted as done");
    s.stop(0);
    p.check(!s.done_for_end(), "a stopping service counted as done at once");
    s.tick(3000);
    s.tick(8000);
    p.check(s.done_for_end(), "a stuck stop blocks the end");
    let mut s = Life::new();
    s.spawned();
    s.stop(0);
    s.ended(100, false);
    p.check(s.done_for_end(), "a stopped service not done");
    let mut s = Life::new();
    s.st = St::Broken;
    p.check(s.done_for_end(), "a broken service not done");
    p.end(&mut fails);

    // 9/11
    let mut p = Part::new(9, "roles are disjoint; stop and start order");
    p.check(role_of(true, false, false) == Ok(Role::NetClient) && role_of(false, true, false) == Ok(Role::Net) && role_of(false, false, true) == Ok(Role::Disk) && role_of(false, false, false) == Ok(Role::Other), "single roles");
    p.check(role_of(true, true, false).is_err() && role_of(true, false, true).is_err() && role_of(false, true, true).is_err() && role_of(true, true, true).is_err(), "two roles accepted");
    // Today's table (manifest files in name order, instances 0, 1, …).
    let names = ["audio0", "audio1", "echo", "edu", "gui", "net0", "net1", "time", "usb0", "usb1"];
    use Role::*;
    let roles = [Other, Other, Other, Other, Other, Net, Net, NetClient, Disk, Disk];
    let mut o = [0usize; 16];
    let n = stop_order(&roles, &mut o);
    let got: Vec<&str> = o[..n].iter().map(|&i| names[i]).collect();
    let want = ["time", "net1", "net0", "gui", "edu", "echo", "audio1", "audio0", "usb1", "usb0"];
    p.check(got == want, format!("stop order {:?}", got));
    let n = start_order(&roles, &mut o);
    let got: Vec<&str> = o[..n].iter().map(|&i| names[i]).collect();
    let want = ["usb0", "usb1", "audio0", "audio1", "echo", "edu", "gui", "net0", "net1", "time"];
    p.check(got == want, format!("start order {:?}", got));
    // A network card in the middle of the table: still before its clients, after the others.
    let names2 = ["aaa", "lan", "zed", "clock"];
    let roles2 = [Other, Net, Other, NetClient];
    let n = start_order(&roles2, &mut o);
    let got: Vec<&str> = o[..n].iter().map(|&i| names2[i]).collect();
    p.check(got == ["aaa", "zed", "lan", "clock"], format!("start order with a card in the middle {:?}", got));
    let n = stop_order(&roles2, &mut o);
    let got: Vec<&str> = o[..n].iter().map(|&i| names2[i]).collect();
    p.check(got == ["clock", "zed", "lan", "aaa"], format!("stop order with a card in the middle {:?}", got));
    // Without a network card the start is exactly the stop reversed.
    let roles3 = [Other, Disk, Other, NetClient, Other];
    let mut a = [0usize; 8];
    let mut b = [0usize; 8];
    let na = stop_order(&roles3, &mut a);
    let nb = start_order(&roles3, &mut b);
    let rev: Vec<usize> = a[..na].iter().rev().copied().collect();
    p.check(na == nb && rev == b[..nb], "start is not the stop reversed without a network card");
    // The name never changes a role: a service called "net" with no card is "other".
    p.check(role_of(false, false, false) == Ok(Role::Other), "role from a name");
    p.end(&mut fails);

    // 10/11
    let mut p = Part::new(10, "requests while a service is stopping change nothing");
    let mut s = Life::new();
    s.spawned();
    s.stop(0);
    let connect_allowed = s.st == St::Running;
    p.check(!connect_allowed, "connect allowed while stopping");
    p.check(s.start() == StartAns::Stopping, "start while stopping");
    p.check(s.stop(1) == StopAns::Stopping, "stop while stopping");
    p.check(!s.kill(Why::Killed), "kill while stopping");
    p.check(s.st == St::Stopping && s.pid_alive && !s.may_spawn(), "the state changed");
    p.end(&mut fails);

    if fails > 0 {
        std::process::exit(1);
    }
}
