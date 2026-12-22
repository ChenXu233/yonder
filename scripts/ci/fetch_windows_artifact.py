#!/usr/bin/env python3
"""Run the Windows workflow for the release commit and download its artifact.

Environment:
  GITHUB_TOKEN       fine-grained PAT (Actions write)
  GITHUB_REPO        default ChenXu233/yonder
  GITHUB_WORKFLOW    default windows-build.yml
  TAG                release tag, default CNB_BRANCH
  CNB_COMMIT         commit SHA for the tag, default git HEAD
  TARGET_DIR         repository root, default cwd
  WINDOWS_BUILD_TIMEOUT_MINUTES  max minutes to wait for GitHub run (default 120)
  WINDOWS_POLL_INTERVAL_SECONDS  seconds between run status polls (default 20)

With --dispatch-only the script only dispatches the GitHub workflow and records
its timestamp under target/windows-dispatch.json; a later default run reuses that
record (when commit and tag match) instead of dispatching a second build.
"""

from __future__ import annotations

import argparse
import http.client
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
import zipfile
from datetime import datetime, timedelta, timezone
from pathlib import Path

ROOT = Path(os.environ.get("TARGET_DIR", os.getcwd())).resolve()
API = "https://api.github.com"


def token() -> str:
    value = os.environ.get("GITHUB_TOKEN", "").strip()
    if not value:
        raise RuntimeError("GITHUB_TOKEN is not set")
    return value


# Backoff delays (seconds) between retries for transient TLS/socket resets.
API_RETRY_DELAYS = (3, 6, 12, 20)
DOWNLOAD_RETRY_DELAYS = (10, 20, 30)


def api(method: str, path: str, body: dict | None = None) -> tuple[int, object]:
    data = json.dumps(body).encode() if body is not None else None
    for attempt in range(len(API_RETRY_DELAYS) + 1):
        request = urllib.request.Request(
            API + path,
            data=data,
            method=method,
            headers={
                "Authorization": "Bearer " + token(),
                "Accept": "application/vnd.github+json",
                "X-GitHub-Api-Version": "2022-11-28",
                "User-Agent": "yonder-release",
                "Content-Type": "application/json",
            },
        )
        try:
            with urllib.request.urlopen(request, timeout=60) as response:
                raw = response.read()
                return response.status, json.loads(raw) if raw.strip() else None
        except urllib.error.HTTPError as error:
            # HTTP 4xx/5xx came from GitHub: permission or API errors must fail fast.
            raw = error.read().decode("utf-8", "replace")
            return error.code, raw
        except (urllib.error.URLError, http.client.HTTPException, OSError) as error:
            # Transport-level resets (SSL EOF, connection reset, read timeout) are
            # routine from CN runners to api.github.com over a long poll window.
            if attempt >= len(API_RETRY_DELAYS):
                raise RuntimeError(
                    f"GitHub API transport error after {attempt + 1} attempts "
                    f"({method} {path}): {error}"
                ) from error
            wait = API_RETRY_DELAYS[attempt]
            print(
                f"GitHub API connection error ({error}); retrying in {wait}s "
                f"({attempt + 1}/{len(API_RETRY_DELAYS)})",
                flush=True,
            )
            time.sleep(wait)
    raise RuntimeError("unreachable")


def env_positive_int(name: str, default: int) -> int:
    raw = os.environ.get(name, "").strip()
    if not raw:
        return default
    try:
        value = int(raw)
    except ValueError as exc:
        raise RuntimeError(f"{name} must be a positive integer, got {raw!r}") from exc
    if value < 1:
        raise RuntimeError(f"{name} must be >= 1, got {value}")
    return value


def repo() -> str:
    return os.environ.get("GITHUB_REPO", "ChenXu233/yonder")


def workflow() -> str:
    return os.environ.get("GITHUB_WORKFLOW", "windows-build.yml")


def tag() -> str:
    value = (
        os.environ.get("TAG")
        or os.environ.get("CNB_BRANCH")
        or os.environ.get("CNB_TAG")
        or ""
    )
    if not value:
        raise RuntimeError("TAG/CNB_BRANCH/CNB_TAG is not set")
    return value


def commit_sha() -> str:
    value = os.environ.get("CNB_COMMIT", "").strip()
    if value:
        return value
    return subprocess.run(
        ["git", "rev-parse", "HEAD"],
        cwd=ROOT,
        text=True,
        capture_output=True,
        check=True,
    ).stdout.strip()


def default_branch() -> str:
    return os.environ.get("GITHUB_DEFAULT_BRANCH", "main")


def dispatch() -> None:
    # Dispatch from the default branch so the workflow file exists, and build
    # the exact release commit through the workflow's ref input. This avoids
    # needing Contents:write just to create a GitHub tag.
    status, payload = api(
        "POST",
        f"/repos/{repo()}/actions/workflows/{workflow()}/dispatches",
        {"ref": default_branch(), "inputs": {"ref": commit_sha()}},
    )
    if status not in (204, 201):
        raise RuntimeError(f"cannot dispatch workflow: {status} {payload}")
    print(f"dispatched {workflow()} on {default_branch()} for {commit_sha()}", flush=True)


def parse_time(value: str) -> datetime:
    return datetime.fromisoformat(value.replace("Z", "+00:00"))


def find_run(dispatched_at: datetime) -> dict | None:
    status, payload = api(
        "GET",
        f"/repos/{repo()}/actions/workflows/{workflow()}/runs?event=workflow_dispatch&per_page=20",
    )
    if status != 200 or not isinstance(payload, dict):
        return None
    for run in payload.get("workflow_runs", []):
        created = run.get("created_at", "")
        if run.get("head_branch") != default_branch() or not created:
            continue
        if parse_time(created) >= dispatched_at - timedelta(seconds=60):
            return run
    return None


def wait_run(dispatched_at: datetime) -> dict:
    timeout_seconds = env_positive_int("WINDOWS_BUILD_TIMEOUT_MINUTES", 120) * 60
    poll_seconds = env_positive_int("WINDOWS_POLL_INTERVAL_SECONDS", 20)
    deadline = time.time() + timeout_seconds
    while True:
        remaining = deadline - time.time()
        if remaining <= 0:
            break
        run = find_run(dispatched_at)
        if run:
            status = run.get("status")
            if status == "completed":
                print(f"run {run.get('id')} completed: {run.get('conclusion')}", flush=True)
                if run.get("conclusion") != "success":
                    raise RuntimeError(f"GitHub run failed: {run.get('html_url')}")
                return run
            print(f"run {run.get('id')} status={status}", flush=True)
        else:
            print("waiting for GitHub run...", flush=True)
        remaining = deadline - time.time()
        if remaining > 0:
            time.sleep(min(poll_seconds, remaining))
    raise RuntimeError(f"timed out waiting for GitHub run after {timeout_seconds // 60} minutes")


class StripAuthOnRedirect(urllib.request.HTTPRedirectHandler):
    """Do not forward the GitHub token to the signed download host."""

    def redirect_request(self, req, fp, code, msg, headers, newurl):
        new = super().redirect_request(req, fp, code, msg, headers, newurl)
        if new is not None:
            new.headers.pop("Authorization", None)
        return new


def download(run: dict) -> Path:
    run_id = run["id"]
    status, payload = api("GET", f"/repos/{repo()}/actions/runs/{run_id}/artifacts")
    if status != 200 or not isinstance(payload, dict):
        raise RuntimeError(f"cannot list artifacts: {status} {payload}")
    artifact = next(
        (item for item in payload.get("artifacts", []) if item.get("name") == "yonder-windows"),
        None,
    )
    if not artifact:
        raise RuntimeError("artifact yonder-windows not found")
    url = f"{API}/repos/{repo()}/actions/artifacts/{artifact['id']}/zip"
    request = urllib.request.Request(
        url,
        headers={
            "Authorization": "Bearer " + token(),
            "Accept": "application/vnd.github+json",
            "User-Agent": "yonder-release",
        },
    )
    destination = Path(tempfile.mkdtemp(prefix="yonder-gh-")) / "artifact.zip"
    opener = urllib.request.build_opener(StripAuthOnRedirect())
    for attempt in range(len(DOWNLOAD_RETRY_DELAYS) + 1):
        try:
            with opener.open(request, timeout=600) as response, destination.open("wb") as output:
                shutil.copyfileobj(response, output)
            print(f"downloaded artifact {artifact['id']} -> {destination}", flush=True)
            return destination
        except (urllib.error.URLError, http.client.HTTPException, OSError) as error:
            if attempt >= len(DOWNLOAD_RETRY_DELAYS):
                raise RuntimeError(
                    f"artifact download failed after {attempt + 1} attempts: {error}"
                ) from error
            wait = DOWNLOAD_RETRY_DELAYS[attempt]
            print(f"artifact download interrupted ({error}); retrying in {wait}s", flush=True)
            time.sleep(wait)
    raise RuntimeError("unreachable")


def download_direct(url: str) -> Path:
    """Download a public artifact when a scoped token cannot dispatch Actions.

    A separately authenticated runner can build the same tagged commit and
    publish the zip as a public release asset. The release job still checks the
    archive layout and copies only the expected tag's executables below.
    """
    destination = Path(tempfile.mkdtemp(prefix="yonder-gh-")) / "artifact.zip"
    request = urllib.request.Request(url, headers={"User-Agent": "yonder-release"})
    with urllib.request.urlopen(request, timeout=600) as response, destination.open("wb") as output:
        shutil.copyfileobj(response, output)
    print(f"downloaded public artifact -> {destination}", flush=True)
    return destination


def install(archive: Path) -> None:
    extract = archive.parent / "extract"
    with zipfile.ZipFile(archive) as package:
        package.extractall(extract)
    client = next(extract.glob(f"**/Yonder-{tag()}-windows-x86_64.exe"), None)
    server = next(extract.glob("**/yonder-server.exe"), None)
    if not client or not server:
        raise RuntimeError("Windows artifact does not contain the expected executables")
    (ROOT / "target" / "dist").mkdir(parents=True, exist_ok=True)
    (ROOT / "server" / "target-sig" / "release").mkdir(parents=True, exist_ok=True)
    target_client = ROOT / "target" / "dist" / client.name
    target_server = ROOT / "server" / "target-sig" / "release" / "yonder-server.exe"
    shutil.copyfile(client, target_client)
    shutil.copyfile(server, target_server)
    print(f"installed {target_client}", flush=True)
    print(f"installed {target_server}", flush=True)


def state_path() -> Path:
    return ROOT / "target" / "windows-dispatch.json"


def load_saved_dispatch() -> datetime | None:
    try:
        data = json.loads(state_path().read_text(encoding="utf-8"))
        if data.get("commit") != commit_sha() or data.get("tag") != tag():
            return None
        saved = datetime.fromisoformat(str(data.get("dispatched_at", "")))
        if saved.tzinfo is None:
            saved = saved.replace(tzinfo=timezone.utc)
        return saved
    except (OSError, ValueError, TypeError):
        return None


def dispatch_only() -> int:
    dispatched_at = datetime.now(timezone.utc)
    dispatch()
    state_path().parent.mkdir(parents=True, exist_ok=True)
    state_path().write_text(
        json.dumps(
            {
                "dispatched_at": dispatched_at.isoformat(),
                "commit": commit_sha(),
                "tag": tag(),
            }
        ),
        encoding="utf-8",
    )
    print(f"recorded windows dispatch state -> {state_path()}", flush=True)
    return 0


def fetch() -> int:
    direct = os.environ.get("WINDOWS_ARTIFACT_URL", "").strip()
    if direct:
        archive = download_direct(direct)
    else:
        dispatched_at = load_saved_dispatch()
        if dispatched_at is None:
            dispatched_at = datetime.now(timezone.utc)
            dispatch()
        else:
            print(
                f"reusing windows build dispatched earlier for {commit_sha()} "
                f"at {dispatched_at.isoformat()}",
                flush=True,
            )
        run = wait_run(dispatched_at)
        archive = download(run)
    install(archive)
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--dispatch-only",
        action="store_true",
        help="dispatch GitHub workflow and record state without waiting",
    )
    args = parser.parse_args(argv)
    if args.dispatch_only:
        return dispatch_only()
    return fetch()


if __name__ == "__main__":
    sys.exit(main())
