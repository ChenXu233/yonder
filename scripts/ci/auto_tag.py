#!/usr/bin/env python3
"""Create the release tag for the version in Cargo.toml."""

from __future__ import annotations

import argparse
import os
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "ci"))
import cnb_api  # noqa: E402


def version() -> str:
    text = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    in_package = False
    for line in text.splitlines():
        stripped = line.strip()
        if stripped == "[package]":
            in_package = True
            continue
        if in_package and stripped.startswith("["):
            break
        if in_package:
            match = re.match(r'^version\s*=\s*"([^"]+)"', stripped)
            if match:
                return match.group(1)
    raise RuntimeError("no [package] version")


def release_head(subject: str, parent_subjects: list[str], expected: str) -> bool:
    """Accept a release commit or a merge commit that brought it into main.

    Some merge APIs keep the pull request title as the merge commit subject and
    put ``chore(release): vX.Y.Z`` on the merged branch tip.  In that case the
    release commit is one of the merge parents, not HEAD itself.
    """
    title = f"chore(release): {expected}"
    if subject == title:
        return True
    return len(parent_subjects) > 1 and title in parent_subjects


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag", default=None)
    parser.add_argument("--target", default=None)
    parser.add_argument(
        "--require-release-commit",
        action="store_true",
        help="only tag when HEAD is a chore(release): commit",
    )
    parser.add_argument("--dry-run", action="store_true")
    args = parser.parse_args()

    parents = subprocess.run(
        ["git", "rev-list", "--parents", "-n", "1", "HEAD"],
        cwd=ROOT,
        text=True,
        capture_output=True,
        check=True,
    ).stdout.strip()
    tag = args.tag or f"v{version()}"
    parent_shas = parents.split()[1:]
    parent_subjects = []
    for sha in parent_shas:
        parent_subjects.append(
            subprocess.run(
                ["git", "log", "-1", "--format=%s", sha],
                cwd=ROOT,
                text=True,
                capture_output=True,
                check=True,
            ).stdout.strip()
        )
    subject = subprocess.run(
        ["git", "log", "-1", "--format=%s"],
        cwd=ROOT,
        text=True,
        capture_output=True,
        check=True,
    ).stdout.strip()
    if args.require_release_commit and not release_head(subject, parent_subjects, tag):
        print(f"not a release commit: {subject}")
        return 0

    target = args.target or os.environ.get("CNB_COMMIT")
    if not target:
        target = subprocess.run(
            ["git", "rev-parse", "HEAD"],
            cwd=ROOT,
            text=True,
            capture_output=True,
            check=True,
        ).stdout.strip()
    print(f"tag {tag} -> {target}")
    if not args.dry_run:
        cnb_api.create_tag(tag, target)
    print(f"RELEASE_TAG={tag}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
