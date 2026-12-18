"""Check the release-head gate without touching a real repository."""

import unittest

from auto_tag import release_head


class ReleaseHeadTest(unittest.TestCase):
    def test_release_commit_and_pr_merge_are_accepted(self):
        self.assertTrue(release_head("chore(release): v0.2.2", [], "v0.2.2"))
        self.assertTrue(release_head(
            "Merge pull request #31: chore(release): v0.2.2",
            ["chore: previous", "chore(release): v0.2.2"],
            "v0.2.2",
        ))

    def test_unrelated_merge_and_wrong_version_are_rejected(self):
        self.assertFalse(release_head(
            "Merge pull request #42: feat(android): viewer",
            ["chore: previous", "feat(android): viewer"],
            "v0.2.2",
        ))
        self.assertFalse(release_head("chore(release): v0.2.3", [], "v0.2.2"))
        self.assertFalse(release_head(
            "Merge pull request #31: chore(release): v0.2.2",
            ["chore: previous", "feat: unrelated two-parent merge"],
            "v0.2.2",
        ))


if __name__ == "__main__":
    unittest.main()
