"""Builds and signs a vault server release into dist/vault. Nothing is published.

    python packaging/vault/release.py [--key FILE]

ssh-keygen asks for the key's password.
"""

import argparse
import hashlib
import json
import re
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / "addons" / "share" / "vault"
sys.path.insert(0, str(SOURCE))
import updater  # noqa: E402


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--key", default=str(Path.home() / ".ssh" / "simpleclip-release"))
    parser.add_argument("--out", default=str(ROOT / "dist" / "vault"))
    args = parser.parse_args()
    public = Path(args.key + ".pub").read_text("utf-8").split()[:2]
    if updater.RELEASE_KEY.split()[:2] != public:
        sys.exit("updater.py does not trust this key, so no vault would accept the release.")
    out = Path(args.out)
    out.mkdir(parents=True, exist_ok=True)
    files = {}
    for name in updater.FILES:
        # Servers run Linux, and the checksum is of exactly what they fetch.
        data = (SOURCE / name).read_bytes().replace(b"\r\n", b"\n")
        (out / name).write_bytes(data)
        files[name] = hashlib.sha256(data).hexdigest()
    version = re.search(r'^VERSION = "([0-9.]+)"', (out / "server.py").read_text("utf-8"), re.M).group(1)
    manifest = out / "vault.json"
    manifest.write_bytes(json.dumps({"version": version, "files": files}, indent=2).encode() + b"\n")
    (out / "vault.json.sig").unlink(missing_ok=True)
    subprocess.run(["ssh-keygen", "-Y", "sign", "-f", args.key, "-n", updater.NAMESPACE, str(manifest)], check=True)
    signers = out.parent / "vault-signers"
    signers.write_text(f"{updater.SIGNER} {updater.RELEASE_KEY}\n", "utf-8")
    with open(out / "vault.json.sig", "rb") as sig:
        checked = sig.read()
    updater.check_signature(manifest.read_bytes(), checked, signers, out.parent)
    (out.parent / "vault.json.sig").unlink(missing_ok=True)
    signers.unlink()
    print(f"Vault server {version} signed and checked in {out}")


if __name__ == "__main__":
    main()
