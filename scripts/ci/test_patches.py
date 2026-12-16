"""Offline regressions for patch review: Git history, not a worktree snapshot."""

import subprocess
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

if __package__:
    from . import patches
else:
    import patches


def row(**fields):
    return dict(
        {
            "id": "FW-001",
            "title": "shared message limit",
            "layer": "upstream",
            "status": "candidate",
            "source_commits": ["a" * 40],
            "paths": ["old name"],
            "include": "share limit",
            "exclude": "branding",
            "verify": "test negotiation",
        },
        **fields,
    )


def register(*rows):
    return patches.validate({"version": 1, "patch": list(rows)})


class RegistryTests(unittest.TestCase):
    def test_invalid_history_and_evidence(self):
        for records in (
            [row(), row()],
            [row(depends_on=["FW-002"])],
            [row(split_from="FW-001")],
            [row(status="submitted")],
            [row(status="accepted", upstream_commit="deadbeef")],
            [row(status="sunset")],
            [row(status="prepared")],
            [row(status="downstream-only")],
            [row(status="not-applicable")],
            [row(depends_on=["FW-002"]), row(id="FW-002", depends_on=["FW-001"])],
        ):
            with self.subTest(records=records), self.assertRaises(ValueError):
                register(*records)

    def test_two_behaviors_can_share_a_source(self):
        rows = register(row(), row(id="YD-001", layer="distro", status="not-applicable"))
        self.assertEqual(len(rows), 2)


class HistoryTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.enterContext(patch.object(patches, "ROOT", self.root))
        self.git("init", "-q", "-b", "trunk")
        self.git("config", "user.name", "Test")
        self.git("config", "user.email", "test@example.org")
        self.git("config", "commit.gpgSign", "false")
        self.git("config", "core.autocrlf", "false")
        self.text = "alpha\nbeta\ngamma\ndelta\nlimit=42\n"
        self.write("old name", self.text)
        self.base = self.commit("upstream")
        self.write("old name", self.text.replace("42", "shared"))
        self.source = self.commit("share")
        self.rows = register(row(source_commits=[self.source]))

    def git(self, *args):
        return subprocess.check_output(["git", *args], cwd=self.root).decode().strip()

    def write(self, path, text):
        (self.root / path).write_text(text, encoding="utf-8")

    def commit(self, message):
        self.git("add", "-A")
        self.git("commit", "-qm", message)
        return self.git("rev-parse", "HEAD")

    def test_path_moved_and_change_lost_at_merge(self):
        self.git("checkout", "-qb", "next", self.base)
        self.git("mv", "old name", "new name")
        upstream = self.commit("move")
        self.git("checkout", "-q", "trunk")
        self.git("merge", "--no-commit", "--no-ff", upstream)
        self.write("new name", self.text)
        merged = self.commit("merge, taking their file")
        preview = "\n".join(patches.sync_review(self.rows, self.source, upstream, [], None))
        self.assertIn("FW-001", preview)
        self.assertNotIn("与已同步上游相同", preview)
        final = "\n".join(patches.sync_review(self.rows, self.source, upstream, [], merged))
        self.assertIn("与已同步上游相同 new name", final)
        report = patches.scan(self.rows, merged, upstream, self.source)
        self.assertEqual(report["unlinked"], [])
        notes = report["patches"][0]["notes"]
        self.assertTrue(any("old name → new name" in n for n in notes))
        self.assertTrue(any("与已同步上游相同" in n for n in notes))
        self.write("new name", self.text.replace("42", "shared"))
        fixed = self.commit("fix\n\nPatch-ID: FW-001\nPatch-ID: FW-999")
        report = patches.scan(self.rows, fixed, upstream, self.source)
        self.assertEqual(report["trailers"][0]["unknown"], ["FW-999"])
        self.assertEqual(report["unlinked"][0]["ids"], ["FW-001", "FW-999"])
        self.assertFalse(any("与已同步上游相同" in n for n in report["patches"][0]["notes"]))

    def test_source_validation(self):
        patches.check_sources(self.rows, self.source)
        with self.assertRaisesRegex(ValueError, "未进入"):
            patches.check_sources(self.rows, self.base)
        with self.assertRaisesRegex(ValueError, "来源没改过"):
            patches.check_sources(
                register(row(source_commits=[self.source], paths=["missing"])), self.source
            )

    def test_wait_for_integration_even_when_accepted(self):
        self.git("checkout", "-qb", "next", self.base)
        self.write("other", "independent change")
        upstream = self.commit("accepted")
        rows = register(
            row(status="accepted", upstream_commit=upstream, source_commits=[self.source])
        )
        report = patches.scan(rows, self.source, upstream, None)
        self.assertIn("等待", report["patches"][0]["notes"][0])
        self.assertEqual(report["delta_paths"], 1)
        self.git("merge", "--no-ff", "-m", "sync", self.source)
        report = patches.scan(rows, self.git("rev-parse", "HEAD"), upstream, None)
        self.assertTrue(any("清理后再 sunset" in n for n in report["patches"][0]["notes"]))
        self.assertEqual(rows["FW-001"]["status"], "accepted")


class CnbTests(unittest.TestCase):
    def test_full_branch_ref_updates_only_same_repo_and_reports_errors(self):
        api = patches.cnb_api
        self.enterContext(patch.object(api, "repo_slug", return_value="team/project"))
        pulls = [
            {"number": n, "head": {"ref": "refs/heads/automation/sync", "repo": {"path": path}}}
            for n, path in ((1, "other/project"), (24, "team/project"))
        ]
        for status in (200, 403):
            with patch.object(api, "api", side_effect=[(200, pulls), (status, {})]) as request:
                if status == 200:
                    self.assertEqual(
                        api.upsert_pr("automation/sync", "main", "title", "body"), "24"
                    )
                else:
                    with self.assertRaisesRegex(RuntimeError, "403"):
                        api.upsert_pr("automation/sync", "main", "title", "body")
                self.assertEqual(request.call_args.args[:2], ("PATCH", "/team/project/-/pulls/24"))
        with patch.object(api, "api", return_value=(500, {})) as request:
            with self.assertRaisesRegex(RuntimeError, "500"):
                api.upsert_pr("automation/sync", "main", "title", "body")
            self.assertEqual(request.call_count, 1)

    def test_success_on_previous_merge_is_not_current(self):
        repo = "team/project"
        head, base, merge = "a" * 40, "b" * 40, "c" * 40
        refs = f"{head}\trefs/pull/23/head\n{merge}\trefs/pull/23/merge"
        data = {
            "list-issues": [{"number": "22", "comment_count": 1}],
            "get-issue": {"title": "sync", "body": ""},
            "list-issue-comments": [{"body": "PR #23 and FW-001"}],
            "list-pulls": [{"number": "23"}],
            "get-pull": {"title": "move", "head": {"sha": head}, "base": {"sha": base}},
            "list-pull-commit-statuses": {"state": "success", "sha": "d" * 40},
        }
        self.enterContext(patch.object(patches.cnb_api, "repo_slug", return_value=repo))
        self.enterContext(patch.object(patches, "git", side_effect=[refs, "old name\0"]))
        self.enterContext(patch.object(patches, "cnb", side_effect=lambda m, cmd, *args: data[cmd]))
        report = patches.review_cnb(register(row()))
        self.assertFalse(report["pulls"][0]["current"])
        self.assertEqual(report["pulls"][0]["touches"], ["FW-001"])
        issue = report["issues"][0]
        self.assertEqual(issue["refs"], ["23"])
        self.assertEqual(issue["mentions"], ["FW-001"])
        self.assertEqual(issue["registered"], [])

    def test_pagination_and_failure(self):
        with patch.object(patches, "cnb", side_effect=[list(range(100)), [100]]):
            self.assertEqual(len(list(patches.pages("issues", "list-issues", "team/project"))), 101)
        with patch.object(patches, "cnb", return_value={}), self.assertRaises(ValueError):
            list(patches.pages("issues", "list-issues", "team/project"))


if __name__ == "__main__":
    unittest.main()
