#!/usr/bin/env python3
"""End-to-end test of the installed Linux service, with real routing.

Run as root on a disposable systemd machine (a VM, or a privileged systemd
container) that has the Splitwire package installed. It replaces that
machine's default route, so never run it on a computer you're using: run.sh
runs it in a container.

It builds a tiny internet in a network namespace: a "web" server at
203.0.113.80 that answers with the address it was called from, a WireGuard
server (at an address beyond the local network, like a real one), a DNS server on the normal network, and one inside the tunnel. An app
that uses the tunnel is seen as 10.99.0.2; one that goes direct, as 10.200.0.2.
"""

import json
import os
import re
import shutil
import signal
import socket
import subprocess
import sys
import textwrap
import time

SOCKET = "/run/splitwire/service.sock"
WORK = "/opt/splitwire-e2e"
WEB, WEB6 = "203.0.113.80", "2001:db8:1::80"
VPN = "203.0.113.51"
TUNNEL, DIRECT = "10.99.0.2", "10.200.0.2"
TUNNEL6, DIRECT6 = "fd99::2", "2001:db8:200::2"
UNIT = "splitwire.service"

failures = []
background = []


def sh(command, check=True):
    result = subprocess.run(command, shell=True, text=True, capture_output=True)
    if check and result.returncode:
        sys.exit(f"setup failed: {command}\n{result.stdout}{result.stderr}")
    return result.stdout.strip()


def spawn(command):
    process = subprocess.Popen(command, shell=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, start_new_session=True)
    background.append(process)
    return process


def check(name, got, want):
    ok = want(got) if callable(want) else got == want
    print(f"{'ok  ' if ok else 'FAIL'} {name}" + ("" if ok else f": got {got!r}" + ("" if callable(want) else f", want {want!r}")), flush=True)
    if not ok:
        failures.append(name)
    return ok


def wait_for(what, done, timeout=15):
    deadline = time.time() + timeout
    while time.time() < deadline:
        if value := done():
            return value
        time.sleep(0.05)
    check(what, "timed out", "done")
    return None


def request(message):
    with socket.socket(socket.AF_UNIX) as client:
        client.settimeout(60)
        client.connect(SOCKET)
        client.sendall(json.dumps(message).encode() + b"\n")
        return json.loads(client.makefile().readline())


def status():
    return request({"type": "getStatus"})["status"]


def connect(addresses=("10.99.0.2/24", "fd99::2/64"), **routing):
    tunnel = {
        "id": "e2e",
        "name": "e2e",
        "interface": {"privateKey": KEYS["client"], "addresses": addresses, "dns": ["10.99.0.1"]},
        "peer": {"publicKey": KEYS["server_pub"], "endpoint": "vpn.test:51820", "allowedIps": ["0.0.0.0/0", "::/0"], "persistentKeepalive": 5},
        "routing": {"appMode": "selected", **routing},
    }
    reply = request({"type": "connect", "tunnel": tunnel, "options": {"healthCheck": False}})
    if reply["type"] != "ok":
        check("connect", reply, "ok")


def name(value):
    return {"kind": "name", "value": value}


def seen_as(app, host=WEB, port=80, timeout=4):
    """Which address the web server sees when `app` calls it."""
    host = f"[{host}]" if ":" in host else host
    result = subprocess.run([f"{WORK}/{app}", "-sS", "-m", str(timeout), f"http://{host}:{port}/"], text=True, capture_output=True)
    return result.stdout.strip() or f"error: {result.stderr.strip()}"


def lookup(host):
    return sh(f"getent ahostsv4 {host} | awk '{{print $1; exit}}'", check=False)


def engine_pid():
    return int(sh("pgrep -x sing-box", check=False).split("\n")[0] or 0)


def journal():
    return sh(f"journalctl -u {UNIT} --no-pager -o cat", check=False)


KEYS = {}


def setup():
    os.makedirs(WORK, exist_ok=True)
    # "Apps": the same program under different names and places.
    for app in ("vpnapp", "otherapp", "bypassapp", "suite/one", "updated"):
        os.makedirs(os.path.dirname(f"{WORK}/{app}"), exist_ok=True)
        shutil.copy("/usr/bin/curl", f"{WORK}/{app}")
    if not os.path.exists("/usr/local/bin/linkedapp"):
        os.symlink(f"{WORK}/otherapp", "/usr/local/bin/linkedapp")

    # Copies, because AppArmor on the host may confine the originals by path,
    # even in a container: Ubuntu's `wg` can't read a key in this folder.
    for tool in ("wg", "dnsmasq"):
        shutil.copy(shutil.which(tool), f"{WORK}/{tool}")

    for who in ("client", "server"):
        KEYS[who] = sh("wg genkey")
        KEYS[f"{who}_pub"] = sh(f"echo {KEYS[who]} | wg pubkey")
    with open(f"{WORK}/server.key", "w") as file:
        file.write(KEYS["server"])

    sh("ip netns add isp; ip link add eth-isp type veth peer name uplink netns isp")
    sh("ip addr add 10.200.0.2/24 dev eth-isp; ip -6 addr add 2001:db8:200::2/64 dev eth-isp nodad; ip link set eth-isp up")
    isp = "ip netns exec isp "
    sh(isp + "sh -ec 'ip link set lo up; ip addr add 10.200.0.1/24 dev uplink; ip -6 addr add 2001:db8:200::1/64 dev uplink nodad; ip link set uplink up; "
       f"ip addr add {WEB}/32 dev lo; ip addr add {VPN}/32 dev lo; ip -6 addr add {WEB6}/128 dev lo'")
    sh(isp + f"sh -ec 'ip link add wg0 type wireguard; {WORK}/wg set wg0 listen-port 51820 private-key {WORK}/server.key "
       f"peer {KEYS['client_pub']} allowed-ips 10.99.0.2/32,fd99::2/128; "
       "ip addr add 10.99.0.1/24 dev wg0; ip -6 addr add fd99::1/64 dev wg0 nodad; ip link set wg0 up'")
    sh("ip route del default; ip -6 route del default", check=False)
    sh("ip route add default via 10.200.0.1; ip -6 route add default via 2001:db8:200::1")

    with open(f"{WORK}/web.py", "w") as file:
        file.write(textwrap.dedent("""
            import http.server, socket, sys
            class Web(http.server.BaseHTTPRequestHandler):
                def do_GET(self):
                    body = self.client_address[0].removeprefix("::ffff:").encode()
                    self.send_response(200); self.send_header("Content-Length", str(len(body))); self.end_headers(); self.wfile.write(body)
                def log_message(self, *args): pass
            class Server(http.server.ThreadingHTTPServer):
                address_family = socket.AF_INET6
            Server(("::", int(sys.argv[1])), Web).serve_forever()
        """))
    for port in (80, 8080):
        spawn(isp + f"python3 {WORK}/web.py {port}")
    # A neighbour on another local network, who calls in from there.
    sh("ip netns add lan; ip link add eth-lan type veth peer name eth0 netns lan")
    sh("ip addr add 192.168.77.1/24 dev eth-lan; ip link set eth-lan up")
    sh("ip -n lan addr add 192.168.77.2/24 dev eth0; ip -n lan link set lo up; ip -n lan link set eth0 up")
    spawn(f"ip netns exec lan python3 {WORK}/web.py 80")
    spawn(f"python3 {WORK}/web.py 8088")
    # The same names mean different things on each side, to tell who answered.
    dns = isp + f"{WORK}/dnsmasq --keep-in-foreground --conf-file=/dev/null --no-resolv --no-hosts --bind-interfaces "
    spawn(dns + f"--listen-address=10.200.0.1 --except-interface=lo --address=/vpn.test/{VPN} --address=/who.test/192.0.2.1 --address=/corp.test/192.0.2.1 --address=/web.test/{WEB} --address=/both.test/{WEB} --address=/both.test/{WEB6}")
    spawn(dns + f"--listen-address=10.99.0.1 --except-interface=lo --address=/who.test/192.0.2.99 --address=/corp.test/{WEB} --address=/both.test/{WEB} --address=/both.test/{WEB6}")
    # Linked first: resolved would use the DNS servers of a file it doesn't own.
    sh("ln -sf /run/systemd/resolve/stub-resolv.conf /etc/resolv.conf; systemctl restart systemd-resolved")
    sh("resolvectl dns eth-isp 10.200.0.1; resolvectl default-route eth-isp yes")
    for link in json.loads(sh("resolvectl --json=short status")):
        if link.get("ifname") not in (None, "lo", "eth-isp"):
            sh(f"resolvectl dns {link['ifname']} ''; resolvectl default-route {link['ifname']} no", check=False)

    wait_for("the test internet", lambda: seen_as("otherapp") == DIRECT and lookup("who.test") == "192.0.2.1")
    sh(f"systemctl restart {UNIT}")


def test_apps():
    connect(apps=[name("vpnapp"), {"kind": "folder", "value": f"{WORK}/suite"}])
    check("selected app uses the tunnel", seen_as("vpnapp"), TUNNEL)
    check("selected app uses the tunnel over IPv6", seen_as("vpnapp", WEB6), TUNNEL6)
    check("app in a selected folder uses the tunnel", seen_as("suite/one"), TUNNEL)
    check("another app goes direct", seen_as("otherapp"), DIRECT)
    check("another app goes direct over IPv6", seen_as("otherapp", WEB6), DIRECT6)
    check("lookups use normal DNS", lookup("who.test"), "192.0.2.1")

    slow = spawn(f"{WORK}/vpnapp -s --limit-rate 1 http://{WEB}:8080/")
    listed = wait_for("connection list", lambda: [c for c in request({"type": "getConnections"})["connections"] if c["port"] == 8080])
    if listed:
        check("connection list names the app", (listed[0]["processName"], listed[0]["route"]), ("vpnapp", "tunnel"))
    slow.kill()

    connect(apps=[name("linkedapp")])
    check("a symlink's rule matches the program it leads to", seen_as("otherapp"), TUNNEL)

    # Like a package update while the app runs: the file is replaced, and the
    # running program's path gets " (deleted)" added.
    connect(apps=[name("updated")])
    script = f"sleep 1.5; exec 3<>/dev/tcp/{WEB}/80; printf 'GET / HTTP/1.0\\r\\n\\r\\n' >&3; tail -n1 <&3"
    shutil.copy("/usr/bin/bash", f"{WORK}/updated.new")
    os.replace(f"{WORK}/updated.new", f"{WORK}/updated")
    running = subprocess.Popen([f"{WORK}/updated", "-c", script], stdout=subprocess.PIPE, text=True)
    time.sleep(0.5)
    os.remove(f"{WORK}/updated")
    check("an app keeps its rule after its file is replaced", running.communicate()[0].strip(), TUNNEL)


def test_all_apps_and_bypass():
    connect(appMode="all", bypassApps=[name("bypassapp")], dnsMode="tunnel")
    check("every app uses the tunnel", seen_as("otherapp"), TUNNEL)
    check("... even to other services on the VPN server", seen_as("otherapp", VPN), TUNNEL)
    check("a bypassed app goes direct", seen_as("bypassapp"), DIRECT)
    check("lookups go through the tunnel", lookup("who.test"), "192.0.2.99")
    connect(appMode="all", bypassIps=[f"{WEB}/32"])
    check("a direct destination skips the adapter", seen_as("otherapp"), DIRECT)
    check("... leaving other destinations alone", seen_as("otherapp", WEB6), TUNNEL6)
    connect(appMode="all", bypassHosts=["web.test"])
    check("a direct destination by hostname", seen_as("otherapp"), DIRECT)


def test_tunnel_without_ipv6():
    connect(addresses=["10.99.0.2/24"], appMode="all", bypassApps=[name("bypassapp")], dnsMode="tunnel")
    # Refused, not accepted and then closed: apps only try IPv4 after the first.
    check("IPv6 is refused at once", seen_as("otherapp", WEB6), lambda r: "Could not connect" in r or "refused" in r)
    check("a site with both falls back to IPv4", seen_as("otherapp", "both.test"), TUNNEL)
    check("a bypassed app keeps IPv6", seen_as("bypassapp", WEB6), DIRECT6)
    connect(addresses=["10.99.0.2/24"], apps=[name("vpnapp")])
    check("a selected app falls back to IPv4", seen_as("vpnapp", "both.test"), TUNNEL)
    check("other apps keep IPv6", seen_as("otherapp", WEB6), DIRECT6)
    connect(addresses=["10.99.0.2/24"], domains=["both.test"])
    check("a tunnel domain falls back to IPv4", seen_as("otherapp", "both.test"), TUNNEL)


def local_network():
    calling_in = sh("ip netns exec lan curl -s -m 3 http://192.168.77.1:8088/", check=False)
    return seen_as("otherapp", "192.168.77.2"), calling_in


def test_local_network():
    works = ("192.168.77.1", "192.168.77.2")
    check("before: the local network works both ways", local_network(), works)
    connect(appMode="all")
    check("all apps: the local network stays local", local_network(), works)
    connect(appMode="all", bypassIps=[f"{WEB}/32", "192.168.0.0/16"], killSwitch=True)
    check("... with direct destinations", local_network(), works)
    connect(appMode="all", bypassHosts=["web.test"])
    check("... with direct hostnames", local_network(), works)


def test_domains():
    check("before: a tunnel domain means something else", lookup("app.corp.test"), "192.0.2.1")
    connect(domains=["corp.test"])
    check("a tunnel domain resolves through the tunnel", lookup("app.corp.test"), WEB)
    check("a tunnel domain uses the tunnel for any app", seen_as("otherapp", "app.corp.test"), TUNNEL)
    check("... on ports with no name in the traffic", seen_as("otherapp", "app.corp.test", 8080), TUNNEL)
    check("other domains stay direct", (lookup("who.test"), seen_as("otherapp", "web.test")), ("192.0.2.1", DIRECT))

    # Without systemd-resolved in between, apps ask the network's DNS server.
    os.remove("/etc/resolv.conf")
    with open("/etc/resolv.conf", "w") as file:
        file.write("nameserver 10.200.0.1\n")
    try:
        connect(domains=["corp.test"])
        answer = sh("dig +short +tries=1 app.corp.test", check=False)
        check("tunnel domains work without systemd-resolved", answer, WEB)
        check("... and other lookups too", sh("dig +short +tries=1 who.test", check=False), "192.0.2.1")
        connect(domains=["corp.test"], bypassIps=["10.200.0.0/24"])
        check("... even when the DNS server is a direct destination", sh("dig +short +tries=1 app.corp.test", check=False), WEB)
    finally:
        sh("ln -sf /run/systemd/resolve/stub-resolv.conf /etc/resolv.conf")


def test_disconnect():
    connect(domains=["corp.test"], apps=[name("vpnapp")], bypassIps=["198.51.100.0/24", "2001:db8:9::/48"])
    check("connected first", seen_as("vpnapp"), TUNNEL)
    request({"type": "disconnect"})
    check("disconnected: apps go direct", (seen_as("vpnapp"), seen_as("vpnapp", WEB6)), (DIRECT, DIRECT6))
    check("disconnected: normal DNS, no stale answers", lookup("app.corp.test"), "192.0.2.1")
    leftovers = sh("ip rule; ip -6 rule; ip link; nft list tables", check=False)
    check("disconnected: nothing left behind", re.findall(r"Splitwire|splitwire|^(?:89|90)\d\d.*", leftovers, re.M), [])


def test_recovery():
    connect(apps=[name("vpnapp")])
    first = engine_pid()
    os.kill(first, signal.SIGKILL)
    wait_for("the engine to come back", lambda: status()["state"] == "connected" and engine_pid() not in (0, first))
    check("reconnects after the engine is killed", (seen_as("vpnapp"), seen_as("otherapp")), (TUNNEL, DIRECT))


def test_kill_switch():
    connect(apps=[name("vpnapp")], killSwitch=True)
    # Each app calls the server over and over while the engine dies. Any call
    # from the selected app that arrives directly is a leak.
    calls = {}
    for app in ("vpnapp", "otherapp"):
        script = f"for i in $(seq 200); do {WORK}/{app} -s -m 1 http://{WEB}/ || echo refused; echo; done"
        calls[app] = subprocess.Popen(["bash", "-c", script], stdout=subprocess.PIPE, text=True)
    for _ in range(3):
        time.sleep(0.6)
        if pid := engine_pid():
            os.kill(pid, signal.SIGKILL)
    results = {app: set(process.communicate()[0].split()) for app, process in calls.items()}
    check("kill switch: the selected app never goes direct", DIRECT in results["vpnapp"], False)
    check("kill switch: it does use the tunnel before and after", TUNNEL in results["vpnapp"], True)
    log = journal()
    check("kill switch: the block engages", "blocking all traffic until the engine is back" in log and "couldn't block traffic" not in log, True)
    wait_for("the tunnel to come back", lambda: status()["state"] == "connected", 40)
    check("kill switch: lifted once connected", (seen_as("vpnapp"), seen_as("otherapp")), (TUNNEL, DIRECT))

    # Keep killing it until the service waits long enough between attempts to
    # run its blocking engine, which refuses only the tunnel's apps.
    # (The status says connected until that engine is up: kill only an engine
    # that has been the tunnel's for a while, not the blocking one.)
    def blocking_apps():
        before = status(), engine_pid()
        if before[0]["blocking"] == "apps":
            return True
        time.sleep(0.5)
        after = status(), engine_pid()
        if before[0]["state"] == after[0]["state"] == "connected" and before[1] and before[1] == after[1]:
            os.kill(after[1], signal.SIGKILL)
        return False

    if wait_for("the blocking engine", blocking_apps, 40):
        blocked = seen_as("vpnapp", timeout=2)
        others = seen_as("otherapp", timeout=2)
        if check("(still blocking)", status()["blocking"], "apps"):
            check("while down: the selected app is refused", blocked, lambda r: r.startswith("error"))
            check("while down: other apps keep working", others, DIRECT)
        wait_for("the tunnel after blocking", lambda: status()["state"] == "connected", 40)
        check("the selected app is back in the tunnel", seen_as("vpnapp"), TUNNEL)


def test_crash():
    connect(appMode="all", killSwitch=True, dnsMode="tunnel")
    check("before the crash", seen_as("otherapp"), TUNNEL)
    engine = engine_pid()
    service = int(sh(f"systemctl show -p MainPID --value {UNIT}"))
    os.kill(service, signal.SIGKILL)
    wait_for("the engine to exit with the service", lambda: engine_pid() != engine, 10)
    wait_for("systemd to restart the service", lambda: os.path.exists(SOCKET) and int(sh(f"systemctl show -p MainPID --value {UNIT}")) not in (0, service) and sh(f"systemctl is-active {UNIT}", check=False) == "active")
    check("a crashed service can't lock you out", (seen_as("otherapp"), lookup("who.test")), (DIRECT, "192.0.2.1"))
    check("... or leave its rules behind", sh("nft list tables", check=False), lambda tables: "splitwire" not in tables)

    # Both at once, so nothing gets to clean up.
    connect(appMode="all", dnsMode="tunnel")
    service = int(sh(f"systemctl show -p MainPID --value {UNIT}"))
    subprocess.run(["kill", "-9", str(service), str(engine_pid())])
    time.sleep(1)
    check("nor can everything being killed at once", (seen_as("otherapp"), seen_as("otherapp", WEB6), lookup("who.test")), (DIRECT, DIRECT6, "192.0.2.1"))
    wait_for("the service again", lambda: os.path.exists(SOCKET) and sh(f"systemctl is-active {UNIT}", check=False) == "active")
    connect(apps=[name("vpnapp")])
    check("and connecting again works", (seen_as("vpnapp"), seen_as("otherapp")), (TUNNEL, DIRECT))
    request({"type": "disconnect"})


def test_access():
    call = f"""python3 -c '
import socket; s = socket.socket(socket.AF_UNIX); s.connect("{SOCKET}")
s.sendall(b"{{\\"type\\":\\"getStatus\\"}}\\n"); print(s.makefile().readline())'"""
    reply = sh(f"setpriv --reuid=65534 --regid=65534 --clear-groups {call}", check=False)
    check("a daemon account can't use the service", reply, lambda r: "Only people logged in" in r)


def main():
    if os.geteuid() != 0 or not os.path.isdir("/run/systemd/system"):
        sys.exit("run this as root on a disposable systemd machine")
    if missing := [tool for tool in ("curl", "dig", "dnsmasq", "ip", "nft", "wg") if not shutil.which(tool)]:
        sys.exit(f"install these first: {', '.join(missing)}")
    setup()
    wanted = sys.argv[1:]
    try:
        for test, run in [(k, v) for k, v in globals().items() if k.startswith("test_")]:
            if not wanted or test.removeprefix("test_") in wanted:
                print(f"# {test}", flush=True)
                run()
    finally:
        for process in background:
            try:
                os.killpg(process.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
    print(f"\n{len(failures)} failed: {', '.join(failures)}" if failures else "\nall passed")
    if failures:
        print(journal()[-6000:])
    sys.exit(bool(failures))


if __name__ == "__main__":
    main()
