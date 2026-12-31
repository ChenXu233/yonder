#!/usr/bin/env python3
"""Generate release notes from git history."""

from __future__ import annotations

import argparse
import hashlib
import os
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def git(*args: str) -> str:
    return subprocess.run(
        ["git", *args],
        cwd=ROOT,
        text=True,
        encoding="utf-8",
        errors="replace",
        capture_output=True,
        check=True,
    ).stdout


def resolve(ref: str) -> str:
    try:
        return git("rev-parse", "--verify", f"{ref}^{{commit}}").strip()
    except subprocess.CalledProcessError:
        # CNB tag checkouts do not always have the tag ref locally.
        return os.environ.get("CNB_COMMIT") or "HEAD"


def previous_tag(tag: str) -> str | None:
    """Return the newest tag reachable from the release commit's parent.

    CNB creates annotated tags whose header stores ``refs/tags/<name>``, so
    ``git describe`` emits an unusable ref name; list merged tag refs instead.
    Tag-push checkouts may also omit previous tags, so fetch them once when
    the local tag list is empty.
    """

    def merged_tags() -> list[str]:
        try:
            output = git("tag", "--merged", f"{tag}^{{commit}}^", "--sort=-creatordate")
        except subprocess.CalledProcessError:
            return []
        return [line.strip() for line in output.splitlines() if line.strip()]

    tags = merged_tags()
    if not tags:
        try:
            git("fetch", "--no-tags", "origin", "+refs/tags/*:refs/tags/*")
        except subprocess.CalledProcessError:
            return None
        tags = merged_tags()
    return tags[0] if tags else None


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--tag", required=True)
    parser.add_argument("--previous", default=None)
    parser.add_argument("--out", required=True)
    parser.add_argument("--assets-dir", default=None)
    args = parser.parse_args()

    previous = args.previous
    if not previous:
        previous = previous_tag(args.tag)
    previous = resolve(previous) if previous else None
    target = resolve(args.tag)
    revision = f"{previous}..{target}" if previous else target
    commits = git("log", "--format=%h %s", revision).splitlines()

    lines = [
        f"# Yonder · 彼方 {args.tag}",
        "",
        "Yonder 是基于 [Farwing](https://github.com/djkcyl/farwing) 的独立发行版。",
        "Windows 客户端、服务端与网页端必须来自同一个版本。",
        "",
    ]
    if previous:
        lines.append(f"变更范围：{previous}..{args.tag}")
    else:
        lines.append("首个版本。")
    lines.append("")
    lines.append("## 变更")
    lines.append("")
    lines.extend(f"- {item}" for item in commits[:200])
    if len(commits) > 200:
        lines.append(f"- 其余 {len(commits) - 200} 个提交见提交历史。")
    lines.append("")

    if args.assets_dir:
        directory = Path(args.assets_dir)
        if directory.is_dir():
            lines.extend(["## 发布文件", "", "| 文件 | 大小 | SHA-256（前缀） |", "| --- | --- | --- |"])
            for path in sorted(directory.iterdir()):
                if path.is_file() and path.name != "release-notes.md":
                    digest = hashlib.sha256(path.read_bytes()).hexdigest()
                    size = path.stat().st_size
                    lines.append(f"| {path.name} | {size / 1048576:.1f} MiB | {digest[:16]}... |")
            lines.append("")

    lines.extend(
        [
            "## 说明",
            "",
            "- 由 CNB 流水线构建；对应源码见本 tag 与 source 压缩包。",
            "- 许可证：AGPL-3.0-only。",
            "",
        ]
    )
    output = Path(args.out)
    output.parent.mkdir(parents=True, exist_ok=True)
    output.write_text("\n".join(lines), encoding="utf-8")
    print(f"wrote {output} ({len(commits)} commits)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
