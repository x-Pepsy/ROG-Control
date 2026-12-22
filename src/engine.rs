//! Motore del demone: l'unico thread che possiede `Hardware`.
//!
//! Richieste dei client, eventi (alimentazione, risveglio, profilo cambiato)
//! e ritentativi passano tutti da qui, uno alla volta. Così nessuno può
//! leggere una config vecchia o interrompere una sequenza di scritture.

use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender};
use std::time::{Duration, Instant};

use crate::error::HwResult;
use crate::hardware::{Clock, Domain, Hardware};
use crate::protocol::*;

const TICK: Duration = Duration::from_secs(2);
/// Attese tra un tentativo e l'altro quando un dispositivo non è pronto.
const RETRY_DELAYS: [Duration; 4] = [
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(40),
];

pub struct Job {
    pub request: Request,
    pub reply: SyncSender<Response>,
}

#[derive(Default)]
struct Retries {
    pending: Vec<(Domain, String)>,
    attempt: usize,
    due: Option<Instant>,
}

impl Retries {
    fn restart(&mut self, failed: Vec<(Domain, String)>, now: Instant) {
        self.pending = failed;
        self.attempt = 0;
        self.schedule(now);
    }

    fn schedule(&mut self, now: Instant) {
        self.due = match RETRY_DELAYS.get(self.attempt) {
            _ if self.pending.is_empty() => None,
            Some(delay) => Some(now + *delay),
            None => {
                for (_, message) in self.pending.drain(..) {
                    eprintln!("impostazione non ripristinata: {message}");
                }
                None
            }
        };
    }

    fn take_due(&mut self, now: Instant) -> Option<Vec<Domain>> {
        self.due.filter(|due| now >= *due)?;
        self.due = None;
        Some(self.pending.iter().map(|(domain, _)| *domain).collect())
    }

    fn finish(&mut self, failed: Vec<(Domain, String)>, now: Instant) {
        self.pending = failed;
        self.attempt += 1;
        self.schedule(now);
    }
}

pub struct Engine {
    hw: Hardware,
    retries: Retries,
}

impl Engine {
    pub fn new(hw: Hardware) -> Self {
        Self {
            hw,
            retries: Retries::default(),
        }
    }

    /// Ripristina le impostazioni salvate e serve le richieste finché esiste
    /// almeno un mittente.
    pub fn run(mut self, jobs: Receiver<Job>) {
        let failed = self.hw.restore(&Domain::ALL);
        self.retries.restart(failed, Instant::now());
        let mut next_tick = Instant::now() + TICK;
        loop {
            let wait = next_tick.saturating_duration_since(Instant::now());
            match jobs.recv_timeout(wait) {
                Ok(job) => {
                    let response = self.handle(job.request);
                    // Il client può aver chiuso la connessione: non importa.
                    let _ = job.reply.try_send(response);
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            if Instant::now() >= next_tick {
                self.tick(Clock::read());
                next_tick = Instant::now() + TICK;
            }
        }
    }

    fn tick(&mut self, clock: Clock) {
        let domains = self.hw.tick(clock);
        if !domains.is_empty() {
            // I gruppi già in attesa ricominciano insieme ai nuovi.
            let mut all: Vec<Domain> = self.retries.pending.iter().map(|(d, _)| *d).collect();
            all.extend(domains);
            let all: Vec<Domain> = Domain::ALL
                .into_iter()
                .filter(|d| all.contains(d))
                .collect();
            let failed = self.hw.restore(&all);
            self.retries.restart(failed, clock.now);
        } else if let Some(due) = self.retries.take_due(clock.now) {
            let failed = self.hw.restore(&due);
            self.retries.finish(failed, clock.now);
        }
    }

    fn handle(&mut self, request: Request) -> Response {
        match execute(&mut self.hw, request.command) {
            Ok(()) => Response::ok(request.id, self.hw.state()),
            Err(e) => Response::err(request.id, e.to_string()),
        }
    }
}

fn execute(hw: &mut Hardware, command: Command) -> HwResult<()> {
    match command {
        Command::State => Ok(()),
        Command::SetKbdBrightness { value } => hw.set_kbd_brightness(value),
        Command::SetAura { effect } => hw.set_aura(effect),
        Command::SetDisplayBrightness { percent } => hw.set_display_brightness(percent),
        Command::SetFanCurve {
            fan,
            points,
            enabled,
        } => hw.set_fan_curve(fan, points, enabled),
        Command::SetOperatingMode { mode } => hw.set_operating_mode(&mode),
        Command::SetGpuMode { mode } => hw.set_gpu_mode(&mode),
        Command::SetPpt { limits } => hw.set_ppt(limits),
        Command::SetNvLimits { limits } => hw.set_nv_limits(limits),
        Command::SetGpuOffsets { offsets } => hw.set_gpu_offsets(offsets),
        Command::SetGpuPowerLimit { watts } => hw.set_gpu_power_limit(watts),
        Command::SaveManualProfile { source, profile } => hw.save_manual_profile(&source, profile),
        Command::SetManualEnabled { enabled } => hw.set_manual_enabled(enabled),
        Command::SetChargeLimit { value } => hw.set_charge_limit(value),
        Command::SetPanelOverdrive { value } => hw.set_panel_overdrive(value),
        Command::SetBootSound { value } => hw.set_boot_sound(value),
        Command::SetCpuBoost { value } => hw.set_cpu_boost(value),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retries_follow_the_schedule_then_give_up() {
        let start = Instant::now();
        let failed = || vec![(Domain::Aura, "assente".to_string())];
        let mut r = Retries::default();
        r.restart(failed(), start);
        let mut now = start;
        for delay in RETRY_DELAYS {
            assert!(r.take_due(now + delay - Duration::from_millis(1)).is_none());
            now += delay;
            assert_eq!(r.take_due(now), Some(vec![Domain::Aura]));
            r.finish(failed(), now);
        }
        assert!(r.due.is_none() && r.pending.is_empty());
    }

    #[test]
    fn success_stops_the_retries() {
        let now = Instant::now();
        let mut r = Retries::default();
        r.restart(vec![(Domain::Power, String::new())], now);
        assert!(r.take_due(now + RETRY_DELAYS[0]).is_some());
        r.finish(Vec::new(), now);
        assert!(r.due.is_none());
    }
}
