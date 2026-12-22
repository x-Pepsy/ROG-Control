//! Configurazione persistente del demone.
//!
//! Contiene solo ciò che l'utente ha scelto: `None` (o un elenco vuoto)
//! significa "mai impostato", e il demone non tocca quel valore.

use serde::{Deserialize, Serialize};

use crate::protocol::{CurvePoint, FanCurve, GpuOffsets, ManualProfile, NvLimits, PptLimits};

pub const CONFIG_VERSION: u32 = 2;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DaemonConfig {
    pub version: u32,
    pub operating_mode: Option<String>,
    pub gpu_mode: Option<String>,
    pub manual_enabled: bool,
    pub manual_ac: ManualProfile,
    pub manual_battery: ManualProfile,
    pub charge_limit: Option<u8>,
    pub ppt: Option<PptLimits>,
    pub nv_limits: Option<NvLimits>,
    pub gpu_offsets: Option<GpuOffsets>,
    /// Watt; `None` = limite predefinito della scheda.
    pub gpu_power_limit: Option<u32>,
    /// Curve attive della pagina Ventole.
    pub fans: Vec<FanCurve>,
    pub cpu_boost: Option<bool>,
    pub panel_overdrive: Option<bool>,
    pub boot_sound: Option<bool>,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            operating_mode: None,
            gpu_mode: None,
            manual_enabled: false,
            manual_ac: ManualProfile::default(),
            manual_battery: ManualProfile::default(),
            charge_limit: None,
            ppt: None,
            nv_limits: None,
            gpu_offsets: None,
            gpu_power_limit: None,
            fans: Vec::new(),
            cpu_boost: None,
            panel_overdrive: None,
            boot_sound: None,
        }
    }
}

impl DaemonConfig {
    pub fn manual_profile(&self, ac: bool) -> &ManualProfile {
        if ac {
            &self.manual_ac
        } else {
            &self.manual_battery
        }
    }

    /// Limiti e curve in vigore: quelli del profilo manuale in uso oppure
    /// quelli generali.
    pub fn active(&self, ac: bool) -> (&[FanCurve], Option<PptLimits>, Option<NvLimits>) {
        if self.manual_enabled {
            let p = self.manual_profile(ac);
            (&p.fans, p.ppt, p.nv)
        } else {
            (&self.fans, self.ppt, self.nv_limits)
        }
    }

    /// Modifica i valori in vigore, così una regolazione ha sempre effetto
    /// immediato anche in modalità manuale.
    pub fn active_mut(&mut self, ac: bool) -> ActiveMut<'_> {
        let manual = if ac {
            &mut self.manual_ac
        } else {
            &mut self.manual_battery
        };
        if self.manual_enabled {
            ActiveMut {
                fans: &mut manual.fans,
                ppt: &mut manual.ppt,
                nv: &mut manual.nv,
            }
        } else {
            ActiveMut {
                fans: &mut self.fans,
                ppt: &mut self.ppt,
                nv: &mut self.nv_limits,
            }
        }
    }
}

pub struct ActiveMut<'a> {
    pub fans: &'a mut Vec<FanCurve>,
    pub ppt: &'a mut Option<PptLimits>,
    pub nv: &'a mut Option<NvLimits>,
}

impl ActiveMut<'_> {
    pub fn set_fan(&mut self, fan: u8, points: Option<Vec<CurvePoint>>) {
        self.fans.retain(|f| f.fan != fan);
        if let Some(points) = points {
            self.fans.push(FanCurve { fan, points });
            self.fans.sort_by_key(|f| f.fan);
        }
    }
}

pub fn parse(text: &str) -> Result<DaemonConfig, String> {
    #[derive(Deserialize)]
    struct Version {
        #[serde(default)]
        version: u32,
    }
    let error = |e: serde_json::Error| e.to_string();
    match serde_json::from_str::<Version>(text)
        .map_err(error)?
        .version
    {
        0 => serde_json::from_str::<ConfigV1>(text)
            .map(Into::into)
            .map_err(error),
        CONFIG_VERSION => serde_json::from_str(text).map_err(error),
        other => Err(format!("versione {other} sconosciuta")),
    }
}

/// Formato senza campo `version`, usato fino alla 0.1.0.
///
/// Salvava anche valori mai scelti dall'utente e usava 5 W come "auto".
#[derive(Debug, Deserialize)]
#[serde(default)]
struct ConfigV1 {
    operating_mode: String,
    gpu_mode: String,
    manual_enabled: bool,
    manual_ac: Option<ManualV1>,
    manual_battery: Option<ManualV1>,
    charge_limit: u8,
    nv_temp_target: u8,
    nv_dynamic_boost: u8,
    gpu_base_offset: i32,
    gpu_memory_offset: i32,
    ppt_spl: Option<u8>,
    ppt_sppt: Option<u8>,
    ppt_fppt: Option<u8>,
    fan_cpu: Option<Vec<CurvePoint>>,
    fan_gpu: Option<Vec<CurvePoint>>,
    fan_cpu_enabled: Option<bool>,
    fan_gpu_enabled: Option<bool>,
    cpu_boost: Option<bool>,
    panel_overdrive: Option<bool>,
    boot_sound: Option<bool>,
}

impl Default for ConfigV1 {
    fn default() -> Self {
        Self {
            operating_mode: String::new(),
            gpu_mode: String::new(),
            manual_enabled: false,
            manual_ac: None,
            manual_battery: None,
            charge_limit: 0,
            nv_temp_target: 75,
            nv_dynamic_boost: 5,
            gpu_base_offset: 0,
            gpu_memory_offset: 0,
            ppt_spl: None,
            ppt_sppt: None,
            ppt_fppt: None,
            fan_cpu: None,
            fan_gpu: None,
            fan_cpu_enabled: None,
            fan_gpu_enabled: None,
            cpu_boost: None,
            panel_overdrive: None,
            boot_sound: None,
        }
    }
}

#[derive(Debug, Deserialize)]
struct ManualV1 {
    cpu: Vec<CurvePoint>,
    gpu: Vec<CurvePoint>,
    nv_temp_target: u8,
    nv_dynamic_boost: u8,
    spl: u8,
    sppt: u8,
    #[serde(default = "ppt_auto_v1")]
    fppt: u8,
}

fn ppt_auto_v1() -> u8 {
    5
}

fn ppt_v1(spl: u8, sppt: u8, fppt: u8) -> Option<PptLimits> {
    // Un solo valore "auto" rendeva comunque incoerente il terzetto.
    (![spl, sppt, fppt].contains(&5)).then_some(PptLimits { spl, sppt, fppt })
}

impl From<ManualV1> for ManualProfile {
    fn from(old: ManualV1) -> Self {
        let watts = (old.spl, old.sppt, old.fppt);
        let nv = NvLimits {
            temp_target: old.nv_temp_target,
            dynamic_boost: old.nv_dynamic_boost,
        };
        Self {
            fans: vec![
                FanCurve {
                    fan: 1,
                    points: old.cpu,
                },
                FanCurve {
                    fan: 2,
                    points: old.gpu,
                },
            ],
            // 28 W ovunque e 75 °C / 5 W erano i predefiniti, non una scelta.
            ppt: ppt_v1(old.spl, old.sppt, old.fppt).filter(|_| watts != (28, 28, 28)),
            nv: (nv
                != NvLimits {
                    temp_target: 75,
                    dynamic_boost: 5,
                })
            .then_some(nv),
        }
    }
}

impl From<ConfigV1> for DaemonConfig {
    fn from(old: ConfigV1) -> Self {
        let text = |s: String| (!s.is_empty()).then_some(s);
        let curve = |fan, points: Option<Vec<CurvePoint>>, enabled| match (points, enabled) {
            (Some(points), Some(true)) => Some(FanCurve { fan, points }),
            _ => None,
        };
        let manual = |m: Option<ManualV1>| m.map(ManualProfile::from).unwrap_or_default();
        let mut cfg = DaemonConfig {
            operating_mode: text(old.operating_mode),
            gpu_mode: text(old.gpu_mode),
            manual_enabled: old.manual_enabled,
            manual_ac: manual(old.manual_ac),
            manual_battery: manual(old.manual_battery),
            charge_limit: (20..100)
                .contains(&old.charge_limit)
                .then_some(old.charge_limit),
            ppt: old.ppt_spl.and_then(|spl| {
                ppt_v1(
                    spl,
                    old.ppt_sppt.unwrap_or(spl),
                    old.ppt_fppt.unwrap_or(spl),
                )
            }),
            // 75 °C / 5 W erano i predefiniti applicati a tutti.
            nv_limits: ((old.nv_temp_target, old.nv_dynamic_boost) != (75, 5)).then_some(
                NvLimits {
                    temp_target: old.nv_temp_target,
                    dynamic_boost: old.nv_dynamic_boost,
                },
            ),
            gpu_offsets: ((old.gpu_base_offset, old.gpu_memory_offset) != (0, 0)).then_some(
                GpuOffsets {
                    base: old.gpu_base_offset,
                    memory: old.gpu_memory_offset,
                },
            ),
            fans: [
                curve(1, old.fan_cpu, old.fan_cpu_enabled),
                curve(2, old.fan_gpu, old.fan_gpu_enabled),
            ]
            .into_iter()
            .flatten()
            .collect(),
            // "Attivo" è lo stato normale: si conserva solo la disattivazione.
            cpu_boost: old.cpu_boost.filter(|on| !on),
            panel_overdrive: old.panel_overdrive,
            boot_sound: old.boot_sound,
            ..DaemonConfig::default()
        };
        if cfg.operating_mode.as_deref() == Some("manual") && !cfg.manual_enabled {
            cfg.operating_mode = None;
        }
        cfg
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn current_format_round_trips() {
        let mut cfg = DaemonConfig {
            charge_limit: Some(80),
            ..Default::default()
        };
        cfg.active_mut(true)
            .set_fan(2, Some(vec![CurvePoint { temp: 40, pwm: 10 }]));
        let text = serde_json::to_string(&cfg).unwrap();
        assert_eq!(parse(&text).unwrap(), cfg);
    }

    #[test]
    fn v1_defaults_are_not_treated_as_choices() {
        let cfg = parse(
            r#"{ "operating_mode": "windows", "charge_limit": 100, "nv_temp_target": 75,
                 "nv_dynamic_boost": 5, "ppt_spl": 5, "ppt_sppt": 5, "ppt_fppt": 5,
                 "cpu_boost": true, "display_brightness": 12, "kbd_brightness": 0 }"#,
        )
        .unwrap();
        assert_eq!(
            cfg,
            DaemonConfig {
                operating_mode: Some("windows".into()),
                ..Default::default()
            }
        );
    }

    #[test]
    fn v1_choices_survive() {
        let points = r#"[{"temp":40,"pwm":0},{"temp":90,"pwm":255}]"#;
        let cfg = parse(&format!(
            r#"{{ "operating_mode": "manual", "manual_enabled": true, "charge_limit": 80,
                 "nv_temp_target": 87, "nv_dynamic_boost": 25, "ppt_spl": 60,
                 "gpu_base_offset": 100, "fan_gpu": {points}, "fan_gpu_enabled": true,
                 "fan_cpu": {points}, "fan_cpu_enabled": false,
                 "manual_ac": {{ "cpu": {points}, "gpu": {points}, "nv_temp_target": 80,
                   "nv_dynamic_boost": 10, "spl": 50, "sppt": 60 }} }}"#
        ))
        .unwrap();
        assert!(cfg.manual_enabled);
        assert_eq!(cfg.charge_limit, Some(80));
        assert_eq!(
            cfg.ppt,
            Some(PptLimits {
                spl: 60,
                sppt: 60,
                fppt: 60
            })
        );
        assert_eq!(
            cfg.nv_limits,
            Some(NvLimits {
                temp_target: 87,
                dynamic_boost: 25
            })
        );
        assert_eq!(
            cfg.gpu_offsets,
            Some(GpuOffsets {
                base: 100,
                memory: 0
            })
        );
        assert_eq!(cfg.fans.iter().map(|f| f.fan).collect::<Vec<_>>(), [2]);
        assert_eq!(cfg.manual_ac.fans.len(), 2);
        assert_eq!(cfg.manual_ac.ppt, None, "fppt mancante valeva auto");
    }

    #[test]
    fn garbage_and_future_versions_are_errors() {
        assert!(parse("{").is_err());
        assert!(parse(r#"{ "version": 99 }"#).is_err());
    }
}
