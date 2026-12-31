// UI-side helpers for app rules, IP ranges and domains. Matching mirrors
// AppRule::to_path_regex and check_domain in crates/splitwire-core/src/model.rs.

import { basename } from "./format";
import { isLinux } from "./platform";
import type { AppRule, AppRuleKind, ProcessInfo, Routing } from "./types";

/** A program's name without ".exe", which rules leave out on Windows. */
export const stripExe = (name: string) => (isLinux ? name : name.replace(/\.exe$/i, ""));
const normPath = (path: string) =>
  isLinux ? path.trim().replace(/(?<=.)\/+$/, "") : path.trim().replace(/\//g, "\\").replace(/\\+$/, "");
/** Paths tell upper and lower case apart on Linux, so rules do too. */
const pathKey = (path: string) => (isLinux ? normPath(path) : normPath(path).toLowerCase());
const SEP = isLinux ? "/" : "\\";

/** A key that's equal for rules matching the same thing. */
export function ruleKey(rule: AppRule): string {
  const value = rule.value.trim();
  switch (rule.kind) {
    case "name":
      return `name:${stripExe(value).toLowerCase()}`;
    case "path":
    case "folder":
      return `${rule.kind}:${pathKey(value)}`;
    case "keyword":
      return `keyword:${value.toLowerCase()}`;
  }
}

export function ruleMatchesPath(rule: AppRule, path: string): boolean {
  const name = basename(path).toLowerCase();
  const value = rule.value.trim().toLowerCase();
  switch (rule.kind) {
    case "name":
      return stripExe(name) === stripExe(value) && (isLinux || name.endsWith(".exe"));
    case "path":
      return pathKey(path) === pathKey(rule.value);
    case "folder":
      return pathKey(path).startsWith(`${pathKey(rule.value)}${SEP}`);
    case "keyword":
      return name.includes(value);
  }
}

/** Running process this rule would match, used for icons and descriptions. */
export function matchProcess(rule: AppRule, processes: ProcessInfo[]): ProcessInfo | undefined {
  return processes.find((p) => ruleMatchesPath(rule, p.path));
}

/** Program whose icon represents this rule. Folder and keyword rules use a glyph instead. */
export function ruleIconPath(rule: AppRule, processes: ProcessInfo[]): string | null {
  if (rule.kind === "folder" || rule.kind === "keyword") return null;
  if (rule.pathHint) return rule.pathHint;
  if (rule.kind === "path") return rule.value;
  return matchProcess(rule, processes)?.path ?? null;
}

export interface RuleLabel {
  title: string;
  detail: string;
}

export function ruleLabel(rule: AppRule, processes: ProcessInfo[]): RuleLabel {
  const value = rule.value.trim();
  switch (rule.kind) {
    case "name": {
      const exe = isLinux || /\.exe$/i.test(value) ? value : `${value}.exe`;
      const description = matchProcess(rule, processes)?.description;
      return { title: description || stripExe(value), detail: exe };
    }
    case "path": {
      const description = matchProcess(rule, processes)?.description;
      return { title: description || stripExe(basename(value)), detail: value };
    }
    case "folder":
      return { title: `${basename(value)} folder`, detail: `${normPath(value)}${SEP}…` };
    case "keyword":
      return { title: `Names containing “${value}”`, detail: `*${value}*${isLinux ? "" : ".exe"}` };
  }
}

export const KIND_LABEL: Record<AppRuleKind, string> = {
  name: isLinux ? "Program name" : "Exe name",
  path: "Exact file",
  folder: "Folder",
  keyword: "Name contains",
};

/** Keys of rules that appear in both lists. */
export function conflictKeys(routing: Routing): Set<string> {
  const bypass = new Set(routing.bypassApps.map(ruleKey));
  return new Set(routing.apps.map(ruleKey).filter((key) => bypass.has(key)));
}

export function ruleHasError(rule: AppRule): string | null {
  const value = rule.value.trim();
  if (!value) return "Enter a value";
  const hasSep = isLinux ? value.includes("/") : /[\\/]/.test(value);
  if ((rule.kind === "name" || rule.kind === "keyword") && hasSep) {
    return "Use an exact file or folder rule to match by location";
  }
  const fullPath = isLinux ? /^\// : /^([a-z]:[\\/]|\\\\|\/\/)/i;
  if ((rule.kind === "path" || rule.kind === "folder") && !fullPath.test(value)) {
    return `Use a full path, like ${isLinux ? "/opt/app" : "C:\\Program Files\\App"}`;
  }
  return null;
}

// ---- IP addresses and ranges ----

function isIpv4(s: string): boolean {
  const parts = s.split(".");
  return (
    parts.length === 4 &&
    parts.every((p) => /^\d{1,3}$/.test(p) && Number(p) <= 255 && (p === "0" || !p.startsWith("0")))
  );
}

function isIpv6(s: string): boolean {
  if (!s.includes(":") || !/^[0-9a-f:.]+$/i.test(s)) return false;
  const halves = s.split("::");
  if (halves.length > 2) return false;
  const groups = (part: string) => (part === "" ? [] : part.split(":"));
  const all = [...groups(halves[0] ?? ""), ...groups(halves[1] ?? "")];
  let count = all.length;
  // An embedded IPv4 address at the end counts as two groups.
  const last = all[all.length - 1];
  if (last?.includes(".")) {
    if (!isIpv4(last)) return false;
    all.pop();
    count += 1;
  }
  if (!all.every((g) => /^[0-9a-f]{1,4}$/i.test(g))) return false;
  return halves.length === 2 ? count < 8 : count === 8;
}

export function isIp(s: string): boolean {
  return isIpv4(s) || isIpv6(s);
}

export function isCidr(s: string): boolean {
  const [ip, prefix, ...rest] = s.trim().split("/");
  if (rest.length || !ip) return false;
  if (prefix === undefined) return isIp(ip);
  if (!/^\d{1,3}$/.test(prefix)) return false;
  const bits = Number(prefix);
  if (isIpv4(ip)) return bits <= 32;
  if (isIpv6(ip)) return bits <= 128;
  return false;
}

/** Adds /32 or /128 to bare addresses, as the backend expects CIDR strings. */
export function toCidr(s: string): string {
  const value = s.trim();
  if (value.includes("/")) return value;
  return value.includes(":") ? `${value}/128` : `${value}/32`;
}

/** Splits "a, b\nc" into trimmed items. */
export function splitList(s: string): string[] {
  return s
    .split(/[\s,]+/)
    .map((x) => x.trim())
    .filter(Boolean);
}

// ---- Domains ----

const DOMAIN_LABEL = /^(?!-)[a-z0-9_-]{1,63}(?<!-)$/;

/**
 * Turns what people paste ("https://Wiki.Corp.example.com/page",
 * "*.corp.example.com") into the form rules match: "wiki.corp.example.com",
 * "corp.example.com". International names become their xn-- form.
 */
export function parseDomain(input: string): { domain: string } | { error: string } {
  let value = input.trim().replace(/^[a-z][a-z0-9+.-]*:\/\//i, "");
  value = (value.split(/[/?#]/)[0] ?? "").replace(/^.*@/, "");
  if (!isIp(value)) value = value.replace(/:\d*$/, "");
  value = value.replace(/^\*\./, "").replace(/^\.+|\.+$/g, "");
  if (isIp(value) || isIp(value.replace(/^\[|\]$/g, ""))) return { error: "Use a domain here, not an IP address" };
  let host: string;
  try {
    host = new URL(`http://${value}`).hostname;
  } catch {
    host = "";
  }
  // The URL parser reads shorthand like "10.1" as an IPv4 address.
  if (isIp(host)) return { error: "Use a domain here, not an IP address" };
  if (!host || host.length > 253 || !host.split(".").every((label) => DOMAIN_LABEL.test(label))) {
    return { error: `“${input.trim()}” isn't a domain, like corp.example.com` };
  }
  return { domain: host };
}

/**
 * A Direct destination hostname, from what people paste, like parseDomain.
 * One exact name, since Splitwire has to look it up: no wildcards.
 */
export function parseHost(input: string): { host: string } | { error: string } {
  if (input.trim().startsWith("*")) {
    return { error: "Wildcards can't be looked up. Enter one exact name, like home.example.com" };
  }
  const parsed = parseDomain(input);
  return "domain" in parsed ? { host: parsed.domain } : { error: `“${input.trim()}” isn't an IP address, range or hostname` };
}

/** Whether `host` is `domain` or one of its subdomains. */
export function inDomain(host: string, domain: string): boolean {
  const h = host.toLowerCase();
  return h === domain || h.endsWith(`.${domain}`);
}
