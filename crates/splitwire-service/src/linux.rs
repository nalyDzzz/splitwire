//! Small safe wrappers over what the service needs from Linux.

use std::ffi::{c_char, c_int, c_uint};
use std::net::{IpAddr, SocketAddr};
use std::os::unix::net::UnixDatagram;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use ipnet::IpNet;
use splitwire_core::model::{AppRule, AppRuleKind, Tunnel};
use splitwire_core::program::{self, Launch};

#[link(name = "systemd")]
extern "C" {
    fn sd_uid_get_seats(uid: libc::uid_t, require_active: c_int, seats: *mut *mut *mut c_char) -> c_int;
}

/// Whether a package update replaced the program this process runs.
pub fn was_updated() -> bool {
    std::fs::read_link("/proc/self/exe").is_ok_and(|path| path.as_os_str().as_encoded_bytes().ends_with(b" (deleted)"))
}

pub fn is_elevated() -> bool {
    unsafe { libc::geteuid() == 0 }
}

/// Whether a user may control the service: root, and anyone logged in at this
/// machine (a login session on a seat, so with a screen and keyboard).
/// Accounts that only run daemons, and people logged in over SSH, can't.
pub fn may_control(uid: libc::uid_t) -> bool {
    // SAFETY: a null `seats` asks for the count only.
    uid == 0 || unsafe { sd_uid_get_seats(uid, 0, std::ptr::null_mut()) } > 0
}

/// Tells systemd the service is ready, when it was started by systemd.
pub fn notify_ready() {
    let Some(address) = std::env::var_os("NOTIFY_SOCKET") else { return };
    let sent = UnixDatagram::unbound().and_then(|socket| {
        let bytes = address.as_encoded_bytes();
        if let Some(name) = bytes.strip_prefix(b"@") {
            use std::os::linux::net::SocketAddrExt;
            socket.send_to_addr(b"READY=1", &std::os::unix::net::SocketAddr::from_abstract_name(name)?)
        } else {
            socket.send_to(b"READY=1", Path::new(&address))
        }
    });
    if let Err(error) = sent {
        tracing::warn!("couldn't tell systemd the service is ready: {error}");
    }
}

/// Makes the kernel ask a child to exit when the service dies, even if the
/// service is killed, so sing-box never outlives it. SIGTERM rather than
/// SIGKILL, so sing-box still removes its routes.
///
/// The kernel ties this to the thread that starts the child, so only call
/// from the async runtime's own threads, which live as long as the service.
pub fn exit_with_service(command: &mut std::process::Command) {
    let service = std::process::id();
    // SAFETY: only async-signal-safe calls between fork and exec.
    unsafe {
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            // The service may have died before the line above took effect.
            if libc::getppid() as u32 != service {
                return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
            }
            Ok(())
        });
    }
}

/// Asks a process to exit cleanly.
pub fn terminate(pid: u32) -> anyhow::Result<()> {
    // SAFETY: plain system call.
    if unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

/// The service's control group, like `system.slice/splitwire.service`, which
/// everything it starts shares.
pub fn control_group() -> anyhow::Result<String> {
    let text = std::fs::read_to_string("/proc/self/cgroup")?;
    parse_control_group(&text).ok_or_else(|| anyhow::anyhow!("the service isn't in a control group of its own"))
}

fn parse_control_group(text: &str) -> Option<String> {
    let path = text.lines().find_map(|line| line.strip_prefix("0::"))?.trim_matches('/');
    let valid = !path.is_empty() && !path.contains(['"', '\\']) && !path.chars().any(char::is_control);
    valid.then(|| path.to_string())
}

fn resolved_running() -> bool {
    Path::new("/run/systemd/resolve/io.systemd.Resolve").exists()
}

async fn resolvectl(args: &[&str]) -> Option<String> {
    let run = tokio::process::Command::new("resolvectl")
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(Duration::from_secs(5), run).await.ok()?.ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Waits until systemd-resolved sends lookups to the adapter. sing-box sets
/// that up in the background and doesn't say when it's done; until then,
/// lookups go to the normal network's DNS servers. Returns false if it
/// doesn't happen in time. True when there's nothing to wait for.
pub async fn wait_for_dns(interface: &str) -> bool {
    if !resolved_running() || !Path::new("/sys/class/net").join(interface).exists() {
        return true;
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        // "Link 5 (Splitwire): 198.18.0.2 …". The servers are set last.
        if let Some(text) = resolvectl(&["dns", interface]).await {
            if text.split_once("):").is_some_and(|(_, servers)| !servers.trim().is_empty()) {
                return true;
            }
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

/// Empties systemd-resolved's cache. Returns whether it worked.
pub async fn flush_dns_cache() -> bool {
    !is_elevated() || !resolved_running() || resolvectl(&["flush-caches"]).await.is_some()
}

/// DNS servers that apps query directly, without a local resolver such as
/// systemd-resolved in between.
pub fn plain_dns_servers() -> Vec<IpAddr> {
    parse_name_servers(&std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default())
}

fn parse_name_servers(resolv_conf: &str) -> Vec<IpAddr> {
    resolv_conf
        .lines()
        .filter_map(|line| line.trim().strip_prefix("nameserver"))
        .filter(|rest| rest.starts_with(char::is_whitespace))
        // Link-local IPv6 servers carry an interface: "fe80::1%wlan0".
        .filter_map(|rest| rest.split_whitespace().next()?.split('%').next()?.parse::<IpAddr>().ok())
        .filter(|ip| !ip.is_loopback() && !ip.is_unspecified())
        .collect()
}

/// Rules match the file a process really runs, but people (and scripts) name
/// programs by symlinks and launchers: `/usr/bin/python` runs `python3.14`,
/// `/usr/bin/firefox` starts `/usr/lib/firefox/firefox`, `/bin` is `/usr/bin`.
/// Adds a rule for the program each one leads to.
pub fn follow_launchers(tunnel: &mut Tunnel) {
    for rules in [&mut tunnel.routing.apps, &mut tunnel.routing.bypass_apps] {
        let real: Vec<AppRule> = rules.iter().filter_map(|rule| real_target(rule, &["/usr/local/bin", "/usr/bin"])).collect();
        for rule in real {
            if !rules.iter().any(|r| r.same_target(&rule)) {
                rules.push(rule);
            }
        }
    }
}

fn real_target(rule: &AppRule, bin_dirs: &[&str]) -> Option<AppRule> {
    let value = rule.value.trim();
    let (kind, path) = match rule.kind {
        AppRuleKind::Keyword => return None,
        AppRuleKind::Path | AppRuleKind::Folder => (rule.kind, PathBuf::from(value)),
        AppRuleKind::Name => {
            (AppRuleKind::Path, bin_dirs.iter().map(|dir| Path::new(dir).join(value)).find(|p| p.exists())?)
        }
    };
    let real = match program::resolve(&path) {
        Ok(Launch::Program(real)) => real,
        _ => std::fs::canonicalize(&path).ok()?,
    };
    if real == path || (rule.kind == AppRuleKind::Name && real.file_name() == path.file_name()) {
        return None;
    }
    Some(AppRule { kind, value: real.to_str()?.to_string(), path_hint: None })
}

// ---- Routing rules ----

/// Marks our rules, so they can be removed without knowing what they say.
const RULE_PROTOCOL: u8 = 157;
/// sing-box's own rules start here; lower numbers go first.
const ENGINE_RULES: u16 = 9000;

/// Routing rules that send destinations out the normal connection, past the
/// adapter: the tunnel's own packets to its server, which would otherwise go
/// back into the adapter for good, and Direct destinations. Removed when
/// dropped. If a crash leaves them behind they do no harm: they only say what
/// happens without an adapter anyway.
pub struct DirectRoutes(());

impl DirectRoutes {
    /// Lookups to `dns_servers` still go to the adapter, so the engine can
    /// answer them even when the server's network goes direct.
    pub fn add(server: Option<SocketAddr>, nets: &[IpNet], dns_servers: &[IpAddr]) -> anyhow::Result<Self> {
        Self::clear();
        let routes = Self(());
        for (family, ipv6) in [("-4", false), ("-6", true)] {
            let commands = direct_rules(server, nets, dns_servers, ipv6);
            if !commands.is_empty() {
                ip(&[family, "-batch", "-"], &commands)?;
            }
        }
        Ok(routes)
    }

    /// Removes the rules, including ones a killed service left behind.
    pub fn clear() {
        for family in ["-4", "-6"] {
            if let Err(error) = ip(&[family, "rule", "flush", "protocol", &RULE_PROTOCOL.to_string()], "") {
                tracing::debug!("couldn't remove routing rules: {error:#}");
            }
        }
    }
}

impl Drop for DirectRoutes {
    fn drop(&mut self) {
        Self::clear();
    }
}

/// Catches what the engine's adapter carried in the moment between a crash
/// and the kill switch's block: when the adapter vanishes, the kernel would
/// otherwise send its traffic out the normal connection at once. This is a
/// second adapter that nobody reads from, with a last-resort route next to
/// the engine's. It exists only as long as this process holds it open, so it
/// can't cut the machine off if the service crashes too.
pub struct KillSwitchNet(#[allow(dead_code)] std::fs::File);

impl KillSwitchNet {
    pub fn spread() -> anyhow::Result<Self> {
        use std::os::fd::AsRawFd;
        const NAME: &str = "SplitwireGuard";
        /// The routing table sing-box uses. Its own routes have low metrics.
        const ENGINE_TABLE: u16 = 2022;

        let device = std::fs::File::options().read(true).write(true).open("/dev/net/tun")?;
        // SAFETY: `ifreq` is plain data, large enough for the call, and the
        // name fits with its terminating zero.
        unsafe {
            let mut request: libc::ifreq = std::mem::zeroed();
            for (to, from) in request.ifr_name.iter_mut().zip(NAME.bytes()) {
                *to = from as c_char;
            }
            request.ifr_ifru.ifru_flags = (libc::IFF_TUN | libc::IFF_NO_PI) as i16;
            if libc::ioctl(device.as_raw_fd(), libc::TUNSETIFF as _, &request) != 0 {
                return Err(std::io::Error::last_os_error().into());
            }
        }
        ip(&["-batch", "-"], &format!("link set dev {NAME} addrgenmode none\nlink set dev {NAME} up\n"))?;
        for family in ["-4", "-6"] {
            let route = ["route", "add", "default", "dev", NAME, "metric", "50000", "table", &ENGINE_TABLE.to_string()].join(" ");
            ip(&[family, "-batch", "-"], &format!("{route}\n"))?;
        }
        Ok(Self(device))
    }
}

fn direct_rules(server: Option<SocketAddr>, nets: &[IpNet], dns_servers: &[IpAddr], ipv6: bool) -> String {
    use std::fmt::Write;
    let nets: Vec<&IpNet> = nets.iter().filter(|net| net.addr().is_ipv6() == ipv6).collect();
    let mut out = String::new();
    for server in dns_servers.iter().filter(|server| nets.iter().any(|net| net.contains(*server))) {
        let _ = writeln!(out, "rule add to {server} dport 53 goto {ENGINE_RULES} pref {} protocol {RULE_PROTOCOL}", ENGINE_RULES - 2);
    }
    // Only WireGuard's port: whatever else runs on the server may be meant for
    // the tunnel.
    if let Some(server) = server.filter(|server| server.is_ipv6() == ipv6) {
        let (ip, port) = (server.ip(), server.port());
        let _ = writeln!(out, "rule add to {ip} ipproto udp dport {port} lookup main pref {} protocol {RULE_PROTOCOL}", ENGINE_RULES - 1);
    }
    for net in nets {
        let _ = writeln!(out, "rule add to {net} lookup main pref {} protocol {RULE_PROTOCOL}", ENGINE_RULES - 1);
    }
    out
}

fn ip(args: &[&str], input: &str) -> anyhow::Result<()> {
    use std::io::Write;
    let mut child = std::process::Command::new("ip")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input.as_bytes())?;
    }
    let output = child.wait_with_output()?;
    anyhow::ensure!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr).trim());
    Ok(())
}

// ---- nftables ----

#[repr(C)]
struct NftContext {
    _opaque: [u8; 0],
}

#[link(name = "nftables")]
extern "C" {
    fn nft_ctx_new(flags: c_uint) -> *mut NftContext;
    fn nft_ctx_free(ctx: *mut NftContext);
    fn nft_ctx_buffer_error(ctx: *mut NftContext) -> c_int;
    fn nft_ctx_get_error_buffer(ctx: *mut NftContext) -> *const c_char;
    fn nft_run_cmd_from_buffer(ctx: *mut NftContext, buf: *const c_char) -> c_int;
}

/// libnftables lets programs we start inherit its connection. sing-box would
/// hold it open, and tables that belong to it would stay in place with it.
fn keep_from_children() {
    // SAFETY: only sets a flag, which everything Rust opens has already.
    unsafe { libc::close_range(3, c_uint::MAX, libc::CLOSE_RANGE_CLOEXEC as c_int) };
}

/// A connection to the kernel's packet filter. Tables created over it with
/// `flags owner` belong to it: the kernel removes them when it closes,
/// including when the service crashes or is killed.
pub struct Nftables(*mut NftContext);

// The context isn't tied to a thread, and `&mut self` rules out sharing.
unsafe impl Send for Nftables {}

impl Nftables {
    pub fn open() -> anyhow::Result<Self> {
        // SAFETY: the context is checked, and freed once, in `drop`.
        unsafe {
            let ctx = nft_ctx_new(0);
            anyhow::ensure!(!ctx.is_null(), "couldn't open nftables");
            nft_ctx_buffer_error(ctx);
            keep_from_children();
            Ok(Self(ctx))
        }
    }

    pub fn run(&mut self, commands: &str) -> anyhow::Result<()> {
        let commands = std::ffi::CString::new(commands)?;
        // SAFETY: both pointers are valid for the calls, and the error text
        // is copied before the context is used again.
        unsafe {
            let result = nft_run_cmd_from_buffer(self.0, commands.as_ptr());
            keep_from_children();
            if result != 0 {
                let error = nft_ctx_get_error_buffer(self.0);
                let text = if error.is_null() { Default::default() } else { std::ffi::CStr::from_ptr(error).to_string_lossy() };
                anyhow::bail!("nftables refused the rules: {}", text.trim());
            }
        }
        Ok(())
    }
}

impl Drop for Nftables {
    fn drop(&mut self) {
        unsafe { nft_ctx_free(self.0) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_control_group() {
        assert_eq!(parse_control_group("0::/system.slice/splitwire.service\n").as_deref(), Some("system.slice/splitwire.service"));
        assert_eq!(parse_control_group("1:cpu:/x\n0::/user.slice/a.scope\n").as_deref(), Some("user.slice/a.scope"));
        assert_eq!(parse_control_group("0::/\n"), None);
        assert_eq!(parse_control_group("0::/a\"; flush ruleset\n"), None);
    }

    #[test]
    fn finds_dns_servers_apps_query_directly() {
        let servers = parse_name_servers(
            "# comment\nnameserver 192.168.1.1\nnameserver\tfe80::1%wlan0\noptions edns0\nnameserverx 9.9.9.9\nnameserver bad\n",
        );
        assert_eq!(servers, ["192.168.1.1".parse::<IpAddr>().unwrap(), "fe80::1".parse().unwrap()]);
        // systemd-resolved's stub: it sends lookups to the adapter itself.
        assert!(parse_name_servers("nameserver 127.0.0.53\nsearch lan\n").is_empty());
    }

    #[test]
    fn direct_destinations_become_routing_rules() {
        let nets = ["192.168.0.0/16".parse().unwrap(), "2001:db8::/32".parse().unwrap()];
        let servers = ["192.168.1.1".parse().unwrap(), "9.9.9.9".parse().unwrap()];
        assert_eq!(
            direct_rules(None, &nets, &servers, false),
            "rule add to 192.168.1.1 dport 53 goto 9000 pref 8998 protocol 157\n\
             rule add to 192.168.0.0/16 lookup main pref 8999 protocol 157\n"
        );
        assert_eq!(direct_rules(None, &nets, &servers, true), "rule add to 2001:db8::/32 lookup main pref 8999 protocol 157\n");
        assert_eq!(direct_rules(None, &nets[..1], &servers, true), "");
    }

    #[test]
    fn the_tunnels_own_packets_skip_the_adapter() {
        let v4 = Some("203.0.113.10:51820".parse().unwrap());
        assert_eq!(
            direct_rules(v4, &[], &[], false),
            "rule add to 203.0.113.10 ipproto udp dport 51820 lookup main pref 8999 protocol 157\n"
        );
        assert_eq!(direct_rules(v4, &[], &[], true), "");
        let v6 = Some("[2001:db8::1]:51820".parse().unwrap());
        assert_eq!(
            direct_rules(v6, &[], &[], true),
            "rule add to 2001:db8::1 ipproto udp dport 51820 lookup main pref 8999 protocol 157\n"
        );
    }

    #[test]
    fn follows_symlinks_and_launchers_to_the_real_program() {
        let dir = std::env::temp_dir().join(format!("splitwire-links-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        let dir = dir.canonicalize().unwrap();
        for file in ["python3.14", "node"] {
            std::fs::write(dir.join(file), "").unwrap();
        }
        std::os::unix::fs::symlink("../python3.14", dir.join("bin/python")).unwrap();
        std::os::unix::fs::symlink("../node", dir.join("bin/node")).unwrap();
        let bin = dir.join("bin");
        let target = |kind, value: &str| {
            let rule = AppRule { kind, value: value.into(), path_hint: None };
            real_target(&rule, &[bin.to_str().unwrap()]).map(|r| (r.kind, r.value))
        };
        let python = Some((AppRuleKind::Path, dir.join("python3.14").to_str().unwrap().to_string()));

        assert_eq!(target(AppRuleKind::Name, "python"), python);
        assert_eq!(target(AppRuleKind::Path, bin.join("python").to_str().unwrap()), python);
        // A launcher script's program, wherever it's installed.
        std::fs::write(dir.join("real-app"), "\x7fELF").unwrap();
        std::fs::write(bin.join("app"), format!("#!/bin/sh\nexec {}\n", dir.join("real-app").display())).unwrap();
        let app = Some((AppRuleKind::Path, dir.join("real-app").to_str().unwrap().to_string()));
        assert_eq!(target(AppRuleKind::Name, "app"), app);
        assert_eq!(target(AppRuleKind::Path, bin.join("app").to_str().unwrap()), app);
        // Same name either way: the rule already matches.
        assert_eq!(target(AppRuleKind::Name, "node"), None);
        assert_eq!(target(AppRuleKind::Name, "missing"), None);
        assert_eq!(target(AppRuleKind::Path, dir.join("node").to_str().unwrap()), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
