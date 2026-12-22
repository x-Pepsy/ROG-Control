use std::borrow::Cow;

use gpui_kit::assets::{Assets as KitAssets, icon_assets};
use gpui_kit::{AssetSource, SharedString};

// Icone usate in aggiunta a quelle dei componenti.
icon_assets!(
    ExtraIcons,
    [
        Activity,
        AppWindow,
        ChartSpline,
        CircleGauge,
        CircuitBoard,
        Fan,
        Gauge,
        Keyboard,
        Leaf,
        Lightbulb,
        Monitor,
        MonitorCheck,
        Plug,
        PowerOff,
        Rocket,
        ServerOff,
        SlidersHorizontal,
        SlidersVertical,
        Thermometer,
        Volume2,
        Layers,
        Mouse,
        Server,
        ShieldCheck,
        Sparkles,
        Laptop,
        Zap,
    ]
);

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        match ExtraIcons.load(path)? {
            Some(icon) => Ok(Some(icon)),
            None => KitAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        let mut names = KitAssets.list(path)?;
        names.extend(ExtraIcons.list(path)?);
        Ok(names)
    }
}
