//! Modalità grafica (MUX e dGPU) e dati della GPU NVIDIA.

use std::process::Command;

use crate::config::DaemonConfig;
use crate::error::{HwError, HwResult};
use crate::nvml;
use crate::protocol::{GpuState, NvLimits, NvidiaInfo};
use crate::sysfs::Sys;

use super::attrs;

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

pub fn state(sys: &Sys, cfg: &DaemonConfig, nv_custom: Option<NvLimits>) -> GpuState {
    let dgpu_disabled = attrs::DGPU_DISABLE.read_bool(sys);
    let mux_mode = attrs::GPU_MUX.read_num(sys);
    let offsets = nvml::get_offsets();
    let (base_clock_offset, memory_clock_offset) = offsets.unwrap_or_default();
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
        base_clock_offset,
        memory_clock_offset,
        offsets_supported: offsets.is_some(),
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

pub fn nvidia_info() -> Option<NvidiaInfo> {
    let output = Command::new("nvidia-smi")
        .args([
            "--query-gpu=name,temperature.gpu,utilization.gpu,power.draw,clocks.sm,clocks.mem,memory.used,memory.total,power.limit,power.max_limit",
            "--format=csv,noheader,nounits",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let parts: Vec<&str> = stdout.lines().next()?.split(',').map(str::trim).collect();
    if parts.len() < 10 {
        return None;
    }
    let num = |i: usize| parts[i].parse::<f32>().unwrap_or(0.0);
    Some(NvidiaInfo {
        name: parts[0].to_string(),
        temp_c: num(1),
        util_pct: num(2),
        power_w: num(3),
        clock_mhz: num(4),
        mem_clock_mhz: num(5),
        mem_used_mb: num(6),
        mem_total_mb: num(7),
        power_limit_w: num(8),
        max_power_limit_w: num(9),
    })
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
