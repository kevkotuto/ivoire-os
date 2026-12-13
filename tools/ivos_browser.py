"""Launch Horizon, the macOS Chromium companion for ivOS."""
import argparse
import os
from pathlib import Path
import stat
import subprocess
import sys
import tempfile
from urllib.parse import urlsplit


HOME = Path(__file__).resolve().with_name("ivos_browser_home.html")
ENGINES = (
    Path("/Applications/Chromium.app/Contents/MacOS/Chromium"),
    Path("/Applications/Google Chrome.app/Contents/MacOS/Google Chrome"),
)


def engine():
    for path in ENGINES:
        if path.is_file() and os.access(path, os.X_OK):
            return path
    raise FileNotFoundError("Installez Chromium ou Google Chrome dans /Applications.")


def profile_directory(home):
    # Never inherit the default browser data directory, even when launched
    # from a standalone VM copied to a removable disk.
    root = home / "Library" / "Application Support"
    for directory in (root / "ivOS", root / "ivOS" / "Horizon"):
        directory.mkdir(mode=0o700, exist_ok=True)
        info = directory.lstat()
        if (not stat.S_ISDIR(info.st_mode) or info.st_uid != os.getuid()
                or info.st_mode & (0o077 if directory.name == "Horizon" else 0o022)):
            raise PermissionError(f"Dossier de profil non sûr : {directory}")
    return directory


def check_url(value):
    if (not value or len(value) > 4096 or "\\" in value
            or any(c.isspace() or not c.isprintable() for c in value)):
        raise ValueError("Adresse HTTPS invalide")
    parts = urlsplit(value)
    if (parts.scheme != "https" or not parts.hostname or parts.username is not None
            or "%" in parts.netloc or parts.port == 0):
        raise ValueError("Adresse HTTPS sans identifiants requise")
    return value


def command(executable, directory, url=None, private=False):
    target = check_url(url) if url is not None else HOME.resolve(strict=True).as_uri()
    return [
        os.fspath(executable), f"--user-data-dir={directory}",
        "--no-first-run", "--no-default-browser-check", "--disable-sync",
        "--disk-cache-size=67108864", "--new-window",
        *(["--incognito"] if private else []), target,
    ]


def check_home(executable):
    # Exercise the production HTML and its script without opening a window,
    # loading a personal profile, or enabling a debugging endpoint.
    with tempfile.TemporaryDirectory(prefix="ivos-horizon-") as tmp:
        args = command(executable, Path(tmp))
        args[1:1] = ["--headless", "--dump-dom", "--disable-background-networking"]
        result = subprocess.run(args, capture_output=True, timeout=30, check=True)
        if b'data-ready="true"' not in result.stdout:
            raise RuntimeError("La page locale n’a pas terminé son initialisation.")
        return executable.name


def main():
    parser = argparse.ArgumentParser(description="Horizon · navigateur compagnon d’ivOS sur Mac")
    parser.add_argument("url", nargs="?", help="adresse HTTPS à ouvrir")
    parser.add_argument("--private", action="store_true", help="ouvrir une fenêtre privée")
    parser.add_argument("--check", action="store_true", help="tester localement le moteur sans fenêtre")
    args = parser.parse_args()
    if sys.platform != "darwin":
        parser.error("Ce prototype nécessite macOS.")
    if args.check and (args.private or args.url is not None):
        parser.error("Le diagnostic utilise uniquement la page d’accueil locale.")
    try:
        browser = engine()
        if args.check:
            print(f"Horizon · {check_home(browser)} · page et JavaScript opérationnels")
            return
        argv = command(browser, profile_directory(Path.home()), args.url, args.private)
        os.execv(argv[0], argv)
    except (OSError, ValueError, RuntimeError, subprocess.SubprocessError) as exc:
        parser.error(str(exc))


if __name__ == "__main__":
    main()
