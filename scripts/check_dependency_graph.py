#!/usr/bin/env python3
"""Checks the workspace's dependency edges against SRS §2.2.1 (NFR-5.9).

The normative graph is the first ```text block under "#### 2.2.1" in docs/SRS.md. Each line reads

    crate → dep, dep?, dep   # comment

where `?` marks a dependency that may only be optional. A crate name may end in `*` to cover
several crates (the `phase*` examples). Every workspace crate must match exactly one line, and
each of its direct normal and build dependencies must be listed on that line. Dev-dependencies
are not checked.

Run from anywhere inside the workspace: python3 scripts/check_dependency_graph.py
"""

import fnmatch
import json
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SRS = ROOT / "docs" / "SRS.md"


def parse_graph(text):
    """Returns {crate pattern: {dependency: optional_only}} from the §2.2.1 block."""
    section = text.index("#### 2.2.1")
    start = text.index("```text\n", section) + len("```text\n")
    end = text.index("```", start)
    graph = {}
    for number, line in enumerate(text[start:end].splitlines(), 1):
        line = line.split("#", 1)[0].strip()
        if not line:
            continue
        if "→" not in line:
            sys.exit(f"error: SRS §2.2.1 line {number} has no '→': {line!r}")
        crate, deps = (part.strip() for part in line.split("→", 1))
        if crate in graph:
            sys.exit(f"error: SRS §2.2.1 lists {crate} twice")
        allowed = {}
        for dep in filter(None, (d.strip() for d in deps.split(","))):
            optional = dep.endswith("?")
            allowed[dep.rstrip("?")] = optional
        graph[crate] = allowed
    return graph


def workspace_packages():
    output = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps", "--locked"],
        cwd=ROOT,
        check=True,
        capture_output=True,
        text=True,
    ).stdout
    return json.loads(output)["packages"]


def check(graph, packages):
    """Returns the list of violations."""
    errors = []
    used_patterns = set()
    for package in sorted(packages, key=lambda p: p["name"]):
        name = package["name"]
        patterns = [p for p in graph if fnmatch.fnmatchcase(name, p)]
        if len(patterns) != 1:
            found = "no line" if not patterns else f"several lines ({', '.join(patterns)})"
            errors.append(f"{name}: SRS §2.2.1 has {found} for this crate")
            continue
        used_patterns.add(patterns[0])
        allowed = graph[patterns[0]]
        for dep in package["dependencies"]:
            if dep["kind"] == "dev":
                continue
            dep_name = dep["name"]
            if dep_name not in allowed:
                errors.append(f"{name} → {dep_name}: edge not permitted by SRS §2.2.1")
            elif allowed[dep_name] and not dep["optional"]:
                errors.append(
                    f"{name} → {dep_name}: SRS §2.2.1 permits it only as an optional dependency"
                )
    for pattern in sorted(set(graph) - used_patterns):
        errors.append(f"{pattern}: listed in SRS §2.2.1 but no workspace crate matches it")
    return errors


def main():
    graph = parse_graph(SRS.read_text(encoding="utf-8"))
    packages = workspace_packages()
    errors = check(graph, packages)
    for error in errors:
        print(f"error: {error}", file=sys.stderr)
    if errors:
        return 1
    print(f"Dependency graph OK: {len(packages)} crates match SRS §2.2.1.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
