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
for tool in tar mktemp awk sort cp mv chmod mkdir rm; do command -v "$tool" >/dev/null 2>&1 || fail "missing $tool"; done
if command -v sha256sum >/dev/null 2>&1; then digest=sha256sum
elif command -v shasum >/dev/null 2>&1; then digest=shasum
else fail 'missing sha256sum or shasum'; fi
base=https://github.com/InstruktAI/instrukt/releases
api_base=https://api.github.com/repos/InstruktAI/instrukt/releases
fetch() {
    if [ "$downloader" = curl ]; then curl --proto '=https' --tlsv1.2 -fsSL "$1"
    else wget --https-only -qO- "$1"; fi
}
fetch_api() {
    if [ "$downloader" = curl ]; then
        curl --proto '=https' --tlsv1.2 -fsSL -H 'Accept: application/vnd.github+json' -H 'X-GitHub-Api-Version: 2022-11-28' "$1"
    else
        wget --https-only -qO- --header='Accept: application/vnd.github+json' --header='X-GitHub-Api-Version: 2022-11-28' "$1"
    fi
}
private_tmp() {
    umask 077
    tmp=$(mktemp -d) || fail 'cannot create private temporary directory'
    staged=
    trap cleanup EXIT
    trap 'exit 1' HUP INT TERM
}
cleanup() { rm -rf "$tmp"; if [ -n "$staged" ]; then rm -f "$staged"; fi; }

# Lookup a single checksum entry for $1 in $2; prints "<count> <sha256>".
lookup_checksum() {
    awk -v file="$1" '
        $2 == file { sum = $1; n++ }
        END { printf "%d %s\n", n + 0, sum }
    ' "$2"
}

# Parse one GitHub Releases API JSON page strictly (tracking string literals and
# object/array nesting so body text cannot spoof fields). Prints:
#   count <N>
#   candidate <tag>
# for every non-draft, non-prerelease strict SemVer vX.Y.Z release carrying both
# SHA256SUMS and a ready archive for $target.
parse_releases_page() {
    awk -v target="$target" '
        function reset_release() {
            rel_tag = ""; rel_draft = 0; rel_pre = 0
            split("", rel_assets)
        }
        function reset_asset() { asset_name = ""; asset_state = "" }
        function emit_release() {
            rel_count++
            if (!rel_draft && !rel_pre && rel_tag ~ /^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/ && ("SHA256SUMS" in rel_assets) && (("instrukt-" rel_tag "-" target ".tar.gz") in rel_assets)) {
                print "candidate", rel_tag
            }
        }
        function finish_asset() {
            if (asset_name != "" && (asset_state == "" || asset_state == "uploaded")) {
                rel_assets[asset_name] = 1
            }
        }
        function on_scalar(val, is_str) {
            if (depth == 2 && stack[2] == "{" && expect_val[2]) {
                k = obj_key[2]
                if (k == "tag_name" && is_str) rel_tag = val
                else if (k == "draft" && !is_str) rel_draft = (val == "true" ? 1 : 0)
                else if (k == "prerelease" && !is_str) rel_pre = (val == "true" ? 1 : 0)
                expect_val[2] = 0
            } else if (depth == 4 && stack[4] == "{" && stack[3] == "[" && obj_key[2] == "assets" && expect_val[4]) {
                k = obj_key[4]
                if (k == "name" && is_str) asset_name = val
                else if (k == "state" && is_str) asset_state = val
                expect_val[4] = 0
            } else if (depth >= 1 && stack[depth] == "{" && expect_val[depth]) {
                expect_val[depth] = 0
            }
        }
        BEGIN {
            depth = 0; in_str = 0; esc = 0; str_buf = ""; bare = ""; rel_count = 0
        }
        {
            line = $0 "\n"
            len = length(line)
            for (i = 1; i <= len; i++) {
                c = substr(line, i, 1)
                if (in_str) {
                    if (esc) {
                        str_buf = str_buf c
                        esc = 0
                    } else if (c == "\\") {
                        esc = 1
                    } else if (c == "\"") {
                        in_str = 0
                        if (depth >= 1 && stack[depth] == "{" && !expect_val[depth]) {
                            obj_key[depth] = str_buf
                        } else {
                            on_scalar(str_buf, 1)
                        }
                        str_buf = ""
                    } else {
                        str_buf = str_buf c
                    }
                    continue
                }
                if (c ~ /[ \t\r\n,:\[\]\{\}"]/) {
                    if (bare != "") {
                        on_scalar(bare, 0)
                        bare = ""
                    }
                }
                if (c == "\"") {
                    in_str = 1; esc = 0; str_buf = ""
                } else if (c == ":") {
                    if (depth >= 1 && stack[depth] == "{") expect_val[depth] = 1
                } else if (c == "{") {
                    depth++; stack[depth] = "{"; obj_key[depth] = ""; expect_val[depth] = 0
                    if (depth == 2 && stack[1] == "[") reset_release()
                    else if (depth == 4 && stack[3] == "[" && obj_key[2] == "assets") reset_asset()
                } else if (c == "}") {
                    if (depth == 4 && stack[3] == "[" && obj_key[2] == "assets") finish_asset()
                    else if (depth == 2 && stack[1] == "[") emit_release()
                    if (depth > 0) depth--
                    if (depth >= 1 && stack[depth] == "{") expect_val[depth] = 0
                } else if (c == "[") {
                    depth++; stack[depth] = "["; obj_key[depth] = ""; expect_val[depth] = 0
                } else if (c == "]") {
                    if (depth > 0) depth--
                    if (depth >= 1 && stack[depth] == "{") expect_val[depth] = 0
                } else if (c !~ /[ \t\r\n,:]/) {
                    bare = bare c
                }
            }
        }
        END {
            if (in_str || depth != 0) exit 1
            print "count", rel_count
        }
    ' "$1"
}

sort_semver_tags_desc() {
    awk '
        {
            v = substr($0, 2)
            split(v, p, ".")
            printf "%010d %010d %010d %s\n", p[1] + 0, p[2] + 0, p[3] + 0, $0
        }
    ' "$1" | sort -r | awk '!seen[$4]++ { print $4 }'
}

resolve_stable_for_target() {
    : > "$tmp/stable-candidates"
    page=1
    while [ "$page" -le 10 ]; do
        fetch_api "$api_base?per_page=100&page=$page" > "$tmp/releases-page.json" \
            || fail "cannot list stable releases for $target"
        parse_releases_page "$tmp/releases-page.json" > "$tmp/parsed-page" \
            || fail "cannot parse stable releases for $target"
        awk '$1 == "candidate" { print $2 }' "$tmp/parsed-page" >> "$tmp/stable-candidates"
        page_count=$(awk '$1 == "count" { print $2 }' "$tmp/parsed-page")
        [ "${page_count:-0}" -eq 100 ] || break
        page=$((page + 1))
    done
    sort_semver_tags_desc "$tmp/stable-candidates" > "$tmp/stable-sorted"
    while IFS= read -r cand_tag || [ -n "$cand_tag" ]; do
        [ -n "$cand_tag" ] || continue
        cand_asset="instrukt-$cand_tag-$target.tar.gz"
        if fetch "$base/download/$cand_tag/SHA256SUMS" > "$tmp/cand-SHA256SUMS" 2>/dev/null; then
            cand_found=$(lookup_checksum "$cand_asset" "$tmp/cand-SHA256SUMS")
            cand_count=${cand_found%% *}
            if [ "$cand_count" -eq 1 ]; then
                mv "$tmp/cand-SHA256SUMS" "$tmp/SHA256SUMS"
                printf '%s\n' "$cand_tag"
                return 0
            fi
        fi
    done < "$tmp/stable-sorted"
    return 0
}

pinned=false
[ -z "$tag" ] || pinned=true
sums_loaded=false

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
    sums_loaded=true
elif [ "$pinned" = false ]; then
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
    private_tmp
    name=instrukt-$tag-$target
    asset=$name.tar.gz
    if [ "$pinned" = false ]; then
        fetch "$base/download/$tag/SHA256SUMS" > "$tmp/SHA256SUMS" || fail "download failed: SHA256SUMS for $asset"
        found=$(lookup_checksum "$asset" "$tmp/SHA256SUMS")
        found_count=${found%% *}
        expected=${found#* }
        if [ "$found_count" -eq 1 ]; then
            sums_loaded=true
        elif [ "$found_count" -gt 1 ]; then
            fail "checksum entry duplicated: $asset"
        else
            # Latest release has no build for this target yet (for example,
            # macOS while the newest stable release carries only Linux builds).
            fallback_tag=$(resolve_stable_for_target)
            [ -n "$fallback_tag" ] || fail "no published stable release has a verified build for $target yet"
            tag=$fallback_tag
            version=${tag#v}
            name=instrukt-$tag-$target
            asset=$name.tar.gz
            found=$(lookup_checksum "$asset" "$tmp/SHA256SUMS")
            expected=${found#* }
            sums_loaded=true
        fi
    fi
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

if [ "$channel" = stable ] && [ "$sums_loaded" != true ]; then
    fetch "$base/download/$tag/SHA256SUMS" > "$tmp/SHA256SUMS" || fail "download failed: SHA256SUMS for $asset"
    found=$(lookup_checksum "$asset" "$tmp/SHA256SUMS")
    found_count=${found%% *}
    expected=${found#* }
    if [ "$found_count" -eq 0 ]; then
        fail "release $tag does not have a verified build for $target yet"
    elif [ "$found_count" -gt 1 ]; then
        fail "checksum entry duplicated: $asset"
    fi
fi

fetch "$base/download/$tag/$asset" > "$tmp/$asset" || fail "download failed: $asset"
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
