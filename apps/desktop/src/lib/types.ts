// Mirrors the Rust types in crates/splitwire-core (model.rs, ipc.rs, wgconf.rs)
// and apps/desktop/src-tauri. Keep the two in sync.

// ---- Tunnel model (splitwire-core/src/model.rs) ----

export interface Tunnel {
  id: string;
  name: string;
  interface: TunnelInterface;
  peer: Peer;
  routing: Routing;
}

export interface TunnelInterface {
  /** Base64 WireGuard private key. */
  privateKey: string;
  /** CIDR strings, e.g. "10.8.0.2/24". */
  addresses: string[];
  /** IP addresses. */
  dns: string[];
  mtu: number | null;
}

export interface Peer {
  publicKey: string;
  presharedKey: string | null;
  /** "host:port", "ip:port" or "[ipv6]:port". */
  endpoint: string;
  /** CIDR strings. Destinations that go through the tunnel. */
  allowedIps: string[];
  /** Seconds; null when off. */
  persistentKeepalive: number | null;
}

/**
 * A connection is tunneled when it's in scope (its app is every app or one of
 * `apps`, or its destination is one of `domains`), its app isn't in
 * `bypassApps`, its destination is inside the peer's allowed IPs, and its
 * destination isn't in `bypassIps` or `bypassHosts`. Bypass rules win.
 */
export interface Routing {
  appMode: AppMode;
  /** Apps to tunnel when appMode is "selected". */
  apps: AppRule[];
  /** Apps that never use the tunnel. */
  bypassApps: AppRule[];
  /** CIDR strings that never use the tunnel. */
  bypassIps: string[];
  /**
   * Hostnames whose addresses never use the tunnel. The service looks them up
   * when it connects and every few minutes while connected. Lowercase, like
   * "home.example.com".
   */
  bypassHosts: string[];
  /**
   * Domains, and their subdomains, that use the tunnel whichever app connects
   * to them. Their lookups go to the tunnel's DNS server, if it has one, even
   * when dnsMode is "system". Lowercase, like "corp.example.com".
   */
  domains: string[];
  dnsMode: DnsMode;
  /**
   * While the tunnel is down and the service is bringing it back, block the
   * traffic that would have used it instead of letting it go direct.
   */
  killSwitch: boolean;
}

/** "all": every app except bypassed ones. "selected": only `apps`. */
export type AppMode = "all" | "selected";

/**
 * The system resolves DNS for all apps in one place, so this can't be set per
 * app. "system": normal network DNS, except for `domains`. "tunnel":
 * every lookup goes to the tunnel's DNS servers through the tunnel.
 */
export type DnsMode = "system" | "tunnel";

export interface AppRule {
  kind: AppRuleKind;
  value: string;
  /** Exe path this rule was created from; only used to show an icon. */
  pathHint: string | null;
}

/**
 * name: exact program name ("node.exe", ".exe" optional; "node" on Linux)
 * path: exact program path ("C:\Tools\node.exe", "/opt/node/bin/node")
 * folder: every program inside a folder, including subfolders
 * keyword: program name contains the text ("docker")
 */
export type AppRuleKind = "name" | "path" | "folder" | "keyword";

export interface ValidationError {
  /** camelCase field path, e.g. "peer.endpoint" or "routing.apps.2". */
  field: string;
  message: string;
}

export interface ImportedTunnel {
  /** Not saved yet; call saveTunnel to keep it. */
  tunnel: Tunnel;
  warnings: string[];
}

// ---- Service status (splitwire-core/src/ipc.rs) ----

export type ConnectionState =
  | "disconnected"
  | "connecting"
  | "connected"
  /** The tunnel dropped after it was up; the service is bringing it back. */
  | "reconnecting"
  | "disconnecting"
  /** The connect attempt failed. Not retried. */
  | "failed";

export interface EngineStatus {
  state: ConnectionState;
  tunnelId: string | null;
  tunnelName: string | null;
  /** Unix ms when the tunnel came up. */
  connectedAt: number | null;
  error: string | null;
  traffic: Traffic;
  /** Whether traffic actually gets through the tunnel. Only meaningful while connected. */
  health: Health;
  /** What the kill switch is blocking right now. */
  blocking: Blocking;
  /** Progress while reconnecting. */
  reconnect: Reconnect | null;
}

/**
 * "off": nothing (kill switch off, or the tunnel is up).
 * "apps": traffic that would use the tunnel is refused; other apps work.
 * "all": everything except the engine, while the engine restarts.
 */
export type Blocking = "off" | "apps" | "all";

export interface Reconnect {
  /** Failures behind the current back-off: failed attempts, and drops soon after a reconnect. */
  failures: number;
  /** Unix ms of the next attempt; null while one is running. */
  retryAt: number | null;
}

/**
 * Result of periodically fetching a test URL through the tunnel.
 * "unsupported": not probed (turned off in settings, or the tunnel only
 * carries some networks so a public test page proves nothing).
 */
export type Health =
  | { state: "unknown" }
  | { state: "checking" }
  | { state: "ok"; latencyMs: number }
  | { state: "failing"; message: string }
  | { state: "unsupported" };

export interface Traffic {
  tunnel: RouteTraffic;
  direct: RouteTraffic;
}

export interface RouteTraffic {
  /** Bytes since the tunnel came up. */
  upload: number;
  download: number;
  /** Bytes per second. */
  uploadRate: number;
  downloadRate: number;
  /** Open connections right now. */
  connections: number;
}

export type Route = "tunnel" | "direct" | "other";

export interface Connection {
  id: string;
  processPath: string | null;
  processName: string | null;
  network: "tcp" | "udp" | string;
  /** Domain when known, otherwise IP. */
  host: string;
  port: number;
  route: Route;
  upload: number;
  download: number;
  /** RFC 3339. */
  startedAt: string | null;
}

export type LogLevel = "debug" | "info" | "warn" | "error";
export type LogSource = "service" | "engine";

export interface LogEntry {
  seq: number;
  /** Unix ms. */
  time: number;
  level: LogLevel;
  source: LogSource;
  message: string;
}

// ---- Desktop app (apps/desktop/src-tauri) ----

/** Whether the background service can be reached. */
export type ServiceStatus =
  | { kind: "notInstalled" }
  | { kind: "stopped" }
  | { kind: "unreachable"; message: string }
  | {
      kind: "running";
      serviceVersion: string;
      engineVersion: string | null;
      status: EngineStatus;
    };

export interface ProcessInfo {
  /** Exe file name, e.g. "Code.exe". */
  name: string;
  /** Full exe path. */
  path: string;
  /** The app's name, e.g. "Visual Studio Code". */
  description: string | null;
  /** How many running processes use this exe. */
  instances: number;
}

export interface PickedApp {
  name: string;
  path: string;
  description: string | null;
}

export interface KeyPair {
  privateKey: string;
  publicKey: string;
}

export interface Settings {
  /** Closing the window hides it to the tray instead of quitting. */
  closeToTray: boolean;
  launchAtLogin: boolean;
  /** Connect to lastTunnelId when the app starts. */
  connectOnLaunch: boolean;
  lastTunnelId: string | null;
  /** Check GitHub for new releases in the background. */
  autoCheckUpdates: boolean;
  /** Fetch a test page through the tunnel every 30 s (applies on next connect). */
  healthCheck: boolean;
  /** Take the colors of the desktop's theme, on Omarchy. */
  followDesktopTheme: boolean;
}

/** What the UI adapts to, besides the platform (see platform.ts). */
export interface Environment {
  /** The window manager arranges windows, so there's nothing to minimize or maximize. */
  tiling: boolean;
  /** Whether the app installs its own updates, rather than the system's package manager. */
  updatesItself: boolean;
  /** Null unless this is Omarchy. */
  theme: DesktopTheme | null;
}

/** Colors as "#rrggbb". */
export interface DesktopTheme {
  accent: string;
  background: string;
  foreground: string;
}

export interface UpdateInfo {
  version: string;
  currentVersion: string;
  /** Release notes, Markdown. */
  notes: string | null;
  /** RFC 3339. */
  date: string | null;
}

export interface UpdateProgress {
  /** Bytes so far. */
  downloaded: number;
  total: number | null;
}

/** Shape of a rejected command promise. */
export type CommandError =
  | { kind: "validation"; errors: ValidationError[] }
  | { kind: "service"; message: string }
  | { kind: "other"; message: string };
