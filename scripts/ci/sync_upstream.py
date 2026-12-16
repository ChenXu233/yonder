#!/usr/bin/env python3
"""Sync upstream/next into an automation branch and open a pull request.

Default mode is a dry run.  --merge performs a real merge on the integration
branch, persists rerere state, applies the reviewed resolution ledger and
lockfile policy, then pushes and opens/updates a CNB pull request.

The merge is never squashed: the resulting commit has two parents, so future
syncs keep the upstream ancestry and do not re-resolve old conflicts.

The ledger in .cnb/upstream/resolutions.json matches a conflict by its exact
(path, base, ours, theirs) blobs, so an entry only fires while those three
sides stay bit-identical; once the conflict moves, the merge fails and needs
hands again.  src/main.rs is resolved to the local thin entry point, so new
upstream CLI surface has to be carried over to src/main_windows.rs by hand
before the ledger entry is refreshed.
"""

from __future__ import annotations

import argparse
import io
import json
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
from datetime import date
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts" / "ci"))
import cnb_api  # noqa: E402
import patches  # noqa: E402

RERERE_BRANCH = "automation/rerere"
RERERE_ARCHIVE = "rerere-cache.tar.gz"
LEDGER = ROOT / ".cnb" / "upstream" / "resolutions.json"
RESOLUTIONS = ROOT / ".cnb" / "upstream" / "resolutions"
LOCKFILES = {"Cargo.lock", "server/Cargo.lock", "server/web/package-lock.json"}


def run(
    args: list[str],
    *,
    check: bool = True,
    input_data: str | bytes | None = None,
    env: dict[str, str] | None = None,
    text: bool = True,
) -> subprocess.CompletedProcess:
    kwargs = {
        "cwd": ROOT,
        "input": input_data,
        "capture_output": True,
        "env": env,
    }
    if text:
        kwargs.update(text=True, encoding="utf-8", errors="replace")
    proc = subprocess.run(args, **kwargs)
    if check and proc.returncode != 0:
        output = proc.stderr if text else proc.stderr.decode("utf-8", "replace")
        raise RuntimeError(" ".join(args) + " failed:\n" + output)
    return proc


def git(*args: str, check: bool = True, env: dict[str, str] | None = None) -> str:
    return run(["git", *args], check=check, env=env).stdout.strip()


def try_git(*args: str) -> str | None:
    proc = run(["git", *args], check=False)
    return proc.stdout.strip() if proc.returncode == 0 else None


def try_rev(ref: str) -> str | None:
    return try_git("rev-parse", "--verify", ref)


def identity_env() -> dict[str, str]:
    env = os.environ.copy()
    env.setdefault("GIT_AUTHOR_NAME", "CNB Sync")
    env.setdefault("GIT_AUTHOR_EMAIL", "cnb-sync@users.noreply.github.com")
    env.setdefault("GIT_COMMITTER_NAME", env["GIT_AUTHOR_NAME"])
    env.setdefault("GIT_COMMITTER_EMAIL", env["GIT_AUTHOR_EMAIL"])
    return env


def auth_env() -> dict[str, str]:
    env = os.environ.copy()
    env["GIT_ASKPASS"] = str(ROOT / "scripts" / "ci" / "git_askpass.sh")
    env.setdefault("GIT_USERNAME", "cnb")
    if not env.get("GIT_PASSWORD"):
        env["GIT_PASSWORD"] = env.get("CNB_TOKEN", "")
    return env


def ensure_upstream(url: str) -> None:
    existing = run(["git", "remote", "get-url", "upstream"], check=False)
    if existing.returncode == 0:
        git("remote", "set-url", "upstream", url)
    else:
        git("remote", "add", "upstream", url)


def fetch_upstream(url: str, ref: str) -> str:
    ensure_upstream(url)
    git("fetch", "--no-tags", "upstream", ref)
    return git("rev-parse", "FETCH_HEAD")


def merge_tree_conflicts(base: str, upstream: str) -> tuple[bool, list[str], str]:
    proc = run(
        ["git", "merge-tree", "--write-tree", "--name-only", base, upstream],
        check=False,
    )
    if proc.returncode == 0:
        return False, [], proc.stdout
    if proc.returncode != 1 or not proc.stdout.strip():
        raise RuntimeError(f"git merge-tree failed: {proc.stderr.strip()}")
    return True, conflicted_paths(proc.stdout), proc.stdout


def conflicted_paths(output: str) -> list[str]:
    """The conflicted paths listed right after `merge-tree`'s tree OID.

    `--name-only` prints the tree OID, then one path per line, then a blank
    line, then the human-readable CONFLICT lines.  Parsing the CONFLICT text
    loses modify/delete entries, whose sentence ends in "left in tree." rather
    than a path, so read the name list instead.
    """
    lines = output.splitlines()
    paths: list[str] = []
    for line in lines[1:]:
        if not line.strip():
            break
        paths.append(line.strip())
    if paths:
        return paths
    for line in lines:
        match = re.match(r"CONFLICT \([^)]*\): .* in (.+)$", line)
        if match:
            paths.append(match.group(1).strip())
    return paths


def restore_rerere() -> None:
    if try_git("fetch", "origin", RERERE_BRANCH) is None:
        return
    ref = f"refs/remotes/origin/{RERERE_BRANCH}"
    proc = run(["git", "show", f"{ref}:{RERERE_ARCHIVE}"], check=False, text=False)
    if proc.returncode != 0 or not proc.stdout:
        return
    with tarfile.open(fileobj=io.BytesIO(proc.stdout), mode="r:gz") as archive:
        for member in archive.getmembers():
            if not member.name.startswith("rr-cache/"):
                continue
            archive.extract(member, ROOT / ".git")
    print("restored rerere cache", flush=True)


def save_rerere() -> None:
    cache = ROOT / ".git" / "rr-cache"
    if not cache.exists():
        return
    buffer = io.BytesIO()
    with tarfile.open(fileobj=buffer, mode="w:gz") as archive:
        archive.add(cache, arcname="rr-cache")
    blob = run(
        ["git", "hash-object", "-w", "--stdin"],
        input_data=buffer.getvalue(),
        text=False,
    ).stdout.decode().strip()
    tree = run(
        ["git", "mktree"],
        input_data=f"100644 blob {blob}\t{RERERE_ARCHIVE}\n",
    ).stdout.strip()
    parent = try_rev(f"refs/remotes/origin/{RERERE_BRANCH}")
    command = ["git", "commit-tree", tree, "-m", f"rerere cache {date.today().isoformat()}"]
    if parent:
        command += ["-p", parent]
    commit = run(command, env=identity_env()).stdout.strip()
    git("update-ref", f"refs/heads/{RERERE_BRANCH}", commit)
    try:
        git("push", "origin", f"refs/heads/{RERERE_BRANCH}", env=auth_env())
        print("saved rerere cache", flush=True)
    except RuntimeError as error:
        print(f"warning: could not push rerere cache: {error}", file=sys.stderr, flush=True)


def load_ledger() -> list[dict]:
    if not LEDGER.is_file():
        return []
    try:
        data = json.loads(LEDGER.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as error:
        print(f"warning: ignoring invalid ledger: {error}", file=sys.stderr, flush=True)
        return []
    entries = data.get("entries", []) if isinstance(data, dict) else []
    return [entry for entry in entries if isinstance(entry, dict)]


def stages(path: str) -> dict[int, str]:
    result: dict[int, str] = {}
    for line in git("ls-files", "-u", "--", path).splitlines():
        left, _, _name = line.partition("\t")
        fields = left.split()
        if len(fields) >= 3:
            result[int(fields[2])] = fields[1]
    return result


def apply_ledger(resolved: list[str]) -> None:
    entries = load_ledger()
    if not entries:
        return
    for path in git("diff", "--name-only", "--diff-filter=U").splitlines():
        index = stages(path)
        if 2 not in index or 3 not in index:
            continue
        base_blob = index.get(1, "")
        recorded = [entry for entry in entries if entry.get("path") == path]
        for entry in recorded:
            if (
                (entry.get("base") or "") == base_blob
                and entry.get("ours") == index[2]
                and entry.get("theirs") == index[3]
            ):
                name = str(entry.get("resolution", ""))
                if not name or "/" in name or "\\" in name or name.startswith("."):
                    continue
                source = RESOLUTIONS / name
                if not source.is_file():
                    continue
                (ROOT / path).write_bytes(source.read_bytes())
                git("add", "--", path)
                resolved.append(f"{path}:ledger")
                break
        else:
            for entry in recorded:
                print(
                    f"ledger entry for {path} did not match: the recorded "
                    f"base/ours/theirs blobs are no longer the conflicted ones "
                    f"(base {short(entry.get('base'))} -> {short(base_blob)}, "
                    f"ours {short(entry.get('ours'))} -> {short(index[2])}, "
                    f"theirs {short(entry.get('theirs'))} -> {short(index[3])}); "
                    f"re-resolve and refresh the entry",
                    file=sys.stderr,
                    flush=True,
                )


def short(blob: object) -> str:
    text = str(blob or "")
    return text[:8] if text else "none"


def apply_lockfiles(resolved: list[str]) -> None:
    for path in git("diff", "--name-only", "--diff-filter=U").splitlines():
        if path not in LOCKFILES:
            continue
        proc = run(["git", "checkout", "--theirs", "--", path], check=False)
        if proc.returncode != 0:
            continue
        regenerated = False
        if path in ("Cargo.lock", "server/Cargo.lock") and shutil.which("cargo"):
            manifest = "Cargo.toml" if path == "Cargo.lock" else "server/Cargo.toml"
            regenerated = run(
                ["cargo", "generate-lockfile", "--manifest-path", manifest],
                check=False,
            ).returncode == 0
        elif path == "server/web/package-lock.json" and shutil.which("npm"):
            regenerated = run(
                ["npm", "--prefix", "server/web", "install", "--package-lock-only", "--ignore-scripts"],
                check=False,
                env={**os.environ, "npm_config_audit": "false", "npm_config_fund": "false"},
            ).returncode == 0
        git("add", "--", path)
        resolved.append(f"{path}:lockfile-{'regenerated' if regenerated else 'theirs'}")


def upstream_renames(base: str, upstream: str) -> list[tuple[str, str]]:
    """Upstream's renames as (old path, new path) pairs.

    A conflict on a moved file cannot be answered with pick-a-side: upstream
    renamed the file and changed it, the fork changed the original path, so
    the fork's edit has to be re-applied at the new path by hand.  The report
    names the move so whoever resolves it does not read the conflict as one
    ordinary content clash among eighty.

    The comparison starts at the merge base, which is what the merge itself
    sees: measured from the fork's tip a moved file that also drifted stops
    looking like a rename.
    """
    fork_point = try_git("merge-base", base, upstream) or base
    proc = run(
        ["git", "diff", "--name-status", "-M", "-z", fork_point, upstream],
        check=False,
        text=False,
    )
    if proc.returncode != 0:
        return []
    fields = proc.stdout.decode("utf-8", "replace").split("\0")
    moves: list[tuple[str, str]] = []
    index = 0
    while index < len(fields):
        status = fields[index]
        if not status:
            index += 1
            continue
        if status[0] in "RC" and index + 2 < len(fields):
            moves.append((fields[index + 1], fields[index + 2]))
            index += 3
        else:
            index += 2
    return moves


def risk_paths(changed: list[str]) -> list[str]:
    prefixes = (
        "crates/protocol/",
        "server/src/",
        "src/",
        "vendor/",
        "server/deploy/",
    )
    return [path for path in changed if path.startswith(prefixes)]


def build_report(
    args: argparse.Namespace,
    upstream_sha: str,
    base_sha: str,
    commits: list[str],
    outcome: str,
    conflicted: list[str],
    resolved: list[str],
    changed: list[str],
) -> str:
    lines = [
        "# Upstream sync",
        "",
        f"- Upstream: {args.upstream_url} {args.upstream_ref}",
        f"- Upstream commit: {upstream_sha}",
        f"- Base: {args.base} ({base_sha})",
        f"- Mode: merge-forward",
        f"- Result: {outcome}",
        f"- New upstream commits: {len(commits)}",
        "",
    ]
    if commits:
        rows = patches.load_register()
        merged = None
        if args.merge and not args.dry_run and outcome in ("clean", "resolved"):
            merged = git("rev-parse", "HEAD")
        lines.extend(patches.sync_review(rows, base_sha, upstream_sha, conflicted, merged))
        lines.extend(["## Commits", "", *[f"- {item}" for item in commits[:100]], ""])
        if len(commits) > 100:
            lines.append(f"- ... and {len(commits) - 100} more")
            lines.append("")
    if conflicted:
        lines.extend(["## Conflicted files", "", *[f"- {path}" for path in conflicted], ""])
    moved = [
        (old_path, new_path)
        for old_path, new_path in upstream_renames(base_sha, upstream_sha)
        if new_path in conflicted or old_path in conflicted
    ]
    if moved:
        lines.extend(
            [
                "## Upstream renames behind these conflicts",
                "",
                "Upstream moved these files. The conflict is at the new path, so",
                "the fork's own change to the old path has to be re-applied there;",
                "picking one side drops it.",
                "",
                *[f"- {old} -> {new}" for old, new in moved],
                "",
            ]
        )
    if resolved:
        lines.extend(["## Automatic resolutions", "", *[f"- {item}" for item in resolved], ""])
    if changed:
        lines.extend(["## Changed files", "", *[f"- {path}" for path in changed[:200]], ""])
        if len(changed) > 200:
            lines.append(f"- ... and {len(changed) - 200} more")
            lines.append("")
    risk = risk_paths(changed)
    if risk:
        lines.extend(
            [
                "## Risk review required",
                "",
                "This sync touches protocol, server, source or vendor paths:",
                "",
                *[f"- {path}" for path in risk[:50]],
                "",
            ]
        )
    if outcome == "CONFLICT":
        lines.extend(
            [
                "## Next steps",
                "",
                "Resolve locally on the integration branch:",
                "",
                "~~~text",
                "git fetch origin main",
                "git checkout -B automation/upstream-sync origin/main",
                "git merge --no-ff " + upstream_sha,
                "~~~",
                "",
                "Resolve the files, commit the merge, then push the branch. If the same conflict will return, add an exact entry to .cnb/upstream/resolutions.json and the resolved file under .cnb/upstream/resolutions/.",
                "",
            ]
        )
    lines.extend(
        [
            "## Merge policy",
            "",
            "Merge this pull request with a **merge commit**. Do not squash: the second parent is the upstream ancestry and is required for the next sync.",
            "",
            "## Checks",
            "",
            "Check current PR results and the supported clients, including the Windows application. Portable crate tests alone are insufficient.",
            "",
        ]
    )
    return "\n".join(lines)


def create_issue(title: str, body: str) -> None:
    try:
        repo = cnb_api.repo_slug()
        status, payload = cnb_api.api(
            "GET", f"/{repo}/-/issues?state=open&page_size=100"
        )
        if status == 200 and isinstance(payload, list):
            for issue in payload:
                if str(issue.get("title", "")).startswith("chore(sync): upstream conflict"):
                    print(f"conflict issue already open: {issue.get('number')}", flush=True)
                    return
        status, payload = cnb_api.api(
            "POST", f"/{repo}/-/issues", {"title": title, "body": body}
        )
        if status >= 300:
            print(f"warning: cannot open issue: {status} {payload}", file=sys.stderr, flush=True)
        else:
            print("opened conflict issue", flush=True)
    except Exception as error:  # noqa: BLE001 - issue creation must not hide the sync failure
        print(f"warning: cannot open issue: {error}", file=sys.stderr, flush=True)


def merge(args: argparse.Namespace, upstream_sha: str, commits: list[str]) -> tuple[int, str]:
    base_sha = git("rev-parse", f"origin/{args.base}")
    git("checkout", "-B", args.branch, base_sha)
    restore_rerere()
    git("config", "rerere.enabled", "true")
    git("config", "rerere.autoupdate", "true")

    proc = run(
        ["git", "merge", "--no-ff", "--no-commit", upstream_sha],
        check=False,
    )
    resolved: list[str] = []
    conflicted: list[str] = []
    if proc.returncode != 0:
        conflicted = git("diff", "--name-only", "--diff-filter=U").splitlines()
        apply_ledger(resolved)
        apply_lockfiles(resolved)
        run(["git", "rerere"], check=False)
        if "Resolved" in (proc.stdout or "") or "Resolved" in (proc.stderr or ""):
            resolved.append("rerere")
        unresolved = git("diff", "--name-only", "--diff-filter=U").splitlines()
        if unresolved:
            git("merge", "--abort", check=False)
            save_rerere()
            changed: list[str] = []
            text = build_report(
                args, upstream_sha, base_sha, commits, "CONFLICT", conflicted, resolved, changed
            )
            return 2, text

    if not git("diff", "--cached", "--name-only").strip():
        save_rerere()
        return 0, build_report(
            args, upstream_sha, base_sha, commits, "already up to date", [], resolved, []
        )

    message = (
        f"Merge upstream {args.upstream_ref} into {args.base}\n\n"
        f"Upstream-Commit: {upstream_sha}\n"
        f"Sync-Mode: merge"
    )
    git("commit", "-m", message)
    parents = git("rev-list", "--parents", "-n", "1", "HEAD").split()
    if len(parents) != 3:
        raise RuntimeError("sync commit is not a two-parent merge commit")
    changed = git("diff", "--name-only", base_sha, "HEAD").splitlines()
    outcome = "resolved" if (conflicted or resolved) else "clean"
    text = build_report(args, upstream_sha, base_sha, commits, outcome, conflicted, resolved, changed)
    save_rerere()

    if args.push:
        git(
            "push",
            "origin",
            f"HEAD:refs/heads/{args.branch}",
            env=auth_env(),
        )

    return 0, text


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--upstream-url", default="https://github.com/djkcyl/farwing.git")
    parser.add_argument("--upstream-ref", default="next")
    parser.add_argument("--base", default="main")
    parser.add_argument("--branch", default="automation/upstream-sync")
    parser.add_argument("--report", default="upstream-sync-report.md")
    parser.add_argument("--dry-run", action="store_true")
    parser.add_argument("--merge", action="store_true")
    parser.add_argument("--push", action="store_true")
    parser.add_argument("--pr", action="store_true")
    parser.add_argument("--no-issue", action="store_true")
    args = parser.parse_args()

    if args.pr and not args.push:
        parser.error("--pr requires --push")
    if args.merge and not args.dry_run and git("status", "--porcelain", "--untracked-files=no").strip():
        print("working tree is dirty", file=sys.stderr)
        return 1

    upstream_sha = fetch_upstream(args.upstream_url, args.upstream_ref)
    base_sha = git("rev-parse", f"origin/{args.base}")
    commits = git("log", "--oneline", "--no-decorate", f"{base_sha}..{upstream_sha}").splitlines()
    conflict, paths, _raw = merge_tree_conflicts(base_sha, upstream_sha)

    if not commits:
        text = build_report(
            args, upstream_sha, base_sha, [], "already up to date", [], [], []
        )
        Path(args.report).write_text(text, encoding="utf-8")
        print(text, flush=True)
        return 0

    if args.dry_run or not args.merge:
        text = build_report(
            args, upstream_sha, base_sha, commits, "CONFLICT" if conflict else "clean", paths, [], []
        )
        Path(args.report).write_text(text, encoding="utf-8")
        print(text, flush=True)
        print(f"##[set-output sync_result={'conflict' if conflict else 'clean'}]", flush=True)
        print(f"##[set-output upstream_sha={upstream_sha}]", flush=True)
        return 0

    status, text = merge(args, upstream_sha, commits)
    Path(args.report).write_text(text, encoding="utf-8")
    print(text, flush=True)

    if status == 2:
        if not args.no_issue:
            create_issue(
                f"chore(sync): upstream conflict {date.today().isoformat()}",
                text,
            )
        return 2
    if status != 0:
        return status

    if args.pr:
        title = f"chore(sync): upstream {args.upstream_ref} {date.today().isoformat()}"
        number = cnb_api.upsert_pr(args.branch, args.base, title, text)
        print(f"pull request #{number}", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
