"""Exercise release tag mirroring entirely in disposable local repositories."""

import os
import tempfile
import unittest
from contextlib import chdir
from pathlib import Path
from unittest.mock import patch

if __package__:
    from . import mirror_tag
else:
    import mirror_tag


class MirrorTagTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        root = Path(tmp.name)
        self.enterContext(chdir(root))
        self.enterContext(patch.object(mirror_tag, "GITHUB", str(root / "mirror.git")))
        self.enterContext(patch.dict(os.environ, {"GIT_CONFIG_GLOBAL": os.devnull}))
        git = mirror_tag.git
        git("init", "--bare", "-q", "mirror.git")
        git("init", "-q", "source")
        os.chdir(root / "source")
        git("config", "user.name", "Test")
        git("config", "user.email", "ci@example.org")
        git("remote", "add", "origin", str(root / "source"))
        git("commit", "--allow-empty", "-qm", "release")
        self.sha = git("rev-parse", "HEAD")
        git("tag", "-a", "v1", "-m", "CNB annotation")
        git("tag", "v2")

    def test_new_tag_keeps_annotation_and_does_not_push_other_tags(self):
        git = mirror_tag.git
        mirror_tag.mirror("v1", self.sha)
        self.assertEqual(git("--git-dir=../mirror.git", "tag"), "v1")
        self.assertEqual(git("--git-dir=../mirror.git", "rev-parse", "v1"), git("rev-parse", "v1"))

    def test_same_commit_different_annotation_then_different_commit(self):
        git = mirror_tag.git
        git("tag", "-a", "other", "-m", "existing GitHub annotation")
        git("push", "../mirror.git", "refs/tags/other:refs/tags/v1")
        mirror_tag.mirror("v1", self.sha)
        git("commit", "--allow-empty", "-qm", "different")
        git("tag", "-f", "v1")
        with self.assertRaisesRegex(ValueError, "different GitHub"):
            mirror_tag.mirror("v1", git("rev-parse", "HEAD"))
        self.assertEqual(
            git("--git-dir=../mirror.git", "rev-parse", "v1"), git("rev-parse", "other")
        )

    def test_event_sha_mismatch_does_not_push(self):
        with self.assertRaisesRegex(ValueError, "event"):
            mirror_tag.mirror("v2", "0" * 40)
        self.assertEqual(mirror_tag.git("--git-dir=../mirror.git", "tag"), "")
