"""Offline invariants for the upstream merge preview and conflict replay."""

import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

if __package__:
    from . import sync_upstream as sync
else:
    import sync_upstream as sync


class SyncTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.enterContext(patch.object(sync, "ROOT", self.root))
        sync.git("init", "-q", "-b", "main")
        sync.git("config", "user.name", "Tests")
        sync.git("config", "user.email", "ci@example.org")
        sync.git("config", "commit.gpgSign", "false")
        self.file = self.root / "some file"
        self.commit("base")

    def commit(self, content):
        self.file.write_text(content + "\n", encoding="utf-8")
        sync.git("add", "--", self.file.name)
        sync.git("commit", "-qm", content)

    def test_deleted_on_one_side(self):
        sync.git("checkout", "-qb", "next")
        sync.git("rm", self.file.name)
        sync.git("commit", "-qm", "delete")
        sync.git("checkout", "-q", "main")
        self.commit("local")
        conflict, paths, _ = sync.merge_tree_conflicts("main", "next")
        self.assertTrue(conflict)
        self.assertEqual(paths, [self.file.name])

    def test_bad_input_is_not_a_conflict(self):
        with self.assertRaises(RuntimeError):
            sync.merge_tree_conflicts("main", "absent")

    def test_rename_measured_from_common_ancestor(self):
        sync.git("checkout", "-qb", "next")
        sync.git("mv", self.file.name, "new location")
        sync.git("commit", "-qm", "move")
        sync.git("checkout", "-q", "main")
        self.commit("completely different")
        self.assertEqual(sync.upstream_renames("main", "next"), [(self.file.name, "new location")])

    def test_replay_requires_all_three_blobs(self):
        sync.git("checkout", "-qb", "next")
        self.commit("incoming")
        sync.git("checkout", "-q", "main")
        self.commit("local")
        result = sync.run(["git", "merge", "--no-commit", "next"], check=False)
        self.assertEqual(result.returncode, 1)
        index = sync.stages(self.file.name)
        record = dict(
            path=self.file.name, base=index[1], ours=index[2], theirs=index[3], resolution="answer"
        )
        self.enterContext(patch.object(sync, "RESOLUTIONS", self.root))
        (self.root / "answer").write_text("reviewed\n", encoding="utf-8")
        applied = []
        for key in ("base", "ours", "theirs"):
            with patch.object(sync, "load_ledger", return_value=[{**record, key: "0" * 40}]):
                with patch.object(sync.sys, "stderr"):
                    sync.apply_ledger(applied)
            self.assertEqual(applied, [])
            self.assertEqual(sync.stages(self.file.name), index)
        with patch.object(sync, "load_ledger", return_value=[record]):
            sync.apply_ledger(applied)
        self.assertEqual(applied, ["some file:ledger"])
        self.assertEqual(sync.stages(self.file.name), {})
        self.assertEqual(self.file.read_text(encoding="utf-8"), "reviewed\n")
