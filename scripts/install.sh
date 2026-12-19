#!/bin/sh
# Install only a verified release binary, then atomically replace the old one.
set -eu
fail() { printf 'instrukt installer: %s\n' "$*" >&2; exit 1; }
tag=${INSTRUKT_VERSION:-}
channel=${INSTRUKT_CHANNEL:-stable}
while [ "$#" -gt 0 ]; do
    case $1 in
        --channel) [ "$#" -ge 2 ] || fail '--channel needs stable or edge'; channel=$2; shift 2 ;;
        --version) [ "$#" -ge 2 ] || fail '--version needs a tag'; tag=$2; shift 2 ;;
        -h|--help) echo 'Usage: install.sh [--channel <stable|edge>] [--version <tag>]'; exit 0 ;;
        *) fail "unknown argument: $1" ;;
    esac
done
case $channel in
    stable) ;;
    edge) [ -z "$tag" ] || fail "the edge channel takes no version (got $tag); pin a version on the stable channel" ;;
    *) fail "unknown channel '$channel'; choose stable or edge" ;;
esac
os=$(uname -s)
arch=$(uname -m)
case "$os/$arch" in
    Darwin/arm64) target=aarch64-apple-darwin ;;
    Linux/x86_64) target=x86_64-unknown-linux-gnu ;;
    Linux/aarch64|Linux/arm64) target=aarch64-unknown-linux-gnu ;;
    *) fail "unsupported platform $os/$arch; supported: aarch64-apple-darwin, x86_64-unknown-linux-gnu, aarch64-unknown-linux-gnu" ;;
esac
if command -v curl >/dev/null 2>&1; then downloader=curl
elif command -v wget >/dev/null 2>&1; then downloader=wget
else fail 'missing curl or wget'; fi
for tool in tar mktemp awk cp mv chmod mkdir rm; do command -v "$tool" >/dev/null 2>&1 || fail "missing $tool"; done
if command -v sha256sum >/dev/null 2>&1; then digest=sha256sum
elif command -v shasum >/dev/null 2>&1; then digest=shasum
else fail 'missing sha256sum or shasum'; fi
base=https://github.com/InstruktAI/instrukt/releases
fetch() {
    if [ "$downloader" = curl ]; then curl --proto '=https' --tlsv1.2 -fsSL "$1"
    else wget --https-only -qO- "$1"; fi
}
private_tmp() {
    umask 077
    tmp=$(mktemp -d) || fail 'cannot create private temporary directory'
    staged=
    trap cleanup EXIT
    trap 'exit 1' HUP INT TERM
}
cleanup() { rm -rf "$tmp"; if [ -n "$staged" ]; then rm -f "$staged"; fi; }
if [ "$channel" = edge ]; then
    # The edge SHA256SUMS names the current build: read it once, before any
    # archive, and verify the archive against that same line.
    tag=edge
    private_tmp
    fetch "$base/download/$tag/SHA256SUMS" > "$tmp/SHA256SUMS" || fail 'download failed: SHA256SUMS of the edge release'
    entry=$(awk -v target="$target" '
        function hex(s, n) { return length(s) == n && s !~ /[^0-9a-f]/ }
        BEGIN { prefix = "instrukt-v"; suffix = "-" target ".tar.gz" }
        {
            file = $2
            if (substr(file, 1, length(prefix)) != prefix) next
            if (length(file) <= length(prefix) + length(suffix)) next
            if (substr(file, length(file) - length(suffix) + 1) != suffix) next
            n++
            build = substr(file, length(prefix) + 1, length(file) - length(prefix) - length(suffix))
            sha = substr(build, length(build) - 11)
            ver = substr(build, 1, length(build) - 18)
            if (NF != 2 || !hex($1, 64) || length(build) <= 18 || substr(build, length(build) - 17, 6) != "-edge." || !hex(sha, 12) || ver ~ /[^0-9A-Za-z.-]/) bad = 1
            print $1, file, ver "+edge." sha
        }
        END { if (n != 1 || bad) exit 1 }
    ' "$tmp/SHA256SUMS") || fail "edge checksum entry missing, duplicated or malformed for $target"
    expected=${entry%% *}
    entry=${entry#* }
    asset=${entry%% *}
    version=${entry#* }
    name=${asset%.tar.gz}
elif [ -z "$tag" ]; then
    if [ "$downloader" = curl ]; then
        latest=$(curl --proto '=https' --tlsv1.2 -fsSL -o /dev/null -w '%{url_effective}' "$base/latest") || fail 'cannot resolve latest release'
    else
        latest=$(wget --https-only --spider --server-response "$base/latest" 2>&1 | awk '/^[[:space:]]*Location:/ {print $2}' | tail -n 1) || fail 'cannot resolve latest release'
    fi
    tag=${latest##*/}
fi
if [ "$channel" = stable ]; then
    case $tag in v*) ;; *) tag=v$tag ;; esac
    version=${tag#v}
    case $version in ''|*[!0-9A-Za-z.+-]*) fail "invalid release tag $tag" ;; esac
    [ "$version" != "$tag" ] || fail "invalid release tag $tag"
fi
dir=${INSTRUKT_INSTALL_DIR:-${XDG_BIN_HOME:-$HOME/.local/bin}}
report() {
    printf 'instrukt %s installed at %s/instrukt\n' "$version" "$dir"
    # Print the literal shell variable for the caller.
    # shellcheck disable=SC2016
    case :${PATH:-}: in *:"$dir":*) ;; *) printf 'Add the directory to PATH: export PATH="%s:$PATH"\n' "$dir" ;; esac
    # An edge build has no SemVer tag, so no skill release to pin.
    if [ "$channel" = edge ]; then printf 'Next: instrukt -h\n'
    else printf 'Next: instrukt -h\nnpx skills add InstruktAI/instrukt@%s --skill instrukt -g -y\n' "$tag"; fi
}
macos_signed_correctly() {
    [ "$os" = Darwin ] || return 0
    /usr/bin/codesign --verify --strict "$1" >/dev/null 2>&1 || return 1
    details=$(/usr/bin/codesign -dvvv "$1" 2>&1) || return 1
    printf '%s\n' "$details" | awk '
        $0 == "Signature=adhoc" { adhoc = 1 }
        $0 == "Identifier=ai.instrukt.cli" { id = 1 }
        $0 == "Authority=InstruktAI Local Code Signing" { auth++ }
        END { exit((!adhoc && id && auth == 1) ? 0 : 1) }
    '
}
if [ -x "$dir/instrukt" ] && [ "$("$dir/instrukt" --version 2>/dev/null || :)" = "instrukt $version" ] && macos_signed_correctly "$dir/instrukt"; then
    printf 'Already installed: instrukt %s\n' "$version"; report; exit 0
fi
if [ "$channel" = stable ]; then
    private_tmp
    name=instrukt-$tag-$target
    asset=$name.tar.gz
fi
fetch "$base/download/$tag/$asset" > "$tmp/$asset" || fail "download failed: $asset"
if [ "$channel" = stable ]; then
    fetch "$base/download/$tag/SHA256SUMS" > "$tmp/SHA256SUMS" || fail "download failed: SHA256SUMS for $asset"
    expected=$(awk -v file="$asset" '$2 == file {print $1; n++} END {if (n != 1) exit 1}' "$tmp/SHA256SUMS") || fail "checksum entry missing or duplicated: $asset"
fi
if [ "$digest" = sha256sum ]; then actual=$(sha256sum "$tmp/$asset")
else actual=$(shasum -a 256 "$tmp/$asset"); fi
actual=${actual%% *}
[ "$expected" = "$actual" ] || fail "checksum failed: $asset"
# Check member names and types before extracting; links are not release files.
tar -tzf "$tmp/$asset" > "$tmp/members" || fail "archive listing failed: $asset"
awk -v root="$name" '
    $0 == root || $0 == root "/" {next}
    $0 == root "/instrukt" {binary++; next}
    $0 == root "/README.md" {readme++; next}
    {exit 1}
    END {if (binary != 1 || readme != 1) exit 1}
' "$tmp/members" || fail "unexpected archive layout: $asset"
tar -tvzf "$tmp/$asset" | awk 'substr($0,1,1) != "-" && substr($0,1,1) != "d" {exit 1}' || fail "archive contains links: $asset"
tar -xzf "$tmp/$asset" -C "$tmp" || fail "unpack failed: $asset"
binary=$tmp/$name/instrukt
[ -f "$binary" ] && [ -x "$binary" ] || fail "binary missing or not executable: $asset"
reported=$("$binary" --version) || fail "binary cannot run: $asset"
[ "$reported" = "instrukt $version" ] || fail "binary version mismatch: $asset (reported $reported)"
[ ! -d "$dir/instrukt" ] || fail "install destination is a directory: $dir/instrukt"
mkdir -p "$dir" || fail "cannot create install directory for $asset"
if [ "$os" = Darwin ]; then
    abs_dir=$(cd "$dir" && pwd) || fail "cannot resolve install directory: $dir"
    "$binary" install-self --destination "$abs_dir/instrukt" || fail "cannot sign and install binary: $asset"
else
    staged=$(mktemp "$dir/.instrukt.XXXXXX") || fail "cannot stage $asset"
    if ! cp "$binary" "$staged" || ! chmod 755 "$staged"; then fail "cannot stage binary: $asset"; fi
    mv -f "$staged" "$dir/instrukt" || fail "cannot replace binary: $asset"
    staged=
fi
report
