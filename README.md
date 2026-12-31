<div align="center">

<img src="apps/desktop/src-tauri/icons/128x128@2x.png" width="96" alt="Splitwire icon" />

# Splitwire

**Per-app split tunneling for WireGuard on Windows, Omarchy and Arch Linux.**
Choose which apps go through your VPN. Everything else stays on your normal connection.

[![CI](https://github.com/nalyDzzz/splitwire/actions/workflows/ci.yml/badge.svg)](https://github.com/nalyDzzz/splitwire/actions/workflows/ci.yml)
[![Latest release](https://img.shields.io/github/v/release/nalyDzzz/splitwire?include_prereleases&label=download)](https://github.com/nalyDzzz/splitwire/releases/latest)
[![License: GPL-3.0](https://img.shields.io/badge/license-GPL--3.0-blue)](LICENSE)

<img src="docs/screenshots/connected.png" width="820" alt="Splitwire connected, with dev tools on the tunnel and everything else direct" />

</div>

## Why

WireGuard on its own can only split traffic by IP address. Splitwire splits it by **app**:

- Send your IDE, database tools and terminals through the work VPN.
- Keep games, calls and streaming on your normal connection.
- Or tunnel everything except a few apps.

It's free and open source, a replacement for tools like TunnlTo.

## Features

- **Pick apps visually.** Choose from running programs with their real icons, or match by program name, exact path, a whole folder, or a keyword.
- **Two modes.** Only the selected apps use the tunnel, or every app except a bypass list.
- **Tunnel domains.** Send chosen domains, like `corp.example.com`, through the tunnel whichever app opens them, and look them up with the tunnel's DNS. Internal sites work in your normal browser while the rest of its traffic stays direct.
- **See it working.**
  - Live upload and download per route.
  - A live connection list showing which app went where.
  - A health check that proves traffic actually gets through the tunnel, not just that it's "connected".
- **Stays connected.** If the tunnel drops, Splitwire brings it back on its own. With the kill switch on, the tunnel's apps are blocked until it's back instead of falling back to your normal connection.
- **Imports your existing configs.** Standard WireGuard `.conf` files, plus TunnlTo/WireSock `AllowedApps`, `DisallowedApps` and `DisallowedIPs`. Search domains in `DNS` become tunnel domains.
- **Lives in the tray.** Connect, disconnect, launch at login, and auto-connect.
- **At home on Omarchy.** Takes its colors from your theme, and changes with it. `splitwire toggle` puts your tunnel on a key.
- **Updates itself.** When a new release is out, an update button appears; one click installs it and reconnects your tunnel. Updates are signed and verified before they run.
- **Secure by design.** The app runs without admin rights; a small background service does the privileged work. On Windows, saved tunnels are encrypted with DPAPI; on Linux, only your user can read them. See [SECURITY.md](SECURITY.md).

<p align="center">
  <img src="docs/screenshots/app-picker.png" width="49%" alt="App picker with running programs" />
  <img src="docs/screenshots/connections.png" width="49%" alt="Live connections by app and route" />
</p>

## Install

### Windows

1. Download `Splitwire_<version>_x64-setup.exe` from the [latest release](https://github.com/nalyDzzz/splitwire/releases/latest).
2. Run it. Windows SmartScreen may warn because the installer isn't code-signed yet. Click **More info → Run anyway**.
3. Approve the admin prompt. It installs the background service that runs your tunnels.

Requires Windows 10 or 11 (x64).

### Omarchy and Arch Linux

1. Run this in a terminal:

   ```sh
   curl -fsSL https://raw.githubusercontent.com/nalyDzzz/splitwire/main/install.sh | bash
   ```

2. Open Splitwire and choose **Turn on the service**. You'll be asked for your password.

[The script](install.sh) adds Splitwire's signed package repository to pacman and installs it from there, so new versions arrive with your normal system updates. If you installed Splitwire from a downloaded package, run it to switch.

To remove Splitwire, run `sudo pacman -R splitwire`, then delete the `[splitwire]` section from `/etc/pacman.conf`.

**Without adding a repository:** download `splitwire-<version>-1-x86_64.pkg.tar.zst` from the [latest release](https://github.com/nalyDzzz/splitwire/releases/latest) and install it with `sudo pacman -U ~/Downloads/splitwire-*.pkg.tar.zst`. Splitwire then updates itself like it does on Windows: it downloads and verifies the new package, and pacman installs it after you enter your password.

<p align="center">
  <img src="docs/screenshots/omarchy-tokyo-night.png" width="49%" alt="Splitwire in Omarchy's Tokyo Night theme" />
  <img src="docs/screenshots/omarchy-catppuccin-latte.png" width="49%" alt="Splitwire in Omarchy's Catppuccin Latte theme" />
</p>

**On other distributions** there's no package yet. Splitwire needs systemd, nftables, polkit and WebKitGTK 4.1. To build and install it yourself, follow `build()` in the [PKGBUILD](packaging/arch/PKGBUILD), then run [install.sh](packaging/linux/install.sh). Only Arch Linux is tested.

### Coming from TunnlTo or WireSock

1. Turn them off first, so the two tools don't fight over your traffic.
2. In Splitwire, choose **Import .conf file**. TunnlTo keeps the tunnel you used last at `%LOCALAPPDATA%\TunnlTo\tunnel.conf`.
3. Your app lists carry over. Splitwire flags apps that are in both lists.

## From the terminal

On Linux, `splitwire` also works as a command:

```sh
splitwire connect [tunnel]      # the one you used last, unless you name one
splitwire disconnect
splitwire toggle [tunnel]
splitwire status [--json]       # --json for scripts and status bars
```

To toggle your tunnel with a key on Omarchy, and see the result as a notification, add this to `~/.config/hypr/bindings.lua`:

```lua
o.bind("SUPER + SHIFT + V", "Toggle VPN", [[omarchy-notification-send Splitwire "$(splitwire toggle 2>&1)"]])
```

A tunnel started this way doesn't need the app open. It stays up until you disconnect it, or quit the app from its tray icon.

## How it works

```
┌────────────────────────┐   named pipe    ┌──────────────────────────┐
│ Splitwire app          │   or socket     │ splitwire-service        │
│ Tauri + React          │  (JSON, local   │ Windows service, SYSTEM  │
│ runs as you, no admin  │   users only)   │ or systemd unit, root    │
│ stores your tunnels    │ ──────────────► │ generates engine config  │
│                        │                 │ supervises sing-box      │
└────────────────────────┘                 └────────────┬─────────────┘
                                                        │ config on stdin
                                           ┌────────────▼─────────────┐
                                           │ sing-box                 │
                                           │ TUN adapter captures     │
                                           │ traffic; route rules     │
                                           │ match the process path:  │
                                           │  tunneled → WireGuard    │
                                           │  other apps → direct     │
                                           └──────────────────────────┘
```

The engine is [sing-box](https://github.com/SagerNet/sing-box), pinned and checksum-verified.

A connection goes through the tunnel when all of these hold:

1. It's in scope: all apps are, or its app is one of the selected apps, or it goes to one of the tunnel domains.
2. Its app isn't on the bypass list.
3. Its destination is inside the peer's `AllowedIPs`.
4. Its destination isn't a Direct destination (an address, range or hostname).

Bypass always wins. Direct destinations are left out of the adapter's routes, so your system sends them out your normal connection and the engine never touches them. Hostnames are looked up when the tunnel connects and every two minutes after. When one gets a new address, the engine restarts to leave that out too, at most once every 10 minutes. If the tunnel has no IPv6 address, tunneled apps' IPv6 traffic is refused rather than leaked, so they fall back to IPv4.

The engine recognizes a tunnel domain from the connection itself (the site name in an HTTPS or HTTP request), or from the DNS lookup the app made before connecting, since every lookup passes through the engine while a tunnel is up.

## Good to know

- **DNS is set per tunnel, not per app.** Your system resolves names for every app in one service, so lookups can't be split per app. Each tunnel either uses your normal DNS or sends every lookup through the tunnel. Tunnel domains are the exception: their lookups go to the tunnel's DNS server either way.
- **Tunnel domains are recognized by name.** For web traffic the name is in the request. For anything else, like SSH or a database, Splitwire relies on the app's DNS lookup. Splitwire clears the system's DNS cache whenever its engine starts, so names get looked up again. Apps that do their own encrypted DNS (DNS over HTTPS), or keep an address in memory across a reconnect, are only recognized for web traffic.
- **Local network traffic stays local.** Addresses on your own subnet don't go through the tunnel.
- **Peer-to-peer apps may need a direct destination.** The system can't route by app, so direct traffic from other apps, including Always direct apps, still passes through Splitwire's adapter. Most apps can't tell. Apps that connect peer to peer, like RustDesk, can: they see the adapter's address as their own and fail to connect. Add their server's address or hostname under Direct destinations, which skips the adapter entirely. A hostname keeps working when its address changes, like a home server on dynamic DNS.
- **Other VPN clients.** Keep other VPNs disconnected while Splitwire is connected. Having them installed is fine.
- **The tray icon matters.** Quitting Splitwire disconnects the tunnel, so nothing keeps routing your traffic without you seeing it.
- **The kill switch blocks everything for a moment.** While the engine itself restarts (a second or two), it blocks all traffic, not only the tunnel's apps. Disconnecting always stops it blocking.

On Linux, also:

- **Rules match the program that runs.** Many Linux apps start through a script or a shared runtime. Splitwire follows launcher scripts to the real program where it can, and tells you when it can't: open the app, then add it from the running apps.
- **Some apps share one program.** Apps built on the system's Electron all run as the same `electron`, and Python apps as `python3`, so a rule for one covers the others too. The same goes for web apps, which run as part of your browser.
- **Containers and virtual machines** make their own connections, which don't belong to an app Splitwire can see. In "Only selected apps" they go direct, and in "All apps" they use the tunnel.

## Privacy

Splitwire has no telemetry and collects nothing about you. Apart from your own tunnel traffic, it makes only two kinds of network request, and you can turn both off:

| What | Where | When | Turn off |
|---|---|---|---|
| Update check | `github.com` (this repo's releases) | Shortly after start, then every few hours | Settings → Updates |
| Tunnel health check | `cp.cloudflare.com`, through your tunnel | Every 30 s while connected | Settings → Privacy |

Installed from a package repository on Linux, Splitwire leaves updates to the system and doesn't check for them itself.

The bundled sing-box engine runs locally, and its control API only listens on your own machine.

## Code signing policy

- **Built from source.** Every release installer and package is built by [GitHub Actions](.github/workflows/release.yml) from this repository's source, with a pinned, checksum-verified sing-box.
- **Not Authenticode-signed yet.** The Windows installers have no Windows publisher signature, so SmartScreen warns.
- **Signed packages.** The pacman repository's packages and package list are signed with the project's PGP key, `982A ECCC 111C C226 1848 5E1F 33ED B104 DADD 0592`.
- **Signed updates.** In-app updates are signed with the project's update key and verified against the public key built into the app. Each signature is bound to its version, so a tampered or replayed release is refused.
- **Team:** [@nalyDzzz](https://github.com/nalyDzzz) is the committer, reviewer and release approver.

## Development

See [CONTRIBUTING.md](CONTRIBUTING.md). The short version:

```sh
pnpm install && pnpm fetch:engine
pnpm dev:web     # UI only, in a browser, with demo data
pnpm service     # the background service (Windows: in an elevated terminal)
pnpm dev         # the full app
pnpm test        # includes a real WireGuard handshake end to end
pnpm build       # the installer, or the Arch package
```

## Roadmap

- Several tunnels at once, each with its own apps
- OpenVPN and OpenConnect tunnels (sing-box already ships both)
- Signed installer (no more SmartScreen warning)
- Packages for more Linux distributions
- A slimmer engine build (the stock sing-box is ~80 MB unpacked)

## License

[GPL-3.0-or-later](LICENSE). Splitwire bundles [sing-box](https://github.com/SagerNet/sing-box) (GPL-3.0); its license ships with every download.
