//! Installed apps on Linux (`.desktop` files): the names and icons that go
//! with the programs in rules and in the app picker.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use splitwire_core::program::{self, Launch};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// "Firefox"
    pub name: String,
    /// An icon theme name, or an absolute path.
    pub icon: Option<String>,
}

/// Finds the installed app a running program belongs to.
#[derive(Default)]
pub struct Entries {
    by_program: HashMap<PathBuf, Entry>,
    /// By file name, for launchers whose program can't be read from the script.
    by_name: HashMap<String, Entry>,
}

impl Entries {
    pub fn load() -> Self {
        let dirs = data_dirs(std::env::var_os("HOME"), std::env::var_os("XDG_DATA_HOME"), std::env::var_os("XDG_DATA_DIRS"));
        let path: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
        Self::load_from(&dirs, &path)
    }

    fn load_from(data_dirs: &[PathBuf], path: &[PathBuf]) -> Self {
        let mut entries = Self::default();
        let mut seen = std::collections::HashSet::new();
        // The user's own entries come first and replace the system's.
        for dir in data_dirs {
            let Ok(files) = std::fs::read_dir(dir.join("applications")) else { continue };
            for file in files.flatten().map(|f| f.path()).filter(|f| f.extension().is_some_and(|e| e == "desktop")) {
                let Some(id) = file.file_stem().and_then(|s| s.to_str()).map(str::to_string) else { continue };
                if !seen.insert(id.clone()) {
                    continue;
                }
                if let Some(app) = std::fs::read_to_string(&file).ok().and_then(|text| App::parse(&text)) {
                    entries.add(&id, app, path);
                }
            }
        }
        entries
    }

    fn add(&mut self, id: &str, app: App, path: &[PathBuf]) {
        let program = if app.program.starts_with('/') {
            Some(PathBuf::from(&app.program))
        } else {
            path.iter().map(|dir| dir.join(&app.program)).find(|p| p.is_file())
        };
        let Some(program) = program else { return };
        let real = match program::resolve(&program) {
            Ok(Launch::Program(real)) => Some(real),
            _ => None,
        };
        // "Obsidian" isn't the name of every Electron app.
        if real.as_deref().is_some_and(program::is_shared_runtime) {
            return;
        }
        if real.is_none() {
            let file_name = program.file_name().and_then(|n| n.to_str());
            for name in [Some(id), file_name, app.wm_class.as_deref()].into_iter().flatten() {
                self.by_name.entry(name.to_lowercase()).or_insert_with(|| app.entry.clone());
            }
        }
        if let Some(real) = real {
            // Several entries can start one program ("New Private Window").
            // Prefer the one that's named like it.
            let named = real.file_stem().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case(id));
            if named {
                self.by_program.insert(real, app.entry);
            } else {
                self.by_program.entry(real).or_insert(app.entry);
            }
        }
    }

    pub fn find(&self, path: &str) -> Option<&Entry> {
        let path = Path::new(path);
        self.by_program.get(path).or_else(|| {
            if program::is_shared_runtime(path) {
                return None;
            }
            self.by_name.get(&path.file_name()?.to_str()?.to_lowercase())
        })
    }
}

struct App {
    entry: Entry,
    /// The first word of `Exec` that names a program.
    program: String,
    wm_class: Option<String>,
}

impl App {
    fn parse(text: &str) -> Option<Self> {
        let mut keys: HashMap<&str, &str> = HashMap::new();
        let mut in_entry = false;
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') {
                in_entry = line == "[Desktop Entry]";
            } else if let (true, Some((key, value))) = (in_entry, line.split_once('=')) {
                keys.entry(key.trim_end()).or_insert(value.trim_start());
            }
        }
        let is_app = keys.get("Type").is_none_or(|kind| *kind == "Application");
        if !is_app || keys.get("Hidden") == Some(&"true") {
            return None;
        }
        let owned = |key: &str| keys.get(key).filter(|v| !v.is_empty()).map(|v| v.to_string());
        Some(Self {
            entry: Entry { name: owned("Name")?, icon: owned("Icon") },
            program: program_of(keys.get("Exec")?)?,
            wm_class: owned("StartupWMClass"),
        })
    }
}

/// `env GTK=1 "/opt/My App/app" %U` starts `/opt/My App/app`.
fn program_of(exec: &str) -> Option<String> {
    let mut rest = exec.trim();
    loop {
        let (word, tail) = if let Some(quoted) = rest.strip_prefix('"') {
            quoted.split_once('"')?
        } else {
            rest.split_once(char::is_whitespace).unwrap_or((rest, ""))
        };
        if word.is_empty() {
            return None;
        }
        if word != "env" && word != "/usr/bin/env" && !word.contains('=') {
            return Some(word.to_string());
        }
        rest = tail.trim_start();
    }
}

fn data_dirs(home: Option<std::ffi::OsString>, data_home: Option<std::ffi::OsString>, data_dirs: Option<std::ffi::OsString>) -> Vec<PathBuf> {
    let set = |value: Option<std::ffi::OsString>| value.filter(|v| !v.is_empty());
    let own = set(data_home).map(PathBuf::from).or_else(|| Some(PathBuf::from(home?).join(".local/share")));
    let system = set(data_dirs).unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    own.into_iter().chain(std::env::split_paths(&system)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_program_an_entry_starts() {
        assert_eq!(program_of("/usr/bin/firefox %u").as_deref(), Some("/usr/bin/firefox"));
        assert_eq!(program_of("env A=1 B=2 code --new-window").as_deref(), Some("code"));
        assert_eq!(program_of("\"/opt/My App/app\" %U").as_deref(), Some("/opt/My App/app"));
        assert_eq!(program_of("env A=1"), None);
        assert_eq!(program_of(""), None);
    }

    #[test]
    fn finds_apps_by_the_program_that_runs() {
        let dir = std::env::temp_dir().join(format!("splitwire-entries-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (user, system, bin, lib) = (dir.join("user"), dir.join("system"), dir.join("bin"), dir.join("lib"));
        for d in [&user.join("applications"), &system.join("applications"), &bin, &lib] {
            std::fs::create_dir_all(d).unwrap();
        }
        let bin = bin.canonicalize().unwrap();
        let lib = lib.canonicalize().unwrap();
        let program = |name: &str| {
            std::fs::write(lib.join(name), "\x7fELF").unwrap();
            lib.join(name)
        };
        let entry = |data: &Path, id: &str, text: &str| {
            std::fs::write(data.join("applications").join(format!("{id}.desktop")), format!("[Desktop Entry]\nType=Application\n{text}\n")).unwrap();
        };
        let firefox = program("firefox");
        std::fs::write(bin.join("firefox"), format!("#!/bin/sh\nexec {} \"$@\"\n", firefox.display())).unwrap();
        entry(&system, "firefox", "Name=Firefox\nIcon=firefox\nExec=firefox %u\n[Desktop Action new]\nName=New window\nExec=other");
        entry(&system, "aaa-private", "Name=Private Window\nExec=firefox --private");
        entry(&user, "firefox", "Name=My Firefox\nIcon=firefox\nExec=firefox %u");
        // The launcher works out the program itself.
        std::fs::write(bin.join("chat"), "#!/usr/bin/python\nstart()").unwrap();
        entry(&system, "org.example.Chat", "Name=Chat\nExec=chat\nStartupWMClass=chat-app");
        let electron = program("electron39");
        entry(&system, "notes", &format!("Name=Notes\nExec={} /usr/lib/notes.asar", electron.display()));
        entry(&system, "gone", "Name=Gone\nExec=not-installed");

        let entries = Entries::load_from(&[user, system], &[bin]);
        let name = |path: &Path| entries.find(path.to_str().unwrap()).map(|e| e.name.as_str());
        assert_eq!(name(&firefox), Some("My Firefox"));
        assert_eq!(name(Path::new("/opt/chat/Chat-App")), Some("Chat"));
        assert_eq!(name(&electron), None);
        assert_eq!(name(Path::new("/usr/bin/other")), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
