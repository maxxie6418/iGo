"""Isolated release rehearsal. No GitHub token, network, or production signing key."""
import contextlib
import io
import json
from pathlib import Path
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import release as r


class FakeGitHub:
    def __init__(self, commit):
        self.commit = commit
        self.ref = None
        self.item = None
        self.uploads = []

    def request(self, endpoint, method="GET", data=None, *, file=None, optional=False):
        if endpoint == "/commits/" + self.commit:
            return dict(sha=self.commit)
        if endpoint.startswith("/git/ref/tags/"):
            return self.ref
        if endpoint.startswith("/releases?"):
            return [self.item] if self.item else []
        if endpoint == "/releases" and method == "POST":
            self.item = dict(data, id=42, assets=[], html_url="https://example.org/draft")
        elif endpoint.startswith("/releases/42/assets?name=") and method == "POST":
            assert self.item["draft"] and endpoint.endswith("=" + file.name)
            self.uploads.append(file.name)
            asset = r.info(file)
            self.item["assets"].append(dict(asset, state="uploaded", digest="sha256:" + asset["sha256"]))
        elif endpoint == "/releases/42" and method == "PATCH":
            self.item.update(data)
            self.ref = {"object": dict(type="commit", sha=self.commit)}
        elif endpoint != "/releases/42" or method != "GET":
            raise AssertionError((endpoint, method))
        return self.item


class ReleaseTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.dest = dest = Path(tmp.name)
        self.enterContext(contextlib.redirect_stdout(io.StringIO()))
        self.enterContext(patch.multiple(r, PRIVATE=dest / "keys/test.key", PUBLIC=dest / "update.pub"))
        r.init_key()
        self.context = dict(product=r.REPO, commit="e" * 40, version="1.2.3", rehearsal=False,
                            public_key=r.public_bytes().hex())
        self.gh = FakeGitHub(self.context["commit"])
        self.packages()

    def packages(self):
        for platform, names in r.package_names(self.context["version"]).items():
            for name in names:
                (self.dest / name).write_bytes(("test " + name).encode())
            receipt = dict(self.context, assets=[r.info(self.dest / name) for name in names])
            (self.dest / (platform + ".json")).write_bytes(r.encode(receipt))
        self.manifest = r.collect(self.dest, self.context)

    def test_explicit_windows_only(self):
        (self.dest / "macos.json").unlink()
        with self.assertRaises(FileNotFoundError):
            r.collect(self.dest, self.context)
        manifest = r.collect(self.dest, self.context, windows_only=True)
        self.assertEqual([a["name"] for a in manifest["assets"]], r.package_names("1.2.3")["windows"])
        r.sign(self.dest, manifest)
        r.release(self.gh, self.dest, manifest, "Windows")
        r.release(self.gh, self.dest, manifest, None, publish=True)
        self.assertEqual(len(self.gh.uploads), 4)

    def test_draft_retry_publish_and_channels(self):
        for version in ("1.2.3", "1.3.0-dev.2"):
            self.context["version"] = version
            self.packages()
            gh = FakeGitHub(self.context["commit"])
            r.sign(self.dest, self.manifest)
            args = (gh, self.dest, self.manifest, "更新说明")
            r.release(*args)
            self.assertTrue(gh.item["draft"])
            self.assertEqual(gh.item["prerelease"], "-" in version)
            self.assertEqual(len(gh.uploads), 5)
            # No local receipt, dictionary, key or other directory entry is uploaded.
            self.assertEqual(set(gh.uploads), {r.MANIFEST, r.SIGNATURE} |
                             {a["name"] for a in self.manifest["assets"]})
            gh.item["assets"].pop()
            with self.assertRaises(ValueError):
                r.release(*args, publish=True)
            r.release(*args)
            self.assertEqual(len(gh.uploads), 6)
            r.release(*args, publish=True)
            self.assertFalse(gh.item["draft"])
            with self.assertRaises(ValueError):
                r.release(*args)

    def test_mismatched_receipts_and_untrusted_bytes(self):
        for field, value in (("rehearsal", True), ("commit", "a" * 40), ("public_key", "x")):
            with self.assertRaises(ValueError):
                r.collect(self.dest, dict(self.context, **{field: value}))
        (self.dest / self.manifest["assets"][0]["name"]).write_bytes(b"changed")
        with self.assertRaises(ValueError):
            r.collect(self.dest, self.context)
        self.packages()
        (self.dest / "macos.json").unlink()
        with self.assertRaises(FileNotFoundError):
            r.collect(self.dest, self.context)

    def test_signature_cannot_be_reused(self):
        with self.assertRaises(ValueError):
            r.init_key()
        r.sign(self.dest, self.manifest)
        (self.dest / r.MANIFEST).write_bytes(json.dumps(self.manifest).encode())
        with self.assertRaises(subprocess.CalledProcessError):
            r.verify_signature(self.dest)

    def test_ref_and_remote_digest_changes_block_publication(self):
        r.sign(self.dest, self.manifest)
        args = (self.gh, self.dest, self.manifest, "release")
        self.gh.ref = {"object": dict(type="commit", sha="a" * 40)}
        with self.assertRaises(ValueError):
            r.release(*args)
        self.assertIsNone(self.gh.item)
        self.gh.ref = None
        r.release(*args)
        self.gh.item["assets"][0]["digest"] = "sha256:" + "0" * 64
        with self.assertRaises(ValueError):
            r.release(*args, publish=True)
        self.assertTrue(self.gh.item["draft"])


if __name__ == "__main__":
    unittest.main()
