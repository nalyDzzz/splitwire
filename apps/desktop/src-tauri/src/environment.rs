//! What the UI adapts to about the desktop it runs on.

use serde::Serialize;
use tauri::AppHandle;

/// Mirrors `Environment` in types.ts.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Environment {
    /// The window manager arranges windows itself (Hyprland, Sway...), so
    /// minimize and maximize buttons do nothing useful.
    tiling: bool,
    /// Whether the app installs its own updates, rather than the system's
    /// package manager.
    updates_itself: bool,
    /// The desktop theme's colors, on Omarchy.
    theme: Option<DesktopTheme>,
}

#[cfg(target_os = "linux")]
type DesktopTheme = crate::omarchy::Theme;
/// Never set: only Omarchy has one.
#[cfg(windows)]
type DesktopTheme = ();

#[tauri::command]
pub async fn get_environment(app: AppHandle) -> Environment {
    #[cfg(target_os = "linux")]
    let theme = tauri::Manager::state::<crate::omarchy::Current>(&app).get();
    #[cfg(windows)]
    let (theme, _) = (None, app);
    Environment { tiling: is_tiling(), updates_itself: crate::updater::updates_itself().await, theme }
}

fn is_tiling() -> bool {
    ["HYPRLAND_INSTANCE_SIGNATURE", "SWAYSOCK", "NIRI_SOCKET"].iter().any(|name| std::env::var_os(name).is_some())
}
