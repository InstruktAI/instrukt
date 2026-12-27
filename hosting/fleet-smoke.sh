#!/usr/bin/env bash
# Checks this host box's company guests and alerts the operator through
# `instrukt events alert`: guest running, disk headroom on host and guest, the
# guest's T3 answering over the operator's link, and a current offsite backup.
# instrukt-fleet-smoke.timer (Linux) and ai.instrukt.fleet-smoke.plist (macOS)
# run it. It reads the fleet manifest and skips suspended guests.
#
# A failure alerts once: its episode is the moment it was first seen, kept
# until the check passes again. What cannot be read counts as failed. A host
# box that is down reports nothing.
#
# No `set -e`: one guest's failed check must not end the others.
set -uo pipefail

manifest=${INSTRUKT_FLEET_MANIFEST:-$HOME/.config/instrukt-fleet/fleet.json}
host=${INSTRUKT_FLEET_HOST:-$(hostname -s)}
state=${INSTRUKT_FLEET_STATE:-${XDG_STATE_HOME:-$HOME/.local/state}/instrukt-fleet}
floor=$((20 * 1024 * 1024)) # KiB
unreported=0

# macOS has no `timeout`; a guest that hangs must not hang the check.
limit() { perl -e 'alarm shift; exec @ARGV; exit 127' 60 "$@"; }

# check SUBJECT NAME SUMMARY COMMAND...
check() {
    local first=$state/$1.$2 episode=fleet.$1.$2 summary=$3
    shift 3
    if "$@"; then rm -f "$first"; return 0; fi
    [[ -s $first ]] || date +%s >"$first"
    echo "$summary"
    limit instrukt events alert --episode "$episode.$(<"$first")" --summary "$summary" >/dev/null || unreported=1
    return 1
}

above_floor() { [[ $1 =~ ^[0-9]+$ && $1 -ge $floor ]]; }

if [[ $(uname -s) == Darwin ]]; then
    running() { [[ $(limit limactl list --format '{{.Status}}' "$1") == Running ]]; }
    in_guest() { limit limactl shell --workdir / "$1" bash -ls; }
    host_free() { df -Pk "${LIMA_HOME:-$HOME/.lima}" | awk 'NR == 2 { print $4 }'; }
else
    running() { [[ $(limit incus list "^$1\$" -f csv -c s) == RUNNING ]]; }
    in_guest() { limit incus exec "$1" -- sudo -iu company bash -ls; }
    host_free() { limit incus query /1.0/storage-pools/instrukt/resources | jq '(.space.total - .space.used) / 1024 | floor'; }
fi

mkdir -p "$state"
# A host the manifest does not name would otherwise pass every check unseen.
guests=$(jq -ec --arg host "$host" '[.guests[] | select(.host == $host)]
    | if . == [] then error("no guest on \($host)") else .[] end
    | if (.slug | test("^[a-z][a-z0-9-]*$"))
      and (.environmentId | test("^\\S+$"))
      and ((.apps // []) | type == "array" and all(
          type == "object"
          and (.name | type == "string" and test("^[a-z][a-z0-9-]*$"))
          and (.maxAgeSeconds | type == "number" and floor == . and . >= 60)))
      then . else error("malformed guest") end' "$manifest")
check _host manifest "Fleet check: the fleet manifest is unreadable or names no guest on this host" [ $? = 0 ]
check _host disk "Fleet check: less than 20 GiB is free for guests on this host" above_floor "$(host_free)"
links=$(limit t3 environment list --json)

while IFS= read -r guest_json; do
    [[ -n $guest_json ]] || continue
    slug=$(jq -r '.slug' <<<"$guest_json")
    environment=$(jq -r '.environmentId' <<<"$guest_json")
    suspended=$(jq -r '.suspended // ""' <<<"$guest_json")
    apps_json=$(jq -c '.apps // []' <<<"$guest_json")
    if [[ -n $suspended ]]; then rm -f "$state/$slug".*; continue; fi
    check "$slug" running "Fleet check: guest $slug is not running" running "$slug" || continue
    { read -r free; read -r backup; } < <(in_guest "$slug" <<'GUEST'
df -Pk / | awk 'NR == 2 { print $4 }'
instrukt status --json | jq -r '.backup | "\(.standing) \(.stale)"'
GUEST
    )
    check "$slug" disk "Fleet check: guest $slug has less than 20 GiB free or cannot be read" above_floor "${free:-}"
    check "$slug" backup "Fleet check: guest $slug has no current offsite backup (${backup:-unreadable})" [ "${backup:-}" = 'ok false' ]
    check "$slug" t3 "Fleet check: T3 on guest $slug does not answer over the operator's link" \
        [ "$(jq -r --arg id "$environment" '.[] | select(.environmentId == $id) | .status' <<<"$links")" = reachable ]
    if [[ -n ${apps_json:-} && ${apps_json:-[]} != '[]' ]]; then
        while IFS=$'\t' read -r app_name max_age; do
            [[ -n $app_name ]] || continue
            app_state=$(in_guest "$slug" 2>/dev/null <<GUEST
app_name=$app_name
slug=$slug
max_age=$max_age
unit="instrukt-app-\${slug}-\${app_name}.timer"
standing="\${INSTRUKT_HOME:-\$HOME/.instrukt}/companies/\${slug}/.instrukt/apps/\${app_name}/standing.json"
if ! systemctl is-active --quiet "\$unit" 2>/dev/null; then
    echo "timer-inactive"
elif [[ "\$(systemctl is-enabled "\$unit" 2>/dev/null || true)" != enabled ]]; then
    echo "timer-disabled"
elif [[ ! -r \$standing ]]; then
    echo "standing-unreadable"
else
    now=\$(date +%s)
    jq -r --argjson now "\$now" --argjson max "\$max_age" '
        if .quiesced == true then "quiesced"
        elif (.last_success_at | type != "number") then "never-succeeded"
        elif (\$now - .last_success_at) > \$max then "stale"
        else "ok" end' "\$standing" 2>/dev/null || echo "standing-malformed"
fi
GUEST
            )
            case ${app_state:-} in
                ok | timer-inactive | timer-disabled | standing-unreadable | standing-malformed | quiesced | never-succeeded | stale) ;;
                *) app_state=unreadable ;;
            esac
            check "$slug" "app-$app_name" \
                "Fleet check: guest $slug application $app_name is stale or inactive ($app_state)" \
                [ "$app_state" = ok ]
            unset app_state
        done < <(jq -r '.[] | [.name, (.maxAgeSeconds | tostring)] | @tsv' <<<"$apps_json")
    fi
    unset free backup
done <<<"$guests"

[[ $unreported == 0 ]] || { echo 'fleet-smoke: an alert could not be recorded' >&2; exit 1; }
