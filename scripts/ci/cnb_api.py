#!/usr/bin/env python3
"""Minimal CNB OpenAPI helpers for release and sync automation."""

from __future__ import annotations

import json
import os
import subprocess
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def repo_slug() -> str:
    slug = os.environ.get("CNB_REPO_SLUG", "").strip()
    if slug:
        return slug
    url = subprocess.run(
        ["git", "remote", "get-url", "origin"],
        cwd=ROOT,
        text=True,
        capture_output=True,
        check=True,
    ).stdout.strip()
    marker = "cnb.cool/"
    if marker in url:
        return url.split(marker, 1)[1].removesuffix(".git")
    raise RuntimeError(f"cannot derive CNB repo slug from origin: {url}")


def api(method: str, path: str, body: dict | None = None) -> tuple[int, object]:
    base = os.environ.get("CNB_API_ENDPOINT", "https://api.cnb.cool").rstrip("/")
    token = os.environ.get("CNB_TOKEN", "").strip()
    if not token:
        raise RuntimeError("CNB_TOKEN is not set")
    data = json.dumps(body).encode("utf-8") if body is not None else None
    request = urllib.request.Request(
        base + path,
        data=data,
        method=method,
        headers={
            "Authorization": "Bearer " + token,
            "Accept": "application/vnd.cnb.api+json",
            "Content-Type": "application/json",
        },
    )
    try:
        with urllib.request.urlopen(request, timeout=60) as response:
            raw = response.read()
            return response.status, json.loads(raw) if raw.strip() else None
    except urllib.error.HTTPError as error:
        raw = error.read().decode("utf-8", "replace")
        return error.code, raw


def list_pulls(base: str) -> list[dict]:
    status, payload = api(
        "GET",
        f"/{repo_slug()}/-/pulls?state=open&base_ref={urllib.parse.quote(base)}&page_size=100",
    )
    if status >= 300:
        raise RuntimeError(f"list pull requests failed: {status}")
    if isinstance(payload, list):
        return [item for item in payload if isinstance(item, dict)]
    if isinstance(payload, dict):
        for key in ("items", "data", "list"):
            value = payload.get(key)
            if isinstance(value, list):
                return [item for item in value if isinstance(item, dict)]
    raise RuntimeError("unexpected pull request list format")


def upsert_pr(head: str, base: str, title: str, body: str) -> str:
    repo = repo_slug()
    for pull in list_pulls(base):
        source = pull.get("head") or {}
        source_repo = (source.get("repo") or {}).get("path", repo)
        if source_repo == repo and source.get("ref", "").removeprefix("refs/heads/") == head:
            number = pull.get("number")
            status, _ = api(
                "PATCH",
                f"/{repo}/-/pulls/{number}",
                {"title": title, "body": body},
            )
            if status >= 300:
                raise RuntimeError(f"update pull request #{number} failed: {status}")
            return str(number)
    status, payload = api(
        "POST",
        f"/{repo}/-/pulls",
        {"head": head, "base": base, "title": title, "body": body},
    )
    if status >= 300:
        raise RuntimeError(f"create pull request failed: {status} {payload}")
    return str(payload.get("number", "?")) if isinstance(payload, dict) else "?"


def create_tag(tag: str, target: str) -> None:
    status, _ = api(
        "GET",
        f"/{repo_slug()}/-/git/tags/{urllib.parse.quote(tag, safe='')}",
    )
    if status < 300:
        print(f"tag already exists: {tag}")
        return
    status, payload = api(
        "POST",
        f"/{repo_slug()}/-/git/tags",
        {"name": tag, "target": target, "message": f"Yonder · 彼方 {tag}"},
    )
    if status >= 300:
        raise RuntimeError(f"create tag failed: {status} {payload}")
    print(f"created tag {tag} at {target}")
