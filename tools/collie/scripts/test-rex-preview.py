#!/usr/bin/env python3
"""Exercise both Collie SSH preview transports against an isolated OpenSSH host."""
import getpass
import json
import os
from pathlib import Path
import runpy
import subprocess
import tempfile
from contextlib import ExitStack


def main():
    fixture = runpy.run_path(str(Path(__file__).with_name("test-rex-launch.py")))["ssh_fixture"]
    with ExitStack() as stack:
        root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        keys, port = fixture(root, stack)
        public = " ".join((keys / "host.pub").read_text().split()[:2])
        (keys / "known").write_text(f"[127.0.0.1]:{port} {public}\n")
        config = keys / "config"
        config.write_text(f"""Host fixture
    HostName 127.0.0.1
    Port {port}
    User {getpass.getuser()}
    IdentityFile {keys / "client"}
    IdentitiesOnly yes
    UserKnownHostsFile {keys / "known"}
    GlobalKnownHostsFile /dev/null
""")
        fingerprint = subprocess.check_output(["ssh-keygen", "-lf", keys / "host.pub"], text=True).split()[1]
        profile = dict(host="127.0.0.1", port=port, user=getpass.getuser(), fingerprint=fingerprint, socket="")
        env = dict(os.environ, COLLIE_PREVIEW_PROFILE=json.dumps(profile),
                   COLLIE_PREVIEW_CONFIG=str(config), COLLIE_PREVIEW_KEY=str(keys / "client"))
        subprocess.run(["cargo", "test", "--locked", "--lib", "--features", "android-client",
                        "isolated_ssh_web_preview", "--", "--ignored"], env=env, check=True)


if __name__ == "__main__":
    main()
