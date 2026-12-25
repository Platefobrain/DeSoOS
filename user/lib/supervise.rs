// supervise.rs – the service manager's rules, without a single system call: restart delays,
// "broken", the heartbeat clock and its misses, the states of a service and the order in which
// services stop and start.  init.rs includes this file (`include!`), and so does the host test
// tests/svchost.rs – the same code, so the host test checks exactly what init does.
// No `use` lines: the includer brings what it needs.
//
// Two counters, each with one meaning:
//   * the streak – only the delay before a restart: every failure adds 1; 60 s of real,
//     unbroken healthy running (`uptime_ms`) sets it back to 0;
//   * the window – only "broken": the times of the last 5 failures (`uptime_ms`); broken when
//     the 5th comes less than 600 000 ms after the oldest of the five.  Healthy running does
//     not clear it.
// A failure is written in one place only: when `wait` gives the service's PID back
// (`Life::ended`).  Killing a process only records why it is going to end.

/// Failures in the window that make a service broken.
pub const FAIL_LIMIT: usize = 5;
/// The window: the 5th failure less than this after the oldest of the five = broken.
pub const FAIL_WINDOW_MS: u64 = 600_000;
/// Real, unbroken healthy running that sets the streak back to 0.
pub const HEALTHY_RESET_MS: u64 = 60_000;
/// Delay before the restart after the 1st, 2nd, … failure of a streak (the last one repeats).
pub const DELAYS_MS: [u64; 7] = [100, 1_000, 2_000, 4_000, 8_000, 16_000, 30_000];
/// The supervision clock adds at most this much per turn of init's loop.
pub const HB_STEP_MAX_MS: u64 = 500;
/// Missed questions in a row that make a service "not answering".
pub const HB_MISSES: u32 = 3;
/// Heartbeat limit of a manifest without the key, and the allowed range (seconds).
pub const HB_DEFAULT_S: u64 = 30;
pub const HB_MIN_S: u64 = 6;
pub const HB_MAX_S: u64 = 600;
/// A stopping service gets this long to end by itself, then it is killed …
pub const STOP_GRACE_MS: u64 = 3_000;
/// … and this long after the kill before init reports it and stops waiting for it.
pub const KILL_GRACE_MS: u64 = 5_000;

/// The delay before the restart after the `streak`-th failure of a streak (streak >= 1).
pub fn next_delay(streak: u32) -> u64 {
    let i = (streak.max(1) - 1) as usize;
    DELAYS_MS[i.min(DELAYS_MS.len() - 1)]
}

/// What a failure leads to.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Verdict {
    /// Restart after this many ms.
    Restart(u64),
    /// 5 failures within the window – no more restarts.
    Broken,
}

/// The streak and the window of one service.
#[derive(Clone, Copy)]
pub struct Failures {
    /// Times (uptime ms) of the last failures, oldest first.
    times: [u64; FAIL_LIMIT],
    n: usize,
    pub streak: u32,
    /// Since when (uptime ms) the service has been running healthy without a break.
    healthy_since: Option<u64>,
}

impl Failures {
    pub const fn new() -> Failures {
        Failures { times: [0; FAIL_LIMIT], n: 0, streak: 0, healthy_since: None }
    }

    /// One failure at `now` (uptime ms): the streak grows, the time goes into the window.
    pub fn record(&mut self, now: u64) -> Verdict {
        self.streak = self.streak.saturating_add(1);
        self.healthy_since = None;
        if self.n == FAIL_LIMIT {
            self.times.copy_within(1.., 0);
            self.n -= 1;
        }
        self.times[self.n] = now;
        self.n += 1;
        if self.n == FAIL_LIMIT && now.saturating_sub(self.times[0]) < FAIL_WINDOW_MS {
            Verdict::Broken
        } else {
            Verdict::Restart(next_delay(self.streak))
        }
    }

    /// Failures in the window now (for the log).
    pub fn in_window(&self, now: u64) -> usize {
        self.times[..self.n].iter().filter(|&&t| now.saturating_sub(t) < FAIL_WINDOW_MS).count()
    }

    /// `services start` of a broken or stopped service: both counters from zero.
    pub fn clear(&mut self) {
        *self = Failures::new();
    }

    /// Called every turn of init's loop: is the service healthy now (running and, with a
    /// heartbeat, no missed question)?  60 s of that without a break (uptime) – streak 0.
    pub fn health(&mut self, now: u64, healthy: bool) {
        if !healthy {
            self.healthy_since = None;
            return;
        }
        let since = *self.healthy_since.get_or_insert(now);
        if now.saturating_sub(since) >= HEALTHY_RESET_MS {
            self.streak = 0;
        }
    }
}

/// The supervision clock: real time, but at most `HB_STEP_MAX_MS` per turn of init's loop, so
/// time when init itself got no CPU (a busy host, TCG) is not counted against the services.
#[derive(Clone, Copy)]
pub struct Clock {
    pub now: u64,
    last_real: u64,
}

impl Clock {
    pub const fn new(real: u64) -> Clock {
        Clock { now: 0, last_real: real }
    }
    pub fn advance(&mut self, real: u64) {
        let d = real.saturating_sub(self.last_real);
        self.last_real = real;
        self.now = self.now.saturating_add(d.min(HB_STEP_MAX_MS));
    }
}

/// Is `text` exactly "pong N" for the question `qid`, with no handle?  Anything else is no
/// answer (and init closes every handle that came with it).
pub fn pong_ok(text: &[u8], qid: u64, handles: u64) -> bool {
    if handles != 0 {
        return false;
    }
    let Some(num) = text.strip_prefix(b"pong ") else { return false };
    parse_gen(num) == Some(qid)
}

/// The number of "ping N" / "pong N": 1-20 decimal digits, nothing else.
pub fn parse_gen(num: &[u8]) -> Option<u64> {
    if num.is_empty() || num.len() > 20 || !num.iter().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let mut v: u64 = 0;
    for &c in num {
        v = v.checked_mul(10)?.checked_add((c - b'0') as u64)?;
    }
    Some(v)
}

/// What the heartbeat wants done this turn (after replies were taken).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum BeatDo {
    Nothing,
    /// The question in flight got no answer in time: init closes its reply channel.
    Missed,
    /// Missed, and that was the 3rd in a row: init closes the channel and kills the service.
    Dead,
    /// Time to send a new question.
    Ask,
}

/// The heartbeat of one service instance, on the supervision clock.
#[derive(Clone, Copy)]
pub struct Beat {
    /// Limit (ms of supervision time); 0 = `heartbeat off`.
    pub limit: u64,
    /// The question in flight: (its number, when it was sent).
    pub in_flight: Option<(u64, u64)>,
    pub misses: u32,
    /// The instance has answered at least once (ends the start period).
    pub answered: bool,
    /// When this instance last gave a right answer (supervision time).
    last_ok: Option<u64>,
    started: u64,
    next_ask: u64,
    /// Statistics for `init: heartbeat …`: questions, slowest answer, misses in total.
    pub pings: u64,
    pub slowest: u64,
    pub missed_total: u64,
}

impl Beat {
    pub const fn new(limit: u64) -> Beat {
        Beat { limit, in_flight: None, misses: 0, answered: false, last_ok: None, started: 0, next_ask: 0, pings: 0, slowest: 0, missed_total: 0 }
    }
    /// One question every limit/3.
    pub fn period(&self) -> u64 {
        (self.limit / 3).max(1)
    }
    /// A new instance started at `clock` (statistics are kept).
    pub fn start(&mut self, clock: u64) {
        self.in_flight = None;
        self.misses = 0;
        self.answered = false;
        self.last_ok = None;
        self.started = clock;
        self.next_ask = clock + self.period();
    }
    /// The instance is going away (killed, stopping, ended): no question in flight any more.
    /// Init clears this first and only then closes the channel – closing it never counts.
    pub fn off(&mut self) {
        self.in_flight = None;
    }
    /// A miss counts only for a question sent after the start period (2× limit) or once the
    /// instance has answered: a service that never answers is "not answering" after exactly
    /// 2× limit + 3 periods = 3× limit.
    fn counts(&self, sent: u64) -> bool {
        self.answered || sent >= self.started + 2 * self.limit
    }
    /// Is the instance known to answer now: a right answer at most two periods old and no miss
    /// since (init confirms an A/B start only then)?  Misses alone do not say it – in the start
    /// period they are not counted.  `heartbeat off`: nothing to ask, true.
    pub fn fresh(&self, clock: u64) -> bool {
        self.limit == 0 || (self.misses == 0 && self.last_ok.is_some_and(|t| clock.saturating_sub(t) <= 2 * self.period()))
    }
    /// The question was sent at `clock` with number `qid`.
    pub fn sent(&mut self, qid: u64, clock: u64) {
        self.in_flight = Some((qid, clock));
        self.pings += 1;
        self.next_ask += self.period();
        if self.next_ask <= clock {
            self.next_ask = clock + self.period();
        }
    }
    /// Sending failed (a full connection channel): a miss like no answer.
    pub fn send_failed(&mut self, clock: u64) -> BeatDo {
        self.sent(0, clock);
        self.miss()
    }
    /// What came on the reply channel of the question in flight (step 3 of the turn): a
    /// right answer resets the misses; anything else – wrong text, number, a handle, the
    /// channel closed by the service – is a miss.  Returns Nothing / Missed / Dead.
    pub fn reply(&mut self, text: &[u8], handles: u64, clock: u64) -> BeatDo {
        let Some((qid, sent)) = self.in_flight else { return BeatDo::Nothing };
        if pong_ok(text, qid, handles) {
            self.in_flight = None;
            self.misses = 0;
            self.answered = true;
            self.last_ok = Some(clock);
            self.slowest = self.slowest.max(clock.saturating_sub(sent));
            return BeatDo::Nothing;
        }
        self.miss()
    }
    /// The service closed the reply channel without answering.
    pub fn closed(&mut self) -> BeatDo {
        if self.in_flight.is_none() {
            return BeatDo::Nothing;
        }
        self.miss()
    }
    fn miss(&mut self) -> BeatDo {
        let Some((_, sent)) = self.in_flight.take() else { return BeatDo::Nothing };
        if !self.counts(sent) {
            return BeatDo::Missed;
        }
        self.misses += 1;
        self.missed_total += 1;
        if self.misses >= HB_MISSES { BeatDo::Dead } else { BeatDo::Missed }
    }
    /// Steps 4–5 of the turn, after the replies: a question past its time is a miss; then a new
    /// question when it is time.  Call again after `Missed` to get `Ask`.
    pub fn due(&mut self, clock: u64) -> BeatDo {
        if self.limit == 0 {
            return BeatDo::Nothing;
        }
        if let Some((_, sent)) = self.in_flight {
            if clock >= sent + self.period() {
                return self.miss();
            }
            return BeatDo::Nothing;
        }
        if clock >= self.next_ask { BeatDo::Ask } else { BeatDo::Nothing }
    }
}

/// The state of a service (as `services` shows it).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum St {
    Running,
    /// (a) killed by init, waiting for `wait` to give the old PID back (`pid_alive`);
    /// (b) PID back, failure written, waiting for the delay (`next_start`).
    Restarting,
    Stopping,
    Stopped,
    Broken,
    NoDevice,
    NoDriver,
}

/// Why the current instance ends (written when init kills it, read in `ended`).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Why {
    Exited,
    Killed,
    NotAnswering,
}

/// Answer to `services start`.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum StartAns {
    /// Start it now (the old PID is gone; counters cleared when it was broken / stopped).
    Start,
    AlreadyRunning,
    Stopping,
    NoDevice,
    NoDriver,
}

/// Answer to `services stop` (the final one comes from `ended` or `tick`).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum StopAns {
    /// Stopping begins: init sends "stop", closes the connection channel and waits.
    Begin,
    /// Nothing ran (waiting for a restart delay): stopped at once.
    StoppedNow,
    Stopping,
    NotRunning,
}

/// What `tick` / `ended` want init to do.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum LifeDo {
    Nothing,
    /// Kill the PID (the stop grace has passed).
    Kill,
    /// The PID did not end 5 s after the kill: tell the `stop` client it failed; the state
    /// stays Stopping (no second instance).
    StopFailed,
    /// Stopped: answer the `stop` client (if any) with how it ended.
    Stopped { killed: bool },
    /// Restart after this delay (state Restarting (b)).
    Restart(u64),
    Broken,
    NoDriver,
}

/// The life of one service: state, PID, stopping, the failure counters.
#[derive(Clone, Copy)]
pub struct Life {
    pub st: St,
    pub pid_alive: bool,
    pub why: Why,
    /// Restarting (b): start at this uptime.
    pub next_start: Option<u64>,
    pub fails: Failures,
    pub restarts: u64,
    /// Stopping: since when, and when the kill was sent.
    pub stop_since: u64,
    pub killed_at: Option<u64>,
    /// The kill grace passed without the PID coming back (reported once).
    pub stuck: bool,
}

impl Life {
    pub const fn new() -> Life {
        Life { st: St::Restarting, pid_alive: false, why: Why::Exited, next_start: Some(0), fails: Failures::new(), restarts: 0, stop_since: 0, killed_at: None, stuck: false }
    }

    /// May a new process be started now?  Only with no PID alive – for every service, with a
    /// device or without; ERROR_BUSY from the kernel is only a second fence.
    pub fn may_spawn(&self) -> bool {
        !self.pid_alive && matches!(self.st, St::Restarting) && self.next_start.is_some()
    }

    /// A process was started.
    pub fn spawned(&mut self) {
        self.st = St::Running;
        self.pid_alive = true;
        self.why = Why::Exited;
        self.next_start = None;
    }

    /// Init kills the running process (heartbeat or a `kill` request): state Restarting (a),
    /// no delay yet, the counters untouched.  False when there is nothing to kill.
    pub fn kill(&mut self, why: Why) -> bool {
        if self.st != St::Running || !self.pid_alive {
            return false;
        }
        self.st = St::Restarting;
        self.why = why;
        self.next_start = None;
        true
    }

    /// `services start`.
    pub fn start(&mut self) -> StartAns {
        match self.st {
            St::Running | St::Restarting => StartAns::AlreadyRunning,
            St::Stopping => StartAns::Stopping,
            St::NoDevice => StartAns::NoDevice,
            St::NoDriver => StartAns::NoDriver,
            St::Stopped | St::Broken => {
                if self.pid_alive {
                    return StartAns::Stopping;
                }
                self.fails.clear();
                self.st = St::Restarting;
                self.next_start = Some(0);
                StartAns::Start
            }
        }
    }

    /// `services stop` (and the end of `init test`) at `now`.
    pub fn stop(&mut self, now: u64) -> StopAns {
        match self.st {
            St::Stopping => StopAns::Stopping,
            St::Running | St::Restarting if self.pid_alive => {
                self.st = St::Stopping;
                self.stop_since = now;
                self.killed_at = None;
                self.stuck = false;
                StopAns::Begin
            }
            St::Restarting => {
                self.st = St::Stopped;
                self.next_start = None;
                StopAns::StoppedNow
            }
            _ => StopAns::NotRunning,
        }
    }

    /// Every turn of init's loop: the stop grace and the kill grace.
    pub fn tick(&mut self, now: u64) -> LifeDo {
        if self.st != St::Stopping || !self.pid_alive {
            return LifeDo::Nothing;
        }
        match self.killed_at {
            None if now.saturating_sub(self.stop_since) >= STOP_GRACE_MS => {
                self.killed_at = Some(now);
                LifeDo::Kill
            }
            Some(k) if !self.stuck && now.saturating_sub(k) >= KILL_GRACE_MS => {
                self.stuck = true;
                LifeDo::StopFailed
            }
            _ => LifeDo::Nothing,
        }
    }

    /// For the end of `init test`: is this service done (the next one may begin)?
    pub fn done_for_end(&self) -> bool {
        match self.st {
            St::Stopping => self.stuck,
            St::Running | St::Restarting => !self.pid_alive && self.next_start.is_none(),
            _ => true,
        }
    }

    /// `wait` gave the PID back with `status` at `now` – the one place a failure is written.
    /// `no_driver`: the exit code of a service without a driver for its device.
    pub fn ended(&mut self, now: u64, no_driver: bool) -> LifeDo {
        self.pid_alive = false;
        match self.st {
            St::Stopping => {
                self.st = St::Stopped;
                // The client already got its answer when the kill grace passed.
                if self.stuck { LifeDo::Nothing } else { LifeDo::Stopped { killed: self.killed_at.is_some() } }
            }
            St::Running | St::Restarting => {
                if no_driver && self.why == Why::Exited {
                    self.st = St::NoDriver;
                    return LifeDo::NoDriver;
                }
                match self.fails.record(now) {
                    Verdict::Broken => {
                        self.st = St::Broken;
                        self.next_start = None;
                        LifeDo::Broken
                    }
                    Verdict::Restart(d) => {
                        self.st = St::Restarting;
                        self.next_start = Some(now + d);
                        self.restarts += 1;
                        LifeDo::Restart(d)
                    }
                }
            }
            // Ended in any other state: nothing more to do.
            _ => LifeDo::Nothing,
        }
    }
}

/// The role of a service, from its manifest (never from its name).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Role {
    /// `grant net`: a client of the network.
    NetClient,
    /// `device class 020000`: a network card.
    Net,
    Other,
    /// `grant blk`: USB disks.
    Disk,
}

/// The role from the three conditions; Err when more than one holds (roles are disjoint –
/// such a manifest is refused).
pub fn role_of(grant_net: bool, net_class: bool, grant_blk: bool) -> Result<Role, ()> {
    match (grant_net, net_class, grant_blk) {
        (false, false, false) => Ok(Role::Other),
        (true, false, false) => Ok(Role::NetClient),
        (false, true, false) => Ok(Role::Net),
        (false, false, true) => Ok(Role::Disk),
        _ => Err(()),
    }
}

/// Stop order: network clients, then network cards and the other services together, then
/// disk services last (the sync comes before the first of them); within a group, the table
/// order from the end.  Writes indexes into `out`, returns how many.
pub fn stop_order(roles: &[Role], out: &mut [usize]) -> usize {
    let mut n = 0;
    let groups: [&[Role]; 3] = [&[Role::NetClient], &[Role::Net, Role::Other], &[Role::Disk]];
    for g in groups {
        for i in (0..roles.len()).rev() {
            if g.contains(&roles[i]) && n < out.len() {
                out[n] = i;
                n += 1;
            }
        }
    }
    n
}

/// Start order: the stop order reversed, except for the network dependency – network cards
/// start before the network clients (within the second group the network cards move, in
/// their own order, to its end).
pub fn start_order(roles: &[Role], out: &mut [usize]) -> usize {
    let mut stop = [0usize; 64];
    let n = stop_order(roles, &mut stop[..roles.len().min(64)]);
    let mut k = 0;
    // Reversed: disks, then the second group in table order, then network clients.
    let rev = |j: usize| stop[n - 1 - j];
    for pass in 0..4 {
        for j in 0..n {
            let i = rev(j);
            let take = match pass {
                0 => roles[i] == Role::Disk,
                1 => roles[i] == Role::Other,
                2 => roles[i] == Role::Net,
                _ => roles[i] == Role::NetClient,
            };
            if take && k < out.len() {
                out[k] = i;
                k += 1;
            }
        }
    }
    k
}
