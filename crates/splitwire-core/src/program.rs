//! Finding the program that really runs when a file is started, on Linux.
//!
//! App rules match the file a process runs. What people pick, or put in a
//! config, is often something else: `/usr/bin/firefox` is a shell script that
//! starts `/usr/lib/firefox/firefox`, and `/usr/bin/python` is a symlink.

use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

/// Enough for any launcher script.
const MAX_SCRIPT: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Launch {
    /// This program runs.
    Program(PathBuf),
    /// The file is a script, and what it starts isn't clear from its text.
    Script,
    /// Not something that can be started.
    Other,
}

/// What runs when `path` is started.
pub fn resolve(path: &Path) -> io::Result<Launch> {
    let real = path.canonicalize()?;
    let mut head = Vec::new();
    File::open(&real)?.take(MAX_SCRIPT).read_to_end(&mut head)?;
    if head.starts_with(b"\x7fELF") {
        return Ok(Launch::Program(real));
    }
    if !head.starts_with(b"#!") {
        return Ok(Launch::Other);
    }
    let text = String::from_utf8_lossy(&head);
    let started = text.lines().filter_map(exec_target).map(PathBuf::from).find_map(|target| {
        let target = target.canonicalize().ok()?;
        (is_elf(&target) && !is_shared_runtime(&target)).then_some(target)
    });
    Ok(started.map_or(Launch::Script, Launch::Program))
}

/// The absolute path a shell line replaces itself with:
/// `exec /usr/lib/firefox/firefox "$@"`.
fn exec_target(line: &str) -> Option<&str> {
    let line = line.trim();
    if line.starts_with('#') {
        return None;
    }
    let mut words = line.split_whitespace().skip_while(|word| *word != "exec").skip(1);
    let word = words.find(|word| !word.contains('='))?.trim_matches(['"', '\'', ';']);
    word.starts_with('/').then_some(word)
}

fn is_elf(path: &Path) -> bool {
    let mut magic = [0u8; 4];
    File::open(path).and_then(|mut file| file.read_exact(&mut magic)).is_ok() && &magic == b"\x7fELF"
}

/// Programs that many unrelated apps run in. A rule for one of them covers
/// all of those apps, so nothing should pick one without the user asking.
pub fn is_shared_runtime(path: &Path) -> bool {
    const RUNTIMES: [&str; 14] = [
        "electron", "python", "node", "java", "ruby", "perl", "bash", "sh", "dash", "zsh", "env", "gjs-console", "bwrap", "mono",
    ];
    let name = path.file_name().and_then(|name| name.to_str()).unwrap_or_default();
    RUNTIMES.contains(&name.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.' || c == '-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_program_behind_launchers() {
        let dir = std::env::temp_dir().join(format!("splitwire-program-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let dir = dir.canonicalize().unwrap();
        let file = |name: &str, text: &str| {
            let path = dir.join(name);
            std::fs::write(&path, text).unwrap();
            path
        };
        let program = file("firefox-bin", "\x7fELF…");
        let electron = file("electron39", "\x7fELF…");
        let runs = |path: &Path| resolve(path).unwrap();

        assert_eq!(runs(&program), Launch::Program(program.clone()));
        let link = dir.join("link");
        std::os::unix::fs::symlink(&program, &link).unwrap();
        assert_eq!(runs(&link), Launch::Program(program.clone()));

        let script = file("firefox", &format!("#!/bin/sh\n# exec /bin/true\nexec {} \"$@\"\n", program.display()));
        assert_eq!(runs(&script), Launch::Program(program.clone()));
        let quoted = file("app", &format!("#!/bin/sh\nif true; then\n  exec env X=1 no\nfi\nA=1 exec \"{}\" --flag\n", program.display()));
        assert_eq!(runs(&quoted), Launch::Program(program));

        // Electron runs many apps; one app's rule mustn't pick them all.
        let shared = file("obsidian", &format!("#!/bin/sh\nexec {} /usr/lib/obsidian/app.asar\n", electron.display()));
        assert_eq!(runs(&shared), Launch::Script);
        assert_eq!(runs(&file("tool", "#!/usr/bin/python\nimport sys\n")), Launch::Script);
        assert_eq!(runs(&file("notes.txt", "hello")), Launch::Other);
        assert!(resolve(&dir.join("missing")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn knows_shared_runtimes() {
        for path in ["/usr/lib/electron39/electron", "/usr/bin/python3.14", "/usr/bin/node", "/usr/lib/jvm/java-26/bin/java"] {
            assert!(is_shared_runtime(Path::new(path)), "{path}");
        }
        for path in ["/usr/lib/firefox/firefox", "/opt/visual-studio-code/code", "/usr/bin/nodejs-thing"] {
            assert!(!is_shared_runtime(Path::new(path)), "{path}");
        }
    }
}
