//! Evita che aprire l'interfaccia svegli la GPU NVIDIA sui portatili ibridi.
//!
//! Vulkan ed EGL interrogano tutti i driver installati, anche quelli delle GPU
//! che poi non vengono usate. Se lo schermo è collegato a un'altra GPU, il
//! driver NVIDIA viene escluso per questo processo.

use std::fs;
use std::path::Path;

const NVIDIA: &str = "0x10de";
const MESA_EGL: &str = "usr/share/glvnd/egl_vendor.d/50_mesa.json";

/// Va chiamata all'inizio di `main`, prima di creare altri thread.
pub fn keep_nvidia_asleep() {
    for (name, value) in overrides(Path::new("/")) {
        if std::env::var_os(name).is_none() {
            // SAFETY: il processo ha ancora un solo thread.
            unsafe { std::env::set_var(name, value) };
        }
    }
}

fn overrides(root: &Path) -> Vec<(&'static str, String)> {
    let mut vars = Vec::new();
    if nvidia_is_spare(root) {
        vars.push(("VK_LOADER_DRIVERS_DISABLE", "*nvidia*".to_string()));
        if root.join(MESA_EGL).exists() {
            vars.push(("__EGL_VENDOR_LIBRARY_FILENAMES", format!("/{MESA_EGL}")));
        }
    }
    vars
}

/// C'è una GPU NVIDIA, ma tutti gli schermi sono collegati ad altre GPU.
fn nvidia_is_spare(root: &Path) -> bool {
    let read = |path: &Path| fs::read_to_string(path).unwrap_or_default();
    let drm = root.join("sys/class/drm");
    let names: Vec<String> = fs::read_dir(&drm)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();

    let (mut nvidia, mut nvidia_in_use, mut other_in_use) = (false, false, false);
    for card in names
        .iter()
        .filter(|n| n.starts_with("card") && !n.contains('-'))
    {
        let is_nvidia = read(&drm.join(card).join("device/vendor")).trim() == NVIDIA;
        let prefix = format!("{card}-");
        let in_use = names
            .iter()
            .filter(|n| n.starts_with(&prefix))
            .any(|n| read(&drm.join(n).join("status")).trim() == "connected");
        nvidia |= is_nvidia;
        nvidia_in_use |= is_nvidia && in_use;
        other_in_use |= !is_nvidia && in_use;
    }
    nvidia && other_in_use && !nvidia_in_use
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `cards`: produttore e stato dell'uscita video di ogni GPU.
    fn vars(name: &str, cards: &[(&str, &str)]) -> Vec<&'static str> {
        let root = std::env::temp_dir().join(format!("rog-gpu-env-{}-{name}", std::process::id()));
        let put = |path: String, text: &str| {
            let path = root.join(path);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        put(MESA_EGL.into(), "{}");
        for (i, (vendor, status)) in cards.iter().enumerate() {
            put(format!("sys/class/drm/card{i}/device/vendor"), vendor);
            put(format!("sys/class/drm/card{i}-DP-1/status"), status);
        }
        let names = overrides(&root).into_iter().map(|(name, _)| name).collect();
        fs::remove_dir_all(&root).unwrap();
        names
    }

    #[test]
    fn hybrid_laptop_leaves_nvidia_alone() {
        let hybrid = [("0x1002\n", "connected\n"), ("0x10de\n", "disconnected\n")];
        assert_eq!(
            vars("hybrid", &hybrid),
            [
                "VK_LOADER_DRIVERS_DISABLE",
                "__EGL_VENDOR_LIBRARY_FILENAMES"
            ]
        );
    }

    #[test]
    fn nvidia_is_used_when_it_drives_a_screen() {
        let ultimate = [("0x1002", "disconnected"), ("0x10de", "connected")];
        let both = [("0x1002", "connected"), ("0x10de", "connected")];
        assert!(vars("ultimate", &ultimate).is_empty());
        assert!(vars("both", &both).is_empty());
        assert!(vars("desktop", &[("0x10de", "connected")]).is_empty());
        assert!(vars("amd", &[("0x1002", "connected")]).is_empty());
    }
}
