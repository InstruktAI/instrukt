#!/usr/bin/env python3
"""Validate judged-release handoffs, inspect releases, and merge checksums.

Stdlib-only helper used by `scripts/plan-release.sh` and
`scripts/publish-release.sh`.
"""

from __future__ import annotations

import json
import re
import secrets
import sys
from pathlib import Path

SHA_RE = re.compile(r"^[0-9a-f]{40}$")
SHA256_RE = re.compile(r"^[0-9a-f]{64}$")
SEMVER_RE = re.compile(r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$")


def _reject_const(token: str) -> object:
    raise ValueError(f"unsupported JSON constant: {token}")


def _load_json(path: Path) -> object:
    return json.loads(path.read_text(encoding="utf-8"), parse_constant=_reject_const)


def _match_v_tag(tag: str) -> tuple[int, int, int] | None:
    if not tag.startswith("v"):
        return None
    match = SEMVER_RE.fullmatch(tag[1:])
    if match is None:
        return None
    return (int(match.group(1)), int(match.group(2)), int(match.group(3)))


def _asset_is_ready(asset: dict[str, object]) -> bool:
    state = asset.get("state")
    return state is None or state == "uploaded"


def _asset_is_starter(asset: dict[str, object]) -> bool:
    return asset.get("state") == "starter"


def _check_handoff(path: Path, expected_tag: str, expected_commit: str) -> int:
    if not SHA_RE.fullmatch(expected_commit):
        print(f"invalid expected commit SHA: {expected_commit!r}", file=sys.stderr)
        return 1
    data = _load_json(path)
    if not isinstance(data, dict):
        print("release handoff must be a JSON object", file=sys.stderr)
        return 1
    tag = data.get("tag")
    commit = data.get("commit")
    dry_run = data.get("dry_run")
    truncated = data.get("notes_truncated_for_github_release")
    if not isinstance(tag, str) or tag != expected_tag:
        print(
            f"handoff tag {tag!r} does not match expected {expected_tag!r}",
            file=sys.stderr,
        )
        return 1
    if not isinstance(commit, str) or commit != expected_commit:
        print(
            f"handoff commit {commit!r} does not match expected {expected_commit!r}",
            file=sys.stderr,
        )
        return 1
    if type(dry_run) is not bool:
        print("handoff dry_run must be a boolean", file=sys.stderr)
        return 1
    if dry_run:
        print("refusing to publish a dry-run handoff", file=sys.stderr)
        return 1
    if type(truncated) is not bool:
        print(
            "handoff notes_truncated_for_github_release must be a boolean",
            file=sys.stderr,
        )
        return 1
    print(f"truncated={'true' if truncated else 'false'}")
    return 0


def _parse_releases(page_path: Path, tag: str, matches_out: Path) -> int:
    data = _load_json(page_path)
    if not isinstance(data, list):
        print("releases page must be a JSON array", file=sys.stderr)
        return 1
    lines: list[str] = []
    for index, item in enumerate(data):
        if not isinstance(item, dict):
            print(f"releases[{index}] must be a JSON object", file=sys.stderr)
            return 1
        if item.get("tag_name") != tag:
            continue
        release_id = item.get("id")
        draft = item.get("draft", False)
        if type(release_id) is not int or release_id <= 0:
            print(f"releases[{index}] has invalid id: {release_id!r}", file=sys.stderr)
            return 1
        if type(draft) is not bool:
            print(f"releases[{index}] has non-boolean draft", file=sys.stderr)
            return 1
        kind = "draft" if draft else "published"
        lines.append(f"{kind} {release_id}\n")
    if lines:
        with matches_out.open("a", encoding="utf-8") as handle:
            handle.writelines(lines)
    print(len(data))
    return 0


def _collect_releases(pages_dir: Path, out_path: Path) -> int:
    combined: list[object] = []
    for page_file in sorted(pages_dir.glob("page-*.json")):
        data = _load_json(page_file)
        if not isinstance(data, list):
            print(f"{page_file.name} must be a JSON array", file=sys.stderr)
            return 1
        combined.extend(data)
    out_path.write_text(json.dumps(combined, sort_keys=True) + "\n", encoding="utf-8")
    return 0


def _parse_ls_remote_tags(raw_text: str) -> dict[str, str]:
    direct: dict[str, str] = {}
    peeled: dict[str, str] = {}
    for line in raw_text.splitlines():
        if "\t" not in line:
            continue
        sha, ref = line.split("\t", 1)
        if not SHA_RE.fullmatch(sha):
            continue
        if ref.startswith("refs/tags/") and ref.endswith("^{}"):
            peeled[ref[len("refs/tags/") : -3]] = sha
        elif ref.startswith("refs/tags/"):
            direct[ref[len("refs/tags/") :]] = sha
    resolved: dict[str, str] = {}
    for tag, sha in direct.items():
        resolved[tag] = peeled.get(tag, sha)
    return resolved


def _inspect_releases(releases_path: Path, ls_remote_tags_path: Path) -> int:
    raw_releases = _load_json(releases_path)
    if not isinstance(raw_releases, list):
        print("releases must be a JSON array", file=sys.stderr)
        return 1
    tag_commits = _parse_ls_remote_tags(ls_remote_tags_path.read_text(encoding="utf-8"))
    published_tags: set[str] = set()
    published_stable: list[tuple[tuple[int, int, int], dict[str, object]]] = []

    for index, item in enumerate(raw_releases):
        if not isinstance(item, dict):
            print(f"releases[{index}] must be a JSON object", file=sys.stderr)
            return 1
        tag = item.get("tag_name")
        if not isinstance(tag, str) or not tag:
            continue
        parsed = _match_v_tag(tag)
        if parsed is None:
            continue
        draft = item.get("draft", False)
        prerelease = item.get("prerelease", False)
        if type(draft) is not bool or type(prerelease) is not bool:
            print(f"releases[{index}] has non-boolean draft/prerelease", file=sys.stderr)
            return 1
        if draft:
            continue
        published_tags.add(tag)
        if prerelease:
            continue

        commit = tag_commits.get(tag, "")
        raw_assets = item.get("assets", [])
        if not isinstance(raw_assets, list):
            print(f"releases[{index}] assets must be a list", file=sys.stderr)
            return 1
        macos_archive = f"instrukt-{tag}-aarch64-apple-darwin.tar.gz"
        has_sums = False
        has_sums_next = False
        has_macos = False
        sums_updated_at = ""
        macos_updated_at = ""
        for asset in raw_assets:
            if not isinstance(asset, dict):
                continue
            name = asset.get("name")
            if not isinstance(name, str):
                continue
            updated_raw = asset.get("updated_at")
            updated_at = updated_raw if isinstance(updated_raw, str) else ""
            if name == "SHA256SUMS" and _asset_is_ready(asset):
                has_sums = True
                sums_updated_at = updated_at
            elif name == "SHA256SUMS.next":
                has_sums_next = True
            elif name == macos_archive and _asset_is_ready(asset):
                has_macos = True
                macos_updated_at = updated_at

        # A release needs macOS work if the macOS archive or SHA256SUMS is missing,
        # if SHA256SUMS.next was left behind by an interrupted swap, or if the
        # macOS archive is newer than SHA256SUMS (verify manifest contents).
        needs_macos = not has_macos or not has_sums or has_sums_next
        needs_sums_check = (
            not needs_macos
            and has_macos
            and has_sums
            and (not sums_updated_at or not macos_updated_at or macos_updated_at > sums_updated_at)
        )
        published_raw = item.get("published_at")
        published_at = published_raw if isinstance(published_raw, str) else ""
        published_stable.append(
            (
                parsed,
                {
                    "tag": tag,
                    "version": tag[1:],
                    "commit": commit,
                    "published_at": published_at,
                    "needs_macos": needs_macos,
                    "needs_sums_check": needs_sums_check,
                },
            )
        )

    unfinished_tags: list[tuple[tuple[int, int, int], dict[str, str]]] = []
    for tag, commit in tag_commits.items():
        parsed = _match_v_tag(tag)
        if parsed is None or tag in published_tags:
            continue
        unfinished_tags.append(
            (parsed, {"tag": tag, "version": tag[1:], "commit": commit})
        )

    published_stable.sort(key=lambda entry: entry[0], reverse=True)
    unfinished_tags.sort(key=lambda entry: entry[0], reverse=True)

    result = {
        "published_tags": sorted(published_tags),
        "tag_commits": tag_commits,
        "unfinished_tags": [entry[1] for entry in unfinished_tags],
        "published_stable": [entry[1] for entry in published_stable],
    }
    print(json.dumps(result, sort_keys=True))
    return 0


def _check_draft_assets(releases_path: Path, tag: str, targets_raw: str) -> int:
    raw_releases = _load_json(releases_path)
    if not isinstance(raw_releases, list):
        print("releases must be a JSON array", file=sys.stderr)
        return 1
    targets = [t for t in targets_raw.split() if t]
    if not targets:
        print("at least one release target is required", file=sys.stderr)
        return 1
    required = {f"instrukt-{tag}-{target}.tar.gz" for target in targets}
    required.add("SHA256SUMS")
    required.add("install.sh")

    matching_ids: list[int] = []
    for item in raw_releases:
        if not isinstance(item, dict):
            continue
        if item.get("tag_name") != tag or item.get("draft") is not True:
            continue
        release_id = item.get("id")
        raw_assets = item.get("assets", [])
        if type(release_id) is not int or release_id <= 0 or not isinstance(raw_assets, list):
            continue
        present = {
            asset["name"]
            for asset in raw_assets
            if isinstance(asset, dict)
            and isinstance(asset.get("name"), str)
            and _asset_is_ready(asset)
        }
        if required.issubset(present):
            matching_ids.append(release_id)

    if len(matching_ids) != 1:
        print(
            f"expected 1 complete draft release for {tag}, found {len(matching_ids)}",
            file=sys.stderr,
        )
        return 1
    print(matching_ids[0])
    return 0


def _inspect_release_assets(releases_path: Path, tag: str, target: str) -> int:
    raw_releases = _load_json(releases_path)
    if not isinstance(raw_releases, list):
        print("releases must be a JSON array", file=sys.stderr)
        return 1
    matches: list[dict[str, object]] = []
    for item in raw_releases:
        if isinstance(item, dict) and item.get("tag_name") == tag:
            matches.append(item)
    if len(matches) != 1:
        print(
            f"expected exactly 1 release for {tag}, found {len(matches)}",
            file=sys.stderr,
        )
        return 1
    release = matches[0]
    draft = release.get("draft", False)
    prerelease = release.get("prerelease", False)
    release_id = release.get("id")
    if type(draft) is not bool or type(prerelease) is not bool:
        print(f"release {tag} has non-boolean draft/prerelease", file=sys.stderr)
        return 1
    if draft or prerelease:
        print(f"release {tag} is draft or prerelease; refusing to join", file=sys.stderr)
        return 1
    if type(release_id) is not int or release_id <= 0:
        print(f"release {tag} has invalid id", file=sys.stderr)
        return 1

    raw_assets = release.get("assets", [])
    if not isinstance(raw_assets, list):
        print(f"release {tag} assets must be a list", file=sys.stderr)
        return 1

    archive_name = f"instrukt-{tag}-{target}.tar.gz"
    has_sums = False
    has_sums_next = False
    uploaded_ids: list[int] = []
    starter_ids: list[int] = []

    for asset in raw_assets:
        if not isinstance(asset, dict):
            continue
        name = asset.get("name")
        if not isinstance(name, str):
            continue
        asset_id = asset.get("id")
        if name == "SHA256SUMS" and _asset_is_ready(asset):
            has_sums = True
        elif name == "SHA256SUMS.next" and _asset_is_ready(asset):
            has_sums_next = True
        elif name == archive_name:
            if type(asset_id) is not int or asset_id <= 0:
                print(f"asset {archive_name} has invalid id", file=sys.stderr)
                return 1
            if _asset_is_starter(asset):
                starter_ids.append(asset_id)
            elif _asset_is_ready(asset):
                uploaded_ids.append(asset_id)
            else:
                print(
                    f"asset {archive_name} has unexpected state {asset.get('state')!r}",
                    file=sys.stderr,
                )
                return 1

    if len(uploaded_ids) > 1:
        print(
            f"release {tag} has {len(uploaded_ids)} uploaded {archive_name} assets",
            file=sys.stderr,
        )
        return 1

    out = {
        "release_id": release_id,
        "has_sums": has_sums,
        "has_sums_next": has_sums_next,
        "target_uploaded_id": uploaded_ids[0] if uploaded_ids else 0,
        "target_starter_ids": starter_ids,
    }
    print(json.dumps(out, sort_keys=True))
    return 0


def _merge_checksums(
    existing_path: Path,
    tag: str,
    target: str,
    digest: str,
    all_targets_raw: str,
    out_path: Path,
) -> int:
    if _match_v_tag(tag) is None:
        print(f"invalid stable release tag: {tag!r}", file=sys.stderr)
        return 1
    if not SHA256_RE.fullmatch(digest):
        print(f"invalid sha256 digest: {digest!r}", file=sys.stderr)
        return 1
    all_targets = [t for t in all_targets_raw.split() if t]
    if target not in all_targets:
        print(f"target {target!r} is not in supported targets {all_targets!r}", file=sys.stderr)
        return 1

    expected_by_target = {t: f"instrukt-{tag}-{t}.tar.gz" for t in all_targets}
    target_by_name = {name: t for t, name in expected_by_target.items()}
    entries: dict[str, str] = {}

    raw_text = existing_path.read_text(encoding="utf-8")
    for raw_line in raw_text.splitlines():
        line = raw_line.strip()
        if not line:
            continue
        parts = line.split()
        if len(parts) != 2:
            print(f"malformed SHA256SUMS line: {line!r}", file=sys.stderr)
            return 1
        line_digest, file_name = parts
        if not SHA256_RE.fullmatch(line_digest):
            print(f"invalid digest in SHA256SUMS for {file_name!r}", file=sys.stderr)
            return 1
        line_target = target_by_name.get(file_name)
        if line_target is None:
            print(
                f"unexpected SHA256SUMS entry {file_name!r} for release {tag}",
                file=sys.stderr,
            )
            return 1
        if line_target in entries:
            print(
                f"duplicate SHA256SUMS entry for target {line_target!r}",
                file=sys.stderr,
            )
            return 1
        entries[line_target] = line_digest

    existing_target_digest = entries.get(target)
    if existing_target_digest is not None:
        if existing_target_digest != digest:
            print(
                f"refusing to replace published digest for {target} on {tag}: "
                f"published={existing_target_digest} candidate={digest}",
                file=sys.stderr,
            )
            return 1
        already_present = True
    else:
        entries[target] = digest
        already_present = False

    ordered_lines = [
        f"{entries[t]}  {expected_by_target[t]}\n"
        for t in all_targets
        if t in entries
    ]
    out_path.write_text("".join(ordered_lines), encoding="utf-8")
    print(f"already_present={'true' if already_present else 'false'}")
    return 0


def _write_github_output(key: str, value_path: Path, output_path: Path) -> int:
    value = value_path.read_text(encoding="utf-8")
    if value.endswith("\n"):
        value = value[:-1]
    delimiter = f"EOF_{secrets.token_hex(12)}"
    while delimiter in value:
        delimiter = f"EOF_{secrets.token_hex(12)}"
    with output_path.open("a", encoding="utf-8") as handle:
        handle.write(f"{key}<<{delimiter}\n{value}\n{delimiter}\n")
    return 0


def main(argv: list[str]) -> int:
    try:
        if len(argv) == 4 and argv[0] == "--check-handoff":
            return _check_handoff(Path(argv[1]), argv[2], argv[3])
        if len(argv) == 4 and argv[0] == "--parse-releases":
            return _parse_releases(Path(argv[1]), argv[2], Path(argv[3]))
        if len(argv) == 3 and argv[0] == "--collect-releases":
            return _collect_releases(Path(argv[1]), Path(argv[2]))
        if len(argv) == 3 and argv[0] == "--inspect-releases":
            return _inspect_releases(Path(argv[1]), Path(argv[2]))
        if len(argv) == 4 and argv[0] == "--check-draft-assets":
            return _check_draft_assets(Path(argv[1]), argv[2], argv[3])
        if len(argv) == 4 and argv[0] == "--inspect-release-assets":
            return _inspect_release_assets(Path(argv[1]), argv[2], argv[3])
        if len(argv) == 7 and argv[0] == "--merge-checksums":
            return _merge_checksums(
                Path(argv[1]),
                argv[2],
                argv[3],
                argv[4],
                argv[5],
                Path(argv[6]),
            )
        if len(argv) == 4 and argv[0] == "--write-github-output":
            return _write_github_output(argv[1], Path(argv[2]), Path(argv[3]))
    except (OSError, ValueError, json.JSONDecodeError) as exc:
        print(f"release-handoff: {exc}", file=sys.stderr)
        return 1
    print("usage: release-handoff.py <subcommand> [args...]", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
