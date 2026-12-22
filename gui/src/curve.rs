//! Curva di una ventola mentre la si modifica.

use rog_control::curve::{self, BOARD_MIN_PERCENT, BOARD_POINTS, SAFETY};
use rog_control::protocol::CurvePoint;

/// Temperature mostrate nel grafico.
pub const MIN_TEMP: u8 = 20;
pub const MAX_TEMP: u8 = 100;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Node {
    pub temp: u8,
    pub percent: u8,
}

pub struct Preset {
    pub id: &'static str,
    pub name: &'static str,
    shape: &'static [(f32, f32)],
}

pub const PRESETS: [Preset; 4] = [
    Preset {
        id: "curva-silenziosa",
        name: "Silenziosa",
        shape: &[(40., 0.), (60., 20.), (75., 35.), (85., 60.), (95., 90.)],
    },
    Preset {
        id: "curva-equilibrata",
        name: "Equilibrata",
        shape: &[(40., 20.), (60., 35.), (75., 55.), (85., 75.), (95., 100.)],
    },
    Preset {
        id: "curva-fresca",
        name: "Fresca",
        shape: &[(40., 35.), (60., 55.), (75., 75.), (85., 95.), (95., 100.)],
    },
    Preset {
        id: "curva-massima",
        name: "Massima",
        shape: &[(40., 100.)],
    },
];

pub struct Draft {
    nodes: Vec<Node>,
    /// Curva in vigore, per capire se c'è qualcosa da applicare.
    saved: Vec<Node>,
    pub selected: usize,
}

fn nodes(points: &[CurvePoint]) -> Vec<Node> {
    (points.iter())
        .map(|p| Node {
            temp: p.temp,
            percent: ((u32::from(p.pwm) * 100 + 127) / 255) as u8,
        })
        .collect()
}

/// Valore di una linea spezzata, costante oltre gli estremi.
fn interpolate(shape: &[(f32, f32)], x: f32) -> f32 {
    let i = shape.partition_point(|p| p.0 <= x);
    match (i.checked_sub(1).map(|i| shape[i]), shape.get(i)) {
        (Some(a), Some(b)) => a.1 + (b.1 - a.1) * (x - a.0) / (b.0 - a.0),
        (Some(p), None) => p.1,
        (None, Some(p)) => p.1,
        (None, None) => 0.,
    }
}

impl Draft {
    pub fn new(points: &[CurvePoint]) -> Self {
        let nodes = nodes(points);
        Self {
            saved: nodes.clone(),
            nodes,
            selected: 0,
        }
    }

    /// Accoglie la curva letta dal demone senza perdere le modifiche in corso.
    pub fn sync(&mut self, points: &[CurvePoint]) {
        let current = nodes(points);
        if current != self.saved {
            if !self.changed() || self.nodes.len() != current.len() {
                self.nodes.clone_from(&current);
                self.selected = self.selected.min(current.len().saturating_sub(1));
            }
            self.saved = current;
        }
    }

    pub fn nodes(&self) -> &[Node] {
        &self.nodes
    }

    pub fn node(&self) -> Option<Node> {
        self.nodes.get(self.selected).copied()
    }

    pub fn changed(&self) -> bool {
        self.nodes != self.saved
    }

    pub fn undo(&mut self) {
        self.nodes.clone_from(&self.saved);
    }

    pub fn points(&self) -> Vec<CurvePoint> {
        (self.nodes.iter())
            .map(|n| CurvePoint {
                temp: n.temp,
                pwm: ((u32::from(n.percent) * 255 + 50) / 100) as u8,
            })
            .collect()
    }

    fn board(&self) -> bool {
        self.nodes.len() == BOARD_POINTS
    }

    /// Velocità più bassa accettata.
    pub fn floor(&self) -> u8 {
        if self.board() {
            BOARD_MIN_PERCENT as u8
        } else {
            0
        }
    }

    /// Sposta il punto selezionato restando tra i due vicini.
    pub fn move_to(&mut self, temp: i32, percent: i32) {
        let i = self.selected;
        let previous = i.checked_sub(1).and_then(|i| self.nodes.get(i)).copied();
        let next = self.nodes.get(i + 1).copied();
        let Some(node) = self.nodes.get_mut(i) else {
            return;
        };
        let between = |value: i32, low: i32, high: i32| value.min(high).max(low) as u8;
        node.temp = between(
            temp,
            previous.map_or(i32::from(MIN_TEMP), |p| i32::from(p.temp) + 1),
            next.map_or(i32::from(MAX_TEMP), |n| i32::from(n.temp) - 1),
        );
        let floor = if self.nodes.len() == BOARD_POINTS {
            BOARD_MIN_PERCENT as i32
        } else {
            0
        };
        self.nodes[i].percent = between(
            percent,
            previous.map_or(floor, |p| i32::from(p.percent)),
            next.map_or(100, |n| i32::from(n.percent)),
        );
    }

    pub fn nudge(&mut self, temp: i32, percent: i32) {
        if let Some(node) = self.node() {
            self.move_to(
                i32::from(node.temp) + temp,
                i32::from(node.percent) + percent,
            );
        }
    }

    pub fn apply_preset(&mut self, preset: &Preset) {
        let (floor, last) = (f32::from(self.floor()), self.nodes.len().max(2) - 1);
        for (i, node) in self.nodes.iter_mut().enumerate() {
            let temp = 40. + 55. * i as f32 / last as f32;
            node.temp = temp.round() as u8;
            node.percent = interpolate(preset.shape, temp).max(floor).round() as u8;
        }
    }

    /// Motivo per cui il demone rifiuterebbe la curva.
    pub fn error(&self) -> Option<String> {
        let points = self.points();
        let result = if self.board() {
            curve::validate_board(&points)
        } else {
            curve::validate(&points, points.len())
        };
        result.err().map(|e| e.to_string())
    }

    /// Velocità prevista a una temperatura; `None` sotto il primo punto, dove
    /// decide il firmware.
    pub fn percent_at(&self, temp: f32) -> Option<f32> {
        let first = self.nodes.first()?;
        let shape: Vec<_> = (self.nodes.iter())
            .map(|n| (f32::from(n.temp), f32::from(n.percent)))
            .collect();
        (temp >= f32::from(first.temp)).then(|| interpolate(&shape, temp))
    }

    /// Zone rifiutate dal demone: da una temperatura in su, sotto una velocità.
    pub fn forbidden(&self) -> Vec<Node> {
        let floor = Node {
            temp: MIN_TEMP,
            percent: self.floor(),
        };
        let safety = SAFETY.map(|(temp, percent)| Node {
            temp,
            percent: percent as u8,
        });
        [floor].into_iter().chain(safety).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(points: &[(u8, u8)]) -> Draft {
        let points: Vec<_> = (points.iter())
            .map(|&(temp, pwm)| CurvePoint { temp, pwm })
            .collect();
        Draft::new(&points)
    }

    fn eight() -> Draft {
        draft(&[
            (40, 30),
            (50, 50),
            (60, 80),
            (70, 110),
            (78, 140),
            (84, 170),
            (90, 210),
            (96, 255),
        ])
    }

    #[test]
    fn presets_are_accepted_on_every_machine() {
        for mut draft in [eight(), draft(&[(40, 60), (55, 90), (70, 150), (85, 255)])] {
            for preset in &PRESETS {
                draft.apply_preset(preset);
                assert_eq!(draft.error(), None, "{}: {:?}", preset.name, draft.nodes());
                assert!(draft.changed());
            }
        }
    }

    #[test]
    fn percentages_survive_the_round_trip() {
        for pwm in 0..=255 {
            let first = nodes(&[CurvePoint { temp: 50, pwm }]);
            let again = nodes(&Draft::new(&[CurvePoint { temp: 50, pwm }]).points());
            assert_eq!(first, again, "pwm {pwm}");
        }
    }

    #[test]
    fn points_stay_between_their_neighbours() {
        let mut draft = eight();
        draft.selected = 3;
        draft.move_to(5, 0);
        assert_eq!(draft.nodes()[3].temp, 61);
        assert_eq!(draft.nodes()[3].percent, draft.nodes()[2].percent);
        draft.move_to(200, 200);
        assert_eq!(draft.nodes()[3].temp, 77);
        assert_eq!(draft.nodes()[3].percent, draft.nodes()[4].percent);

        // Curve del firmware con punti coincidenti non fanno danni.
        let mut same = super::tests::draft(&[(60, 90), (60, 90), (60, 90), (60, 90)]);
        same.selected = 1;
        same.nudge(1, 1);
        assert_eq!(same.nodes().len(), 4);
    }

    #[test]
    fn unsafe_curves_are_explained_before_sending() {
        let mut draft = eight();
        for i in 0..7 {
            draft.selected = i;
            draft.move_to(0, 0);
        }
        draft.selected = 6;
        draft.move_to(95, 0);
        assert!(draft.error().unwrap().contains("80 °C"));
        draft.undo();
        assert_eq!(draft.error(), None);
        assert!(!draft.changed());
    }

    #[test]
    fn editing_is_not_overwritten_by_the_daemon() {
        let mut draft = eight();
        let external = draft.points();
        draft.nudge(0, 5);
        let edited = draft.nodes().to_vec();
        draft.sync(&external);
        assert_eq!(draft.nodes(), edited);
        // Applicata: la curva in vigore è quella modificata.
        draft.sync(&draft.points());
        assert!(!draft.changed());
        draft.sync(&external);
        assert_eq!(draft.points(), external);
    }

    #[test]
    fn expected_speed_follows_the_line() {
        let draft = draft(&[(40, 51), (60, 102), (80, 204), (90, 255)]);
        assert_eq!(draft.percent_at(30.), None);
        assert_eq!(draft.percent_at(50.), Some(30.));
        assert_eq!(draft.percent_at(99.), Some(100.));
    }
}
