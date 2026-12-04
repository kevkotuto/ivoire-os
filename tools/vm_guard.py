"""Ram privée et réservation facultative de l’hôte pour les VM lancées par Ivoire OS."""
import fcntl
import os
from pathlib import Path
import pwd
import resource
import stat
import sys

MODE_ENV = "IVOIRE_VM_ISOLATION"


def machine_options(options):
    options = list(options)
    machine = options.index("-machine") + 1
    options[machine] += ",mem-merge=off"
    if sys.platform.startswith("linux"):
        options[machine] += ",dump-guest-core=off"
    return options


def command(qemu, options):
    return [sys.executable, str(Path(__file__).resolve()), str(qemu), *machine_options(options)]


def reserve(path, mode):
    if mode not in ("normal", "exclusive"):
        raise ValueError(f"{MODE_ENV} doit valoir normal ou exclusive")
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    fd = os.open(path, os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600)
    try:
        info = os.fstat(fd)
        if not stat.S_ISREG(info.st_mode) or info.st_uid != os.getuid() or info.st_mode & 0o077:
            raise PermissionError("le verrou de l’hôte doit appartenir au compte et être privé")
        how = fcntl.LOCK_EX if mode == "exclusive" else fcntl.LOCK_SH
        fcntl.flock(fd, how | fcntl.LOCK_NB)
        # Le verrou suit le processus QEMU, y compris si son lanceur est interrompu.
        os.set_inheritable(fd, True)
        return fd
    except BaseException:
        os.close(fd)
        raise


def private_disk_writes(options):
    """Les écritures des disques du profil sensible doivent rester dans une superposition propre à la VM."""
    for index, arg in enumerate(options):
        if arg != "-drive":
            continue
        # Les virgules d'un chemin QEMU sont doublées. Elles ne séparent pas des options.
        if index + 1 >= len(options):
            return False
        fields = options[index + 1].replace(",,", "\0").split(",")
        values = dict(field.split("=", 1) for field in fields if "=" in field)
        if values.get("snapshot") != "on" and values.get("readonly") != "on":
            return False
    return True


def main(args):
    if not args:
        sys.exit("exécutable QEMU manquant")
    account = Path(pwd.getpwuid(os.getuid()).pw_dir)
    path = account / ".local/state/ivoire-os/vm.lock"
    mode = os.environ.get(MODE_ENV, "normal")
    if mode == "exclusive" and not private_disk_writes(args[1:]):
        print("Ivoire OS : le mode exclusif exige un disque temporaire ou en lecture seule.", file=sys.stderr)
        return 1
    try:
        fd = reserve(path, mode)
    except BlockingIOError:
        print("Ivoire OS : hôte réservé ou autre VM active, démarrage différé.", file=sys.stderr)
        return 75
    except (ValueError, OSError) as error:
        print(f"Ivoire OS : réservation impossible ({error})", file=sys.stderr)
        return 1
    try:
        resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
        os.execvp(args[0], args)
    finally:
        os.close(fd)


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
