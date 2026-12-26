#!/bin/sh
# Whether sharing port 443 (`moosed front`) makes a server easier to put out
# of reach: many connections, from one address and from 50, that say nothing or
# take in nothing of what they asked for, against the web server alone and
# with the front before it, each with the memory it has on a small server.
# Then how fast a large file comes, near by and from 100 ms away.
#
#   sh scripts/front-load-test.sh <image of moosed>
#
# Run it on a Linux machine with Docker and nothing else on it, as root; it
# needs python3 and about 2 GB of memory. It takes about eight minutes, and
# exits 1 where the front does worse. The 100 ms need the kernel's netem.
set -eu
IMAGE="${1:?which image of moosed}"
cd "$(dirname "$0")/.."
WORK="$(mktemp -d)"
CADDY="$(sed -n 's/^ *image: *\(caddy:.*\)$/\1/p' deploy/compose.yaml)"
part() { sed -n "/^  $1:\$/,/^  [a-z]*:\$\|^networks:/p" deploy/compose.yaml; } # part <service>
MEMORY="$(part front | sed -n 's/^ *mem_limit: *//p')"
sysctls() { part "$1" | sed -n 's/^ *\(net\.[a-z0-9_.]*\): *"\(.*\)"$/--sysctl "\1=\2"/p' | tr '\n' ' '; }

clean() {
    docker rm -fv load-front load-caddy >/dev/null 2>&1 || :
    ip netns del load-far 2>/dev/null || :
    docker network rm load-test >/dev/null 2>&1 || :
}
trap 'clean; rm -rf "$WORK"' EXIT
clean
docker network create --subnet 10.77.0.0/16 -o com.docker.network.bridge.name=load-test load-test >/dev/null
ip netns add load-far
ip link add load-in type veth peer name far netns load-far
ip link set load-in master load-test up
ip -n load-far link set lo up
ip -n load-far link set far up
for i in $(seq 1 50) 200; do ip -n load-far addr add "10.77.9.$i/16" dev far; done
ip netns exec load-far sysctl -q net.ipv4.ip_local_port_range="1024 65535"

cat > "$WORK/client.py" <<'P'
import socket, ssl, struct, sys, threading, time
kind, at, addresses, count, seconds = sys.argv[1], sys.argv[2], int(sys.argv[3]), int(sys.argv[4]), 25
context = ssl.create_default_context()
context.check_hostname, context.verify_mode = False, ssl.CERT_NONE
ask = lambda path: f"GET {path} HTTP/1.1\r\nHost: load.test\r\n\r\n".encode()
def connect(i, limit=10):
    s = socket.socket()
    s.settimeout(limit)
    s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    s.bind((f"10.77.9.{i}", 0))
    s.connect((at, 443))
    return s
def page():
    """How long one page takes, or None."""
    began = time.time()
    try:
        with context.wrap_socket(connect(200, 5), server_hostname="load.test") as s:
            s.sendall(ask("/page"))
            return time.time() - began if s.recv(100).startswith(b"HTTP/1.1 200") else None
    except OSError:
        return None
if kind == "speed":
    for path in ("/big",) * 3:
        s = context.wrap_socket(connect(200, 60), server_hostname="load.test")
        s.sendall(ask(path))
        began, got = time.time(), 0
        while got < count and (n := len(s.recv(1 << 18))): got += n
        print(round(got / (time.time() - began) / 1e6, 1), end=" ")
        s.close()
    sys.exit()
stop, held, opened = time.time() + seconds, [0], [0]
def hold(k, workers):
    mine, i = [], k
    while time.time() < stop:
        # Those that were closed are opened again: nobody gives up so soon.
        if len(mine) >= count // workers:
            s = mine.pop(0)
            try:
                s.setblocking(False)
                s.recv(1, socket.MSG_PEEK) if kind == "silent" else s.send(b"")
                gone = kind == "silent" or s.getsockopt(socket.SOL_SOCKET, socket.SO_ERROR) or struct.unpack("B", s.getsockopt(socket.IPPROTO_TCP, socket.TCP_INFO, 1))[0] != 1
            except (BlockingIOError, ssl.SSLWantReadError): gone = False
            except (OSError, ValueError): gone = True
            if not gone:
                mine.append(s)
                time.sleep(.002)
                continue
            s.close()
        i += 1
        try:
            s = connect(1 + i % addresses)
            if kind == "stuck":
                s.setsockopt(socket.SOL_SOCKET, socket.SO_RCVBUF, 4096)
                s = context.wrap_socket(s, server_hostname="load.test")
                s.sendall(ask("/big"))
            mine.append(s)
            opened[0] += 1
        except OSError: time.sleep(.05)
        held[0] = max(held[0], opened[0])
# Someone who was there before, and says something now and then.
before = context.wrap_socket(connect(200), server_hostname="load.test")
def there():
    try:
        before.sendall(ask("/page"))
        return before.recv(4096).startswith(b"HTTP/1.1 200")
    except OSError: return False
stays = there()
threads = [threading.Thread(target=hold, args=(k, 40)) for k in range(40)]
for t in threads: t.start()
times, rounds = [], 0
while time.time() < stop:
    times.append(page())
    rounds += 1
    if rounds % 20 == 0: stays = stays and there()
    time.sleep(.1)
stays = stays and there()
for t in threads: t.join()
good = sorted(t for t in times if t is not None)
print(len(times), len(times) - len(good), round(1000 * good[len(good) // 2]) if good else 0, round(1000 * good[-1 - len(good) // 20]) if good else 0, int(stays), opened[0])
P

start() { # start <alone|front>
    docker rm -fv load-front load-caddy >/dev/null 2>&1 || :
    {
        echo '{'
        [ "$1" = alone ] || printf '\tservers {\n\t\tlistener_wrappers {\n\t\t\tproxy_protocol {\n\t\t\t\ttimeout 5s\n\t\t\t\tallow 10.77.0.0/16\n\t\t\t}\n\t\t\ttls\n\t\t}\n\t}\n'
        printf '\tskip_install_trust\n}\nload.test {\n\ttls internal\n\trespond /page "a page"\n\troot * /srv\n\tfile_server\n}\n'
    } > "$WORK/Caddyfile"
    # The options of each are words, some of them quoted.
    eval docker run -d --name load-caddy --network load-test --network-alias caddy --restart unless-stopped --memory 512m --memory-swap 512m --cpus 2 \
        "$([ "$1" = alone ] || sysctls caddy)" '-v "$WORK/Caddyfile:/etc/caddy/Caddyfile:ro" -v "$WORK/srv:/srv:ro" "$CADDY"' >/dev/null
    FACING=load-caddy
    if [ "$1" = front ]; then
        eval docker run -d --name load-front --network load-test --restart unless-stopped --memory "$MEMORY" --memory-swap "$MEMORY" --cpus 2 --ulimit nofile=1048576:1048576 "$(sysctls front)" '"$IMAGE"' front >/dev/null
        FACING=load-front
    fi
    AT="$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$FACING")"
    PORT=443
    if [ "$1" = front ]; then PORT=8443; fi
    for i in $(seq 40); do ip netns exec load-far curl -sk --max-time 2 --connect-to "load.test:443:$AT:$PORT" https://load.test/page >/dev/null && return 0; sleep .5; done
    echo "it didn't start"; docker logs --tail 5 load-caddy; [ "$1" = alone ] || docker logs --tail 5 load-front; exit 2
}
client() { sed "s/(at, 443)/(at, $PORT)/" "$WORK/client.py" > "$WORK/c.py"; ip netns exec load-far prlimit --nofile=100000:100000 python3 "$WORK/c.py" "$@"; }
killed() { # how often the system or a fault ended one of them
    local n=0 c
    for c in $(docker ps -aq --filter name=load-); do n=$((n + $(docker inspect -f '{{.RestartCount}}' "$c"))); done
    echo "$n"
}
most() { cat "/sys/fs/cgroup$(docker inspect -f '{{.State.Pid}}' "$1" | xargs -I{} sed 's/^0:://' /proc/{}/cgroup)/memory.peak" 2>/dev/null | awk '{ print int($1 / 1048576) }' || :; }
mkdir "$WORK/srv"
head -c 100000000 /dev/urandom > "$WORK/srv/big"
chmod -R a+rX "$WORK"

worse=0
printf '%-32s %-6s %6s %7s %9s %8s %6s %7s %7s\n' '' '' pages failed 'median ms' '95% ms' stays killed 'MB used'
for what in "silent 1 12200" "silent 50 12200" "stuck 1 1300" "stuck 50 1300" "stuck 50 4000"; do
    # shellcheck disable=SC2086 # its three words
    set -- $what
    for way in alone front; do
        start "$way"
        said="$(client "$1" "$AT" "$2" "$3")"
        dead="$(killed)"
        echo "$said $dead $(most load-caddy)$([ "$way" = alone ] || echo "+$(most load-front)")" > "$WORK/$way"
        read -r pages failed median slow stays opened dead memory < "$WORK/$way"
        printf '%-32s %-6s %6s %7s %9s %8s %6s %7s %7s  (%s opened)\n' "$3 $1, $2 address(es)" "$way" "$pages" "$failed" "$median" "$slow" "$([ "$stays" = 1 ] && echo yes || echo no)" "$dead" "$memory" "$opened"
    done
    # Worse: another share of pages failed, one of them was ended more often,
    # someone who was there was closed, or pages take a tenth of a second more.
    paste -d' ' "$WORK/alone" "$WORK/front" | awk '{ exit !($10 / $9 > $2 / $1 + 0.02 || $15 > $7 || $13 < $5 || $11 > $3 + 100) }' && { worse=1; echo "  ^ worse with the front"; }
done
echo
for far in no yes; do
    if [ "$far" = yes ]; then
        ip link show load-in >/dev/null
        tc qdisc add dev load-in root netem delay 50ms limit 100000 && ip netns exec load-far tc qdisc add dev far root netem delay 50ms limit 100000 || { echo "no netem here: 100 ms left out"; break; }
    fi
    for way in alone front; do
        start "$way"
        echo "a large file, $([ "$far" = no ] && echo near by || echo '100 ms away'), $way: $(client speed "$AT" 1 100000000)MB/s"
    done
done
exit "$worse"
