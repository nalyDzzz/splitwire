import clsx from "clsx";
import { AnimatePresence, motion } from "motion/react";
import { ArrowDownUp, Plus, TriangleAlert, X } from "lucide-react";
import { useState, type ReactNode } from "react";

import { AppIcon } from "@/components/AppIcon";
import { Button, Segmented, Switch } from "@/components/ui";
import { plural } from "@/lib/format";
import { isLinux } from "@/lib/platform";
import {
  KIND_LABEL,
  conflictKeys,
  isCidr,
  parseDomain,
  parseHost,
  ruleIconPath,
  ruleKey,
  ruleLabel,
  toCidr,
} from "@/lib/rules";
import type { AppMode, AppRule, Routing, Tunnel } from "@/lib/types";
import { useStore } from "@/store";

type ListName = "apps" | "bypassApps";

export function RoutingEditor({ tunnel }: { tunnel: Tunnel }) {
  const saveTunnel = useStore((s) => s.saveTunnel);
  const openDialog = useStore((s) => s.openDialog);
  const errors = useStore((s) => s.errors[tunnel.id]);
  const routing = tunnel.routing;
  const conflicts = conflictKeys(routing);

  const update = (fn: (r: Routing) => Routing) => void saveTunnel({ ...tunnel, routing: fn(routing) });

  const remove = (list: ListName, index: number) =>
    update((r) => ({ ...r, [list]: r[list].filter((_, i) => i !== index) }));

  const move = (from: ListName, index: number) => {
    const to: ListName = from === "apps" ? "bypassApps" : "apps";
    update((r) => {
      const rule = r[from][index]!;
      const target = r[to].some((x) => ruleKey(x) === ruleKey(rule)) ? r[to] : [...r[to], rule];
      return { ...r, [from]: r[from].filter((_, i) => i !== index), [to]: target };
    });
  };

  const keepInTunnel = () =>
    update((r) => ({ ...r, bypassApps: r.bypassApps.filter((x) => !conflicts.has(ruleKey(x))) }));

  const conflictRules = routing.apps.filter((r) => conflicts.has(ruleKey(r)));
  const fieldError = (list: ListName, index: number) =>
    errors?.find((e) => e.field === `routing.${list}.${index}`)?.message ?? null;
  const domainError = errors?.find((e) => e.field.startsWith("routing.domains."));
  const hostError = errors?.find((e) => e.field.startsWith("routing.bypassHosts."));

  const dnsServer = tunnel.interface.dns[0];
  const allLookupsInTunnel = routing.dnsMode === "tunnel" && !!dnsServer;
  const hasDomains = routing.domains.length > 0;

  return (
    <div className="flex max-w-[1080px] flex-col gap-9">
      <Section
        tone="lamp"
        title="Through the tunnel"
        description={
          routing.appMode === "selected"
            ? "Only these apps use the tunnel. Everything else stays on your normal connection."
            : "Every app uses the tunnel, except the ones under Always direct."
        }
        aside={
          <Segmented<AppMode>
            value={routing.appMode}
            onChange={(appMode) => update((r) => ({ ...r, appMode }))}
            options={[
              { value: "selected", label: "Only selected apps" },
              { value: "all", label: "All apps" },
            ]}
          />
        }
      >
        <AnimatePresence initial={false}>
          {routing.appMode === "selected" && routing.apps.length === 0 && (
            <Notice key="empty" tone="lamp">
              No apps are selected, so nothing will use the tunnel. Add the apps you want to route.
            </Notice>
          )}
          {routing.appMode === "selected" && conflictRules.length > 0 && (
            <Notice key="conflict" tone="signal">
              <span>
                {conflictRules.length === 1
                  ? `${ruleLabel(conflictRules[0]!, []).detail} is also under Always direct, so it won't use the tunnel.`
                  : `${plural(conflictRules.length, "app")} are also under Always direct, so they won't use the tunnel: ${conflictRules
                      .map((r) => ruleLabel(r, []).detail)
                      .join(", ")}.`}
              </span>
              <Button size="sm" variant="outline" onClick={keepInTunnel}>
                Keep in tunnel
              </Button>
            </Notice>
          )}
        </AnimatePresence>

        {routing.appMode === "selected" ? (
          <RuleGrid
            rules={routing.apps}
            list="apps"
            conflicts={conflicts}
            errorFor={(i) => fieldError("apps", i)}
            onRemove={(i) => remove("apps", i)}
            onMove={(i) => move("apps", i)}
            onAdd={() => openDialog({ kind: "picker", target: "apps" })}
          />
        ) : (
          routing.apps.length > 0 && (
            <p className="text-xs text-ink-3">
              Your {plural(routing.apps.length, "selected app")} are kept for when you switch back to Only selected apps.
            </p>
          )
        )}
      </Section>

      <Section
        tone="track"
        title="Always direct"
        description={
          routing.appMode === "selected"
            ? "These apps never use the tunnel, even if they're also selected above."
            : "These apps never use the tunnel."
        }
      >
        <RuleGrid
          rules={routing.bypassApps}
          list="bypassApps"
          conflicts={routing.appMode === "selected" ? conflicts : new Set()}
          errorFor={(i) => fieldError("bypassApps", i)}
          onRemove={(i) => remove("bypassApps", i)}
          onMove={(i) => move("bypassApps", i)}
          onAdd={() => openDialog({ kind: "picker", target: "bypassApps" })}
        />
      </Section>

      <Section
        tone="lamp"
        title="Tunnel domains"
        description="Any app that connects to these domains or their subdomains goes through the tunnel. Use it for internal sites, or sites you want to reach from the tunnel's network. Always direct apps still go direct."
      >
        <ChipInput
          values={routing.domains}
          onChange={(domains) => update((r) => ({ ...r, domains }))}
          parse={(item) => {
            const parsed = parseDomain(item);
            return "domain" in parsed ? { value: parsed.domain } : parsed;
          }}
          placeholder="Add a domain, like corp.example.com"
          error={domainError ? `${routing.domains[Number(domainError.field.split(".")[2])] ?? ""}: ${domainError.message}` : null}
        />
        {hasDomains && (
          <p className="text-xs text-ink-3">
            {routing.appMode === "all"
            ? allLookupsInTunnel || !dnsServer
              ? "Every app already uses the tunnel, so this list only matters with Only selected apps."
              : `Every app already uses the tunnel, so here this only sends their lookups to ${dnsServer}.`
            : allLookupsInTunnel
              ? `Their names are looked up with ${dnsServer} through the tunnel, like every other name.`
              : dnsServer
                ? `Their names are looked up with ${dnsServer} through the tunnel, so internal names work. Other names use your normal DNS.`
                : "This tunnel has no DNS server, so their names are looked up with your normal DNS. For internal names, add the tunnel's DNS server in WireGuard settings."}
          </p>
        )}
      </Section>

      <Section
        tone="track"
        title="Direct destinations"
        description="Traffic to these addresses and hostnames goes straight out your normal connection, whichever app sends it. Add servers here for apps that only work with a fully direct connection, like remote desktop tools. Your local network already stays direct."
      >
        <ChipInput
          values={[...routing.bypassIps, ...routing.bypassHosts]}
          onChange={(values) =>
            update((r) => ({
              ...r,
              bypassIps: values.filter(isCidr),
              bypassHosts: values.filter((v) => !isCidr(v)),
            }))
          }
          parse={(item) => {
            if (isCidr(item)) return { value: toCidr(item) };
            const parsed = parseHost(item);
            return "host" in parsed ? { value: parsed.host } : parsed;
          }}
          placeholder="Add an address, range or hostname, like home.example.com"
          error={hostError ? `${routing.bypassHosts[Number(hostError.field.split(".")[2])] ?? ""}: ${hostError.message}` : null}
        />
        {routing.bypassHosts.length > 0 && (
          <p className="text-xs text-ink-3">
            Hostnames are looked up when you connect and again every couple of minutes, so a server on dynamic DNS
            keeps working. A new address restarts the engine, which cuts open connections for a moment, at most once
            every 10 minutes. Use names whose addresses rarely change, not big websites.
          </p>
        )}
      </Section>

      <Section
        title="Kill switch"
        description="Splitwire always reconnects a dropped tunnel by itself. This decides what happens until it's back."
      >
        <div className="flex items-center justify-between gap-6 rounded-xl border border-rule bg-plate px-4 py-3">
          <div>
            <p className="text-[13px] font-medium">
              {routing.appMode === "all" ? "Block apps while the tunnel is down" : "Block these apps while the tunnel is down"}
            </p>
            <p className="mt-0.5 text-xs text-ink-3">
              {routing.killSwitch
                ? routing.appMode === "all"
                  ? "Only Always direct apps can connect until the tunnel is back."
                  : hasDomains
                    ? "The apps and domains above can't connect until the tunnel is back. Everything else keeps working."
                    : "The apps above can't connect until the tunnel is back. Other apps keep working."
                : routing.appMode === "all"
                  ? "Off: apps use your normal connection until the tunnel is back."
                  : hasDomains
                    ? "Off: the apps and domains above use your normal connection until the tunnel is back."
                    : "Off: the apps above use your normal connection until the tunnel is back."}
            </p>
            {routing.killSwitch && (
              <p className="mt-1.5 text-xs text-ink-3">
                For the second or two the engine takes to restart, all traffic is blocked.
                {allLookupsInTunnel
                  ? " DNS lookups are blocked too, since this tunnel sends them through the tunnel."
                  : hasDomains && dnsServer && " Lookups for tunnel domains are blocked too."}
              </p>
            )}
          </div>
          <Switch
            label="Kill switch"
            checked={routing.killSwitch}
            onChange={(killSwitch) => update((r) => ({ ...r, killSwitch }))}
          />
        </div>
      </Section>

      <Section
        title="DNS"
        description={`${isLinux ? "The system" : "Windows"} looks up names for every app in one place, so this applies to all apps, not only tunneled ones.`}
      >
        <div className="flex items-center justify-between gap-6 rounded-xl border border-rule bg-plate px-4 py-3">
          <div>
            <p className="text-[13px] font-medium">Send DNS lookups through the tunnel</p>
            <p className="mt-0.5 text-xs text-ink-3">
              {dnsServer
                ? routing.dnsMode === "tunnel"
                  ? `Every lookup goes to ${dnsServer} through the tunnel.`
                  : hasDomains
                    ? `Lookups use your normal network's DNS, except for tunnel domains. Turn on to use ${dnsServer} for every lookup.`
                    : `Lookups use your normal network's DNS. Turn on to use ${dnsServer} instead.`
                : "Add a DNS server in WireGuard settings to use this."}
            </p>
          </div>
          <Switch
            label="Send DNS lookups through the tunnel"
            checked={routing.dnsMode === "tunnel"}
            disabled={!tunnel.interface.dns.length}
            onChange={(on) => update((r) => ({ ...r, dnsMode: on ? "tunnel" : "system" }))}
          />
        </div>
      </Section>
    </div>
  );
}

function Section({
  title,
  description,
  aside,
  tone,
  children,
}: {
  title: string;
  description: string;
  aside?: ReactNode;
  tone?: "lamp" | "track";
  children: ReactNode;
}) {
  return (
    <section className="flex flex-col gap-3.5">
      <div className="flex items-end justify-between gap-6">
        <div className="min-w-0">
          <h3 className="flex items-center gap-2.5 font-semiexpanded text-[14.5px] font-semibold tracking-[-0.01em]">
            {tone && (
              <span
                aria-hidden
                className={clsx(
                  "h-[3px] w-4 rounded-full",
                  tone === "lamp" ? "bg-lamp shadow-[0_0_8px_color-mix(in_srgb,var(--color-lamp)_60%,transparent)]" : "bg-track/70",
                )}
              />
            )}
            {title}
          </h3>
          <p className="mt-1 text-sm text-ink-3">{description}</p>
        </div>
        {aside}
      </div>
      {children}
    </section>
  );
}

function Notice({ tone, children }: { tone: "lamp" | "signal"; children: ReactNode }) {
  return (
    <motion.div
      initial={{ opacity: 0, height: 0 }}
      animate={{ opacity: 1, height: "auto" }}
      exit={{ opacity: 0, height: 0 }}
      className="overflow-hidden"
    >
      <div
        className={clsx(
          "flex items-center justify-between gap-4 rounded-xl border px-3.5 py-2.5 text-sm",
          tone === "lamp" ? "border-lamp/25 bg-lamp-deep/50 text-lamp-2" : "border-signal/30 bg-signal-deep/60 text-signal-2",
        )}
      >
        <span className="flex items-center gap-2.5">
          <TriangleAlert size={15} className="shrink-0" />
          {children}
        </span>
      </div>
    </motion.div>
  );
}

function RuleGrid({
  rules,
  list,
  conflicts,
  errorFor,
  onRemove,
  onMove,
  onAdd,
}: {
  rules: AppRule[];
  list: ListName;
  conflicts: Set<string>;
  errorFor: (index: number) => string | null;
  onRemove: (index: number) => void;
  onMove: (index: number) => void;
  onAdd: () => void;
}) {
  const processes = useStore((s) => s.processes);
  const seen = new Map<string, number>();
  return (
    <div className="grid grid-cols-[repeat(auto-fill,minmax(232px,1fr))] gap-2">
      <AnimatePresence initial={false}>
        {rules.map((rule, index) => {
          const key = ruleKey(rule);
          const occurrence = seen.get(key) ?? 0;
          seen.set(key, occurrence + 1);
          const label = ruleLabel(rule, processes);
          const conflict = conflicts.has(key);
          const error = errorFor(index);
          return (
            <motion.div
              key={occurrence ? `${key}#${occurrence}` : key}
              layout
              initial={{ opacity: 0, scale: 0.96 }}
              animate={{ opacity: 1, scale: 1 }}
              exit={{ opacity: 0, scale: 0.96 }}
              transition={{ duration: 0.18 }}
              className={clsx(
                "group relative flex h-[52px] items-center gap-3 overflow-hidden rounded-xl border bg-plate pr-2 pl-3.5 transition-colors hover:bg-plate-2",
                error ? "border-signal/60" : "border-rule hover:border-rule-2",
              )}
              title={error ?? (conflict ? "Also under Always direct — it won't use the tunnel" : label.detail)}
            >
              <span
                aria-hidden
                className={clsx(
                  "absolute top-3 bottom-3 left-0 w-[2px] rounded-r-full",
                  conflict || error ? "bg-signal" : list === "apps" ? "bg-lamp" : "bg-track/50",
                )}
              />
              <AppIcon
                path={ruleIconPath(rule, processes)}
                name={label.title}
                size={28}
                kind={rule.kind === "folder" || rule.kind === "keyword" ? rule.kind : undefined}
              />
              <span className="min-w-0 flex-1">
                <span className="flex items-center gap-1.5">
                  <span className="truncate text-[13px] font-medium text-ink">{label.title}</span>
                  {conflict && <TriangleAlert size={12} className="shrink-0 text-signal" />}
                </span>
                <span className="flex items-center gap-1.5">
                  {rule.kind !== "name" && (
                    <span className="engrave shrink-0 text-[9px] text-ink-3">{KIND_LABEL[rule.kind]}</span>
                  )}
                  <span className="truncate font-mono text-2xs text-ink-3">{error ?? label.detail}</span>
                </span>
              </span>
              <span className="flex shrink-0 opacity-0 transition-opacity group-focus-within:opacity-100 group-hover:opacity-100">
                <TileAction
                  label={list === "apps" ? "Move to Always direct" : "Move to the tunnel list"}
                  onClick={() => onMove(index)}
                >
                  <ArrowDownUp size={14} />
                </TileAction>
                <TileAction label="Remove" onClick={() => onRemove(index)}>
                  <X size={14} />
                </TileAction>
              </span>
            </motion.div>
          );
        })}
      </AnimatePresence>
      <button
        type="button"
        onClick={onAdd}
        className="flex h-[52px] items-center gap-3 rounded-xl border border-dashed border-rule-2 px-3.5 text-[13px] text-ink-2 transition-colors hover:border-ink-3 hover:bg-plate hover:text-ink"
      >
        <span className="flex size-7 items-center justify-center rounded-lg border border-rule-2">
          <Plus size={15} />
        </span>
        Add app
      </button>
    </div>
  );
}

function TileAction({ label, onClick, children }: { label: string; onClick: () => void; children: ReactNode }) {
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      onClick={onClick}
      className="inline-flex size-7 items-center justify-center rounded-md text-ink-3 transition-colors hover:bg-plate-3 hover:text-ink"
    >
      {children}
    </button>
  );
}

/**
 * Chips typed or pasted as a list. `parse` turns each item into the value to
 * keep, or explains what's wrong with it. `error` is shown when the input has
 * none of its own, e.g. from saving.
 */
function ChipInput({
  values,
  onChange,
  parse,
  placeholder,
  error: savedError,
}: {
  values: string[];
  onChange: (values: string[]) => void;
  parse: (item: string) => { value: string } | { error: string };
  placeholder: string;
  error?: string | null;
}) {
  const [draft, setDraft] = useState("");
  const [inputError, setInputError] = useState<string | null>(null);
  const error = inputError ?? savedError ?? null;

  const commit = () => {
    const items = draft.split(/[\s,]+/).filter(Boolean);
    if (!items.length) return;
    const parsed = items.map(parse);
    const bad = parsed.find((p) => "error" in p);
    if (bad && "error" in bad) {
      setInputError(bad.error);
      return;
    }
    const next = [...values];
    for (const p of parsed) if ("value" in p && !next.includes(p.value)) next.push(p.value);
    onChange(next);
    setDraft("");
    setInputError(null);
  };

  return (
    <div>
      <div
        className={clsx(
          "flex min-h-10 flex-wrap items-center gap-1.5 rounded-xl border bg-sunk px-2 py-1.5 transition-colors focus-within:border-lamp/60",
          error ? "border-signal/60" : "border-rule",
        )}
      >
        {values.map((value) => (
          <span
            key={value}
            className="flex h-7 items-center gap-1 rounded-lg border border-rule-2 bg-plate-2 pr-1 pl-2.5 font-mono text-xs text-ink"
          >
            {value}
            <button
              type="button"
              aria-label={`Remove ${value}`}
              onClick={() => onChange(values.filter((v) => v !== value))}
              className="inline-flex size-5 items-center justify-center rounded text-ink-3 hover:bg-plate-3 hover:text-ink"
            >
              <X size={12} />
            </button>
          </span>
        ))}
        <input
          value={draft}
          spellCheck={false}
          onChange={(e) => {
            setDraft(e.target.value);
            setInputError(null);
          }}
          onKeyDown={(e) => {
            if (e.key === "Enter" || e.key === "," || e.key === " ") {
              e.preventDefault();
              commit();
            } else if (e.key === "Backspace" && !draft && values.length) {
              onChange(values.slice(0, -1));
            }
          }}
          onBlur={commit}
          placeholder={values.length ? "" : placeholder}
          className="h-7 min-w-[180px] flex-1 bg-transparent px-1.5 font-mono text-xs outline-none"
        />
      </div>
      {error && <p className="mt-1.5 text-xs text-signal">{error}</p>}
    </div>
  );
}
