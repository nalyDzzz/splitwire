//! The tunnel model: what the UI edits, what gets saved, and what the service runs.
//!
//! Serialized as camelCase JSON; `apps/desktop/src/lib/types.ts` mirrors these types.

use std::net::IpAddr;

use ipnet::IpNet;
use serde::{Deserialize, Serialize};

use crate::keys;

/// The operating system the engine runs on. Executable paths look different
/// on each, so app rules match differently. A parameter rather than `cfg` so
/// both are tested everywhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Windows,
    Linux,
}

impl Platform {
    pub const fn current() -> Self {
        if cfg!(windows) {
            Platform::Windows
        } else {
            Platform::Linux
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tunnel {
    pub id: String,
    pub name: String,
    pub interface: Interface,
    pub peer: Peer,
    #[serde(default)]
    pub routing: Routing,
}

/// The local side of the WireGuard tunnel (`[Interface]` in a `.conf`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Interface {
    pub private_key: String,
    pub addresses: Vec<IpNet>,
    #[serde(default)]
    pub dns: Vec<IpAddr>,
    #[serde(default)]
    pub mtu: Option<u16>,
}

/// The remote side of the WireGuard tunnel (`[Peer]` in a `.conf`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Peer {
    pub public_key: String,
    #[serde(default)]
    pub preshared_key: Option<String>,
    /// `host:port`, `ip:port` or `[ipv6]:port`.
    pub endpoint: String,
    /// Destinations that go through the tunnel. Usually `0.0.0.0/0` and `::/0`.
    pub allowed_ips: Vec<IpNet>,
    #[serde(default)]
    pub persistent_keepalive: Option<u16>,
}

/// Which traffic goes through the tunnel.
///
/// A connection is tunneled when it's in scope (its app is every app or one
/// of `apps`, or its destination is one of `domains`), its app is not in
/// `bypass_apps`, its destination is inside the peer's allowed IPs, and its
/// destination is not in `bypass_ips` or `bypass_hosts`. Bypass rules always
/// win.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Routing {
    pub app_mode: AppMode,
    /// Apps to tunnel when `app_mode` is [`AppMode::Selected`].
    pub apps: Vec<AppRule>,
    /// Apps that never use the tunnel.
    pub bypass_apps: Vec<AppRule>,
    /// Destinations that never use the tunnel.
    pub bypass_ips: Vec<IpNet>,
    /// Hostnames whose addresses never use the tunnel. The service looks them
    /// up when it connects and every few minutes while connected, and treats
    /// their addresses like `bypass_ips`. Meant for names whose addresses
    /// rarely change, like a home server on dynamic DNS.
    pub bypass_hosts: Vec<String>,
    /// Domains, and their subdomains, that use the tunnel whichever app
    /// connects to them. Their lookups go to the tunnel's DNS server, if it
    /// has one, even when `dns_mode` is [`DnsMode::System`].
    pub domains: Vec<String>,
    pub dns_mode: DnsMode,
    /// While the tunnel is down and the service is bringing it back, block
    /// the traffic that would have used it instead of letting it go direct.
    pub kill_switch: bool,
}

impl Default for Routing {
    fn default() -> Self {
        Self {
            app_mode: AppMode::Selected,
            apps: Vec::new(),
            bypass_apps: Vec::new(),
            bypass_ips: Vec::new(),
            bypass_hosts: Vec::new(),
            domains: Vec::new(),
            dns_mode: DnsMode::System,
            kill_switch: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AppMode {
    /// Every app uses the tunnel, except bypassed ones.
    All,
    /// Only the listed apps use the tunnel.
    Selected,
}

/// Where DNS lookups go. The system resolves names for every app in one
/// service (the DNS client on Windows, systemd-resolved on Linux), so this
/// can't be decided per app. [`Routing::domains`] are the
/// exception: they always use the tunnel's DNS.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DnsMode {
    /// Use the DNS servers of the normal network connection.
    System,
    /// Send every lookup to the tunnel's DNS servers, through the tunnel.
    Tunnel,
}

/// Matches processes by their executable.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppRule {
    pub kind: AppRuleKind,
    pub value: String,
    /// Full path of an executable this rule was created from. Only used to
    /// show an icon; never used for matching.
    #[serde(default)]
    pub path_hint: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AppRuleKind {
    /// Exact executable name, e.g. `node.exe` or `node` (`.exe` is optional).
    Name,
    /// Exact executable path, e.g. `C:\Tools\node.exe` or `/usr/bin/node`.
    Path,
    /// Every executable inside a folder, including subfolders.
    Folder,
    /// Executable name contains this text, e.g. `docker`.
    Keyword,
}

impl AppRule {
    pub fn name(value: impl Into<String>) -> Self {
        Self { kind: AppRuleKind::Name, value: value.into(), path_hint: None }
    }

    /// Regular expression (Go RE2 syntax) matched against the full process
    /// path, as sing-box's `process_path_regex` expects.
    ///
    /// Windows paths match case-insensitively. On Linux, paths and folders are
    /// case-sensitive like the file system, but names and keywords aren't, so
    /// "firefox" and "Firefox" both work.
    pub fn to_path_regex(&self, platform: Platform) -> String {
        let value = escape_regex(&normalize_rule_value(platform, self.kind, &self.value));
        match (platform, self.kind) {
            (Platform::Windows, AppRuleKind::Name) => format!(r"(?i)(?:^|\\){value}\.exe$"),
            (Platform::Windows, AppRuleKind::Path) => format!(r"(?i)^{value}$"),
            (Platform::Windows, AppRuleKind::Folder) => format!(r"(?i)^{value}\\"),
            (Platform::Windows, AppRuleKind::Keyword) => format!(r"(?i)(?:^|\\)[^\\]*{value}[^\\]*$"),
            // Linux adds " (deleted)" to the path of a running program whose
            // file was replaced, which every package update does. Its rules
            // must keep matching until it's restarted.
            (Platform::Linux, AppRuleKind::Name) => format!(r"(?i)(?:^|/){value}(?: \(deleted\))?$"),
            (Platform::Linux, AppRuleKind::Path) => format!(r"^{value}(?: \(deleted\))?$"),
            (Platform::Linux, AppRuleKind::Folder) => format!(r"^{value}/"),
            (Platform::Linux, AppRuleKind::Keyword) => format!(r"(?i)(?:^|/)[^/]*{value}[^/]*$"),
        }
    }

    /// Whether two rules match the same thing.
    pub fn same_target(&self, other: &AppRule) -> bool {
        let platform = Platform::current();
        let a = normalize_rule_value(platform, self.kind, &self.value);
        let b = normalize_rule_value(platform, other.kind, &other.value);
        let location = matches!(self.kind, AppRuleKind::Path | AppRuleKind::Folder);
        self.kind == other.kind
            && if platform == Platform::Linux && location { a == b } else { a.eq_ignore_ascii_case(&b) }
    }

    fn validate(&self, platform: Platform, field: &str, errors: &mut Vec<ValidationError>) {
        let value = self.value.trim();
        if value.is_empty() {
            errors.push(ValidationError::new(field, "App rule is empty"));
            return;
        }
        if value.chars().any(char::is_control) {
            errors.push(ValidationError::new(field, "App rule contains control characters"));
        }
        if value.len() > 1024 {
            errors.push(ValidationError::new(field, "App rule is too long"));
        }
        let has_separator = value.contains(['\\', '/']);
        match self.kind {
            AppRuleKind::Name | AppRuleKind::Keyword if has_separator => errors.push(
                ValidationError::new(field, "Use a path or folder rule to match by location"),
            ),
            AppRuleKind::Path | AppRuleKind::Folder if !looks_absolute(platform, value) => {
                errors.push(ValidationError::new(
                    field,
                    match platform {
                        Platform::Windows => "Path must be absolute, like C:\\Program Files\\App",
                        Platform::Linux => "Path must be absolute, like /opt/app",
                    },
                ))
            }
            _ => {}
        }
    }
}

fn normalize_rule_value(platform: Platform, kind: AppRuleKind, value: &str) -> String {
    let value = value.trim();
    match (platform, kind) {
        (Platform::Windows, AppRuleKind::Path | AppRuleKind::Folder) => {
            value.replace('/', "\\").trim_end_matches('\\').to_string()
        }
        (Platform::Linux, AppRuleKind::Path | AppRuleKind::Folder) => value.trim_end_matches('/').to_string(),
        // On Linux too, so tunnels exported on Windows keep working.
        (_, AppRuleKind::Name) => strip_exe(value).to_string(),
        (_, AppRuleKind::Keyword) => value.to_string(),
    }
}

fn strip_exe(name: &str) -> &str {
    let len = name.len();
    if len > 4 && name.is_char_boundary(len - 4) && name[len - 4..].eq_ignore_ascii_case(".exe") {
        &name[..len - 4]
    } else {
        name
    }
}

fn looks_absolute(platform: Platform, path: &str) -> bool {
    if platform == Platform::Linux {
        return path.starts_with('/');
    }
    let bytes = path.as_bytes();
    let drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/');
    drive || path.starts_with(r"\\") || path.starts_with("//")
}

/// Escapes RE2 metacharacters (same set as Go's `regexp.QuoteMeta`).
fn escape_regex(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for ch in text.chars() {
        if r"\.+*?()|[]{}^$".contains(ch) {
            out.push('\\');
        }
        out.push(ch);
    }
    out
}

/// The form of a domain that rules match: lowercase, without a leading `*.`
/// or surrounding dots. `*.Example.com.` becomes `example.com`.
pub fn normalize_domain(input: &str) -> String {
    let value = input.trim();
    let value = value.strip_prefix("*.").unwrap_or(value);
    value.trim_matches('.').to_ascii_lowercase()
}

/// Checks a domain for [`Routing::domains`], after [`normalize_domain`].
pub fn check_domain(input: &str) -> Result<(), &'static str> {
    let domain = normalize_domain(input);
    if domain.is_empty() {
        return Err("Domain is empty");
    }
    if domain.parse::<IpAddr>().is_ok() {
        return Err("Use a domain name here, not an IP address");
    }
    if !is_dns_name(&domain) {
        return Err("Enter a domain like corp.example.com");
    }
    Ok(())
}

/// Checks a hostname for [`Routing::bypass_hosts`], after [`normalize_domain`].
/// Unlike a tunnel domain it's one exact name, since the service looks it up.
pub fn check_host(input: &str) -> Result<(), &'static str> {
    if input.trim().starts_with('*') {
        return Err("Wildcards can't be looked up. Enter one exact name, like home.example.com");
    }
    let host = normalize_domain(input);
    if host.is_empty() {
        return Err("Hostname is empty");
    }
    if host.parse::<IpAddr>().is_ok() {
        return Err("This is an IP address; add it as an address instead");
    }
    if !is_dns_name(&host) {
        return Err("Enter a hostname like home.example.com");
    }
    Ok(())
}

fn is_dns_name(name: &str) -> bool {
    let valid_label = |label: &str| {
        (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    };
    name.len() <= 253 && name.split('.').all(valid_label)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, thiserror::Error)]
#[serde(rename_all = "camelCase")]
#[error("{field}: {message}")]
pub struct ValidationError {
    /// camelCase path of the offending field, e.g. `peer.endpoint` or `routing.apps.2`.
    pub field: String,
    pub message: String,
}

impl ValidationError {
    pub fn new(field: impl Into<String>, message: impl Into<String>) -> Self {
        Self { field: field.into(), message: message.into() }
    }
}

/// A `host:port` endpoint split into its parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
}

pub fn parse_endpoint(input: &str) -> Result<Endpoint, String> {
    let input = input.trim();
    let (host, port) = if let Some(rest) = input.strip_prefix('[') {
        let (host, rest) = rest.split_once(']').ok_or("Missing closing ] in IPv6 endpoint")?;
        let port = rest.strip_prefix(':').ok_or("Endpoint needs a port, like [::1]:51820")?;
        (host, port)
    } else {
        let (host, port) = input
            .rsplit_once(':')
            .ok_or("Endpoint needs a port, like vpn.example.com:51820")?;
        if host.contains(':') {
            return Err("Wrap IPv6 endpoints in brackets, like [2001:db8::1]:51820".into());
        }
        (host, port)
    };
    if host.is_empty() {
        return Err("Endpoint is missing a host".into());
    }
    let port: u16 = port.parse().map_err(|_| format!("Invalid port \"{port}\""))?;
    if port == 0 {
        return Err("Port can't be 0".into());
    }
    let is_ip = host.parse::<IpAddr>().is_ok();
    let is_hostname = host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        });
    if !is_ip && !is_hostname {
        return Err(format!("\"{host}\" isn't a valid hostname or IP address"));
    }
    Ok(Endpoint { host: host.to_string(), port })
}

impl Tunnel {
    pub fn new_id() -> String {
        uuid::Uuid::new_v4().to_string()
    }

    pub fn endpoint(&self) -> Result<Endpoint, String> {
        parse_endpoint(&self.peer.endpoint)
    }

    pub fn has_ipv6_address(&self) -> bool {
        self.interface.addresses.iter().any(|a| matches!(a, IpNet::V6(_)))
    }

    pub fn validate(&self) -> Result<(), Vec<ValidationError>> {
        let platform = Platform::current();
        let mut errors = Vec::new();
        let err = |errors: &mut Vec<ValidationError>, field: &str, message: &str| {
            errors.push(ValidationError::new(field, message))
        };

        if self.name.trim().is_empty() {
            err(&mut errors, "name", "Give the tunnel a name");
        } else if self.name.chars().count() > 64 {
            err(&mut errors, "name", "Name is too long (64 characters max)");
        }

        if !keys::is_valid_key(&self.interface.private_key) {
            err(&mut errors, "interface.privateKey", "Private key must be a base64 WireGuard key");
        }
        if self.interface.addresses.is_empty() {
            err(&mut errors, "interface.addresses", "Add at least one address, like 10.8.0.2/32");
        }
        if let Some(mtu) = self.interface.mtu {
            if !(1280..=9000).contains(&mtu) {
                err(&mut errors, "interface.mtu", "MTU must be between 1280 and 9000");
            }
        }

        if !keys::is_valid_key(&self.peer.public_key) {
            err(&mut errors, "peer.publicKey", "Public key must be a base64 WireGuard key");
        }
        if let Some(psk) = &self.peer.preshared_key {
            if !keys::is_valid_key(psk) {
                err(&mut errors, "peer.presharedKey", "Preshared key must be a base64 WireGuard key");
            }
        }
        if let Err(message) = self.endpoint() {
            err(&mut errors, "peer.endpoint", &message);
        }
        if self.peer.allowed_ips.is_empty() {
            err(&mut errors, "peer.allowedIps", "Add at least one allowed IP, like 0.0.0.0/0");
        }

        for (i, rule) in self.routing.apps.iter().enumerate() {
            rule.validate(platform, &format!("routing.apps.{i}"), &mut errors);
        }
        for (i, rule) in self.routing.bypass_apps.iter().enumerate() {
            rule.validate(platform, &format!("routing.bypassApps.{i}"), &mut errors);
        }
        for (i, host) in self.routing.bypass_hosts.iter().enumerate() {
            if let Err(message) = check_host(host) {
                err(&mut errors, &format!("routing.bypassHosts.{i}"), message);
            }
        }
        for (i, domain) in self.routing.domains.iter().enumerate() {
            if let Err(message) = check_domain(domain) {
                err(&mut errors, &format!("routing.domains.{i}"), message);
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_rule_regex_matches_exe_name_only() {
        let rule = AppRule::name("node");
        assert_eq!(rule.to_path_regex(Platform::Windows), r"(?i)(?:^|\\)node\.exe$");
        assert_eq!(AppRule::name("Node.EXE").to_path_regex(Platform::Windows), r"(?i)(?:^|\\)Node\.exe$");
        assert_eq!(
            AppRule::name("Beekeeper Studio").to_path_regex(Platform::Windows),
            r"(?i)(?:^|\\)Beekeeper Studio\.exe$"
        );
    }

    #[test]
    fn path_and_folder_rules_escape_and_normalize() {
        let path = AppRule { kind: AppRuleKind::Path, value: "C:/Tools (x86)/a+b.exe".into(), path_hint: None };
        assert_eq!(path.to_path_regex(Platform::Windows), r"(?i)^C:\\Tools \(x86\)\\a\+b\.exe$");

        let folder = AppRule { kind: AppRuleKind::Folder, value: r"C:\Program Files\JetBrains\".into(), path_hint: None };
        assert_eq!(folder.to_path_regex(Platform::Windows), r"(?i)^C:\\Program Files\\JetBrains\\");

        let keyword = AppRule { kind: AppRuleKind::Keyword, value: "docker".into(), path_hint: None };
        assert_eq!(keyword.to_path_regex(Platform::Windows), r"(?i)(?:^|\\)[^\\]*docker[^\\]*$");
    }

    #[test]
    fn linux_rules_match_linux_paths() {
        let regex = |kind, value: &str| AppRule { kind, value: value.into(), path_hint: None }.to_path_regex(Platform::Linux);
        assert_eq!(regex(AppRuleKind::Name, "node"), r"(?i)(?:^|/)node(?: \(deleted\))?$");
        // From a tunnel exported on Windows.
        assert_eq!(regex(AppRuleKind::Name, "chrome.exe"), r"(?i)(?:^|/)chrome(?: \(deleted\))?$");
        assert_eq!(regex(AppRuleKind::Path, "/opt/a+b/run"), r"^/opt/a\+b/run(?: \(deleted\))?$");
        assert_eq!(regex(AppRuleKind::Folder, "/opt/JetBrains/"), "^/opt/JetBrains/");
        assert_eq!(regex(AppRuleKind::Keyword, "docker"), "(?i)(?:^|/)[^/]*docker[^/]*$");
        assert!(looks_absolute(Platform::Linux, "/usr/bin/node"));
        assert!(!looks_absolute(Platform::Linux, "~/bin/node"));
        assert!(!looks_absolute(Platform::Linux, r"C:\Tools\node.exe"));
    }

    #[test]
    fn same_target_ignores_trailing_slash_and_case_where_the_system_does() {
        let folder = |value: &str| AppRule { kind: AppRuleKind::Folder, value: value.into(), path_hint: None };
        if cfg!(windows) {
            assert!(folder(r"C:\Apps\").same_target(&folder("c:/apps")));
        } else {
            assert!(folder("/opt/apps/").same_target(&folder("/opt/apps")));
            assert!(!folder("/opt/Apps").same_target(&folder("/opt/apps")));
        }
        assert!(AppRule::name("Node.exe").same_target(&AppRule::name("node")));
        assert!(!AppRule::name("node").same_target(&AppRule::name("python")));
    }

    #[test]
    fn parses_endpoints() {
        assert_eq!(parse_endpoint("203.0.113.10:51820").unwrap().port, 51820);
        assert_eq!(parse_endpoint("vpn.example.com:443").unwrap().host, "vpn.example.com");
        assert_eq!(parse_endpoint("[2001:db8::1]:51820").unwrap().host, "2001:db8::1");
        assert!(parse_endpoint("2001:db8::1:51820").is_err());
        assert!(parse_endpoint("vpn.example.com").is_err());
        assert!(parse_endpoint("bad host:1").is_err());
        assert!(parse_endpoint("host:0").is_err());
    }

    #[test]
    fn validation_reports_fields() {
        let tunnel = Tunnel {
            id: "x".into(),
            name: " ".into(),
            interface: Interface { private_key: "nope".into(), addresses: vec![], dns: vec![], mtu: Some(100) },
            peer: Peer {
                public_key: keys::public_key(&keys::generate_private_key()).unwrap(),
                preshared_key: None,
                endpoint: "nope".into(),
                allowed_ips: vec![],
                persistent_keepalive: None,
            },
            routing: Routing {
                apps: vec![AppRule::name(r"C:\x\node.exe")],
                bypass_hosts: vec!["home.example.net".into(), "*.example.net".into()],
                domains: vec!["corp.example.com".into(), "10.0.0.1".into()],
                ..Routing::default()
            },
        };
        let fields: Vec<String> = tunnel.validate().unwrap_err().into_iter().map(|e| e.field).collect();
        assert_eq!(
            fields,
            [
                "name",
                "interface.privateKey",
                "interface.addresses",
                "interface.mtu",
                "peer.endpoint",
                "peer.allowedIps",
                "routing.apps.0",
                "routing.bypassHosts.1",
                "routing.domains.1"
            ]
        );
    }

    #[test]
    fn domains_are_normalized_and_checked() {
        assert_eq!(normalize_domain(" *.Corp.Example.COM. "), "corp.example.com");
        assert_eq!(normalize_domain(".lan"), "lan");
        for ok in ["corp.example.com", "*.example.com", "lan", "_ldap._tcp.corp", "xn--bcher-kva.example"] {
            assert!(check_domain(ok).is_ok(), "{ok}");
        }
        for bad in ["", "*.", "10.0.0.1", "::1", "exa mple.com", "-bad.com", "a..b", "https://x.com", "x.com/path"] {
            assert!(check_domain(bad).is_err(), "{bad}");
        }
        assert!(check_domain(&format!("{}.com", "a".repeat(64))).is_err());
    }

    #[test]
    fn hosts_are_exact_names() {
        for ok in ["home.example.net", "Home.Example.NET.", "nas", "xn--bcher-kva.example"] {
            assert!(check_host(ok).is_ok(), "{ok}");
        }
        for bad in ["", "*.example.net", "*", "203.0.113.7", "::1", "exa mple.net", "-bad.net", "a..b", "https://x.net"] {
            assert!(check_host(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn routing_without_bypass_hosts_still_loads() {
        // Saved by 0.4.0 and earlier.
        let routing: Routing = serde_json::from_str(r#"{"appMode":"all","bypassIps":["10.0.0.0/8"]}"#).unwrap();
        assert!(routing.bypass_hosts.is_empty());
        assert_eq!(routing.bypass_ips.len(), 1);
    }
}
