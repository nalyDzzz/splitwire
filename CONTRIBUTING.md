# Contributing

Thanks for helping out. Bug reports, fixes, UI polish and new VPN types are all welcome.

## Setup

You need Rust (stable), Node 22+ and pnpm, on either:

- **Windows 10/11**, with Rust's MSVC toolchain.
- **Omarchy or Arch Linux**, with the libraries the app and service use:

  ```sh
  sudo pacman -S --needed base-devel rust nodejs pnpm webkit2gtk-4.1 gtk3 libayatana-appindicator nftables polkit
  ```

```sh
pnpm install
pnpm fetch:engine      # pinned, checksum-verified sing-box into vendor/
```

### Working on the UI only

```sh
pnpm dev:web           # http://localhost:1420, backed by an in-memory mock
```

No Rust and no admin rights needed. The mock lives in `apps/desktop/src/lib/mock.ts`.

URL switches:

- `?service=notInstalled|stopped|unreachable` shows the service states.
- `?empty` starts with no tunnels.
- `?connect=work` connects on load.
- `?health=failing` shows a tunnel that's up but passing no traffic.
- `?update` offers a newer release; `?update=fail` makes installing it fail.
- `?drop` drops the tunnel a few seconds after it connects, so you can see reconnecting. `home` has the kill switch on; `work` doesn't. `splitwireMock.drop()` in the console drops it on demand.
- `?platform=windows|linux` shows that system's wording and window buttons.
- `?theme=ember|tokyo|latte|mono|matrix` applies an Omarchy theme's colors.
- `?update=system` shows Settings as if the system's package manager handled updates.
- Connecting to `lab` always fails, so you can see the error state.
- `work` has `corp.example.com` as a tunnel domain, so Postman and Remote Desktop use the tunnel without being selected. `lab` has a tunnel domain but no DNS server.

### Running the real thing

```sh
# Terminal 1 (Windows: "Run as administrator"; Linux: asks for your password):
pnpm service           # the background service, in the console

# Terminal 2, normal:
pnpm dev               # the Tauri app with hot reload
```

Turn off other split-tunneling tools (TunnlTo, WireSock) while testing. If Splitwire is installed on your Linux machine, stop its service first: `sudo systemctl stop splitwire`.

## Layout

| Path | What |
|---|---|
| `crates/splitwire-core` | Tunnel model, `.conf` import/export, sing-box config generation, IPC types |
| `crates/splitwire-service` | The privileged service: named pipe or socket server, sing-box supervisor, kill switch, stats, health probe. `win.rs`, `linux.rs` and `systemd.rs` hold what differs per system |
| `apps/desktop/src-tauri` | Tauri host: tunnel storage, process list and icons, tray, commands, and on Linux the command line and Omarchy theme |
| `apps/desktop/src` | React UI |
| `install.sh` | The one-line installer for Omarchy and Arch Linux |
| `packaging/` | systemd unit, polkit policy, launcher entry and `PKGBUILD` for Linux |
| `tests/linux` | End-to-end tests of the installed Linux package, and of `install.sh` |
| `scripts/` | Engine download, installer and package builds, version bump |

The UI talks to Rust only through `apps/desktop/src/lib/api.ts`. Its types (`src/lib/types.ts`) mirror the Rust ones, so change both together.

## Before opening a PR

```sh
pnpm test              # Rust tests, including a real WireGuard handshake end to end
pnpm check             # clippy + TypeScript
```

CI runs the same checks on Windows and Arch Linux. On Windows, the kill switch's firewall test needs an elevated terminal, so it's skipped by default. Run it with `cargo test -p splitwire-service -- --ignored wfp`; while it runs (about 3 seconds), new connections from every app are blocked. If you change how the engine config is generated, add a case to `sing_box_accepts_generated_configs` in `crates/splitwire-core/src/singbox.rs`. It runs every generated config through the real `sing-box check`.

### Real tunnels on Linux

`tests/linux/e2e.py` tests the installed package with real routing: apps, domains, DNS, the local network, crashes and the kill switch. It replaces the machine's routes, so run it in a container, which needs Docker:

```sh
pnpm build
sudo tests/linux/run.sh target/arch/splitwire-*.pkg.tar.zst               # everything
sudo tests/linux/run.sh target/arch/splitwire-*.pkg.tar.zst kill_switch   # one test
```

CI runs all of it. Run it yourself when you change routing, DNS or the kill switch on Linux.

## Building the package

`pnpm build` makes the installer on Windows, and on Arch Linux or Omarchy a pacman package in `target/arch/` from your working tree, uncommitted changes included. Install it with `sudo pacman -U`.

`packaging/arch/PKGBUILD` also works by itself: run `makepkg` next to it, and it builds the tagged release from GitHub.

## Releasing

1. Run `node scripts/bump-version.mjs 0.2.0`, then `cargo check` to refresh `Cargo.lock`.
2. Commit, then `git tag v0.2.0 && git push && git push --tags`.
3. The **Release** workflow:
   - builds the Windows installer and the Arch package;
   - signs both for the in-app updater, and the package for pacman;
   - writes `latest.json`, and the package list for the pacman repository;
   - publishes everything with checksums and generated notes.

   Tags with a suffix (`v0.2.0-beta.1`) are published as prereleases. Prereleases aren't offered as in-app updates, because the app reads `releases/latest/download/latest.json`. pacman reads its package list from the same place, so they aren't offered as system updates either.

### The update signing key

In-app updates are verified against the public key in `apps/desktop/src-tauri/tauri.conf.json` (`plugins.updater.pubkey`).

The matching private key lives in the repository secrets `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`. Keep an offline backup of both, for example in a password manager. If the key is lost, existing installs can't be updated in-app any more; users would have to reinstall by hand.

### The pacman signing key

`install.sh` sets up a pacman repository that is simply the latest GitHub release: `packaging/arch/repository.sh` makes its files. pacman verifies them against the public key in `install.sh`.

The matching private key is the repository secret `PACMAN_SIGNING_KEY`. Keep an offline backup of it too. If it's lost or replaced, everyone who used `install.sh` has to run the new one before their system updates work again.

After changing `install.sh` or `repository.sh`, run `tests/linux/install.sh` in a container, as it explains at the top. CI runs it too.

### Testing updates locally

Build a debug app that points at a local manifest and stops after verifying the download:

```powershell
$env:SPLITWIRE_UPDATE_ENDPOINT = "http://127.0.0.1:8787/latest.json"
$env:SPLITWIRE_UPDATE_DRY_RUN = "1"   # download + verify, but don't install
pnpm --filter splitwire-desktop tauri dev --config dev-updater.json
```

`dev-updater.json` needs these settings:

```json
{
  "identifier": "dev.splitwire.updatertest",
  "plugins": { "updater": { "dangerousInsecureTransportProtocol": true } }
}
```

- The separate identifier lets it run next to an installed copy.
- `dangerousInsecureTransportProtocol` allows plain HTTP.

Make the manifest with `tauri signer sign --app-version <v>` and `scripts/updater-manifest.mjs`, then serve its folder over HTTP.

On Linux, a development build never offers updates, because only an installed package updates itself. To test there, put those settings (and your own `pubkey`) in `tauri.conf.json`, build and install two versions of the package, and start the older one with `SPLITWIRE_UPDATE_ENDPOINT` set.

## Upgrading sing-box

Update `VERSION` and the checksums in `scripts/fetch-sing-box.mjs` (the digests of the release's Windows `.zip` and Linux `.tar.gz` files), run `pnpm fetch:engine --force`, then `pnpm test`.
