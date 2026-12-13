"""Horizon host tests. Never inspect a user's browser or its normal profile."""
import base64
import hashlib
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

from tools import ivos_browser as browser


class Horizon(unittest.TestCase):
    def test_isolated_profile_and_safe_arguments(self):
        with tempfile.TemporaryDirectory() as tmp:
            home = Path(tmp)
            (home / "Library/Application Support").mkdir(parents=True)
            profile = browser.profile_directory(home)
            self.assertEqual(profile.stat().st_mode & 0o777, 0o700)
            self.assertEqual(profile, browser.profile_directory(home))
            args = browser.command(Path("/fixture/Chromium"), profile)
            self.assertIn(f"--user-data-dir={profile}", args)
            self.assertEqual(args[-1], browser.HOME.as_uri())
            self.assertFalse(any("sandbox" in arg or "remote-debugging" in arg for arg in args))
            profile.rmdir()
            profile.symlink_to(home, target_is_directory=True)
            with self.assertRaises(PermissionError):
                browser.profile_directory(home)

    def test_explicit_urls(self):
        url = "https://example.org/page?q=mettre%20en%20forme"
        args = browser.command(Path("/fixture/Chromium"), Path("/fixture/Profile"), url, True)
        self.assertIn("--incognito", args)
        self.assertEqual(args[-1], url)
        for value in ("--no-sandbox", "file:///etc/hosts", "javascript:alert(1)",
                      "http://example.org", "https://x:y@example.org", "https://example.org:99999",
                      "https://example.org\n--flag", "https://", "https://a\\b"):
            with self.subTest(value=value), self.assertRaises(ValueError):
                browser.check_url(value)

    def test_local_policy(self):
        source = browser.HOME.read_text(encoding="utf-8")
        js = source.split("<script>")[1].split("</script>")[0]
        digest = base64.b64encode(hashlib.sha256(js.encode()).digest()).decode()
        self.assertIn("script-src 'sha256-" + digest + "'", source)
        self.assertIn("default-src 'none'", source)

    @unittest.skipUnless(sys.platform == "darwin", "macOS host only")
    def test_chromium_home_and_favorites(self):
        try:
            engine = browser.engine()
        except FileNotFoundError:
            self.skipTest("Chromium absent")
        self.assertEqual(browser.check_home(engine), engine.name)
        # Exercise the page's own controls in a disposable local copy, without
        # a WebDriver, network requests or a remotely accessible DevTools port.
        probe = """
        const verify = condition => { if (!condition) throw Error("Invalid Horizon behavior"); };
        verify(destination("exemple.ci") === "https://exemple.ci/");
        verify(destination("café noir") === "https://duckduckgo.com/?q=caf%C3%A9%20noir");
        for (const value of ["javascript:alert(1)","file:///tmp","https://u:p@example.org","http://test"]) {
          verify(destination(value) === null);
        }
        el("theme").click();
        verify(el("theme").getAttribute("aria-pressed") === "true");
        const count = links.length;
        el("add").click();
        el("label").value = "Essai";
        el("address").value = "https://example.org/";
        el("save").requestSubmit();
        verify(links.length === count + 1);
        verify(JSON.parse(localStorage.getItem(store)).length === count + 1);
        el("favorites").lastElementChild.querySelector("button").click();
        verify(JSON.parse(localStorage.getItem(store)).length === count);
        document.documentElement.dataset.test = "passed";
        """
        source = browser.HOME.read_text(encoding="utf-8")
        digest = base64.b64encode(hashlib.sha256(probe.encode()).digest()).decode()
        source = source.replace("script-src ", f"script-src 'sha256-{digest}' ")
        source = source.replace("</body>", f"<script>{probe}</script></body>")
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp).resolve() / "probe.html"
            path.write_text(source, encoding="utf-8")
            args = browser.command(engine, path.parent / "profile")
            args[-1:] = ["--headless", "--disable-background-networking", "--dump-dom", path.as_uri()]
            result = subprocess.run(args, capture_output=True, timeout=30, check=True)
            self.assertTrue(b'data-test="passed"' in result.stdout)
