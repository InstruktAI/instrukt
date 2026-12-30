#!/usr/bin/env bash
# Sets up one company's Linux guest and proves its isolation, run inside the
# guest as the user the company's agents run as. hosting/provision-guest.sh
# runs it from the host box and supplies the addresses to try.
#
#   bootstrap-guest.sh --profile assistant|builder --blocked ADDRESS:PORT...
#                      [--channel stable|edge] [--agents "claude codex agy"] [--prove]
#
# It installs what is missing and leaves what is present as it is: versions
# belong to each tool's own updates, and configuration, secrets, sign-ins and
# services to the steps after it. It starts none of instrukt, T3 or a tunnel
# and takes no secret, so it also prepares a migration's destination. --prove
# repeats only the proof. Admit no company secret before the proof passes.
set -euo pipefail

say() { printf '%s\n' "$*"; }
fail() { printf 'bootstrap-guest: %s\n' "$*" >&2; exit 1; }
has() { command -v "$1" >/dev/null 2>&1; }

packages() {
    local package missing=()
    for package in "$@"; do
        [[ $(dpkg-query -W -f '${db:Status-Status}' "$package" 2>/dev/null) == installed ]] || missing+=("$package")
    done
    [[ ${#missing[@]} -gt 0 ]] || return 0
    say "install packages: ${missing[*]}"
    sudo apt-get update -qq
    sudo env DEBIAN_FRONTEND=noninteractive apt-get install -yqq "${missing[@]}" >/dev/null
}

# apt_source NAME KEY_URL "REPOSITORY SUITE COMPONENT"
apt_source() {
    local key=/etc/apt/keyrings/$1.asc
    curl -fsSL "$2" | sudo install -D -m 644 /dev/stdin "$key"
    echo "deb [signed-by=$key] $3" | sudo tee "/etc/apt/sources.list.d/$1.list" >/dev/null
}

# vendor COMMAND URL [ARGUMENT...]: run a vendor's installer once it is whole.
vendor() {
    local command=$1 url=$2 work
    shift 2
    ! has "$command" || return 0
    say "install $command"
    work=$(mktemp -d)
    curl -fsSL "$url" -o "$work/install" || fail "cannot download the $command installer: $url"
    bash "$work/install" "$@" </dev/null >"$work/log" 2>&1 ||
        { cat "$work/log" >&2; fail "the $command installer failed"; }
    rm -rf "$work"
    has "$command" || fail "$command is not on PATH after its installer ran"
}

install_baseline() {
    packages age ca-certificates curl git gnupg iputils-ping jq poppler-utils sqlite3 unattended-upgrades
    if [[ $(apt-config dump APT::Periodic::Unattended-Upgrade) != *'"1"'* ]]; then
        printf 'APT::Periodic::Update-Package-Lists "1";\nAPT::Periodic::Unattended-Upgrade "1";\n' |
            sudo tee /etc/apt/apt.conf.d/52instrukt-guest >/dev/null
    fi
    vendor tailscale https://tailscale.com/install.sh
    if ! has cloudflared; then
        apt_source cloudflared https://pkg.cloudflare.com/cloudflare-main.gpg \
            'https://pkg.cloudflare.com/cloudflared any main'
        packages cloudflared
    fi
}

install_builder() {
    packages build-essential nodejs npm pkg-config python3-venv unzip
    if ! has docker; then
        local ID VERSION_CODENAME
        # shellcheck source=/dev/null
        . /etc/os-release
        apt_source docker "https://download.docker.com/linux/$ID/gpg" \
            "https://download.docker.com/linux/$ID $VERSION_CODENAME stable"
        packages docker-ce docker-ce-cli containerd.io docker-buildx-plugin docker-compose-plugin
    fi
    if ! grep -qw docker <<<"$(id -nG "$USER")"; then
        sudo usermod -aG docker "$USER"
        say 'restart the guest once, so services started for this user can use Docker'
    fi
}

install_instrukt() {
    local release=latest/download revision
    [[ $channel == stable ]] || release=download/edge
    vendor instrukt "https://github.com/InstruktAI/instrukt/releases/$release/install.sh" --channel "$channel"
    if [[ ! -e ${INSTRUKT_HOME:-$HOME/.instrukt}/instrukt.yaml ]]; then
        instrukt config init --global
        # Self-update follows the configured channel, not the installed one.
        revision=$(instrukt config get --global --revision)
        instrukt config patch --global --revision "$revision" --yaml "channel: $channel"
    fi
    # The marker precedes every install and sync, so host-only documentation
    # never reaches this guest.
    if [[ $(instrukt config get --global --json | jq '.installation.guest') != true ]]; then
        revision=$(instrukt config get --global --revision)
        instrukt config patch --global --revision "$revision" --yaml 'installation: {guest: true}' ||
            fail 'this instrukt release cannot mark a guest; install a newer one'
    fi
}

install_agents() {
    local agent
    vendor t3 https://t3.codes/install.sh
    for agent in $agents; do
        case $agent in
            claude) vendor claude https://claude.ai/install.sh ;;
            codex) vendor codex https://chatgpt.com/codex/install.sh ;;
            agy) vendor agy https://antigravity.google/cli/install.sh ;;
        esac
    done
    # User services have to run without anyone signed in.
    sudo loginctl enable-linger "$USER"
}

pass() { say "pass: $*"; }
flunk() { say "FAIL: $*"; failures=$((failures + 1)); }

# Everything mounted is a kernel filesystem or a disk of this guest's own. A
# host folder shows as a share, or in a container as part of another disk.
prove_mounts() {
    local kind source target foreign=0
    while read -r kind source target; do
        case $kind in
            proc | sysfs | devtmpfs | devpts | tmpfs | ramfs | cgroup2 | securityfs | pstore | efivarfs | bpf | \
                autofs | mqueue | hugetlbfs | debugfs | tracefs | fusectl | configfs | binfmt_misc | nsfs | \
                rpc_pipefs | overlay | squashfs | fuse.lxcfs) ;;
            ext4 | xfs | btrfs | zfs | vfat | iso9660)
                [[ $target == / || $source != *'['* ]] || { flunk "part of another disk is mounted at $target"; foreign=1; }
                continue ;;
            *) flunk "a $kind filesystem is mounted at $target"; foreign=1; continue ;;
        esac
        case $target in
            /dev | /dev/* | /proc | /proc/* | /sys | /sys/* | /run | /run/* | /var/lib/docker/*) ;;
            *) [[ $source != *'['* ]] || { flunk "a folder from outside is mounted at $target"; foreign=1; } ;;
        esac
    done < <(findmnt -rn -o FSTYPE,SOURCE,TARGET)
    [[ $foreign == 1 ]] || pass 'no host folder is mounted'
}

prove_sockets() {
    if [[ -n ${SSH_AUTH_SOCK:-} ]]; then flunk 'an SSH agent is forwarded into this guest'
    elif [[ -S /dev/incus/sock ]]; then flunk 'the Incus host API is exposed at /dev/incus/sock'
    else pass 'no host socket is exposed'; fi
}

reaches() {
    if [[ $2 == ping ]]; then ping -c 1 -W 3 "$1" >/dev/null 2>&1
    else timeout 5 bash -c "exec 3<>/dev/tcp/$1/$2" 2>/dev/null; fi
}

prove_egress() {
    local target
    if ! reaches github.com 443; then
        flunk 'the internet does not answer, so an unreachable address shows nothing'
        return
    fi
    for target in "${blocked[@]}"; do
        # A container bridge, and Lima's own network, have the same address on
        # every guest. Trying it would only reach this one.
        if [[ $(ip route get "${target%:*}" 2>/dev/null) == local* ]]; then say "skip: $target is this guest's own address"
        elif reaches "${target%:*}" "${target##*:}"; then flunk "$target answers from this guest"
        else pass "$target does not answer"; fi
    done
}

prove_profile() {
    case $(systemctl is-system-running 2>/dev/null || true) in
        running | degraded | starting) pass 'systemd is running' ;;
        *) flunk 'systemd is not running' ;;
    esac
    if [[ $profile == assistant ]]; then
        if has dockerd; then flunk 'Docker is installed; an assistant guest has none'
        else pass 'no Docker daemon is installed'; fi
    # The guest's own daemon, whatever context or variable selects another.
    elif sudo env -u DOCKER_HOST -u DOCKER_CONTEXT docker --host unix:///var/run/docker.sock \
        run --rm hello-world >/dev/null; then pass 'a container runs on this guest'
    else flunk 'a container does not run on this guest'; fi
}

main() {
    local profile='' channel=stable agents='claude codex' blocked=() prove=false failures=0 agent target
    while [[ $# -gt 0 ]]; do
        case $1 in
            --prove) prove=true; shift; continue ;;
            --profile | --channel | --agents | --blocked) [[ $# -ge 2 ]] || fail "$1 needs a value" ;;
            *) fail "unknown argument: $1" ;;
        esac
        case $1 in
            --profile) profile=$2 ;;
            --channel) channel=$2 ;;
            --agents) agents=$2 ;;
            --blocked) blocked+=("$2") ;;
        esac
        shift 2
    done
    case $profile in assistant | builder) ;; *) fail '--profile needs assistant or builder' ;; esac
    case $channel in stable | edge) ;; *) fail '--channel needs stable or edge' ;; esac
    for agent in $agents; do
        case $agent in claude | codex | agy) ;; *) fail "unknown agent CLI '$agent'; choose claude, codex or agy" ;; esac
    done
    [[ ${#blocked[@]} -gt 0 ]] || fail 'name each address this guest must not reach with --blocked ADDRESS:PORT'
    for target in "${blocked[@]}"; do
        [[ $target =~ ^[0-9A-Za-z.:-]+:([0-9]+|ping)$ ]] || fail "not an ADDRESS:PORT: $target"
    done
    USER=$(id -un)
    [[ $USER != root ]] || fail "run as the user the company's agents run as, not root"
    has apt-get || fail 'this guest is neither Debian nor Ubuntu'
    export PATH="$HOME/.local/bin:$PATH"

    if [[ $prove == false ]]; then
        sudo -n true || fail "$USER needs sudo without a password"
        install_baseline
        [[ $profile == assistant ]] || install_builder
        install_instrukt
        install_agents
    fi
    prove_mounts
    prove_sockets
    prove_egress
    prove_profile
    [[ $failures == 0 ]] || fail "isolation is not proven ($failures failed); admit no company secret"
    say "isolation proven for this $profile guest"
}

main "$@"
