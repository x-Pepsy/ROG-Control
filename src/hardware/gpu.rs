//! Modalità grafica: MUX e attivazione della dGPU.

use crate::config::DaemonConfig;
use crate::error::{HwError, HwResult};
use crate::protocol::{GpuState, NvLimits};
use crate::sysfs::Sys;

use super::attrs;
use super::nvidia::{Power, Sample};

/// Modalità GPU effettiva. L'hardware ha sempre la precedenza sulla config:
/// "optimized" è uno Standard scelto esplicitamente dall'utente.
fn mode_name(saved: Option<&str>, dgpu_disabled: bool, mux: Option<u8>) -> &'static str {
    match (dgpu_disabled, mux) {
        (true, _) => "eco",
        // gpu_mux_mode: 0 = solo dGPU (Ultimate), 1 = Optimus/Hybrid.
        (false, Some(0)) => "ultimate",
        _ if saved == Some("optimized") => "optimized",
        _ => "standard",
    }
}

pub fn state(
    sys: &Sys,
    cfg: &DaemonConfig,
    nv_custom: Option<NvLimits>,
    power: Power,
    sample: &Sample,
) -> GpuState {
    let dgpu_disabled = attrs::DGPU_DISABLE.read_bool(sys);
    let mux_mode = attrs::GPU_MUX.read_num(sys);
    // A GPU sospesa restano gli ultimi valori noti o quelli scelti.
    let offsets = sample.offsets.or(cfg.gpu_offsets);
    GpuState {
        mode: mode_name(
            cfg.gpu_mode.as_deref(),
            dgpu_disabled == Some(true),
            mux_mode,
        )
        .to_string(),
        dgpu_disabled: dgpu_disabled == Some(true),
        mux_mode,
        panel_overdrive: attrs::PANEL_OVERDRIVE.read_bool(sys),
        boot_sound: attrs::BOOT_SOUND.read_bool(sys),
        pending_reboot: sys
            .read(format!("{}/pending_reboot", attrs::FW_ATTRS))
            .as_deref()
            == Some("1"),
        dgpu_available: dgpu_disabled.is_some(),
        mux_available: mux_mode.is_some(),
        nv_limits_supported: attrs::NV_TEMP.supported(sys) && attrs::NV_BOOST.supported(sys),
        nv_custom,
        nvidia_power: power.name().to_string(),
        base_clock_offset: offsets.unwrap_or_default().base,
        memory_clock_offset: offsets.unwrap_or_default().memory,
        offsets_supported: offsets.is_some() && power != Power::Absent,
        power_limit: sample.limit.map(Into::into),
    }
}

/// Cambia modalità GPU rispettando i vincoli del kernel:
/// - il MUX non può passare alla dGPU mentre questa è disattivata;
/// - la dGPU non si può disattivare mentre il MUX è su di essa.
///
/// Ci si ferma al primo errore, senza lasciare il passaggio a metà.
pub fn set_mode(sys: &Sys, mode: &str) -> HwResult<()> {
    let steps: [(attrs::Attr, &str); 2] = match mode {
        "ultimate" => [(attrs::DGPU_DISABLE, "0"), (attrs::GPU_MUX, "0")],
        "standard" | "optimized" => [(attrs::DGPU_DISABLE, "0"), (attrs::GPU_MUX, "1")],
        "eco" => [(attrs::GPU_MUX, "1"), (attrs::DGPU_DISABLE, "1")],
        other => {
            return Err(HwError::invalid(format!(
                "modalità GPU non valida: {other}"
            )))
        }
    };
    let supported = match mode {
        "ultimate" => attrs::GPU_MUX.supported(sys),
        "eco" => attrs::DGPU_DISABLE.supported(sys),
        _ => true,
    };
    if !supported {
        return Err(HwError::unsupported(format!("modalità GPU {mode}")));
    }
    for (attr, value) in steps {
        match attr.read(sys) {
            // Attributo assente (niente MUX) o già al valore richiesto.
            None => continue,
            Some(current) if current == value => continue,
            Some(_) => {}
        }
        attr.write(sys, value).map_err(|e| {
            HwError::failed(format!(
                "{e}. Riavvia per completare il cambio precedente, poi riprova"
            ))
        })?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mode_names() {
        assert_eq!(
            mode_name(None, false, None),
            "standard",
            "senza MUX non è Ultimate"
        );
        assert_eq!(mode_name(None, false, Some(0)), "ultimate");
        assert_eq!(mode_name(Some("optimized"), false, Some(1)), "optimized");
        assert_eq!(mode_name(Some("optimized"), true, Some(1)), "eco");
    }
}
