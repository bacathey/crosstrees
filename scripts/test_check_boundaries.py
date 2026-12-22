#!/usr/bin/env python3
"""Self-tests for check_boundaries.find_violations, on synthetic metadata."""

import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))
from check_boundaries import find_violations  # noqa: E402


def pkg(name, deps=(), source=None):
    return {
        "name": name,
        "source": source,
        "dependencies": [{"name": d} for d in deps],
    }


CLEAN = {
    "packages": [
        pkg("crosstrees-shell", ["tauri", "crosstrees-core", "crosstrees-store"]),
        pkg("crosstrees-core", ["crosstrees-store", "crosstrees-protocol"]),
        pkg("crosstrees-harness", ["crosstrees-protocol"]),
        pkg("crosstrees-fleet", ["crosstrees-protocol"]),
        pkg("crosstrees-protocol", []),
        pkg("crosstrees-store", []),
        pkg("crosstrees-node", ["crosstrees-core", "crosstrees-fleet"]),
        pkg("serde", [], source="registry+https://github.com/rust-lang/crates.io-index"),
    ]
}

CORE_TAKES_TAURI = {
    "packages": [
        pkg("crosstrees-core", ["tauri"]),
        pkg("tauri", [], source="registry+https://github.com/rust-lang/crates.io-index"),
    ]
}

CORE_TAKES_SHELL = {
    "packages": [
        pkg("crosstrees-core", ["crosstrees-shell"]),
        pkg("crosstrees-shell", ["tauri"]),
        pkg("tauri", [], source="registry+https://github.com/rust-lang/crates.io-index"),
    ]
}

PROTOCOL_LEAF_VIOLATION = {
    "packages": [
        pkg("crosstrees-protocol", ["crosstrees-store"]),
        pkg("crosstrees-store", []),
    ]
}


def test_clean_passes():
    assert find_violations(CLEAN) == []


def test_core_may_not_depend_on_tauri():
    v = find_violations(CORE_TAKES_TAURI)
    assert len(v) == 1 and "Tauri" in v[0], v


def test_gui_free_crates_may_not_depend_on_shell():
    v = find_violations(CORE_TAKES_SHELL)
    assert any("skin" in x for x in v), v


def test_leaf_crates_depend_on_nothing_internal():
    v = find_violations(PROTOCOL_LEAF_VIOLATION)
    assert len(v) == 1 and "leaf" in v[0], v


if __name__ == "__main__":
    failures = 0
    for name, fn in sorted(globals().items()):
        if name.startswith("test_") and callable(fn):
            try:
                fn()
                print(f"ok   {name}")
            except AssertionError as e:
                failures += 1
                print(f"FAIL {name}: {e}")
    sys.exit(1 if failures else 0)