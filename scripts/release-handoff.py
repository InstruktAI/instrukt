#!/usr/bin/env python3
"""Validate judged-release handoff JSON and inspect GitHub release listings.

Stdlib-only helper used by `scripts/publish-release.sh`:
- `--check-handoff <handoff-json> <expected-tag> <expected-commit>`
- `--parse-releases <page-json> <tag> <matches-out>`
"""

import json
import re
import sys
from pathlib import Path

SHA_RE = re.compile(r"^[0-9a-f]{40}$")


def _reject_const(token: str) -> object:
    raise ValueError(f"unsupported JSON constant: {token}")


def _load_json(path: Path) -> object:
    return json.loads(path.read_text(encoding="utf-8"), parse_constant=_reject_const)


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


def main(argv: list[str]) -> int:
    try:
        if len(argv) == 4 and argv[0] == "--check-handoff":
            return _check_handoff(Path(argv[1]), argv[2], argv[3])
        if len(argv) == 4 and argv[0] == "--parse-releases":
            return _parse_releases(Path(argv[1]), argv[2], Path(argv[3]))
    except (OSError, ValueError, json.JSONDecodeError) as exc:
        print(f"release-handoff: {exc}", file=sys.stderr)
        return 1
    print(
        "usage: release-handoff.py "
        "(--check-handoff <json> <tag> <commit> | --parse-releases <json> <tag> <out>)",
        file=sys.stderr,
    )
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
