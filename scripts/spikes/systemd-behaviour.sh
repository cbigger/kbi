#!/usr/bin/env bash
# Checks systemd behaviour that the Revision 3 design depends on but that has
# not been tested (architecture.md Appendix A). Each check prints PASS, FAIL
# or INFO with what was observed; nothing is fixed or changed permanently.
#
# RUN ONLY IN A DISPOSABLE VM, AS ROOT. The script creates and deletes test
# users, writes /etc/userdb records and installs throwaway units under
# /run/systemd/system. It cleans up after itself, but do not run it on a
# machine you care about.
#
#     sudo KBI_SPIKE_DISPOSABLE=1 bash scripts/spikes/systemd-behaviour.sh
#
# Paste the full output back into the conversation.
#
# Note: in ExecStart= lines, "$$" is a literal "$" for the shell; systemd
# substitutes "$NAME" itself.
set -uo pipefail

if [ "$(id -u)" -ne 0 ]; then echo "must run as root" >&2; exit 2; fi
if [ "${KBI_SPIKE_DISPOSABLE:-}" != 1 ]; then
    echo "refusing to run: set KBI_SPIKE_DISPOSABLE=1 to confirm this is a disposable VM" >&2
    exit 2
fi

U=/run/systemd/system
OUT=/run/kbi-spike-out
EG=/run/kbi-spike-egress
USERS=(kbispagent kbispother kbispsvc1 kbispsvc2)
pass=0; fail=0

report() { # status name detail
    printf '%-5s %-28s %s\n' "$1" "$2" "$3"
    case "$1" in PASS) pass=$((pass+1));; FAIL) fail=$((fail+1));; esac
}

cleanup() {
    systemctl stop 'kbi-spike-*' 2>/dev/null
    rm -f "$U"/kbi-spike-*
    rm -rf "$U"/kbi-spike-*.d
    systemctl daemon-reload
    for u in "${USERS[@]}"; do id "$u" >/dev/null 2>&1 && userdel -r "$u" >/dev/null 2>&1; done
    rm -f /etc/userdb/kbispikeu.user /etc/userdb/kbispikeg.group /etc/userdb/kbispikeu:kbispikeg.membership
    rm -rf "$OUT" "$EG" /run/kbi-spike /var/lib/kbi-spike-state /var/lib/kbi-spike-r2 /home/kbispother
}
trap cleanup EXIT

unit() { printf '%s\n' "$2" > "$U/$1"; }
run_oneshot() { systemctl daemon-reload; systemctl start "$1" 2>&1; }
outfile() { cat "$OUT/$1" 2>/dev/null; }

mkdir -p "$OUT" /run/kbi-spike
echo "== environment"
echo "systemd: $(systemctl --version | head -1)"
echo "os: $(. /etc/os-release; echo "$PRETTY_NAME")"
echo "nsswitch passwd: $(grep -E '^passwd' /etc/nsswitch.conf)"
echo "systemd-userdbd: $(systemctl is-active systemd-userdbd.socket 2>/dev/null || true)"
echo "systemd-resolved: $(systemctl is-active systemd-resolved 2>/dev/null || true)"
echo

useradd -m kbispagent >/dev/null
mkdir -p /home/kbispother
useradd -r -s /usr/sbin/nologin kbispsvc1 >/dev/null
useradd -r -s /usr/sbin/nologin kbispsvc2 >/dev/null

# 1. Two sockets delivered to one service by Sockets= (ADR-0012 d12).
unit kbi-spike-a.socket "[Socket]
ListenStream=/run/kbi-spike/a.sock
FileDescriptorName=units
Service=kbi-spike-fds.service"
unit kbi-spike-b.socket "[Socket]
ListenStream=/run/kbi-spike/b.sock
FileDescriptorName=admin
Service=kbi-spike-fds.service"
unit kbi-spike-fds.service "[Service]
Type=oneshot
Sockets=kbi-spike-a.socket kbi-spike-b.socket
ExecStart=/bin/sh -c 'echo \"\$\${LISTEN_FDS} \$\${LISTEN_FDNAMES}\"'
StandardOutput=file:$OUT/fds"
systemctl daemon-reload; systemctl start kbi-spike-a.socket kbi-spike-b.socket; run_oneshot kbi-spike-fds.service >/dev/null
got="$(outfile fds)"
if [[ "$got" == 2* && "$got" == *units* && "$got" == *admin* ]]; then report PASS sockets-two-fds "$got"; else report FAIL sockets-two-fds "got: '$got'"; fi

# 2. Egress socket from a 0700 root directory, bound into the unit's
#    RuntimeDirectory, reached by a static service account and by a dynamic
#    user (ADR-0012 d1, ADR-0020). The listener is systemd itself: an
#    Accept=yes socket that answers "pong". The client is python3, or curl.
if command -v python3 >/dev/null; then
    cat > /run/kbi-spike/client.py <<'PY'
import socket, sys
s = socket.socket(socket.AF_UNIX)
s.settimeout(3)
s.connect(sys.argv[1])
print(s.recv(64).decode().strip())
PY
    chmod 644 /run/kbi-spike/client.py
    client() { echo "$(command -v python3) /run/kbi-spike/client.py $1"; }
elif command -v curl >/dev/null; then
    client() { echo "$(command -v curl) -s --max-time 3 --http0.9 --unix-socket $1 http://localhost/"; }
else
    client() { echo ""; }
fi
if [ -n "$(client x)" ]; then
    mkdir -p "$EG"; chmod 0700 "$EG"
    unit kbi-spike-pong.socket "[Socket]
ListenStream=$EG/s.sock
SocketMode=0666
Accept=yes"
    unit kbi-spike-pong@.service "[Service]
ExecStart=/bin/echo pong
StandardInput=socket
StandardOutput=socket"
    systemctl daemon-reload; systemctl start kbi-spike-pong.socket
    for who in "User=kbispsvc1" "DynamicUser=yes"; do
        tag="${who%%=*}"
        unit kbi-spike-bind-$tag.service "[Service]
Type=oneshot
$who
RuntimeDirectory=kbi-spike-rt-$tag
BindReadOnlyPaths=$EG/s.sock:/run/kbi-spike-rt-$tag/egress.sock
PrivateNetwork=yes
ExecStart=$(client /run/kbi-spike-rt-$tag/egress.sock)
StandardOutput=file:$OUT/bind-$tag
StandardError=file:$OUT/bind-$tag.err"
        run_oneshot kbi-spike-bind-$tag.service >/dev/null
        got="$(outfile bind-$tag)"
        if [ "$got" = pong ]; then report PASS "runtime-dir-bind ($tag)" "connect() through the bind works"
        else report FAIL "runtime-dir-bind ($tag)" "got: '$got' $(outfile bind-$tag.err | head -2)"; fi
    done
    # Control: the same account without the bind cannot reach the 0700 directory.
    unit kbi-spike-nobind.service "[Service]
Type=oneshot
User=kbispsvc1
ExecStart=$(client $EG/s.sock)
StandardOutput=file:$OUT/nobind
StandardError=file:$OUT/nobind.err"
    run_oneshot kbi-spike-nobind.service >/dev/null
    if [ "$(outfile nobind)" = pong ]; then report FAIL "egress-dir-is-private" "reached the socket without the bind"
    else report PASS "egress-dir-is-private" "no access without the bind, as intended"; fi
else
    report INFO runtime-dir-bind "neither python3 nor curl installed; skipped"
fi

# 3. ProtectHome=tmpfs plus BindPaths of the account's home (ADR-0014 d11).
unit kbi-spike-home.service "[Service]
Type=oneshot
User=kbispagent
ProtectHome=tmpfs
BindPaths=/home/kbispagent
ExecStart=/bin/sh -c 'echo \"home: \$\$(ls -A /home | tr \"\\n\" \" \")\"; touch /home/kbispagent/.w && echo writable'
StandardOutput=file:$OUT/home"
run_oneshot kbi-spike-home.service >/dev/null
got="$(outfile home | tr '\n' ' ')"
if [[ "$got" == *"home: kbispagent "* && "$got" == *writable* && "$got" != *kbispother* ]]; then
    report PASS protecthome-tmpfs-bind "$got"
else report FAIL protecthome-tmpfs-bind "got: '$got'"; fi

# 4. StateDirectory= ownership for a static User=, including a kept directory
#    from a previous account (ADR-0020 d7, d11).
unit kbi-spike-state.service "[Service]
Type=oneshot
User=kbispsvc1
StateDirectory=kbi-spike-state
ExecStart=/bin/sh -c 'mkdir -p /var/lib/kbi-spike-state/sub && touch /var/lib/kbi-spike-state/sub/f'"
run_oneshot kbi-spike-state.service >/dev/null
first="$(stat -c %U /var/lib/kbi-spike-state 2>/dev/null)"
sed -i 's/^User=kbispsvc1/User=kbispsvc2/' "$U/kbi-spike-state.service"
userdel kbispsvc1
run_oneshot kbi-spike-state.service >/dev/null
top="$(stat -c %U /var/lib/kbi-spike-state 2>/dev/null)"
nested="$(stat -c %U /var/lib/kbi-spike-state/sub/f 2>/dev/null)"
report INFO statedir-static-user "first owner: $first; after switching to kbispsvc2: top-level $top, nested file $nested"
useradd -r -s /usr/sbin/nologin kbispsvc1 >/dev/null

# 5. userdb drop-in records resolved through nss-systemd without restarts (ADR-0009 d14).
mkdir -p /etc/userdb
printf '{"userName":"kbispikeu","uid":59990,"gid":59991,"disposition":"regular","homeDirectory":"/nonexistent","shell":"/usr/sbin/nologin"}\n' > /etc/userdb/kbispikeu.user
printf '{"groupName":"kbispikeg","gid":59991}\n' > /etc/userdb/kbispikeg.group
: > /etc/userdb/kbispikeu:kbispikeg.membership
sleep 1
pw="$(getent passwd kbispikeu)"; gr="$(getent group kbispikeg)"; ids="$(id kbispikeu 2>&1)"
if [ -n "$pw" ] && [ -n "$gr" ]; then report PASS userdb-dropins "passwd: $pw | group: $gr | id: $ids"
else report FAIL userdb-dropins "passwd: '${pw}' group: '${gr}' (nss-systemd or systemd-userdbd missing?)"; fi

# 6. Resolver access through the systemd-resolved stub. systemd-resolved is a
#    platform requirement (ADR-0024): a host without it fails here. The
#    lookup is tried under IPAddressDeny=any and under the egress deny table
#    (ADR-0012 d8, d14).
if ! systemctl is-active -q systemd-resolved; then
    report FAIL resolver-active "systemd-resolved is not active; it is required (ADR-0024)"
else
    report PASS resolver-active "systemd-resolved active"
    if grep -q '^nameserver 127.0.0.53' /etc/resolv.conf; then
        report PASS resolver-stub "/etc/resolv.conf -> $(readlink -f /etc/resolv.conf)"
    else
        report FAIL resolver-stub "/etc/resolv.conf does not use the stub: $(grep nameserver /etc/resolv.conf | head -1)"
    fi
    EGRESS_DENY='IPAddressDeny=0.0.0.0/8 10.0.0.0/8 100.64.0.0/10 127.0.0.0/8 169.254.0.0/16 172.16.0.0/12
IPAddressDeny=192.0.0.0/24 192.0.2.0/24 192.168.0.0/16 198.18.0.0/15 198.51.100.0/24
IPAddressDeny=203.0.113.0/24 224.0.0.0/4 240.0.0.0/4
IPAddressDeny=::/128 ::1/128 fe80::/10 fc00::/7 ff00::/8 2001:db8::/32'
    for variant in deny-any egress-table; do
        if [ "$variant" = deny-any ]; then deny='IPAddressDeny=any'; else deny="$EGRESS_DENY"; fi
        unit "kbi-spike-dns-$variant.service" "[Service]
Type=oneshot
User=kbispsvc2
$deny
IPAddressAllow=127.0.0.53/32
ExecStart=/bin/sh -c 'getent hosts example.com || echo RESOLUTION-FAILED'
StandardOutput=file:$OUT/dns-$variant"
        run_oneshot "kbi-spike-dns-$variant.service" >/dev/null
        got="$(outfile "dns-$variant")"
        if [ -n "$got" ] && [[ "$got" != *RESOLUTION-FAILED* ]]; then report PASS "resolver-$variant" "$got"
        else report FAIL "resolver-$variant" "got: '$got' (resolv.conf: $(grep nameserver /etc/resolv.conf | head -1))"; fi
    done
fi

# 7. Template instances with User=%i, and an instance-specific file overriding
#    the template (ADR-0011 d11, ADR-0014 d12).
unit kbi-spike-tmpl@.service "[Service]
Type=oneshot
User=%i
ExecStart=/bin/sh -c 'id -un'
StandardOutput=file:$OUT/tmpl-%i"
unit kbi-spike-tmpl@root.service "[Service]
Type=oneshot
ExecStart=/bin/sh -c 'echo override'
StandardOutput=file:$OUT/tmpl-root"
run_oneshot kbi-spike-tmpl@kbispagent.service >/dev/null
run_oneshot kbi-spike-tmpl@root.service >/dev/null
a="$(outfile tmpl-kbispagent)"; r="$(outfile tmpl-root)"
if [ "$a" = kbispagent ]; then report PASS template-user-instance "User=%i ran as $a"; else report FAIL template-user-instance "got: '$a'"; fi
if [ "$r" = override ]; then report PASS instance-file-override "kbi-spike-tmpl@root.service took precedence"; else report FAIL instance-file-override "got: '$r'"; fi

# 8. Ring 2 mounts: TemporaryFileSystem=/var:ro with StateDirectory=, a package
#    bind and PrivateUsers= under a static account (ADR-0012, ADR-0020).
mkdir -p /run/kbi-spike/pkg && echo pkg > /run/kbi-spike/pkg/file
unit kbi-spike-r2.service "[Service]
Type=oneshot
User=kbispsvc2
StateDirectory=kbi-spike-r2
PrivateUsers=yes
TemporaryFileSystem=/var:ro
BindReadOnlyPaths=/run/kbi-spike/pkg:/var/lib/kbi-spike-pkg
ExecStart=/bin/sh -c 'touch /var/lib/kbi-spike-r2/x && echo state-writable; cat /var/lib/kbi-spike-pkg/file; echo \"var: \$\$(ls /var/lib | tr \"\\n\" \" \")\"'
StandardOutput=file:$OUT/r2
StandardError=file:$OUT/r2.err"
run_oneshot kbi-spike-r2.service >/dev/null
got="$(outfile r2 | tr '\n' ' ')"
if [[ "$got" == *state-writable* && "$got" == *pkg* ]]; then report PASS ring2-mounts "$got"
else report FAIL ring2-mounts "got: '$got' $(outfile r2.err | head -2)"; fi

echo
echo "== $pass passed, $fail failed"
