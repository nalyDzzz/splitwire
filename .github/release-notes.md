## Install

### Windows

1. Download **`Splitwire_<version>_x64-setup.exe`** below.
2. Run it. Windows may show "Windows protected your PC" because the installer isn't code-signed yet. Click **More info → Run anyway**.
3. Approve the administrator prompt. Splitwire installs a small background service that runs the tunnel, so the app itself never needs admin rights.

Coming from TunnlTo or WireSock? Turn them off first, then import your `.conf`. Your `AllowedApps` / `DisallowedApps` lists carry over.

### Omarchy and Arch Linux

1. Run this in a terminal:

   ```sh
   curl -fsSL https://raw.githubusercontent.com/nalyDzzz/splitwire/main/install.sh | bash
   ```

2. Open Splitwire and choose **Turn on the service**. You'll be asked for your password.

New versions then arrive with your system updates. To install it by hand instead, download only **`splitwire-<version>-1-x86_64.pkg.tar.zst`** below and run `sudo pacman -U ~/Downloads/splitwire-*.pkg.tar.zst`. The `.sig` and `splitwire.*` files are for pacman.

### Verify your download

With `SHA256SUMS.txt`, in PowerShell:

```powershell
Get-FileHash .\Splitwire_*_x64-setup.exe -Algorithm SHA256
```

or on Linux:

```sh
sha256sum --check --ignore-missing SHA256SUMS.txt
```
