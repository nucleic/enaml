#!/usr/bin/env python3
from __future__ import annotations

import re
from collections import Counter
from pathlib import Path


REPOSITORY_ROOT = Path(__file__).resolve().parents[2]
SOURCE_PATH = (
    REPOSITORY_ROOT
    / "crates"
    / "enaml-ast"
    / "src"
    / "lib.rs"
)


def main() -> int:
    text = SOURCE_PATH.read_text(encoding="utf-8")
    patterns = Counter(
        match.group("method")
        for match in re.finditer(
            r"\bsource\.(?P<method>contains|starts_with|find|rfind)\(",
            text,
        )
    )
    print(f"{SOURCE_PATH.relative_to(REPOSITORY_ROOT).as_posix()}:")
    for method, count in sorted(patterns.items(), key=lambda item: item[0]):
        print(f"  {method}: {count}")
    print(
        "  total exact-source probes:",
        sum(patterns.values()),
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
