#!/usr/bin/env python3
"""Select Cargo workspace crates for commit checks and CI input classification.

Default mode prints three lines of `-p <crate>` arguments for the given paths:
every selected crate, those with a library target, and those with a binary
target (nothing is printed when no path is given).

CI mode (`--ci`) reads changed paths from standard input (one per line) and
prints key=value lines describing Rust package selection, binary impact,
whether any crates/ path had no workspace owner, and whether the change reaches
Rust only through the embedded platform documents. Paths not owned by Rust can
be written to `--unowned-out PATH`.

Validation mode (`--validate-packages`) checks CI_RUST_MODE, CI_RUST_PACKAGES,
CI_RUST_LIB_MODE, and CI_RUST_LIB_PACKAGES against Cargo workspace metadata.
"""

import json
import os
import re
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path, PurePath
from typing import NotRequired, TypedDict, cast

PKG_NAME_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9_-]*$")


class Target(TypedDict):
    name: str
    kind: list[str]


class Dependency(TypedDict):
    name: str
    kind: NotRequired[str | None]
    path: NotRequired[str | None]
    source: NotRequired[str | None]


class Package(TypedDict):
    id: str
    name: str
    manifest_path: str
    targets: list[Target]
    dependencies: list[Dependency]


class Metadata(TypedDict):
    workspace_root: str
    workspace_members: NotRequired[list[str]]
    packages: list[Package]


# Directories outside the crates' folders that crates compile or unit-test,
# with those crates; each entry cites its readers. More-specific prefixes MUST
# precede broader ones (`docs/domain/company-base` and `docs/domain/sdlc/workflow`
# before `docs/domain`).
OUTSIDE_INPUTS: dict[PurePath, tuple[str, ...]] = {
    # crates/instrukt-todos/src/workflow/_testing.rs (unit tests) and
    # crates/instrukt-platform-docs/build.rs (compiled platform docs).
    PurePath("docs/domain/sdlc/workflow"): ("instrukt-todos", "instrukt-platform-docs"),
    # crates/instrukt-core/build.rs and publication/_company_base.rs: compiled release sources.
    PurePath("docs/domain/company-base"): ("instrukt-core",),
    PurePath("docs/_compressed/domain/company-base"): ("instrukt-core",),
    # crates/instrukt-platform-docs/build.rs: compiled release-carried platform docs.
    PurePath("docs/system"): ("instrukt-platform-docs",),
    PurePath("docs/domain"): ("instrukt-platform-docs",),
    PurePath("docs/_compressed/system"): ("instrukt-platform-docs",),
    PurePath("docs/_compressed/domain"): ("instrukt-platform-docs",),
    # crates/instrukt-core/src/config/_generation.rs: the compiled starter overview.
    PurePath("docs/_assets/company-home/company.md"): ("instrukt-core",),
    # crates/instrukt-core/build.rs and publication/_reading.rs: the compiled
    # authored reading guidance.
    PurePath("docs/_assets/publication/knowledge-reading.md"): ("instrukt-core",),
}

# Subset of OUTSIDE_INPUTS compiled into the shipped binary.
BINARY_OUTSIDE_INPUTS: frozenset[PurePath] = frozenset(
    {
        PurePath("docs/domain/sdlc/workflow"),
        PurePath("docs/domain/company-base"),
        PurePath("docs/_compressed/domain/company-base"),
        PurePath("docs/system"),
        PurePath("docs/domain"),
        PurePath("docs/_compressed/system"),
        PurePath("docs/_compressed/domain"),
        PurePath("docs/_assets/company-home/company.md"),
        PurePath("docs/_assets/publication/knowledge-reading.md"),
    }
)

# The crate that only carries documents into the program: its own sources do not
# change with them, so an edit that reaches nothing else needs the tests that
# read those documents (scripts/ci-packages.sh embedded-docs), not every
# dependent's suite.
EMBEDDED_DOCS_READERS: tuple[str, ...] = ("instrukt-platform-docs",)

# CI-only test readers outside crates/ (none compiled into the shipped binary).
CI_OUTSIDE_INPUTS: dict[PurePath, tuple[str, ...]] = {
    # crates/instrukt-company/src/conversations/tests.rs
    PurePath("docs/domain/company/procedure/assistance.md"): ("instrukt-company",),
    PurePath("docs/domain/general/procedure/technical-coordinator.md"): ("instrukt-company",),
    # crates/instrukt-company/tests/visitor-assistance.rs
    PurePath("docs/domain/company/procedure/public-help-desk.md"): ("instrukt-company",),
    # crates/instrukt-company/tests/inbound-mail-answering.rs
    PurePath("docs/domain/company/procedure/email-answering.md"): ("instrukt-company",),
    PurePath("docs/domain/company/procedure/email-reviewing.md"): ("instrukt-company",),
    # crates/instrukt-cli/tests/cases/company-guests.rs
    PurePath("hosting"): ("instrukt-cli",),
    # crates/instrukt-cli/tests/cases/owned-files.rs
    PurePath("scripts/dev-instrukt"): ("instrukt-cli",),
    PurePath("scripts/with-build-lock.sh"): ("instrukt-cli",),
    # crates/instrukt-cli/tests/cases/compressed-units.rs
    PurePath("scripts/check-docs-units-and-budget.sh"): ("instrukt-cli",),
    PurePath("scripts/with-runtime-homes.py"): ("instrukt-cli",),
    # crates/instrukt-cli/tests/cases/release-installer.rs and transitively sourced helpers
    PurePath("scripts/install.sh"): ("instrukt-cli",),
    PurePath("scripts/publish-release.sh"): ("instrukt-cli",),
    PurePath("scripts/release-commit.sh"): ("instrukt-cli",),
    PurePath("scripts/plan-release.sh"): ("instrukt-cli",),
    PurePath("scripts/route-release.sh"): ("instrukt-cli",),
    PurePath("scripts/prepare-release-candidate.sh"): ("instrukt-cli",),
    PurePath("scripts/release-handoff.py"): ("instrukt-cli",),
    PurePath("scripts/package-release.sh"): ("instrukt-cli",),
    PurePath("scripts/verify-linux-arm64-gnu-archive.sh"): ("instrukt-cli",),
    PurePath("scripts/prepare-edge-release.sh"): ("instrukt-cli",),
    PurePath("scripts/release-linux-arm64-baseline.env"): ("instrukt-cli",),
    PurePath("scripts/check-release-version.sh"): ("instrukt-cli",),
    PurePath("scripts/workspace-version.sh"): ("instrukt-cli",),
    PurePath("scripts/release-targets.sh"): ("instrukt-cli",),
    PurePath("scripts/publish-edge-release.sh"): ("instrukt-cli",),
    PurePath("scripts/edge-release-state.sh"): ("instrukt-cli",),
    PurePath("scripts/checkout-edge-commit.sh"): ("instrukt-cli",),
}

# Verified #[cfg(test)] modules and test-only files inside crate directories.
TEST_ONLY_CRATE_FILES: frozenset[PurePath] = frozenset(
    {
        PurePath("crates/instrukt-company/src/conversations/tests.rs"),
        PurePath("crates/instrukt-company/src/proposals/tests.rs"),
        PurePath("crates/instrukt-core/src/docs/_validate/tests.rs"),
        PurePath("crates/instrukt-core/src/publication/_plugin/tests.rs"),
        PurePath("crates/instrukt-core/src/publication/_render/tests.rs"),
        PurePath("crates/instrukt-runner/src/events/_tests.rs"),
        PurePath("crates/instrukt-runner/src/self_update/_tests.rs"),
        PurePath("crates/instrukt-todos/src/workflow/_testing.rs"),
        PurePath("crates/instrukt-runner/src/history/history-store-v1.sql"),
    }
)


@dataclass(frozen=True)
class Crate:
    name: str
    directory: PurePath
    kinds: frozenset[str]
    bin_targets: frozenset[str]
    depends_on: frozenset[str]
    shipping_depends_on: frozenset[str]


def _relative_to_root(target: str, root: PurePath) -> PurePath | None:
    normalized = PurePath(os.path.normpath(target))
    try:
        rel = normalized.relative_to(root)
    except ValueError:
        try:
            rel = Path(target).resolve().relative_to(Path(root).resolve())
        except ValueError:
            return None
    return PurePath(rel)


def workspace_crates() -> list[Crate]:
    # Cargo is the only source of the workspace's crates and their
    # dependencies; it has no Python interface.
    output = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps", "--locked"],
        capture_output=True,
        check=True,
        text=True,
    ).stdout
    metadata = cast(Metadata, json.loads(output))
    root_str = metadata.get("workspace_root")
    packages = metadata.get("packages")
    if not isinstance(root_str, str) or not root_str or not isinstance(packages, list) or not packages:
        raise ValueError("invalid cargo metadata: missing workspace_root or packages")
    root = PurePath(os.path.normpath(root_str))
    members = metadata.get("workspace_members")
    if members is not None:
        package_ids = {package["id"] for package in packages}
        if not members or set(members) != package_ids:
            raise ValueError("invalid cargo metadata: workspace_members mismatch")

    dir_to_name: dict[PurePath, str] = {}
    member_names: set[str] = set()
    raw_entries: list[tuple[Package, PurePath]] = []
    for package in packages:
        name = package["name"]
        if not PKG_NAME_RE.match(name) or name in member_names:
            raise ValueError(f"invalid or duplicate workspace package name: {name!r}")
        rel_dir = _relative_to_root(str(PurePath(package["manifest_path"]).parent), root)
        if rel_dir is None or not rel_dir.parts or rel_dir in dir_to_name:
            raise ValueError(f"invalid or duplicate manifest path for {name!r}")
        member_names.add(name)
        dir_to_name[rel_dir] = name
        raw_entries.append((package, rel_dir))

    crates: list[Crate] = []
    for package, rel_dir in raw_entries:
        all_deps: set[str] = set()
        ship_deps: set[str] = set()
        for dep in package["dependencies"]:
            dep_name: str | None = None
            dep_path = dep.get("path")
            if isinstance(dep_path, str) and dep_path:
                dep_rel = _relative_to_root(dep_path, root)
                if dep_rel is not None:
                    if dep_rel not in dir_to_name:
                        raise ValueError(f"unresolved local workspace dependency path: {dep_path!r}")
                    dep_name = dir_to_name[dep_rel]
            elif dep.get("source") is None and dep["name"] in member_names:
                dep_name = dep["name"]
            if dep_name is not None:
                all_deps.add(dep_name)
                if dep.get("kind") != "dev":
                    ship_deps.add(dep_name)
        kinds = frozenset(kind for target in package["targets"] for kind in target["kind"])
        bins = frozenset(target["name"] for target in package["targets"] if "bin" in target["kind"])
        crates.append(
            Crate(
                name=package["name"],
                directory=rel_dir,
                kinds=kinds,
                bin_targets=bins,
                depends_on=frozenset(all_deps),
                shipping_depends_on=frozenset(ship_deps),
            )
        )
    return crates


def reverse_closure(seeds: set[str], crates: list[Crate]) -> set[str]:
    """Return seeds plus every crate that transitively depends on them."""
    chosen = set(seeds)
    grown = True
    while grown:
        dependents = {crate.name for crate in crates if crate.name not in chosen and crate.depends_on & chosen}
        chosen |= dependents
        grown = bool(dependents)
    return chosen


def binary_crates(crates: list[Crate]) -> set[str]:
    """Return workspace crates contributing normal/build inputs to the instrukt binary."""
    by_name = {crate.name: crate for crate in crates}
    shippers = [crate.name for crate in crates if "instrukt" in crate.bin_targets]
    if len(shippers) != 1:
        raise ValueError(f"expected exactly one instrukt binary crate, found {shippers!r}")
    chosen = {shippers[0]}
    grown = True
    while grown:
        added = {
            dep for name in chosen for dep in by_name[name].shipping_depends_on if dep not in chosen
        }
        chosen |= added
        grown = bool(added)
    return chosen


def project_packages(chosen: set[str], crates: list[Crate]) -> tuple[list[str], list[str], list[str]]:
    """Return sorted (all, lib, bin) package names for the chosen crates."""
    picked = [crate for crate in crates if crate.name in chosen]
    all_names = sorted(crate.name for crate in picked)
    lib_names = sorted(crate.name for crate in picked if "lib" in crate.kinds)
    bin_names = sorted(crate.name for crate in picked if "bin" in crate.kinds)
    return all_names, lib_names, bin_names


def owners(path: PurePath, crates: list[Crate]) -> set[str]:
    """The crates a path belongs to; empty for a path outside every crate and outside input."""
    for directory, readers in OUTSIDE_INPUTS.items():
        if path.is_relative_to(directory):
            return set(readers)
    return {crate.name for crate in crates if crate.directory.parts and path.is_relative_to(crate.directory)}


def selected(paths: list[PurePath], crates: list[Crate]) -> set[str]:
    chosen: set[str] = set()
    for path in paths:
        found = owners(path, crates)
        if not found:
            return {crate.name for crate in crates}
        chosen |= found
    return reverse_closure(chosen, crates)


def flags(names: list[str]) -> str:
    return " ".join(f"-p {name}" for name in names)


def _is_test_only_in_crate(path: PurePath, crate: Crate) -> bool:
    rel = path.relative_to(crate.directory)
    if rel.parts and rel.parts[0] == "tests":
        return True
    if "snapshots" in rel.parts and path.suffix == ".snap":
        return True
    return path in TEST_ONLY_CRATE_FILES


def _is_workspace_binary_input(path: PurePath) -> bool:
    text = path.as_posix()
    return (
        text in {"Cargo.toml", "Cargo.lock"}
        or text.startswith("rust-toolchain")
        or path.is_relative_to(PurePath(".cargo"))
    )


def _is_workspace_test_input(path: PurePath) -> bool:
    return path.as_posix() == "clippy.toml" or path.is_relative_to(PurePath(".config"))


def _validate_reader_maps(member_names: set[str]) -> None:
    for table in (OUTSIDE_INPUTS, CI_OUTSIDE_INPUTS):
        for readers in table.values():
            missing = [name for name in readers if name not in member_names]
            if missing:
                raise ValueError(f"configured reader package(s) missing from workspace: {missing!r}")


def _run_ci(unowned_out: str | None) -> int:
    raw_lines = [line for line in sys.stdin.read().splitlines() if line]
    if not raw_lines:
        return 1
    crates = workspace_crates()
    member_names = {crate.name for crate in crates}
    _validate_reader_maps(member_names)
    bin_members = binary_crates(crates)

    workspace_all = False
    binary = False
    unknown_rust = False
    embedded_docs = False
    seeds: set[str] = set()
    unowned: list[str] = []

    for raw in raw_lines:
        path = PurePath(raw)
        if _is_workspace_binary_input(path):
            workspace_all = True
            binary = True
            continue
        if _is_workspace_test_input(path):
            workspace_all = True
            continue
        if path.parts and path.parts[0] == "crates":
            matched = [crate for crate in crates if path.is_relative_to(crate.directory)]
            if len(matched) != 1:
                unknown_rust = True
                workspace_all = True
                binary = True
                unowned.append(raw)
                continue
            crate = matched[0]
            seeds.add(crate.name)
            if crate.name in bin_members and not _is_test_only_in_crate(path, crate):
                binary = True
            continue
        matched_outside = False
        for directory, readers in OUTSIDE_INPUTS.items():
            if path.is_relative_to(directory):
                if readers == EMBEDDED_DOCS_READERS:
                    embedded_docs = True
                else:
                    seeds.update(readers)
                if directory in BINARY_OUTSIDE_INPUTS:
                    binary = True
                matched_outside = True
                break
        for directory, readers in CI_OUTSIDE_INPUTS.items():
            if path.is_relative_to(directory):
                seeds.update(readers)
                matched_outside = True
                break
        if not matched_outside:
            unowned.append(raw)

    if unowned_out is not None:
        with open(unowned_out, "w", encoding="utf-8") as handle:
            for item in unowned:
                handle.write(f"{item}\n")

    embedded_docs_only = embedded_docs and not workspace_all and not seeds
    if embedded_docs and not embedded_docs_only:
        seeds.update(EMBEDDED_DOCS_READERS)
    if workspace_all:
        lines = [
            "rust=true",
            f"binary={'true' if binary else 'false'}",
            "rust_mode=workspace",
            "rust_lib_mode=workspace",
            "rust_packages=",
            "rust_lib_packages=",
            f"unknown_rust={'true' if unknown_rust else 'false'}",
            "embedded_docs=false",
        ]
    elif seeds:
        chosen = reverse_closure(seeds, crates)
        all_names, lib_names, _ = project_packages(chosen, crates)
        lines = [
            "rust=true",
            f"binary={'true' if binary else 'false'}",
            "rust_mode=selected",
            f"rust_lib_mode={'selected' if lib_names else 'none'}",
            f"rust_packages={' '.join(all_names)}",
            f"rust_lib_packages={' '.join(lib_names)}",
            "unknown_rust=false",
            "embedded_docs=false",
        ]
    else:
        lines = [
            "rust=false",
            f"binary={'true' if embedded_docs_only else 'false'}",
            "rust_mode=none",
            "rust_lib_mode=none",
            "rust_packages=",
            "rust_lib_packages=",
            "unknown_rust=false",
            f"embedded_docs={'true' if embedded_docs_only else 'false'}",
        ]
    sys.stdout.write("\n".join(lines) + "\n")
    return 0


def _validate_packages() -> int:
    mode = os.environ.get("CI_RUST_MODE", "")
    raw_pkgs = os.environ.get("CI_RUST_PACKAGES", "")
    lib_mode = os.environ.get("CI_RUST_LIB_MODE", "")
    raw_libs = os.environ.get("CI_RUST_LIB_PACKAGES", "")
    if mode != "selected":
        return 1
    pkgs = raw_pkgs.split()
    if not pkgs or len(pkgs) != len(set(pkgs)) or any(not PKG_NAME_RE.match(p) for p in pkgs):
        return 1
    crates = workspace_crates()
    by_name = {crate.name: crate for crate in crates}
    if any(pkg not in by_name for pkg in pkgs):
        return 1
    expected_libs = sorted(pkg for pkg in pkgs if "lib" in by_name[pkg].kinds)
    libs = raw_libs.split()
    if expected_libs:
        if lib_mode != "selected" or len(libs) != len(set(libs)) or sorted(libs) != expected_libs:
            return 1
    elif lib_mode != "none" or libs:
        return 1
    sys.stdout.write(f"{' '.join(sorted(pkgs))}\n{' '.join(expected_libs)}\n")
    return 0


def main(argv: list[str]) -> None:
    if argv and argv[0] == "--ci":
        unowned_out: str | None = None
        if len(argv) == 3 and argv[1] == "--unowned-out":
            unowned_out = argv[2]
        elif len(argv) != 1:
            sys.exit(2)
        try:
            sys.exit(_run_ci(unowned_out))
        except Exception as exc:
            sys.stderr.write(f"rust-crates.py: {exc}\n")
            sys.exit(1)
    if argv == ["--validate-packages"]:
        try:
            sys.exit(_validate_packages())
        except Exception as exc:
            sys.stderr.write(f"rust-crates.py: {exc}\n")
            sys.exit(1)
    if not argv:
        return
    crates = workspace_crates()
    chosen = selected([PurePath(path) for path in argv], crates)
    all_names, lib_names, bin_names = project_packages(chosen, crates)
    print(flags(all_names))
    print(flags(lib_names))
    print(flags(bin_names))


if __name__ == "__main__":
    main(sys.argv[1:])
