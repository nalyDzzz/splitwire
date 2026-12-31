## Install

### Windows

1. Download **`Splitwire_<version>_x64-setup.exe`** below.
2. Run it. Windows may show "Windows protected your PC" because the installer isn't code-signed yet. Click **More info → Run anyway**.
3. Approve the administrator prompt. Splitwire installs a small background service that runs the tunnel, so the app itself never needs admin rights.

Coming from TunnlTo or WireSock? Turn them off first, then import your `.conf`. Your `AllowedApps` / `DisallowedApps` lists carry over.

### Omarchy and Arch Linux

1. Download **`splitwire-<version>-1-x86_64.pkg.tar.zst`** below.
2. Install it: `sudo pacman -U ~/Downloads/splitwire-*.pkg.tar.zst`
3. Open Splitwire and choose **Turn on the service**. You'll be asked for your password once.

### Verify your download

With `SHA256SUMS.txt`, in PowerShell:

```powershell
Get-FileHash .\Splitwire_*_x64-setup.exe -Algorithm SHA256
```

or on Linux:

```sh
sha256sum --check --ignore-missing SHA256SUMS.txt
```
