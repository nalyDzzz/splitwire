//! Generates the sing-box (1.14) config that runs a tunnel.
//!
//! How it works: a TUN adapter captures all traffic, a WireGuard endpoint
//! carries tunneled traffic, and route rules pick between the two by process
//! path, destination and domain. Everything not matched goes out directly.
//!
//! The service generates this itself from a validated [`Tunnel`]; it never
//! accepts raw engine config from clients, because sing-box runs as SYSTEM or
//! root.

use std::net::{IpAddr, Ipv6Addr, SocketAddr};

use ipnet::IpNet;
use serde_json::{json, Value};

use crate::consts::{TUN_ADDRESS_V4, TUN_ADDRESS_V6};
use crate::model::{normalize_domain, AppMode, AppRule, DnsMode, Platform, Tunnel};

/// Outbound tags. The service reads these back from the engine's connection list.
pub const TUNNEL_TAG: &str = "tunnel";
pub const DIRECT_TAG: &str = "direct";

const DNS_DIRECT_TAG: &str = "dns-direct";
const DNS_TUNNEL_TAG: &str = "dns-tunnel";
const DEFAULT_WG_MTU: u16 = 1420;

/// What the engine is started for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineMode {
    /// Route traffic through the tunnel.
    Tunnel,
    /// Kill switch while the tunnel is down: refuse the traffic that would
    /// have used the tunnel and let everything else go direct as usual. Has
    /// no WireGuard endpoint, so it starts without the server or DNS.
    Blocked,
}

#[derive(Debug, Clone)]
pub struct EngineOptions {
    pub mode: EngineMode,
    /// The system the engine runs on; decides how app rules match.
    pub platform: Platform,
    pub interface_name: String,
    /// Where sing-box serves its Clash-compatible API (for stats and connections).
    pub api_listen: SocketAddr,
    pub api_secret: String,
    /// sing-box log level: trace, debug, info, warn, error.
    pub log_level: String,
    /// Whether this machine has IPv6 internet outside the tunnel.
    pub host_ipv6: bool,
    /// The peer's address as resolved by the service. Used instead of the
    /// endpoint's hostname, so starting the engine never waits on DNS.
    pub peer_address: Option<IpAddr>,
    /// Addresses of the tunnel's `bypass_hosts`, as resolved by the service.
    /// They go direct like `bypass_ips`.
    pub bypass_addresses: Vec<IpAddr>,
    /// DNS servers that apps query directly, whose lookups the engine must
    /// answer instead. Empty where the system sends lookups to the adapter's
    /// own DNS address, as Windows and systemd-resolved do.
    pub hijack_dns: Vec<IpAddr>,
}

pub fn build_config(tunnel: &Tunnel, opts: &EngineOptions) -> Result<Value, String> {
    let blocked = opts.mode == EngineMode::Blocked;
    let routing = &tunnel.routing;
    let endpoints = if blocked { Vec::new() } else { vec![wireguard_endpoint(tunnel, opts.peer_address)?] };

    let domains = domains(tunnel);
    let mut dns_servers = vec![json!({ "type": "local", "tag": DNS_DIRECT_TAG })];
    let mut dns_rules = Vec::new();
    let mut dns_final = DNS_DIRECT_TAG;
    // The tunnel's DNS answers every lookup, or only those for tunnel domains.
    let all_lookups = routing.dns_mode == DnsMode::Tunnel;
    let tunnel_dns = tunnel.interface.dns.first().filter(|_| all_lookups || !domains.is_empty());
    if let Some(server) = tunnel_dns {
        let mut rule = if all_lookups { json!({}) } else { json!({ "domain_suffix": domains }) };
        if blocked {
            // These lookups are meant to go through the tunnel. Refuse them
            // rather than leak the names to the normal network.
            rule["action"] = json!("reject");
            dns_rules.push(rule);
        } else {
            dns_servers.push(json!({
                "type": "udp",
                "tag": DNS_TUNNEL_TAG,
                "server": server.to_string(),
                "detour": TUNNEL_TAG,
            }));
            if all_lookups {
                dns_final = DNS_TUNNEL_TAG;
            } else {
                rule["server"] = json!(DNS_TUNNEL_TAG);
                dns_rules.push(rule);
            }
        }
    }

    let mut dns = json!({
        "servers": dns_servers,
        "final": dns_final,
        // Remember which domain each answered IP belongs to. Route rules
        // match tunnel domains with it, and the connection list shows
        // names instead of bare IPs.
        "reverse_mapping": true,
    });
    if !dns_rules.is_empty() {
        dns["rules"] = json!(dns_rules);
    }
    // With no IPv6 anywhere, stop handing out IPv6 addresses so apps don't
    // try (and wait on) connections that can't work.
    if !opts.host_ipv6 && !tunnel.has_ipv6_address() {
        dns["strategy"] = json!("ipv4_only");
    }

    // Where in-scope traffic goes.
    let to_tunnel = if blocked { json!({ "action": "reject" }) } else { json!({ "outbound": TUNNEL_TAG }) };
    let bypass = bypass_nets(tunnel, &opts.bypass_addresses);

    let mut tun = json!({
        "type": "tun",
        "tag": "tun-in",
        "interface_name": opts.interface_name,
        // Always both families: with strict_route, a TUN without IPv6
        // makes sing-box block all IPv6, including ::1 loopback (which
        // breaks local dev servers). IPv-6-less hosts are handled by the
        // route rules and DNS strategy instead.
        "address": [TUN_ADDRESS_V4, TUN_ADDRESS_V6],
        "mtu": 9000,
        "auto_route": true,
        "strict_route": true,
        // The default "mixed" stack hands TCP to the system through a local
        // listener, which only works if a firewall rule lets it in. When
        // the firewall blocks it, every TCP connection stalls and Windows'
        // dead-gateway detection silently routes around the tunnel (on
        // Linux, UFW's default rules block it). The userspace stack has no
        // such dependency.
        "stack": "gvisor",
        // On Linux, sing-box recommends "auto_redirect". It's left off on
        // purpose: it redirects connections with nftables rules that outlive
        // a killed engine, which would cut the whole machine off. Routes
        // vanish with the adapter.
    });
    // Bypassed destinations are left out of the adapter's routes, so the system
    // sends them out the normal connection and the engine never sees them.
    // Going direct through the adapter isn't the same: the engine re-creates
    // each connection from its own socket, so apps see the adapter's address
    // as their own and the outside sees a different port. Peer-to-peer apps
    // (remote desktop, games) advertise that address and fail to connect.
    //
    // On Linux the service does this with routing rules instead. sing-box
    // would cover everything but these addresses with specific routes, which
    // there come before the machine's own: anything on the local network, and
    // replies to whoever connects to this machine, would go into the adapter.
    if !bypass.is_empty() && opts.platform == Platform::Windows {
        tun["route_exclude_address"] = json!(nets(&bypass));
    }

    Ok(json!({
        "log": { "level": opts.log_level, "timestamp": false },
        "dns": dns,
        "endpoints": endpoints,
        "inbounds": [tun],
        "outbounds": [{ "type": "direct", "tag": DIRECT_TAG }],
        "route": {
            "auto_detect_interface": true,
            "find_process": true,
            "default_domain_resolver": DNS_DIRECT_TAG,
            "rules": route_rules(tunnel, opts, &domains, &bypass, &to_tunnel),
            "final": DIRECT_TAG,
        },
        "experimental": {
            "clash_api": {
                "external_controller": opts.api_listen.to_string(),
                "secret": opts.api_secret,
            },
        },
    }))
}

fn wireguard_endpoint(tunnel: &Tunnel, peer_address: Option<IpAddr>) -> Result<Value, String> {
    let endpoint = tunnel.endpoint()?;
    let host = peer_address.map_or(endpoint.host, |ip| ip.to_string());

    let mut peer = json!({
        "address": host,
        "port": endpoint.port,
        "public_key": tunnel.peer.public_key.trim(),
        "allowed_ips": nets(&tunnel.peer.allowed_ips),
    });
    if let Some(psk) = &tunnel.peer.preshared_key {
        peer["pre_shared_key"] = json!(psk.trim());
    }
    if let Some(keepalive) = tunnel.peer.persistent_keepalive.filter(|k| *k > 0) {
        peer["persistent_keepalive_interval"] = json!(keepalive);
    }

    let mut wireguard = json!({
        "type": "wireguard",
        "tag": TUNNEL_TAG,
        "mtu": tunnel.interface.mtu.unwrap_or(DEFAULT_WG_MTU),
        "address": nets(&tunnel.interface.addresses),
        "private_key": tunnel.interface.private_key.trim(),
        "peers": [peer],
    });
    // With auto_detect_interface on, sing-box binds the WireGuard socket to
    // the default adapter as dual-stack. On adapters without IPv6 that bind
    // fails, the endpoint stays down, and the handshake never happens. Pin
    // the socket to IPv4 unless the peer is an IPv6 address.
    if host.parse::<Ipv6Addr>().is_err() {
        wireguard["inet4_bind_address"] = json!("0.0.0.0");
    }
    Ok(wireguard)
}

/// Destinations that go direct: `bypass_ips`, then the addresses found for
/// `bypass_hosts`, without duplicates.
pub fn bypass_nets(tunnel: &Tunnel, addresses: &[IpAddr]) -> Vec<IpNet> {
    let mut out = tunnel.routing.bypass_ips.clone();
    for net in addresses.iter().map(|ip| IpNet::from(*ip)) {
        if !out.contains(&net) {
            out.push(net);
        }
    }
    out
}

/// The tunnel's domains as rules match them, without duplicates.
fn domains(tunnel: &Tunnel) -> Vec<String> {
    let mut domains: Vec<String> = tunnel.routing.domains.iter().map(|d| normalize_domain(d)).collect();
    domains.sort();
    domains.dedup();
    domains
}

/// `to_tunnel` is merged into the rules that pick tunneled traffic: an
/// outbound normally, a reject action in [`EngineMode::Blocked`].
fn route_rules(tunnel: &Tunnel, opts: &EngineOptions, domains: &[String], bypass: &[IpNet], to_tunnel: &Value) -> Vec<Value> {
    let routing = &tunnel.routing;
    let host_ipv6 = opts.host_ipv6;
    let regexes = |rules: &[AppRule]| regexes(rules, opts.platform);
    // Refusing straight away (TCP reset / ICMP unreachable) makes apps fall
    // back to IPv4 at once, instead of waiting on a connection that can't work.
    let reject_ipv6 = json!({ "ip_version": 6, "action": "reject" });
    let scopes = match routing.app_mode {
        // Every app is in scope already, so domains add nothing.
        AppMode::All => vec![Scope::AllApps],
        AppMode::Selected => {
            let mut scopes = Vec::new();
            if !routing.apps.is_empty() {
                scopes.push(Scope::Apps(regexes(&routing.apps)));
            }
            if !domains.is_empty() {
                scopes.push(Scope::Domains(domains.to_vec()));
            }
            scopes
        }
    };
    let mut rules = Vec::new();
    if !opts.hijack_dns.is_empty() {
        let servers: Vec<IpNet> = opts.hijack_dns.iter().map(|ip| IpNet::from(*ip)).collect();
        rules.push(json!({ "ip_cidr": nets(&servers), "port": 53, "action": "hijack-dns" }));
    }
    // Before sniffing: to read a name, the engine has to accept the connection,
    // and an app that got through never tries IPv4.
    if !host_ipv6 && !tunnel.has_ipv6_address() {
        // Nothing can carry IPv6.
        rules.push(reject_ipv6.clone());
    } else {
        let refused: Vec<Value> = scopes.iter().filter_map(|scope| refuse_ipv6(tunnel, scope)).collect();
        if !refused.is_empty() {
            // What goes direct still does.
            if !routing.bypass_apps.is_empty() {
                rules.push(json!({ "ip_version": 6, "process_path_regex": regexes(&routing.bypass_apps), "outbound": DIRECT_TAG }));
            }
            let bypass_v6: Vec<IpNet> = bypass.iter().filter(|net| net.addr().is_ipv6()).copied().collect();
            if !bypass_v6.is_empty() {
                rules.push(json!({ "ip_cidr": nets(&bypass_v6), "outbound": DIRECT_TAG }));
            }
            rules.extend(refused);
        }
    }
    rules.push(
        // Only client-first protocols, so server-first ones (MySQL, SSH...)
        // aren't delayed waiting for the sniffer. The name it finds (TLS
        // server name, HTTP host) is shown in the connection list, and
        // matches tunnel domains more reliably than a DNS answer can: a
        // shared IP maps back to whichever name was looked up last.
        json!({ "port": [80, 443], "action": "sniff", "sniffer": ["http", "tls", "quic"] }),
    );
    if !routing.bypass_apps.is_empty() {
        rules.push(json!({ "process_path_regex": regexes(&routing.bypass_apps), "outbound": DIRECT_TAG }));
    }
    if !bypass.is_empty() {
        // These normally never reach the adapter (see above),
        // but anything that still does, such as an app bound to the adapter's
        // address, must not end up in the tunnel.
        rules.push(json!({ "ip_cidr": nets(bypass), "outbound": DIRECT_TAG }));
    }
    for scope in &scopes {
        rules.extend(tunnel_rules(tunnel, scope, to_tunnel));
    }
    if !host_ipv6 && tunnel.has_ipv6_address() {
        // Only the tunnel can carry IPv6; anything left would go direct.
        rules.push(reject_ipv6);
    }
    rules
}

/// Which connections a set of tunnel rules picks.
enum Scope {
    AllApps,
    /// Apps whose path matches one of these regexes.
    Apps(Vec<String>),
    /// Connections to these domains or their subdomains, from any app.
    Domains(Vec<String>),
}

/// Rules that pick in-scope traffic and send it where `to_tunnel` says.
fn tunnel_rules(tunnel: &Tunnel, scope: &Scope, to_tunnel: &Value) -> Vec<Value> {
    // Again, for domains that only sniffing could tell.
    let mut rules: Vec<Value> = refuse_ipv6(tunnel, scope).into_iter().collect();
    let tunneled: Vec<IpNet> =
        tunnel.peer.allowed_ips.iter().filter(|net| net.addr().is_ipv4() || tunnel.has_ipv6_address()).copied().collect();
    if !tunneled.is_empty() {
        rules.push(scoped(scope, &tunneled, to_tunnel));
    }
    rules
}

/// When the tunnel can't carry IPv6 but this traffic is meant to be inside it:
/// refuses IPv6, so it falls back to IPv4 instead of leaking outside.
fn refuse_ipv6(tunnel: &Tunnel, scope: &Scope) -> Option<Value> {
    let v6: Vec<IpNet> = tunnel.peer.allowed_ips.iter().filter(|net| net.addr().is_ipv6()).copied().collect();
    (!tunnel.has_ipv6_address() && !v6.is_empty()).then(|| scoped(scope, &v6, &json!({ "action": "reject" })))
}

/// `action` for the scope's connections to `destinations`.
fn scoped(scope: &Scope, destinations: &[IpNet], action: &Value) -> Value {
    let destination = json!({ "ip_cidr": nets(destinations) });
    let mut rule = match scope {
        Scope::AllApps => destination,
        Scope::Apps(regexes) => {
            let mut rule = destination;
            rule["process_path_regex"] = json!(regexes);
            rule
        }
        // In one rule, sing-box ORs a domain with an IP range. Both
        // must hold: a domain whose address is outside the allowed IPs
        // can't go through the tunnel.
        Scope::Domains(domains) => json!({
            "type": "logical",
            "mode": "and",
            "rules": [{ "domain_suffix": domains }, destination],
        }),
    };
    for (key, value) in action.as_object().into_iter().flatten() {
        rule[key] = value.clone();
    }
    rule
}

fn nets(nets: &[IpNet]) -> Vec<String> {
    nets.iter().map(ToString::to_string).collect()
}

fn regexes(rules: &[AppRule], platform: Platform) -> Vec<String> {
    let mut out: Vec<String> = rules.iter().map(|rule| rule.to_path_regex(platform)).collect();
    out.dedup();
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys;
    use crate::model::{AppRuleKind, Interface, Peer, Routing};

    fn tunnel(routing: Routing, addresses: &[&str]) -> Tunnel {
        let private = keys::generate_private_key();
        Tunnel {
            id: "t".into(),
            name: "wg".into(),
            interface: Interface {
                private_key: private,
                addresses: addresses.iter().map(|a| a.parse().unwrap()).collect(),
                dns: vec!["1.1.1.1".parse().unwrap()],
                mtu: None,
            },
            peer: Peer {
                public_key: keys::public_key(&keys::generate_private_key()).unwrap(),
                preshared_key: None,
                endpoint: "vpn.example.com:51820".into(),
                allowed_ips: vec!["0.0.0.0/0".parse().unwrap(), "::/0".parse().unwrap()],
                persistent_keepalive: Some(25),
            },
            routing,
        }
    }

    fn opts() -> EngineOptions {
        EngineOptions {
            mode: EngineMode::Tunnel,
            platform: Platform::Windows,
            interface_name: "Splitwire".into(),
            api_listen: "127.0.0.1:19090".parse().unwrap(),
            api_secret: "secret".into(),
            log_level: "info".into(),
            host_ipv6: true,
            peer_address: None,
            bypass_addresses: Vec::new(),
            hijack_dns: Vec::new(),
        }
    }

    /// The route rules before the one that sniffs, and from it on.
    fn around_sniffing(config: &Value) -> (&[Value], &[Value]) {
        let rules = config["route"]["rules"].as_array().unwrap();
        rules.split_at(rules.iter().position(|rule| rule["action"] == "sniff").unwrap())
    }

    #[test]
    fn linux_matches_linux_paths_and_can_hijack_plain_dns() {
        let routing = Routing { apps: vec![AppRule::name("node")], ..Routing::default() };
        let linux = EngineOptions {
            platform: Platform::Linux,
            hijack_dns: vec!["192.168.1.1".parse().unwrap()],
            ..opts()
        };
        let config = build_config(&tunnel(routing, &["10.8.0.2/24"]), &linux).unwrap();
        let rules = config["route"]["rules"].as_array().unwrap();
        // Before anything can send the lookup elsewhere.
        assert_eq!(rules[0], json!({ "ip_cidr": ["192.168.1.1/32"], "port": 53, "action": "hijack-dns" }));
        assert_eq!(rules.last().unwrap()["process_path_regex"][0], r"(?i)(?:^|/)node(?: \(deleted\))?$");
    }

    #[test]
    fn ipv4_only_hosts_refuse_ipv6_instead_of_dropping_it() {
        let reject_v6 = json!({ "ip_version": 6, "action": "reject" });
        let routing = Routing { apps: vec![AppRule::name("node")], ..Routing::default() };
        let v4_tunnel = tunnel(routing.clone(), &["10.8.0.2/24"]);
        let ipv4_host = EngineOptions { host_ipv6: false, ..opts() };

        // The TUN always keeps IPv6 (strict_route would otherwise block ::1).
        let config = build_config(&v4_tunnel, &ipv4_host).unwrap();
        assert_eq!(config["inbounds"][0]["stack"], "gvisor");
        assert_eq!(config["inbounds"][0]["address"], json!([TUN_ADDRESS_V4, TUN_ADDRESS_V6]));
        assert_eq!(config["dns"]["strategy"], "ipv4_only");
        assert_eq!(around_sniffing(&config).0, std::slice::from_ref(&reject_v6));

        // IPv6-capable host: nothing changes.
        let config = build_config(&v4_tunnel, &opts()).unwrap();
        assert!(config["dns"].get("strategy").is_none());
        assert!(!config["route"]["rules"].as_array().unwrap().contains(&reject_v6));

        // IPv6-capable tunnel on an IPv4-only host: tunneled IPv6 still goes
        // through; only what's left over is refused.
        let v6_tunnel = tunnel(routing, &["10.8.0.2/24", "fd00::2/128"]);
        let config = build_config(&v6_tunnel, &ipv4_host).unwrap();
        let rules = config["route"]["rules"].as_array().unwrap();
        assert!(config["dns"].get("strategy").is_none());
        assert_eq!(rules[rules.len() - 2]["outbound"], TUNNEL_TAG);
        assert_eq!(rules.last().unwrap(), &reject_v6);
    }

    #[test]
    fn selected_apps_without_ipv6_reject_v6_and_tunnel_v4() {
        let routing = Routing {
            app_mode: AppMode::Selected,
            apps: vec![AppRule::name("node.exe")],
            bypass_apps: vec![AppRule::name("chrome")],
            bypass_ips: vec!["10.0.0.0/8".parse().unwrap()],
            bypass_hosts: Vec::new(),
            domains: Vec::new(),
            dns_mode: DnsMode::System,
            kill_switch: false,
        };
        let config = build_config(&tunnel(routing, &["10.8.0.2/24"]), &opts()).unwrap();
        let (first, rules) = around_sniffing(&config);

        // IPv6 is refused before the engine accepts the connection to read
        // a name from it, except from a bypassed app.
        assert_eq!(first.len(), 2);
        assert_eq!((&first[0]["outbound"], &first[0]["ip_version"]), (&json!(DIRECT_TAG), &json!(6)));
        assert_eq!(first[0]["process_path_regex"][0], r"(?i)(?:^|\\)chrome\.exe$");
        assert_eq!((&first[1]["action"], &first[1]["ip_cidr"]), (&json!("reject"), &json!(["::/0"])));
        assert_eq!(first[1]["process_path_regex"][0], r"(?i)(?:^|\\)node\.exe$");

        assert_eq!(rules[1]["outbound"], DIRECT_TAG);
        assert_eq!(rules[1]["process_path_regex"][0], r"(?i)(?:^|\\)chrome\.exe$");
        assert_eq!(rules[2]["ip_cidr"][0], "10.0.0.0/8");
        assert_eq!(rules[3]["action"], "reject");
        assert_eq!(rules[3]["ip_cidr"], json!(["::/0"]));
        assert_eq!(rules[4]["outbound"], TUNNEL_TAG);
        assert_eq!(rules[4]["ip_cidr"], json!(["0.0.0.0/0"]));
        assert_eq!(rules[4]["process_path_regex"][0], r"(?i)(?:^|\\)node\.exe$");
        assert_eq!(config["dns"]["final"], DNS_DIRECT_TAG);
        assert_eq!(config["endpoints"][0]["peers"][0]["address"], "vpn.example.com");
        assert_eq!(config["endpoints"][0]["peers"][0]["persistent_keepalive_interval"], 25);
        assert_eq!(config["endpoints"][0]["inet4_bind_address"], "0.0.0.0");
    }

    #[test]
    fn bypassed_destinations_skip_the_adapter() {
        let routing = Routing {
            bypass_ips: vec!["203.0.113.7/32".parse().unwrap(), "2001:db8::/32".parse().unwrap()],
            ..Routing::default()
        };
        let t = tunnel(routing, &["10.8.0.2/24"]);
        let config = build_config(&t, &opts()).unwrap();
        assert_eq!(config["inbounds"][0]["route_exclude_address"], json!(["203.0.113.7/32", "2001:db8::/32"]));

        // The kill switch keeps them direct too.
        let blocked = build_config(&t, &EngineOptions { mode: EngineMode::Blocked, ..opts() }).unwrap();
        assert_eq!(blocked["inbounds"], config["inbounds"]);

        // Nothing to exclude: the key is left out.
        let config = build_config(&tunnel(Routing::default(), &["10.8.0.2/24"]), &opts()).unwrap();
        assert!(config["inbounds"][0].get("route_exclude_address").is_none());

        // On Linux the service adds routing rules for them.
        let linux = build_config(&t, &EngineOptions { platform: Platform::Linux, ..opts() }).unwrap();
        assert!(linux["inbounds"][0].get("route_exclude_address").is_none());
        assert_eq!(bypass_nets(&t, &["203.0.113.7".parse().unwrap(), "198.51.100.20".parse().unwrap()]).len(), 3);
    }

    #[test]
    fn bypassed_hosts_skip_the_adapter_by_address() {
        let routing = Routing {
            bypass_ips: vec!["203.0.113.7/32".parse().unwrap()],
            bypass_hosts: vec!["Home.Example.net.".into(), "home.example.net".into()],
            app_mode: AppMode::All,
            ..Routing::default()
        };
        let resolved = EngineOptions {
            bypass_addresses: vec!["203.0.113.7".parse().unwrap(), "198.51.100.20".parse().unwrap()],
            ..opts()
        };
        let config = build_config(&tunnel(routing, &["10.8.0.2/24"]), &resolved).unwrap();
        let excluded = json!(["203.0.113.7/32", "198.51.100.20/32"]);
        assert_eq!(config["inbounds"][0]["route_exclude_address"], excluded);

        // They go direct before anything can pick the tunnel. Only by
        // address: a name (TLS server name, HTTP host) is whatever the app
        // says it is, so matching it would let any app out of the tunnel.
        let (_, rules) = around_sniffing(&config);
        assert_eq!(rules[1], json!({ "ip_cidr": excluded, "outbound": DIRECT_TAG }));
        assert!(!config.to_string().contains("home.example.net"));
        assert_eq!(rules.last().unwrap()["outbound"], TUNNEL_TAG);
    }

    #[test]
    fn ipv6_peers_keep_dual_stack_bind() {
        let mut t = tunnel(Routing::default(), &["10.8.0.2/32"]);
        t.peer.endpoint = "[2001:db8::1]:51820".into();
        let config = build_config(&t, &opts()).unwrap();
        assert!(config["endpoints"][0].get("inet4_bind_address").is_none());
        assert_eq!(config["endpoints"][0]["peers"][0]["address"], "2001:db8::1");
    }

    #[test]
    fn all_apps_with_ipv6_tunnels_everything_and_uses_tunnel_dns() {
        let routing = Routing { app_mode: AppMode::All, dns_mode: DnsMode::Tunnel, ..Routing::default() };
        let config = build_config(&tunnel(routing, &["10.8.0.2/32", "fd00::2/128"]), &opts()).unwrap();
        let rules = config["route"]["rules"].as_array().unwrap();

        assert_eq!(rules.len(), 2);
        assert_eq!(rules[1]["ip_cidr"], json!(["0.0.0.0/0", "::/0"]));
        assert!(rules[1].get("process_path_regex").is_none());
        assert_eq!(config["dns"]["final"], DNS_TUNNEL_TAG);
        assert_eq!(config["dns"]["servers"][1]["detour"], TUNNEL_TAG);
    }

    #[test]
    fn selected_mode_with_no_apps_tunnels_nothing() {
        let config = build_config(&tunnel(Routing::default(), &["10.8.0.2/32"]), &opts()).unwrap();
        let rules = config["route"]["rules"].as_array().unwrap();
        assert!(rules.iter().all(|r| r.get("outbound") != Some(&json!(TUNNEL_TAG))));
    }

    #[test]
    fn folder_rules_become_prefix_regexes() {
        let routing = Routing {
            apps: vec![AppRule { kind: AppRuleKind::Folder, value: r"C:\Program Files\JetBrains".into(), path_hint: None }],
            ..Routing::default()
        };
        let config = build_config(&tunnel(routing, &["10.8.0.2/32"]), &opts()).unwrap();
        let last = config["route"]["rules"].as_array().unwrap().last().unwrap().clone();
        assert_eq!(last["process_path_regex"][0], r"(?i)^C:\\Program Files\\JetBrains\\");
    }

    #[test]
    fn resolved_peer_address_replaces_the_hostname() {
        let t = tunnel(Routing::default(), &["10.8.0.2/32"]);
        let v4 = EngineOptions { peer_address: Some("203.0.113.10".parse().unwrap()), ..opts() };
        let config = build_config(&t, &v4).unwrap();
        assert_eq!(config["endpoints"][0]["peers"][0]["address"], "203.0.113.10");
        assert_eq!(config["endpoints"][0]["peers"][0]["port"], 51820);
        assert_eq!(config["endpoints"][0]["inet4_bind_address"], "0.0.0.0");

        // A hostname that only resolves to IPv6 keeps the dual-stack bind.
        let v6 = EngineOptions { peer_address: Some("2001:db8::1".parse().unwrap()), ..opts() };
        let config = build_config(&t, &v6).unwrap();
        assert_eq!(config["endpoints"][0]["peers"][0]["address"], "2001:db8::1");
        assert!(config["endpoints"][0].get("inet4_bind_address").is_none());
    }

    #[test]
    fn blocked_mode_refuses_what_the_tunnel_would_carry() {
        let routing = Routing {
            app_mode: AppMode::Selected,
            apps: vec![AppRule::name("qbittorrent")],
            bypass_apps: vec![AppRule::name("chrome")],
            bypass_ips: vec!["10.0.0.0/8".parse().unwrap()],
            bypass_hosts: Vec::new(),
            domains: Vec::new(),
            dns_mode: DnsMode::System,
            kill_switch: true,
        };
        let t = tunnel(routing, &["10.8.0.2/24"]);
        let normal = build_config(&t, &opts()).unwrap();
        let blocked = build_config(&t, &EngineOptions { mode: EngineMode::Blocked, ..opts() }).unwrap();

        // No WireGuard endpoint, so nothing can fail to resolve or bind.
        assert_eq!(blocked["endpoints"], json!([]));
        assert!(!blocked.to_string().contains(&format!("\"{TUNNEL_TAG}\"")));

        // Same rules, same order: only the tunnel rule turns into a reject.
        let normal_rules = normal["route"]["rules"].as_array().unwrap();
        let blocked_rules = blocked["route"]["rules"].as_array().unwrap();
        assert_eq!(normal_rules.len(), blocked_rules.len());
        let last = blocked_rules.last().unwrap();
        assert_eq!(last["action"], "reject");
        assert!(last.get("outbound").is_none());
        assert_eq!(last["ip_cidr"], json!(["0.0.0.0/0"]));
        assert_eq!(last["process_path_regex"][0], r"(?i)(?:^|\\)qbittorrent\.exe$");
        for (a, b) in normal_rules.iter().zip(blocked_rules).take(normal_rules.len() - 1) {
            assert_eq!(a, b);
        }
        assert_eq!(blocked["route"]["final"], DIRECT_TAG);
        assert_eq!(blocked["inbounds"], normal["inbounds"]);
        // Normal DNS still works for everything else.
        assert!(blocked["dns"].get("rules").is_none());
    }

    #[test]
    fn blocked_mode_refuses_lookups_meant_for_the_tunnel() {
        let routing = Routing { app_mode: AppMode::All, dns_mode: DnsMode::Tunnel, kill_switch: true, ..Routing::default() };
        let blocked = build_config(&tunnel(routing, &["10.8.0.2/32"]), &EngineOptions { mode: EngineMode::Blocked, ..opts() }).unwrap();
        assert_eq!(blocked["dns"]["rules"], json!([{ "action": "reject" }]));
        assert_eq!(blocked["dns"]["final"], DNS_DIRECT_TAG);
        assert_eq!(blocked["dns"]["servers"].as_array().unwrap().len(), 1);
        let rules = blocked["route"]["rules"].as_array().unwrap();
        assert_eq!(rules.last().unwrap()["action"], "reject");
        assert!(rules.last().unwrap().get("process_path_regex").is_none());
    }

    fn domain_routing() -> Routing {
        Routing {
            apps: vec![AppRule::name("node")],
            bypass_apps: vec![AppRule::name("chrome")],
            domains: vec!["*.Corp.Example.com".into(), "corp.example.com".into(), "lan".into()],
            ..Routing::default()
        }
    }

    #[test]
    fn domains_use_the_tunnel_for_every_app() {
        let config = build_config(&tunnel(domain_routing(), &["10.8.0.2/24"]), &opts()).unwrap();
        let (first, rules) = around_sniffing(&config);
        let domains = json!(["corp.example.com", "lan"]);
        assert_eq!(first.len(), 3);
        assert_eq!(first[2], rules[4]);

        // Bypassed apps still win: they come first.
        assert_eq!(rules[1]["process_path_regex"][0], r"(?i)(?:^|\\)chrome\.exe$");
        assert_eq!(rules[1]["outbound"], DIRECT_TAG);
        // Then the selected apps, then the domains from any app, each still
        // limited to the allowed IPs. The tunnel has no IPv6, so IPv6 to
        // them is refused instead of going around the tunnel.
        assert_eq!(rules[3]["process_path_regex"][0], r"(?i)(?:^|\\)node\.exe$");
        assert_eq!(rules.last().unwrap()["outbound"], TUNNEL_TAG);
        assert_eq!(
            rules[4],
            json!({
                "type": "logical",
                "mode": "and",
                "rules": [{ "domain_suffix": domains }, { "ip_cidr": ["::/0"] }],
                "action": "reject",
            })
        );
        assert_eq!(
            rules[5],
            json!({
                "type": "logical",
                "mode": "and",
                "rules": [{ "domain_suffix": domains }, { "ip_cidr": ["0.0.0.0/0"] }],
                "outbound": TUNNEL_TAG,
            })
        );
        assert_eq!(rules.len(), 6);

        // Their lookups go to the tunnel's DNS; everything else stays normal.
        assert_eq!(config["dns"]["rules"], json!([{ "domain_suffix": domains, "server": DNS_TUNNEL_TAG }]));
        assert_eq!(config["dns"]["final"], DNS_DIRECT_TAG);
        assert_eq!(config["dns"]["servers"][1]["tag"], DNS_TUNNEL_TAG);
        assert_eq!(config["dns"]["servers"][1]["detour"], TUNNEL_TAG);
    }

    #[test]
    fn domains_without_a_tunnel_dns_server_use_normal_dns() {
        let mut t = tunnel(domain_routing(), &["10.8.0.2/24"]);
        t.interface.dns.clear();
        let config = build_config(&t, &opts()).unwrap();
        assert!(config["dns"].get("rules").is_none());
        assert_eq!(config["dns"]["servers"].as_array().unwrap().len(), 1);
        let last = config["route"]["rules"].as_array().unwrap().last().unwrap().clone();
        assert_eq!(last["type"], "logical");
        assert_eq!(last["outbound"], TUNNEL_TAG);
    }

    #[test]
    fn domains_only_change_dns_when_every_app_is_tunneled() {
        let routing = Routing { app_mode: AppMode::All, ..domain_routing() };
        let config = build_config(&tunnel(routing.clone(), &["10.8.0.2/24"]), &opts()).unwrap();
        assert!(!config["route"].to_string().contains("domain_suffix"));
        assert_eq!(config["dns"]["rules"][0]["server"], DNS_TUNNEL_TAG);

        // With every lookup going to the tunnel already, no rule is needed.
        let routing = Routing { dns_mode: DnsMode::Tunnel, ..routing };
        let config = build_config(&tunnel(routing, &["10.8.0.2/24"]), &opts()).unwrap();
        assert!(config["dns"].get("rules").is_none());
        assert_eq!(config["dns"]["final"], DNS_TUNNEL_TAG);
    }

    #[test]
    fn blocked_mode_refuses_domains_and_their_lookups() {
        let routing = Routing { kill_switch: true, ..domain_routing() };
        let blocked = build_config(&tunnel(routing, &["10.8.0.2/24"]), &EngineOptions { mode: EngineMode::Blocked, ..opts() }).unwrap();
        let last = blocked["route"]["rules"].as_array().unwrap().last().unwrap().clone();
        assert_eq!(last["type"], "logical");
        assert_eq!(last["action"], "reject");
        assert!(last.get("outbound").is_none());
        assert_eq!(
            blocked["dns"]["rules"],
            json!([{ "domain_suffix": ["corp.example.com", "lan"], "action": "reject" }])
        );
        assert_eq!(blocked["dns"]["servers"].as_array().unwrap().len(), 1);
        assert_eq!(blocked["dns"]["final"], DNS_DIRECT_TAG);
    }

    /// Validates generated configs with a real sing-box binary when one is
    /// available (run `pnpm fetch:engine` first). Skipped otherwise.
    #[test]
    fn sing_box_accepts_generated_configs() {
        let exe = std::env::var("SPLITWIRE_SING_BOX").map(std::path::PathBuf::from).unwrap_or_else(|_| {
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/sing-box").join(crate::consts::ENGINE_EXE)
        });
        if !exe.exists() {
            eprintln!("skipping: {} not found", exe.display());
            return;
        }
        let routings = [
            Routing {
                app_mode: AppMode::Selected,
                apps: vec![
                    AppRule::name("node"),
                    AppRule { kind: AppRuleKind::Keyword, value: "docker".into(), path_hint: None },
                    AppRule { kind: AppRuleKind::Folder, value: r"C:\Program Files (x86)\Steam".into(), path_hint: None },
                ],
                bypass_apps: vec![AppRule::name("chrome")],
                bypass_ips: vec!["192.168.0.0/16".parse().unwrap()],
                bypass_hosts: vec!["home.example.net".into()],
                domains: vec!["corp.example.com".into(), "lan".into()],
                dns_mode: DnsMode::System,
                kill_switch: true,
            },
            Routing { app_mode: AppMode::All, dns_mode: DnsMode::Tunnel, ..Routing::default() },
            Routing { domains: vec!["corp.example.com".into()], ..Routing::default() },
        ];
        let hosts = [
            opts(),
            EngineOptions { host_ipv6: false, ..opts() },
            EngineOptions { platform: Platform::Linux, hijack_dns: vec!["192.168.1.1".parse().unwrap()], ..opts() },
            EngineOptions { peer_address: Some("203.0.113.10".parse().unwrap()), ..opts() },
            EngineOptions { mode: EngineMode::Blocked, ..opts() },
            EngineOptions { mode: EngineMode::Blocked, host_ipv6: false, ..opts() },
            EngineOptions {
                bypass_addresses: vec!["198.51.100.20".parse().unwrap(), "2001:db8::20".parse().unwrap()],
                ..opts()
            },
        ];
        for (routing, host) in routings.iter().flat_map(|r| hosts.iter().map(move |h| (r.clone(), h))) {
            let config = build_config(&tunnel(routing, &["10.8.0.2/24"]), host).unwrap();
            let mut child = std::process::Command::new(&exe)
                .args(["check", "-c", "stdin"])
                .stdin(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            use std::io::Write;
            child.stdin.take().unwrap().write_all(config.to_string().as_bytes()).unwrap();
            let output = child.wait_with_output().unwrap();
            assert!(output.status.success(), "sing-box rejected config: {}", String::from_utf8_lossy(&output.stderr));
        }
    }
}
