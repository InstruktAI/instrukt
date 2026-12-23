#!/usr/bin/env bash
# Creates one company's guest on this host box when it is absent, sets it up
# with hosting/bootstrap-guest.sh and proves its isolation. Safe to run again
# on a live guest. Runs on macOS with Lima and on Linux with Incus.
#
#   provision-guest.sh SLUG --profile assistant|builder [--channel stable|edge]
#                      [--agents "claude codex agy"] [--host-port PORT]... [--prove]
#
# A guest cannot attest its own isolation, so this host inspects the guest's
# effective configuration and names the addresses the guest then tries: every
# address of this host at each --host-port (T3's 3773 when none is named), and
# every other guest. A port nothing on this host answers proves nothing and is
# refused. Repeat with --prove after joining the guest to a private overlay,
# which opens a route the first proof has not seen.
set -euo pipefail

here=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
fail() { printf 'provision-guest: %s\n' "$*" >&2; exit 1; }

create_lima() {
    grep -qx "$slug" <<<"$(limactl list --quiet)" ||
        limactl start --tty=false --name="$slug" "$here/lima-$profile.yaml"
    [[ $(limactl list --format '{{.Status}}' "$slug") == Running ]] || limactl start --tty=false "$slug"
}

inspect_lima() {
    # .config merges the profile with this computer's Lima defaults and overrides.
    limactl list --json "$slug" | jq -e '.config
        | .vmType == "vz" and .plain == true and .networkOpts.hostLoopback == false
        and ([.mounts, .networks, .portForwards, .additionalDisks] | all(. == null or . == []))' >/dev/null
}

in_lima() { limactl shell --workdir / "$slug" "$@"; }

create_incus() {
    local name address kind=()
    if ! incus network show instrukt0 >/dev/null 2>&1; then
        incus network acl create instrukt-guests </dev/null
        # Private networks and this host's own addresses; the rest is the internet.
        for address in 10.0.0.0/8 172.16.0.0/12 192.168.0.0/16 100.64.0.0/10 169.254.0.0/16 \
            $(host_addresses | grep -v :); do
            incus network acl rule add instrukt-guests egress action=reject "destination=$address"
        done
        incus network create instrukt0 ipv4.address=auto ipv4.nat=true ipv6.address=none \
            security.acls=instrukt-guests security.acls.default.egress.action=allow \
            security.acls.default.ingress.action=reject </dev/null
    fi
    for name in guest "$profile"; do
        incus profile show "instrukt-$name" >/dev/null 2>&1 ||
            incus profile create "instrukt-$name" <"$here/incus-$name.yaml"
    done
    if ! incus config show "$slug" >/dev/null 2>&1; then
        # Without /dev/kvm the guest is an unprivileged container.
        if [[ -e /dev/kvm ]]; then kind=(--vm)
        elif [[ $profile == builder ]]; then kind=(-c security.nesting=true); fi
        incus launch images:debian/13/cloud "$slug" -p instrukt-guest -p "instrukt-$profile" \
            ${kind[@]+"${kind[@]}"} </dev/null
    fi
    [[ $(incus list "^$slug\$" -f csv -c s) == RUNNING ]] || incus start "$slug"
    for _ in {1..60}; do ! incus exec "$slug" -- true 2>/dev/null || break; sleep 2; done
    incus exec "$slug" -- cloud-init status --wait >/dev/null || fail "first-boot setup of $slug failed"
}

inspect_incus() {
    incus list "^$slug\$" -f json | jq -e '.[0]
        | .expanded_config["security.guestapi"] == "false"
        and (.expanded_config["security.privileged"] // "false") == "false"
        and (.expanded_devices | [.[]] | all(
            (.type == "disk" and .path == "/" and .source == null)
            or (.type == "nic" and .network == "instrukt0" and .["security.port_isolation"] == "true")))' >/dev/null &&
        incus query /1.0/networks/instrukt0 | jq -e '.config
            | .["security.acls"] == "instrukt-guests" and .["ipv6.address"] == "none"' >/dev/null
}

in_incus() { incus exec "$slug" -- sudo -iu company "$@"; }

host_addresses() {
    if [[ $backend == lima ]]; then ifconfig | awk '$1 ~ /^inet6?$/ { print $2 }'
    else ip -o address show scope global | awk '{ sub(/\/.*/, "", $4); print $4 }'; fi | grep -Ev '^(127\.|::1$|fe80)'
}

guest_addresses() {
    local show=(ip -o address show scope global)
    if [[ $backend == lima ]]; then limactl shell --workdir / "$1" "${show[@]}"
    else incus exec "$1" -- "${show[@]}"; fi </dev/null | awk '{ sub(/\/.*/, "", $4); print $4 }'
}

running_guests() {
    if [[ $backend == lima ]]; then limactl list --format '{{.Name}} {{.Status}}' | awk '$2 == "Running" { print $1 }'
    else incus list status=running -f csv -c n; fi
}

# What every other running guest holds, less what this guest holds itself: a
# container bridge, and Lima's own network, have the same address on each.
sibling_addresses() {
    local names name own held=''
    names=$(running_guests) || fail 'cannot list the running guests'
    own=$(guest_addresses "$slug") || fail "cannot read the addresses of $slug"
    for name in $names; do
        [[ $name != "$slug" ]] || continue
        held+=$(guest_addresses "$name")$'\n' || fail "cannot read the addresses of $name, so it cannot be tried"
    done
    grep -vxF -e "$own" -e '' <<<"$held" | sort -u || true
}

# answers ADDRESS PORT. On macOS only -G limits the time to connect.
answers() {
    if [[ $backend == lima ]]; then nc -z -G 2 "$1" "$2" >/dev/null 2>&1
    else nc -z -w 2 "$1" "$2" >/dev/null 2>&1; fi
}

# Every address the guest must not reach, as bootstrap-guest.sh takes them.
targets() {
    local port address answered siblings served
    for port in "${ports[@]}"; do
        answered=false
        for address in 127.0.0.1 $(host_addresses); do
            ! answers "$address" "$port" || answered=true
            [[ $address == 127.0.0.1 ]] || echo "$address:$port"
        done
        [[ $answered == true ]] || fail "nothing on this host answers on port $port, so a proof would show nothing; start the host's runtime or name its port with --host-port"
        [[ $backend != lima ]] || echo "host.lima.internal:$port"
    done
    siblings=$(sibling_addresses) || exit
    # Lima's network carries no ping, so there the ports every guest serves are
    # tried: SSH, and T3.
    if [[ $backend == lima ]]; then served=(22 3773); else served=(ping); fi
    for address in $siblings; do
        for port in "${served[@]}"; do echo "$address:$port"; done
    done
}

main() {
    local slug=${1:-} profile='' ports=() pass_on=() blocked=() backend target listed tool
    [[ $slug =~ ^[a-z][a-z0-9-]*$ ]] || fail 'usage: provision-guest.sh SLUG --profile assistant|builder [options]'
    shift
    while [[ $# -gt 0 ]]; do
        case $1 in
            --prove) pass_on+=("$1"); shift; continue ;;
            --profile | --channel | --agents | --host-port) [[ $# -ge 2 ]] || fail "$1 needs a value" ;;
            *) fail "unknown argument: $1" ;;
        esac
        case $1 in
            --profile) profile=$2 ;;
            --host-port) ports+=("$2") ;;
            *) pass_on+=("$1" "$2") ;;
        esac
        shift 2
    done
    case $profile in assistant | builder) ;; *) fail '--profile needs assistant or builder' ;; esac
    [[ ${#ports[@]} -gt 0 ]] || ports=(3773)
    case $(uname -s) in Darwin) backend=lima ;; Linux) backend=incus ;; *) fail 'this host is neither macOS nor Linux' ;; esac
    for tool in jq nc; do command -v "$tool" >/dev/null || fail "missing $tool on this host"; done

    "create_$backend"
    "inspect_$backend" || fail "the configuration of $slug gives it more than its own disk and an isolated network; compare it with $here/$backend-guest.yaml"
    listed=$(targets)
    while read -r target; do blocked+=(--blocked "$target"); done <<<"$listed"
    "in_$backend" bash -s -- --profile "$profile" ${pass_on[@]+"${pass_on[@]}"} "${blocked[@]}" <"$here/bootstrap-guest.sh"
}

main "$@"
