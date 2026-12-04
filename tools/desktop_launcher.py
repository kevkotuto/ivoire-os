"""Start an installed Ivoire desktop from its own directory."""
import json
import os
from pathlib import Path
import sys

import vm_guard


def main():
    directory = Path(__file__).resolve().parent
    os.chdir(directory)
    config = json.loads((directory / "machine.json").read_text())
    options = config["options"]
    if os.environ.get(vm_guard.MODE_ENV) == "exclusive":
        # All guest writes are private to this launch in exclusive mode.
        index = options.index("file=data.img,if=none,id=hd1,format=raw,cache=writeback")
        options[index] = options[index].replace("cache=writeback", "snapshot=on")
        print("Mode exclusif : les modifications de cette session sont temporaires.", file=sys.stderr)
    return vm_guard.main([config["qemu"], *vm_guard.machine_options(options)])


if __name__ == "__main__":
    sys.exit(main())
