//! Running the service installer with admin rights (shows a UAC prompt, or
//! the desktop's polkit prompt on Linux).

use std::path::Path;

#[cfg(windows)]
pub fn run_elevated(exe: &Path, args: &[&str]) -> anyhow::Result<()> {
    use anyhow::{bail, Context};
    use windows::core::{w, HSTRING, PCWSTR};
    use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, WAIT_OBJECT_0};
    use windows::Win32::System::Threading::{GetExitCodeProcess, WaitForSingleObject, INFINITE};
    use windows::Win32::UI::Shell::{ShellExecuteExW, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW};
    use windows::Win32::UI::WindowsAndMessaging::SW_HIDE;

    let file = HSTRING::from(exe.as_os_str());
    let params = HSTRING::from(args.join(" "));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    unsafe {
        if let Err(error) = ShellExecuteExW(&mut info) {
            let error: windows::core::Error = error;
            if error.code() == ERROR_CANCELLED.to_hresult() {
                bail!("The administrator prompt was cancelled");
            }
            return Err(error).context("couldn't start the service installer");
        }
        if info.hProcess.is_invalid() {
            bail!("couldn't start the service installer");
        }
        let waited = WaitForSingleObject(info.hProcess, INFINITE);
        let mut code = 1u32;
        let _ = GetExitCodeProcess(info.hProcess, &mut code);
        let _ = CloseHandle(info.hProcess);
        if waited != WAIT_OBJECT_0 || code != 0 {
            bail!("The service installer failed (exit code {code}). See the service log for details.");
        }
    }
    Ok(())
}

#[cfg(unix)]
pub fn run_elevated(exe: &Path, args: &[&str]) -> anyhow::Result<()> {
    use anyhow::{bail, Context};

    let output = std::process::Command::new("pkexec").arg(exe).args(args).output().context("couldn't run pkexec (is polkit installed?)")?;
    match output.status.code() {
        Some(0) => Ok(()),
        // The prompt was dismissed.
        Some(126) => bail!("The administrator prompt was cancelled"),
        // Wrong password, or nothing on this desktop can show the prompt.
        Some(127) => bail!("Permission wasn't given. You can also run this in a terminal: sudo {} {}", exe.display(), args.join(" ")),
        _ => {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let reason = stderr.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or("no details");
            bail!("{}", reason.trim().trim_start_matches("error: "))
        }
    }
}
