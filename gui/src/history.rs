//! Andamento recente dei sensori, per i grafici.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use rog_control::protocol::State;

/// Periodo mostrato nei grafici.
pub const WINDOW: Duration = Duration::from_secs(180);
/// Oltre questa pausa tra due letture la linea si interrompe.
const GAP: f32 = 12.0;

struct Sample {
    at: Instant,
    cpu_temp: Option<f32>,
    gpu_temp: Option<f32>,
    cpu_use: Option<f32>,
    gpu_use: Option<f32>,
    gpu_power: Option<f32>,
    battery_power: Option<f32>,
    fans: Vec<(u8, f32)>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Metric {
    CpuTemp,
    GpuTemp,
    CpuUse,
    GpuUse,
    GpuPower,
    BatteryPower,
    Fan(u8),
}

/// Punto di un grafico: secondi trascorsi e valore.
pub type Point = (f32, f32);

#[derive(Default)]
pub struct History {
    samples: VecDeque<Sample>,
}

impl History {
    pub fn push(&mut self, at: Instant, state: &State) {
        self.samples.push_back(Sample {
            at,
            cpu_temp: cpu_temp(state),
            gpu_temp: gpu_temp(state),
            cpu_use: Some(state.cpu.usage_pct),
            gpu_use: state.nvidia.as_ref().map(|n| n.util_pct),
            gpu_power: state.nvidia.as_ref().map(|n| n.power_w),
            battery_power: state.battery.as_ref().map(|b| b.power_now_w),
            fans: state.fans.iter().map(|f| (f.fan, f.rpm as f32)).collect(),
        });
        while (self.samples.front()).is_some_and(|s| at.duration_since(s.at) > WINDOW) {
            self.samples.pop_front();
        }
    }

    /// Tratti continui della serie, dal più vecchio, rispetto all'ultima lettura.
    pub fn series(&self, metric: Metric) -> Vec<Vec<Point>> {
        let Some(now) = self.samples.back().map(|s| s.at) else {
            return Vec::new();
        };
        let mut segments: Vec<Vec<Point>> = vec![Vec::new()];
        for sample in &self.samples {
            let value = match metric {
                Metric::CpuTemp => sample.cpu_temp,
                Metric::GpuTemp => sample.gpu_temp,
                Metric::CpuUse => sample.cpu_use,
                Metric::GpuUse => sample.gpu_use,
                Metric::GpuPower => sample.gpu_power,
                Metric::BatteryPower => sample.battery_power,
                Metric::Fan(id) => sample.fans.iter().find(|f| f.0 == id).map(|f| f.1),
            };
            let age = now.duration_since(sample.at).as_secs_f32();
            let last = segments.last_mut().expect("c'è sempre un tratto");
            let broken = last.last().is_some_and(|p| p.0 - age > GAP);
            match value {
                Some(value) if !broken => last.push((age, value)),
                Some(value) => segments.push(vec![(age, value)]),
                None if last.is_empty() => {}
                None => segments.push(Vec::new()),
            }
        }
        segments.retain(|s| !s.is_empty());
        segments
    }
}

pub fn cpu_temp(state: &State) -> Option<f32> {
    let find = |wanted: fn(&str) -> bool| state.temps.iter().find(|t| wanted(&t.label));
    find(|l| l == "CPU Tctl")
        .or_else(|| find(|l| l.starts_with("CPU Package")))
        .or_else(|| find(|l| l.starts_with("CPU ")))
        .map(|t| t.celsius)
}

/// Temperatura della GPU principale. Con una NVIDIA sospesa non c'è lettura:
/// mostrare quella dell'integrata al suo posto sarebbe fuorviante.
pub fn gpu_temp(state: &State) -> Option<f32> {
    if let Some(n) = &state.nvidia {
        return Some(n.temp_c);
    }
    if state.gpu.nvidia_power == "suspended" {
        return None;
    }
    (state.temps.iter())
        .find(|t| t.label.starts_with("GPU"))
        .map(|t| t.celsius)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rog_control::protocol::TempReading;

    fn state(cpu: Option<f32>) -> State {
        State {
            temps: cpu
                .map(|celsius| TempReading {
                    label: "CPU Tctl".into(),
                    celsius,
                })
                .into_iter()
                .collect(),
            ..State::default()
        }
    }

    #[test]
    fn old_samples_leave_and_gaps_break_the_line() {
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        let mut history = History::default();
        history.push(at(0), &state(Some(10.)));
        history.push(at(100), &state(Some(20.)));
        history.push(at(102), &state(Some(30.)));
        history.push(at(104), &state(None));
        history.push(at(106), &state(Some(40.)));
        history.push(at(190), &state(Some(50.)));
        assert_eq!(
            history.series(Metric::CpuTemp),
            [
                vec![(90., 20.), (88., 30.)],
                vec![(84., 40.)],
                vec![(0., 50.)]
            ]
        );
        assert!(history.series(Metric::GpuTemp).is_empty());
    }
}
