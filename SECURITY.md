# Security

Splitwire runs a privileged background service, so security reports matter a lot.

## Reporting a vulnerability

Please **don't open a public issue**. Use GitHub's private reporting instead: **Security → Report a vulnerability** on this repository. Include steps to reproduce and the version you tested. You'll get a reply as soon as possible.

## How Splitwire is meant to be safe

- **Small privileged surface.** Only `splitwire-service` runs with full rights: as SYSTEM on Windows, and as root on Linux, where systemd limits it to networking and to seeing which app owns a connection. The app runs as the signed-in user.
- **Restricted access.** On Windows, the service's named pipe accepts SYSTEM, Administrators and interactive users only. Network logons are refused. On Linux, its socket accepts root and people logged in at the machine itself. Daemon accounts, and people connected only over SSH, are refused.
- **No raw engine config from clients.** Clients send a typed, validated tunnel description, and the service generates the sing-box config itself, so a client can't make sing-box read or write arbitrary files.
- **Keys stay off disk.** Private keys reach sing-box over stdin, never in a file. On Windows, saved tunnels are encrypted with DPAPI for the user's account. On Linux they're **not encrypted**: like SSH keys, they're in a file only that user can read (`~/.local/share/dev.splitwire.desktop`). Disk encryption, which Omarchy sets up by default, protects them on a lost or stolen computer.
- **Engine API locked down.** sing-box's local stats API listens on a random localhost port with a random per-session secret.
- **No orphaned engine.** sing-box can't outlive the service: it runs inside a kill-on-close job object on Windows, and the kernel kills it with its parent on Linux.
- **The kill switch can't lock you out.** Its rules belong to the service, so the system removes them as soon as it stops or crashes: they're in a dynamic Windows Filtering Platform session on Windows, and in an nftables table with an owner on Linux.
- **Signed updates.** In-app updates are checked against the public key built into the app before the installer or package manager runs. Installing one takes administrator approval, or your password on Linux, where the file is checked once more after you've entered it. Signatures are bound to their version, so a manifest can't pair a new version number with an old (or different) installer.
- **Signed packages on Linux.** `install.sh` has pacman trust one key, the project's, and pacman refuses packages from Splitwire's repository that aren't signed with it.

Anything that breaks one of these is a vulnerability worth reporting.
