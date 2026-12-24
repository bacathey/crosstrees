#!/usr/bin/env python3
"""Crate dependency-direction check (ADR 0018).

Enforces the clean-architecture rule from ARCHITECTURE §2:

    dependencies point inward only: shell -> core/fleet/harness -> store/protocol

Concretely:
  * Only crosstrees-shell may depend on Tauri (any `tauri*` package).
  * crosstrees-core, crosstrees-fleet, crosstrees-harness, crosstrees-protocol,
    and crosstrees-store never depend on Tauri or on crosstrees-shell.
  * crosstrees-protocol and crosstrees-store are leaf crates: they depend on
    no other Crosstrees crate.

Violations fail like a test failure (exit 1), not as a review comment.
Run locally via scripts/verify.sh; wire into CI when CI exists.
"""

import json
import subprocess
import sys

# Crates that must never pull in Tauri or the shell (the GUI-free core).
GUI_FREE = {
    "crosstrees-agents-cli",
    "crosstrees-agents-native",
    "crosstrees-core",
    "crosstrees-mcp",
    "crosstrees-fleet",
    "crosstrees-harness",
    "crosstrees-protocol",
    "crosstrees-store",
}
# The only crate allowed to depend on Tauri.
SHELL = "crosstrees-shell"
# Crates that must depend on no other Crosstrees crate.
LEAF = {"crosstrees-protocol", "crosstrees-store"}


def find_violations(meta: dict) -> list[str]:
    """Given `cargo metadata` output, return boundary violations (empty = clean)."""
    workspace_names = {p["name"] for p in meta["packages"] if p.get("source") is None}
    violations: list[str] = []

    for pkg in meta["packages"]:
        name = pkg["name"]
        if name not in workspace_names:
            continue
        # Direct dependency names for this package (workspace-internal edges).
        deps = {d["name"] for d in pkg["dependencies"]}

        for dep in deps:
            is_tauri = dep == "tauri" or dep.startswith("tauri-") or dep.startswith("tauri_")
            if is_tauri and name != SHELL:
                violations.append(f"{name} depends on Tauri ({dep}); only {SHELL} may (ADR 0002/0018)")
            if name in GUI_FREE and dep == SHELL:
                violations.append(f"{name} depends on {SHELL}; the shell is a skin (ADR 0018)")
            if name in LEAF and dep in workspace_names and dep != name:
                violations.append(
                    f"{name} is a leaf crate but depends on {dep}; leaves depend on nothing internal"
                )

    return violations


def main() -> int:
    meta = json.loads(
        subprocess.run(
            ["cargo", "metadata", "--format-version", "1"],
            check=True,
            capture_output=True,
            text=True,
        ).stdout
    )
    violations = find_violations(meta)
    n_crates = len({p["name"] for p in meta["packages"] if p.get("source") is None})

    if violations:
        print("Boundary violations (ADR 0018):")
        for v in violations:
            print(f"  - {v}")
        return 1
    print(f"Boundary check passed: {n_crates} crates, dependencies point inward.")
    return 0


if __name__ == "__main__":
    sys.exit(main())