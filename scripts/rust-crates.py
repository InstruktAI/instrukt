#!/usr/bin/env python3
"""Prints the cargo package arguments of the Rust check for the given paths.

Each path selects the workspace crate whose directory holds it, whether the
path still exists or the commit removed it. A path under a directory outside
the crates' folders that crates compile or read selects those crates, as
OUTSIDE_INPUTS names them. Any other path outside every crate,
such as the workspace manifest, the lock file or the toolchain and clippy
configuration, selects every crate. Every crate that depends on a selected
crate is selected too. Three lines are printed, each of `-p <crate>`
arguments: every selected crate, those with a library target, those with a
binary target. Nothing is printed when no path is given.

    rust-crates.py [PATH ...]
"""

import json
import subprocess
import sys
from dataclasses import dataclass
from pathlib import PurePath
from typing import TypedDict, cast


class Target(TypedDict):
    kind: list[str]


class Dependency(TypedDict):
    name: str


class Package(TypedDict):
    name: str
    manifest_path: str
    targets: list[Target]
    dependencies: list[Dependency]


class Metadata(TypedDict):
    workspace_root: str
    packages: list[Package]


# Directories outside the crates' folders that crates compile or read, with
# those crates; each entry cites its readers.
OUTSIDE_INPUTS: dict[PurePath, tuple[str, ...]] = {
    # crates/instrukt-todos/src/workflow/_testing.rs: the real flavor's authoring source.
    PurePath("docs/domain/sdlc/workflow"): ("instrukt-todos",),
    # crates/instrukt-core/build.rs and publication/_company_base.rs: compiled release sources.
    PurePath("docs/domain/company-base"): ("instrukt-core",),
    PurePath("docs/_compressed/domain/company-base"): ("instrukt-core",),
    # crates/instrukt-core/src/config/_generation.rs: the compiled starter overview.
    PurePath("docs/_assets/company-home/company.md"): ("instrukt-core",),
    # crates/instrukt-core/build.rs and publication/_reading.rs: the compiled
    # authored reading guidance.
    PurePath("docs/_assets/publication/knowledge-reading.md"): ("instrukt-core",),
}


@dataclass(frozen=True)
class Crate:
    name: str
    directory: PurePath
    kinds: frozenset[str]
    depends_on: frozenset[str]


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
    root = PurePath(metadata["workspace_root"])
    return [
        Crate(
            name=package["name"],
            directory=PurePath(package["manifest_path"]).parent.relative_to(root),
            kinds=frozenset(kind for target in package["targets"] for kind in target["kind"]),
            depends_on=frozenset(dependency["name"] for dependency in package["dependencies"]),
        )
        for package in metadata["packages"]
    ]


def owners(path: PurePath, crates: list[Crate]) -> set[str]:
    """The crates a path belongs to; empty for a path outside every crate and outside input."""
    for directory, readers in OUTSIDE_INPUTS.items():
        if path.is_relative_to(directory):
            return set(readers)
    return {crate.name for crate in crates if crate.directory.parts and path.is_relative_to(crate.directory)}


def reverse_closure(seeds: set[str], crates: list[Crate]) -> set[str]:
    """Return seeds plus every crate that transitively depends on them."""
    chosen = set(seeds)
    grown = True
    while grown:
        dependents = {crate.name for crate in crates if crate.name not in chosen and crate.depends_on & chosen}
        chosen |= dependents
        grown = bool(dependents)
    return chosen


def project_packages(chosen: set[str], crates: list[Crate]) -> tuple[list[str], list[str], list[str]]:
    """Return sorted (all, lib, bin) package names for the chosen crates."""
    picked = [crate for crate in crates if crate.name in chosen]
    all_names = sorted(crate.name for crate in picked)
    lib_names = sorted(crate.name for crate in picked if "lib" in crate.kinds)
    bin_names = sorted(crate.name for crate in picked if "bin" in crate.kinds)
    return all_names, lib_names, bin_names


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


def main(argv: list[str]) -> None:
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
