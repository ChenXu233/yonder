#!/usr/bin/env python3
"""Mirror only the release tag that triggered CNB, never rewrite a published tag."""

import os
import subprocess
from pathlib import Path

GITHUB = "https://github.com/ChenXu233/yonder.git"


def git(*args: str) -> str:
    env = os.environ.copy()
    if GITHUB in args and GITHUB.startswith("https://"):
        env.update(
            GIT_ASKPASS=str(Path(__file__).resolve().with_name("git_askpass.sh")),
            GIT_USERNAME=env["GITHUB_USERNAME"],
            GIT_PASSWORD=env["GITHUB_TOKEN"],
        )
    return subprocess.check_output(["git", *args], text=True, env=env).strip()


def mirror(tag: str, expected: str) -> None:
    if not tag.startswith("v") or not expected:
        raise ValueError("expected a CNB release tag and commit SHA")
    ref = "refs/tags/" + tag
    git("check-ref-format", ref)
    # FETCH_HEAD avoids collisions with a runner’s local tags.
    git("fetch", "--no-tags", "origin", ref)
    obj = git("rev-parse", "FETCH_HEAD")
    commit = git("rev-parse", "FETCH_HEAD^{commit}")
    if expected not in (obj, commit):
        raise ValueError(f"{tag}: CNB event and current tag disagree")
    remote = git("ls-remote", "--tags", GITHUB, ref, ref + "^{}")
    refs = dict(line.split()[::-1] for line in remote.splitlines())
    if ref in refs:
        if refs.get(ref + "^{}", refs[ref]) != commit:
            raise ValueError(f"{tag}: different GitHub release commit; refusing to replace it")
        print(f"{tag} already resolves to {commit}")
        return
    git("push", GITHUB, f"{obj}:{ref}")


if __name__ == "__main__":
    mirror(os.environ["CNB_BRANCH"], os.environ["CNB_COMMIT"])
