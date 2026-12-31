//! Follows the desktop's colors on Omarchy.
//!
//! Omarchy keeps the current theme in one folder, and replaces the files in
//! it when the theme changes. This reads the palette from there and watches
//! the folder. It never writes anything.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use gtk::gio;
use gtk::gio::prelude::*;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

/// The colors the UI builds its palette from, as "#rrggbb". Mirrors
/// `DesktopTheme` in types.ts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Theme {
    pub accent: String,
    pub background: String,
    pub foreground: String,
}

/// The theme in use; `None` when this isn't Omarchy.
#[derive(Default)]
pub struct Current(Mutex<Option<Theme>>);

impl Current {
    pub fn get(&self) -> Option<Theme> {
        self.0.lock().unwrap().clone()
    }
}

/// Reads the theme and keeps following it. Call on the main thread, which
/// delivers the folder's change events.
pub fn follow(app: &AppHandle) {
    app.manage(Current::default());
    let Some(dir) = current_dir() else { return };
    *app.state::<Current>().0.lock().unwrap() = read(&dir);

    let folder = gio::File::for_path(&dir);
    let monitor = match folder.monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE) {
        Ok(monitor) => monitor,
        Err(error) => {
            tracing::warn!("can't watch {} for theme changes: {error}", dir.display());
            return;
        }
    };
    let app = app.clone();
    let pending = std::rc::Rc::new(std::cell::Cell::new(false));
    monitor.connect_changed(move |_, _, _, _| {
        // Switching themes touches many files; read once they've settled.
        if pending.replace(true) {
            return;
        }
        let (app, dir, pending) = (app.clone(), dir.clone(), pending.clone());
        gtk::glib::timeout_add_local_once(Duration::from_millis(150), move || {
            pending.set(false);
            // Keep the old colors if the new ones can't be read.
            let Some(theme) = read(&dir) else { return };
            let current = app.state::<Current>();
            if current.0.lock().unwrap().replace(theme.clone()).as_ref() != Some(&theme) {
                let _ = app.emit("theme-changed", &theme);
            }
        });
    });
    // Watches for as long as the app runs.
    std::mem::forget(monitor);
}

fn current_dir() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    // Omarchy 4 and later, then earlier versions.
    [".local/state/omarchy/current", ".config/omarchy/current"]
        .iter()
        .map(|dir| home.join(dir))
        .find(|dir| dir.join("theme").exists())
}

fn read(dir: &Path) -> Option<Theme> {
    parse(&std::fs::read_to_string(dir.join("theme/colors.toml")).ok()?)
}

/// Theme files write colors quoted or bare, sometimes with a comment after.
fn parse(text: &str) -> Option<Theme> {
    let color = |wanted: &str| {
        text.lines().find_map(|line| {
            let (key, value) = line.split_once('=')?;
            if key.trim() != wanted {
                return None;
            }
            let digits = value.split_once('#')?.1.get(..6)?;
            digits.bytes().all(|b| b.is_ascii_hexdigit()).then(|| format!("#{}", digits.to_lowercase()))
        })
    };
    Some(Theme { accent: color("accent")?, background: color("background")?, foreground: color("foreground")? })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_colors_however_they_are_written() {
        let text = "accent = \"#BE3F50\"\nforeground=#14b9b5 # teal\n  background = '#0e091d' \nselection_background = \"#ffffff\"\n";
        let theme = parse(text).unwrap();
        assert_eq!((theme.accent.as_str(), theme.foreground.as_str(), theme.background.as_str()), ("#be3f50", "#14b9b5", "#0e091d"));
        assert_eq!(parse("accent = \"#BE3F50\"\n"), None);
        assert_eq!(parse("accent = \"red\"\nforeground = \"#fff\"\nbackground = \"#000000\"\n"), None);
    }
}
