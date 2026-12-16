#!/usr/bin/env python3
"""Review logical downstream patches against Git and, optionally, open CNB work."""

from __future__ import annotations

import argparse
import json
import re
import shutil
import subprocess
import sys
import tomllib
from graphlib import TopologicalSorter
from pathlib import Path

if __package__:
    from . import cnb_api
else:
    import cnb_api

ROOT = Path(__file__).resolve().parents[2]
REGISTER = ROOT / "docs/distro/patches.toml"
ID = re.compile(r"(?:FW|YD)-[0-9]{3,}")
SHA = re.compile(r"[0-9a-f]{40}")
REQUIRED = {
    "candidate": (),
    "prepared": ("topic", "base", "topic_commits"),
    "submitted": ("upstream_pr",),
    "accepted": ("upstream_commit",),
    "superseded": ("upstream_commit",),
    "sunset": ("retirement",),
    "rejected": ("reason",),
    "downstream-only": ("reason",),
    "not-applicable": (),
}


def git(*args: str) -> str:
    proc = subprocess.run(["git", *args], cwd=ROOT, capture_output=True)
    if proc.returncode:
        raise ValueError(proc.stderr.decode("utf-8", "replace").strip() or "Git 查询失败")
    return proc.stdout.decode("utf-8", "replace").rstrip("\n")


def resolve(ref: str) -> str:
    return git("rev-parse", "--verify", "--end-of-options", ref + "^{commit}")


def ancestor(commit: str, tip: str) -> bool:
    return git("merge-base", commit, tip) == commit


def validate(doc: dict) -> dict[str, dict]:
    if (
        type(doc.get("version")) is not int
        or doc["version"] != 1
        or not isinstance(doc.get("patch"), list)
        or not doc["patch"]
    ):
        raise ValueError("需要 version = 1 和非空 [[patch]]")
    rows = {}
    for row in doc["patch"]:
        if not isinstance(row, dict):
            raise ValueError("补丁必须是表")
        key = row.get("id")
        if not isinstance(key, str) or not ID.fullmatch(key) or key in rows:
            raise ValueError(f"编号无效或重复：{key}")
        status = row.get("status")
        if not isinstance(status, str) or status not in REQUIRED:
            raise ValueError(f"{key}: status 无效")
        if row.get("layer") not in ("upstream", "fork-core", "distro"):
            raise ValueError(f"{key}: layer 无效")
        if status == "not-applicable" and row["layer"] != "distro":
            raise ValueError(f"{key}: not-applicable 仅用于发行内容")
        for field in ("title", "include", "exclude", "verify", *REQUIRED[status]):
            if field != "topic_commits" and not (
                isinstance(row.get(field), str) and row[field].strip()
            ):
                raise ValueError(f"{key}: 缺少 {field}")
        for field in ("paths", "source_commits", "topic_commits", "depends_on"):
            values = row.get(field, [])
            if not isinstance(values, list) or not all(
                isinstance(v, str) and v.strip() for v in values
            ):
                raise ValueError(f"{key}: {field} 必须是字符串数组")
            if len(values) != len(set(values)) or (
                not values and field in ("paths", "source_commits", *REQUIRED[status])
            ):
                raise ValueError(f"{key}: {field} 缺失、为空或重复")
        for field in ("base", "upstream_commit"):
            if field in row and not (isinstance(row[field], str) and SHA.fullmatch(row[field])):
                raise ValueError(f"{key}: {field} 需要完整 SHA")
        for sha in row["source_commits"] + row.get("topic_commits", []):
            if not SHA.fullmatch(sha):
                raise ValueError(f"{key}: 无效 SHA {sha}")
        for field in ("cnb_issue", "downstream_pr", "upstream_pr"):
            url = row.get(field, "")
            if not isinstance(url, str) or (url and not re.fullmatch(r"https://[^/\s]+/\S+", url)):
                raise ValueError(f"{key}: {field} 链接无效")
        rows[key] = row
    for field in ("depends_on", "split_from"):
        graph = {}
        for key, row in rows.items():
            refs = (
                row.get("depends_on", [])
                if field == "depends_on"
                else [row[field]]
                if field in row
                else []
            )
            if any(not isinstance(ref, str) or ref not in rows for ref in refs):
                raise ValueError(f"{key}: {field} 引用不存在")
            graph[key] = refs
        TopologicalSorter(graph).prepare()  # CycleError is a ValueError
    return rows


def load_register() -> dict[str, dict]:
    return validate(tomllib.loads(REGISTER.read_text(encoding="utf-8")))


def check_sources(rows: dict, head: str) -> None:
    changed = {}
    for key, row in rows.items():
        paths = set()
        for sha in row["source_commits"]:
            if sha not in changed:
                if not ancestor(sha, head):
                    raise ValueError(f"{key}: 来源 {sha} 未进入检查目标")
                names = git(
                    "diff-tree",
                    "--root",
                    "-m",
                    "-r",
                    "--no-renames",
                    "--no-commit-id",
                    "--name-only",
                    "-z",
                    sha,
                )
                changed[sha] = set(names.split("\0"))
            paths.update(changed[sha])
        missing = set(row["paths"]) - paths
        if missing:
            raise ValueError(f"{key}: 来源没改过 {sorted(missing)}")


def moved_paths(before: str, after: str) -> dict[str, str]:
    # Low similarity is a review hint only, never proof of semantic equivalence.
    fields = iter(
        git("diff", "--name-status", "--diff-filter=R", "-M30%", "-z", before, after).split("\0")
    )
    moves = {}
    for status in fields:
        if status:
            old, new = next(fields), next(fields)
            moves[old] = new
    return moves


def sync_review(
    rows: dict, base: str, upstream: str, conflicts: list[str], merged: str | None
) -> list[str]:
    """Distinguish incoming paths from verified changes in a finished merge."""
    common = git("merge-base", base, upstream)
    incoming = set(git("diff", "--no-renames", "--name-only", "-z", common, upstream).split("\0"))
    affected = incoming | set(conflicts)
    notes = {}
    if merged:
        report = scan(rows, merged, upstream, base)
        notes = {p["id"]: p["notes"] for p in report["patches"]}
    lines = ["## 补丁影响复核", "", "以下为路径与提交线索，按登记表验收行为；不自动退出维护。", ""]
    for key, row in rows.items():
        if row["status"] == "sunset":
            continue
        hits = sorted(affected.intersection(row["paths"]))
        hints = notes.get(key, [])
        if not hits and not hints:
            continue
        lines.append(f"- [ ] **{key}** {row['title']}（{row['status']}）")
        lines.extend(f"  - `{path}`" for path in hits)
        lines.extend(f"  - {hint}" for hint in hints)
        lines.append(f"  - 验收：{row['verify']}")
    if len(lines) == 4:
        lines.append("未命中登记路径，仍需检查未登记的行为。")
    return [*lines, ""]


def scan(rows: dict, head: str, upstream: str, since: str | None) -> dict:
    common = git("merge-base", head, upstream)
    if since and not ancestor(since, head):
        raise ValueError("--since 必须是 --head 的祖先")
    # Compare against the last integrated upstream, not incoming changes.
    delta = set(git("diff", "--no-renames", "--name-only", "-z", common, head).split("\0")) - {""}
    files = set(git("ls-tree", "-rz", "--name-only", head).split("\0"))
    moves = moved_paths(since, head) if since else {}
    known = {sha for row in rows.values() for sha in row["source_commits"]}
    result = {
        "head": head,
        "upstream": upstream,
        "integrated": common,
        "since": since,
        "incoming": int(git("rev-list", "--count", f"{head}..{upstream}")),
        "delta_paths": len(delta),
        "patches": [],
        "unlinked": [],
        "trailers": [],
    }
    args = [
        "log",
        "--no-merges",
        "--format=%H%x00%s%x00%(trailers:key=Patch-ID,valueonly,separator=%x2C)%x00",
        head,
        "--not",
        upstream,
    ]
    if since:
        args.append(since)
    fields = iter(git(*args).split("\0"))
    for sha in fields:
        if not sha.strip():
            continue
        subject, trailer = next(fields), next(fields)
        ids = [value.strip() for value in trailer.split(",") if value.strip()]
        if ids:
            result["trailers"].append(
                {"sha": sha.strip(), "ids": ids, "unknown": sorted(set(ids) - rows.keys())}
            )
        if sha.strip() not in known:
            result["unlinked"].append({"sha": sha.strip(), "subject": subject, "ids": ids})
    for key, row in rows.items():
        notes = []
        if row["status"] != "sunset":
            for path in row["paths"]:
                if path not in files:
                    target = moves.get(path)
                    notes.append(f"疑似迁移 {path} → {target}" if target else f"路径缺失 {path}")
                if moves.get(path, path) in files and moves.get(path, path) not in delta:
                    notes.append(
                        f"与已同步上游相同 {moves.get(path, path)}，核对行为是否丢失或已替代"
                    )
            if row["status"] == "prepared":
                if row["base"] != upstream:
                    notes.append("主题基线已变化，重验上游差异")
                previous = row["base"]
                for sha in row["topic_commits"]:
                    try:
                        resolve(sha)
                    except ValueError:
                        notes.append(f"缺少主题对象 {sha[:10]}，取回后再验证")
                        break
                    if not ancestor(previous, sha) or previous == sha:
                        raise ValueError(f"{key}: 主题提交顺序与基线不符")
                    previous = sha
            if row["status"] in ("accepted", "superseded"):
                sha = row["upstream_commit"]
                if not ancestor(sha, upstream):
                    notes.append("在上游目标中未确认登记的提交")
                elif ancestor(sha, head):
                    notes.append("上游实现已同步，复验并清理后再 sunset")
                else:
                    notes.append("等待 merge-forward 带回上游实现")
        result["patches"].append(
            {
                "id": key,
                "status": row["status"],
                "title": row["title"],
                "layer": row["layer"],
                "notes": notes,
            }
        )
    return result


def cnb(module: str, command: str, repo: str, *args: str):
    cli = shutil.which("cnb")
    if not cli:
        raise ValueError("--cnb 需要已登录的 CNB CLI")
    proc = subprocess.run(
        [cli, module, command, "--repo", repo, "-v", *args],
        cwd=ROOT,
        capture_output=True,
        timeout=60,
    )
    if proc.returncode:
        raise ValueError(f"CNB {command} 查询失败，请检查登录和只读权限")
    payload = json.loads(proc.stdout)
    if payload.get("status") != 200:
        raise ValueError(f"CNB {command} 返回 {payload.get('status')}")
    return payload["data"]


def pages(module: str, command: str, repo: str, *args: str):
    page = 1
    while True:
        batch = cnb(module, command, repo, *args, "--page", str(page), "--page-size", "100")
        if not isinstance(batch, list):
            raise ValueError(f"CNB {command} 列表格式错误")
        yield from batch
        if len(batch) < 100:
            break
        page += 1


def review_cnb(rows: dict) -> dict:
    repo = cnb_api.repo_slug()
    if not re.fullmatch(r"[\w.-]+(?:/[\w.-]+)+", repo):
        raise ValueError("CNB 仓库路径无效")
    refs = {}
    for line in git(
        "ls-remote", f"https://cnb.cool/{repo}", "refs/pull/*/merge", "refs/pull/*/head"
    ).splitlines():
        sha, ref = line.split()
        refs[ref] = sha
    result = {"repo": repo, "pulls": [], "issues": []}
    for module in ("issues", "pulls"):
        for item in pages(module, "list-" + module, repo, "--state", "open"):
            number = str(int(item["number"]))
            kind = module[:-1]
            detail = cnb(module, "get-" + kind, repo, "--number", number)
            url = f"https://cnb.cool/{repo}/-/{module}/{number}"
            text = detail["title"] + "\n" + (detail.get("body") or "")
            if item.get("comment_count"):
                comments = pages(module, f"list-{kind}-comments", repo, "--number", number)
                text += "\n" + "\n".join(c.get("body") or "" for c in comments)
            link = "cnb_issue" if module == "issues" else "downstream_pr"
            entry = {
                "number": number,
                "title": detail["title"],
                "url": url,
                "registered": [k for k, r in rows.items() if r.get(link) == url],
                "mentions": sorted(set(re.findall(r"\b(?:FW|YD)-[0-9]{3,}\b", text))),
                "refs": sorted(set(re.findall(r"(?<![\w#])#([0-9]+)\b", text)) - {number}),
            }
            if module == "pulls":
                checks = cnb(module, "list-pull-commit-statuses", repo, "--number", number)
                prefix = f"refs/pull/{number}/"
                merge = refs.get(prefix + "merge")
                head = detail["head"]["sha"]
                base = detail["base"]["sha"]
                if not SHA.fullmatch(head) or not SHA.fullmatch(base):
                    raise ValueError(f"PR #{number}: 无效 SHA")
                try:
                    changed = set(
                        git("diff", "--no-renames", "--name-only", "-z", f"{base}...{head}").split(
                            "\0"
                        )
                    )
                except ValueError:
                    entry["touches"] = None  # A remote head need not be available locally.
                else:
                    entry["touches"] = [
                        k for k, row in rows.items() if changed.intersection(row["paths"])
                    ]
                entry.update(
                    head=head,
                    base=base,
                    merge=merge,
                    ci=checks.get("state"),
                    tested=checks.get("sha"),
                    current=bool(
                        merge and refs.get(prefix + "head") == head and merge == checks.get("sha")
                    ),
                    mergeable=detail.get("mergeable_state"),
                )
            result[module].append(entry)
    return result


def display(report: dict, limit: int) -> None:
    print(
        f"目标 {report['head'][:10]} · 上游 {report['upstream'][:10]} · 共同基线 {report['integrated'][:10]}"
    )
    print(f"上游待同步 {report['incoming']} 提交；相对共同基线 {report['delta_paths']} 个差异路径")
    for patch in report["patches"]:
        print(f"{patch['id']} [{patch['layer']} / {patch['status']}] {patch['title']}")
        for note in patch["notes"]:
            print("  -", note)
    for item in report["trailers"]:
        if item["unknown"]:
            print(f"{item['sha'][:10]} 未知 Patch-ID: {item['unknown']}")
    commits = report["unlinked"]
    print(f"未登记来源 SHA 的非合并提交 {len(commits)} 个（含仅有 trailer 的提交，按需审查）：")
    for item in commits[:limit]:
        print(" ", item["sha"][:10], item["subject"], ",".join(item["ids"]))
    if "cnb" in report:
        for group in ("issues", "pulls"):
            for entry in report["cnb"][group]:
                print(entry["url"], entry["title"])
                print(
                    "  登记:",
                    entry["registered"],
                    "提及:",
                    entry["mentions"],
                    "#引用:",
                    entry["refs"],
                )
                if group == "pulls":
                    print(
                        "  路径交集（仅提示）:",
                        entry["touches"]
                        if entry["touches"] is not None
                        else "请取回 PR 基线与头提交",
                    )
                    print(
                        "  CI:",
                        entry["ci"],
                        "当前预合并" if entry["current"] else "未确认覆盖当前预合并",
                        "head:",
                        entry["head"][:10],
                        "base:",
                        entry["base"][:10],
                    )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="离线验证登记表和来源，不依赖上游引用")
    parser.add_argument("--head", default="HEAD", help="目标提交或试合分支")
    parser.add_argument("--upstream", default="upstream/next", help="本地上游引用")
    parser.add_argument("--since", help="只列此提交之后的待审来源，并比较迁移路径")
    parser.add_argument("--cnb", action="store_true", help="用 CNB CLI 核对开放 PR 与 Issue")
    parser.add_argument("--json", action="store_true", help="输出完整 JSON")
    parser.add_argument("--limit", type=int, default=10, help="文本最多列出的待审提交数")
    args = parser.parse_args()
    try:
        if git("rev-parse", "--is-shallow-repository") == "true":
            raise ValueError("需要完整的 Git 历史")
        rows = load_register()
        head = resolve(args.head)
        check_sources(rows, head)
        if args.check:
            result = {"head": head, "validated": len(rows)}
            print(json.dumps(result) if args.json else f"{len(rows)} 项补丁的登记和来源有效")
            return 0
        report = scan(
            rows, head, resolve(args.upstream), resolve(args.since) if args.since else None
        )
        if args.cnb:
            report["cnb"] = review_cnb(rows)
    except (ValueError, OSError, subprocess.SubprocessError, KeyError, TypeError) as exc:
        print(f"补丁检查失败：{exc}", file=sys.stderr)
        return 1
    if args.json:
        print(json.dumps(report, ensure_ascii=False, indent=2))
    else:
        display(report, max(0, args.limit))
    return 0


if __name__ == "__main__":
    sys.stdout.reconfigure(encoding="utf-8")
    sys.stderr.reconfigure(encoding="utf-8")
    sys.exit(main())
