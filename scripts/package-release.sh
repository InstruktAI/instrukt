#!/bin/sh
# Package a built release binary for one target into
# instrukt-<tag>-<target>.tar.gz in the current directory.
# Usage: scripts/package-release.sh <tag> <archive-target> [<build-target>]
set -eu
script_dir=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
# shellcheck source=scripts/release-linux-arm64-baseline.env
. "$script_dir/release-linux-arm64-baseline.env"
tag="$1"
target="$2"
build_target=${3:-$target}
binary="target/${build_target}/release/instrukt"
case "$build_target" in
    *-linux-musl)
        elf=$(readelf --program-headers --dynamic --wide "$binary")
        if printf '%s\n' "$elf" | grep -Eq '^[[:space:]]*INTERP[[:space:]]|\(NEEDED\)'; then
            echo "Linux release binary requires a dynamic loader or shared library" >&2
            exit 1
        fi
        ;;
    aarch64-unknown-linux-gnu)
        elf=$(readelf --program-headers --dynamic --wide "$binary")
        printf '%s\n' "$elf" | awk '
            BEGIN {
                allowed["libc.so.6"] = 1
                allowed["ld-linux-aarch64.so.1"] = 1
                allowed["libgcc_s.so.1"] = 1
                allowed["libm.so.6"] = 1
                allowed["libdl.so.2"] = 1
                allowed["libpthread.so.0"] = 1
                allowed["librt.so.1"] = 1
                interp_headers = 0
                interp_paths = 0
                interp_path = ""
                expect_interp = 0
                has_libc = 0
                failed = 0
            }
            expect_interp {
                expect_interp = 0
                line = $0
                sub(/^[[:space:]]*\[Requesting program interpreter:[[:space:]]*/, "", line)
                if (line == $0 || line !~ /\][[:space:]]*$/) {
                    print "Linux ARM64 release binary has malformed PT_INTERP line: " $0
                    failed = 1
                    exit 1
                }
                sub(/\][[:space:]]*$/, "", line)
                interp_path = line
                interp_paths++
                next
            }
            $1 == "INTERP" {
                interp_headers++
                expect_interp = 1
                next
            }
            $2 == "(NEEDED)" {
                lib = $0
                sub(/^.*Shared library:[[:space:]]*\[/, "", lib)
                if (lib == $0 || lib !~ /\][[:space:]]*$/) {
                    print "Linux ARM64 release binary has malformed DT_NEEDED line: " $0
                    failed = 1
                    exit 1
                }
                sub(/\][[:space:]]*$/, "", lib)
                if (lib == "libc.so.6") has_libc = 1
                if (!(lib in allowed)) {
                    print "Linux ARM64 release binary links unexpected shared library: " lib
                    failed = 1
                    exit 1
                }
            }
            END {
                if (failed) exit 1
                if (interp_headers != 1 || interp_paths != 1 || interp_path != "/lib/ld-linux-aarch64.so.1") {
                    print "Linux ARM64 release binary must declare exactly one PT_INTERP=/lib/ld-linux-aarch64.so.1 (got headers=" interp_headers ", path=" interp_path ")"
                    exit 1
                }
                if (!has_libc) {
                    print "Linux ARM64 release binary must declare DT_NEEDED libc.so.6"
                    exit 1
                }
            }
        ' >&2
        verinfo=$(readelf --version-info --wide "$binary")
        printf '%s\n' "$verinfo" | awk -v glibc_max="$LINUX_ARM64_GLIBC_MAX" -v gcc_max="$LINUX_ARM64_GCC_MAX" '
            function ver_gt(actual, limit,   a, b, na, nb, i, n, va, vb) {
                na = split(actual, a, ".")
                nb = split(limit, b, ".")
                n = (na > nb) ? na : nb
                for (i = 1; i <= n; i++) {
                    va = (i <= na) ? a[i] + 0 : 0
                    vb = (i <= nb) ? b[i] + 0 : 0
                    if (va > vb) return 1
                    if (va < vb) return 0
                }
                return 0
            }
            BEGIN {
                in_verneed = 0
                saw_verneed = 0
                glibc_count = 0
                failed = 0
                if (glibc_max !~ /^[0-9]+\.[0-9]+(\.[0-9]+)?$/ || gcc_max !~ /^[0-9]+\.[0-9]+(\.[0-9]+)?$/) {
                    print "Invalid Linux ARM64 symbol-version ceilings: GLIBC=" glibc_max " GCC=" gcc_max
                    failed = 1
                    exit 1
                }
            }
            /^Version needs section / && index($0, ".gnu.version_r") > 0 {
                in_verneed = 1
                saw_verneed = 1
                next
            }
            in_verneed && (/^[[:space:]]*$/ || /^Version /) {
                in_verneed = 0
                next
            }
            in_verneed && $2 == "Name:" {
                ver = $3
                if (ver ~ /^GLIBC_[0-9]+\.[0-9]+(\.[0-9]+)?$/) {
                    glibc_count++
                    num = substr(ver, 7)
                    if (ver_gt(num, glibc_max)) {
                        print "Linux ARM64 release binary requires " ver " above baseline GLIBC_" glibc_max
                        failed = 1
                        exit 1
                    }
                } else if (ver ~ /^GCC_[0-9]+\.[0-9]+(\.[0-9]+)?$/) {
                    num = substr(ver, 5)
                    if (ver_gt(num, gcc_max)) {
                        print "Linux ARM64 release binary requires " ver " above baseline GCC_" gcc_max
                        failed = 1
                        exit 1
                    }
                } else {
                    print "Linux ARM64 release binary requires disallowed symbol version: " ver
                    failed = 1
                    exit 1
                }
            }
            END {
                if (failed) exit 1
                if (!saw_verneed) {
                    print "Linux ARM64 release binary is missing .gnu.version_r section"
                    exit 1
                }
                if (glibc_count == 0) {
                    print "Linux ARM64 release binary declares no GLIBC_* symbol versions in .gnu.version_r"
                    exit 1
                }
            }
        ' >&2
        ;;
esac
# A build that lost its edge commit must not be packaged under edge names. The
# publisher can run only the Linux x86-64 binary, and ARM64 Linux is checked in
# its baseline image (verify-linux-arm64-gnu-archive.sh).
case "$build_target" in
    *-linux-musl | *-apple-darwin)
        expected=${tag#v}
        case "$expected" in
            *-edge.*) expected="${expected%-edge.*}+edge.${expected##*-edge.}" ;;
        esac
        reported=$("$binary" --version)
        if [ "$reported" != "instrukt $expected" ]; then
            echo "release binary reports '$reported', expected 'instrukt $expected'" >&2
            exit 1
        fi
        ;;
esac
name="instrukt-${tag}-${target}"
mkdir "$name"
cp "$binary" README.md "$name/"
tar -czf "$name.tar.gz" "$name"
rm -r "$name"
