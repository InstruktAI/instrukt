#!/usr/bin/env python3
"""Validate judged-release handoffs, inspect releases, and format candidate metadata.

Stdlib-only helper used by `scripts/plan-release.sh`,
`scripts/prepare-release-candidate.sh`, `scripts/release-commit.sh`, and
`scripts/publish-release.sh`.
"""

from __future__ import annotations

import base64
import json
import re
import secrets
import sys
from pathlib import Path

SHA_RE = re.compile(r"^[0-9a-f]{40}$")
SEMVER_RE = re.compile(r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$")
GITHUB_RELEASE_BODY_UTF16_LIMIT = 125_000
TRAILER_KEYS = (
    "Release-Version",
    "Release-Tag",
    "Release-Decision-Mode",
    "Release-Classification",
    "Release-Baseline-Version",
    "Release-Baseline-Commit",
    "Release-Source-Commit",
    "Release-Summary-Base64",
)
VALID_DECISION_MODES = frozenset({"judged", "stated"})
VALID_CLASSIFICATIONS = frozenset({"", "patch", "minor", "major"})


def _reject_const(token: str) -> object:
    raise ValueError(f"unsupported JSON constant: {token}")


def _load_json(path: Path) -> object:
    return json.loads(path.read_text(encoding="utf-8"), parse_constant=_reject_const)


def _parse_semver(raw: str) -> tuple[int, int, int]:
    match = SEMVER_RE.fullmatch(raw)
    if match is None:
        raise ValueError(f"invalid stable SemVer: {raw!r}")
    return (int(match.group(1)), int(match.group(2)), int(match.group(3)))


def _match_v_tag(tag: str) -> tuple[int, int, int] | None:
    if not tag.startswith("v"):
        return None
    match = SEMVER_RE.fullmatch(tag[1:])
    if match is None:
        return None
    return (int(match.group(1)), int(match.group(2)), int(match.group(3)))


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


def _utf16_len(text: str) -> int:
    return len(text.encode("utf-16-le")) // 2


def _truncate_utf16(text: str, max_units: int) -> str:
    if _utf16_len(text) <= max_units:
        return text
    raw = text.encode("utf-16-le")
    cut = max_units * 2
    if cut >= 2 and 0xD800 <= int.from_bytes(raw[cut - 2 : cut], "little") <= 0xDBFF:
        cut -= 2
    return raw[:cut].decode("utf-16-le")


def _retitle_release_markdown(text: str, old_tag: str, new_tag: str, label: str) -> str:
    old_heading = f"# Release {old_tag}\n"
    if not text.startswith(old_heading):
        raise ValueError(f"{label} does not start with expected heading {old_heading.strip()!r}")
    return f"# Release {new_tag}\n" + text[len(old_heading) :]


def _prepare_floor_handoff(
    handoff_dir: Path,
    expected_tag: str,
    expected_commit: str,
    out_dir: Path,
) -> int:
    if not SHA_RE.fullmatch(expected_commit):
        print(f"invalid expected commit SHA: {expected_commit!r}", file=sys.stderr)
        return 1
    expected_ver = _match_v_tag(expected_tag)
    if expected_ver is None:
        print(f"invalid expected release tag: {expected_tag!r}", file=sys.stderr)
        return 1

    data = _load_json(handoff_dir / "release-handoff.json")
    if not isinstance(data, dict):
        print("release handoff must be a JSON object", file=sys.stderr)
        return 1

    handoff_tag = data.get("tag")
    commit = data.get("commit")
    dry_run = data.get("dry_run")
    decision_mode = data.get("decision_mode")
    baseline_version = data.get("baseline_version")
    truncated = data.get("notes_truncated_for_github_release")

    if not isinstance(handoff_tag, str):
        print("handoff tag must be a string", file=sys.stderr)
        return 1
    handoff_ver = _match_v_tag(handoff_tag)
    if handoff_ver is None:
        print(f"invalid handoff tag: {handoff_tag!r}", file=sys.stderr)
        return 1
    if not isinstance(commit, str) or commit != expected_commit:
        print(
            f"handoff commit {commit!r} does not match expected {expected_commit!r}",
            file=sys.stderr,
        )
        return 1
    if type(dry_run) is not bool or dry_run:
        print("refusing to apply version floor to dry-run or malformed handoff", file=sys.stderr)
        return 1
    if decision_mode != "judged":
        print(
            f"version floor applies only to judged handoffs, got {decision_mode!r}",
            file=sys.stderr,
        )
        return 1
    if not isinstance(baseline_version, str) or not baseline_version:
        print("version floor requires a published baseline_version in handoff", file=sys.stderr)
        return 1
    baseline_ver = _parse_semver(baseline_version)
    if expected_ver <= baseline_ver:
        print(
            f"floor tag {expected_tag!r} must exceed baseline {baseline_version!r}",
            file=sys.stderr,
        )
        return 1
    if expected_ver <= handoff_ver:
        print(
            f"floor tag {expected_tag!r} must exceed judged handoff tag {handoff_tag!r}",
            file=sys.stderr,
        )
        return 1
    if type(truncated) is not bool:
        print(
            "handoff notes_truncated_for_github_release must be a boolean",
            file=sys.stderr,
        )
        return 1

    notes_raw = (handoff_dir / "release-notes.md").read_text(encoding="utf-8")
    body_raw = (handoff_dir / "github-release-body.md").read_text(encoding="utf-8")
    notes_out = _retitle_release_markdown(notes_raw, handoff_tag, expected_tag, "release-notes.md")
    body_out = _retitle_release_markdown(
        body_raw, handoff_tag, expected_tag, "github-release-body.md"
    )
    if _utf16_len(body_out) > GITHUB_RELEASE_BODY_UTF16_LIMIT:
        footer = (
            "\n\n---\nComplete release notes are attached as `release-notes.md`.\n"
        )
        budget = GITHUB_RELEASE_BODY_UTF16_LIMIT - _utf16_len(footer)
        body_out = _truncate_utf16(body_out, max(budget, 0)).rstrip() + footer
        truncated = True

    out_dir.mkdir(parents=True, exist_ok=True)
    (out_dir / "release-notes.md").write_text(notes_out, encoding="utf-8")
    (out_dir / "github-release-body.md").write_text(body_out, encoding="utf-8")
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
    baseline_candidates: list[tuple[str, tuple[int, int, int], str, str]] = []
    drafts: dict[str, list[dict[str, object]]] = {}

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
            release_id = item.get("id")
            if type(release_id) is not int or release_id <= 0:
                print(f"releases[{index}] has invalid draft id", file=sys.stderr)
                return 1
            raw_assets = item.get("assets", [])
            if not isinstance(raw_assets, list):
                print(f"releases[{index}] assets must be a list", file=sys.stderr)
                return 1
            asset_names: list[str] = []
            for asset in raw_assets:
                if isinstance(asset, dict) and isinstance(asset.get("name"), str):
                    asset_names.append(asset["name"])
            drafts.setdefault(tag, []).append(
                {"id": release_id, "assets": sorted(asset_names)}
            )
            continue

        published_tags.add(tag)
        commit = tag_commits.get(tag, "")
        if not prerelease and SHA_RE.fullmatch(commit):
            pub_raw = item.get("published_at") or item.get("created_at") or ""
            pub = pub_raw if isinstance(pub_raw, str) else ""
            baseline_candidates.append((pub, parsed, tag[1:], commit))

    baseline_version = ""
    baseline_commit = ""
    if baseline_candidates:
        _, _, baseline_version, baseline_commit = max(
            baseline_candidates, key=lambda entry: (entry[0], entry[1])
        )

    result = {
        "baseline_version": baseline_version,
        "baseline_commit": baseline_commit,
        "published_tags": sorted(published_tags),
        "tag_commits": tag_commits,
        "drafts": drafts,
    }
    print(json.dumps(result, sort_keys=True))
    return 0


def _extract_summary(
    handoff_path: Path,
    attempt_arg: str,
    explicit_summary_arg: str,
    out_path: Path,
) -> int:
    handoff = _load_json(handoff_path)
    if not isinstance(handoff, dict):
        print("release handoff must be a JSON object", file=sys.stderr)
        return 1
    decision_mode = handoff.get("decision_mode")
    if not isinstance(decision_mode, str) or not decision_mode:
        print("release handoff missing decision_mode", file=sys.stderr)
        return 1

    handoff_summary = handoff.get("summary")
    if isinstance(handoff_summary, str) and handoff_summary.strip():
        out_path.write_text(handoff_summary.strip() + "\n", encoding="utf-8")
        return 0

    if decision_mode == "stated":
        if explicit_summary_arg == "-":
            print("stated release requires explicit summary file", file=sys.stderr)
            return 1
        summary = Path(explicit_summary_arg).read_text(encoding="utf-8").strip()
        if not summary:
            print("stated release summary must be non-blank", file=sys.stderr)
            return 1
        out_path.write_text(summary + "\n", encoding="utf-8")
        return 0

    if attempt_arg == "-":
        print("judged release requires attempt.json to extract summary", file=sys.stderr)
        return 1
    attempt = _load_json(Path(attempt_arg))
    if not isinstance(attempt, dict):
        print("attempt.json must be a JSON object", file=sys.stderr)
        return 1
    if attempt.get("valid") is not True:
        print("attempt.json is not marked valid", file=sys.stderr)
        return 1
    report = attempt.get("report")
    if not isinstance(report, dict):
        print("attempt.json missing report object", file=sys.stderr)
        return 1
    notes = report.get("release_notes")
    if not isinstance(notes, str) or not notes.strip():
        print("attempt.json missing non-blank report.release_notes", file=sys.stderr)
        return 1
    out_path.write_text(notes.strip() + "\n", encoding="utf-8")
    return 0


def _format_candidate_message(
    version: str,
    decision_mode: str,
    classification: str,
    baseline_version: str,
    baseline_commit: str,
    source_commit: str,
    summary_path: Path,
    out_path: Path,
) -> int:
    _parse_semver(version)
    if decision_mode not in VALID_DECISION_MODES:
        print(f"invalid decision mode: {decision_mode!r}", file=sys.stderr)
        return 1
    if classification not in VALID_CLASSIFICATIONS:
        print(f"invalid classification: {classification!r}", file=sys.stderr)
        return 1
    if baseline_version:
        _parse_semver(baseline_version)
    if baseline_commit and not SHA_RE.fullmatch(baseline_commit):
        print(f"invalid baseline commit SHA: {baseline_commit!r}", file=sys.stderr)
        return 1
    if bool(baseline_version) != bool(baseline_commit):
        print("baseline version and baseline commit must be set together", file=sys.stderr)
        return 1
    if not SHA_RE.fullmatch(source_commit):
        print(f"invalid source commit SHA: {source_commit!r}", file=sys.stderr)
        return 1
    summary = summary_path.read_text(encoding="utf-8").strip()
    if not summary:
        print("release summary must be non-blank", file=sys.stderr)
        return 1
    summary_b64 = base64.b64encode(summary.encode("utf-8")).decode("ascii")
    tag = f"v{version}"
    lines = [
        f"chore(release): prepare {tag}",
        "",
        summary,
        "",
        f"Release-Version: {version}",
        f"Release-Tag: {tag}",
        f"Release-Decision-Mode: {decision_mode}",
        f"Release-Classification: {classification}",
        f"Release-Baseline-Version: {baseline_version}",
        f"Release-Baseline-Commit: {baseline_commit}",
        f"Release-Source-Commit: {source_commit}",
        f"Release-Summary-Base64: {summary_b64}",
        "",
    ]
    out_path.write_text("\n".join(lines), encoding="utf-8")
    return 0


def _parse_candidate_message(msg_path: Path) -> int:
    text = msg_path.read_text(encoding="utf-8")
    trailers: dict[str, str] = {}
    duplicate_key = ""
    for line in text.splitlines():
        if ":" not in line:
            continue
        key, raw_value = line.split(":", 1)
        if key in TRAILER_KEYS:
            if key in trailers:
                duplicate_key = key
            trailers[key] = raw_value.strip()

    if not trailers:
        print(json.dumps({"has_trailers": False, "valid": False, "error": ""}, sort_keys=True))
        return 0

    def invalid(reason: str) -> int:
        print(
            json.dumps(
                {"has_trailers": True, "valid": False, "error": reason},
                sort_keys=True,
            )
        )
        return 0

    if duplicate_key:
        return invalid(f"duplicate trailer: {duplicate_key}")
    missing = [key for key in TRAILER_KEYS if key not in trailers]
    if missing:
        return invalid(f"missing trailers: {', '.join(missing)}")

    version = trailers["Release-Version"]
    tag = trailers["Release-Tag"]
    decision_mode = trailers["Release-Decision-Mode"]
    classification = trailers["Release-Classification"]
    baseline_version = trailers["Release-Baseline-Version"]
    baseline_commit = trailers["Release-Baseline-Commit"]
    source_commit = trailers["Release-Source-Commit"]
    summary_b64 = trailers["Release-Summary-Base64"]

    try:
        _parse_semver(version)
    except ValueError as exc:
        return invalid(str(exc))
    if tag != f"v{version}":
        return invalid(f"Release-Tag {tag!r} does not match Release-Version {version!r}")
    if decision_mode not in VALID_DECISION_MODES:
        return invalid(f"invalid Release-Decision-Mode: {decision_mode!r}")
    if classification not in VALID_CLASSIFICATIONS:
        return invalid(f"invalid Release-Classification: {classification!r}")
    if baseline_version:
        try:
            _parse_semver(baseline_version)
        except ValueError as exc:
            return invalid(f"invalid Release-Baseline-Version: {exc}")
    if baseline_commit and not SHA_RE.fullmatch(baseline_commit):
        return invalid(f"invalid Release-Baseline-Commit: {baseline_commit!r}")
    if bool(baseline_version) != bool(baseline_commit):
        return invalid("Release-Baseline-Version and Release-Baseline-Commit must be paired")
    if not SHA_RE.fullmatch(source_commit):
        return invalid(f"invalid Release-Source-Commit: {source_commit!r}")
    try:
        summary = base64.b64decode(summary_b64.encode("ascii"), validate=True).decode("utf-8").strip()
    except (ValueError, UnicodeDecodeError):
        return invalid("invalid Release-Summary-Base64")
    if not summary:
        return invalid("decoded Release-Summary-Base64 is blank")

    print(
        json.dumps(
            {
                "has_trailers": True,
                "valid": True,
                "error": "",
                "version": version,
                "tag": tag,
                "decision_mode": decision_mode,
                "classification": classification,
                "baseline_version": baseline_version,
                "baseline_commit": baseline_commit,
                "source_commit": source_commit,
                "summary": summary,
            },
            sort_keys=True,
        )
    )
    return 0


def _semver_gt(candidate: str, current: str) -> int:
    return 0 if _parse_semver(candidate) > _parse_semver(current) else 1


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
            if isinstance(asset, dict) and isinstance(asset.get("name"), str)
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
        if len(argv) == 5 and argv[0] == "--prepare-floor-handoff":
            return _prepare_floor_handoff(Path(argv[1]), argv[2], argv[3], Path(argv[4]))
        if len(argv) == 4 and argv[0] == "--parse-releases":
            return _parse_releases(Path(argv[1]), argv[2], Path(argv[3]))
        if len(argv) == 3 and argv[0] == "--collect-releases":
            return _collect_releases(Path(argv[1]), Path(argv[2]))
        if len(argv) == 3 and argv[0] == "--inspect-releases":
            return _inspect_releases(Path(argv[1]), Path(argv[2]))
        if len(argv) == 5 and argv[0] == "--extract-summary":
            return _extract_summary(Path(argv[1]), argv[2], argv[3], Path(argv[4]))
        if len(argv) == 9 and argv[0] == "--format-candidate-message":
            return _format_candidate_message(
                argv[1],
                argv[2],
                argv[3],
                argv[4],
                argv[5],
                argv[6],
                Path(argv[7]),
                Path(argv[8]),
            )
        if len(argv) == 2 and argv[0] == "--parse-candidate-message":
            return _parse_candidate_message(Path(argv[1]))
        if len(argv) == 3 and argv[0] == "--semver-gt":
            return _semver_gt(argv[1], argv[2])
        if len(argv) == 4 and argv[0] == "--check-draft-assets":
            return _check_draft_assets(Path(argv[1]), argv[2], argv[3])
        if len(argv) == 4 and argv[0] == "--write-github-output":
            return _write_github_output(argv[1], Path(argv[2]), Path(argv[3]))
    except (OSError, ValueError, json.JSONDecodeError) as exc:
        print(f"release-handoff: {exc}", file=sys.stderr)
        return 1
    print("usage: release-handoff.py <subcommand> [args...]", file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
