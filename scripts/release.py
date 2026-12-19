"""Rehearse a native release in a disposable prefix without publishing."""

import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import tempfile


BINARIES = ("mana", "mana-server")
PAYLOAD = (*BINARIES, "LICENSE", "sbom.spdx.json")
NAMESPACE = "mana-rehearsal"


def manifest(bundle):
    entries = []
    for name in sorted(PAYLOAD):
        digest = hashlib.sha256((bundle / name).read_bytes()).hexdigest()
        entries.append(f"{digest}  {name}\n")
    return "".join(entries).encode()


def sign(bundle, private):
    key = private / "ephemeral"
    allowed = private / "allowed_signers"
    sums = bundle / "SHA256SUMS"
    sums.write_bytes(manifest(bundle))
    subprocess.run(["ssh-keygen", "-q", "-t", "ed25519", "-C", NAMESPACE,
                    "-N", "", "-f", key], check=True)
    allowed.write_text("test " + key.with_suffix(".pub").read_text())
    subprocess.run(["ssh-keygen", "-q", "-Y", "sign", "-f", key, "-n", NAMESPACE, sums],
                   check=True)
    key.unlink()
    return allowed


def verify(bundle, allowed):
    if {p.name for p in bundle.iterdir()} != {*PAYLOAD, "SHA256SUMS", "SHA256SUMS.sig"}:
        raise ValueError("unexpected contents in release bundle")
    if any(p.is_symlink() or not p.is_file() for p in bundle.iterdir()):
        raise ValueError("release bundle must contain regular files only")
    sums = (bundle / "SHA256SUMS").read_bytes()
    result = subprocess.run(
        ["ssh-keygen", "-Y", "verify", "-f", allowed, "-I", "test",
         "-n", NAMESPACE, "-s", bundle / "SHA256SUMS.sig"],
        input=sums, capture_output=True,
    )
    if result.returncode:
        raise ValueError("signature rejected")
    if sums != manifest(bundle):
        raise ValueError("checksum mismatch")


def check_sbom(document, expected):
    packages = {(p["name"], p.get("versionInfo")) for p in document["packages"]}
    if not expected or expected - packages:
        raise ValueError(f"missing packages in SBOM: {sorted(expected - packages)}")


def smoke(bundle, prefix):
    prefix.mkdir()
    foreign = prefix / "unmanaged"
    foreign.write_bytes(b"keep")
    for _ in range(2):
        for name in BINARIES:
            target = prefix / name
            temp = prefix / (name + ".new")
            shutil.copy2(bundle / name, temp)
            temp.replace(target)
            run = subprocess.run(
                [target], env={"HOME": str(prefix)}, cwd=prefix,
                stdin=subprocess.DEVNULL, capture_output=True, timeout=10, check=True,
            )
            if run.stdout or run.stderr:
                raise ValueError(f"unexpected startup output from {name}")
    for name in BINARIES:
        (prefix / name).unlink()
    if list(prefix.iterdir()) != [foreign] or foreign.read_bytes() != b"keep":
        raise ValueError("unexpected change to installation prefix")


def main():
    with tempfile.TemporaryDirectory() as work:
        root = Path(work).resolve()
        target, bundle = root / "target", root / "dist"
        bundle.mkdir()
        subprocess.run(["cargo", "build", "--locked", "--release", "--workspace",
                        "--bins", "--target-dir", target], check=True)
        for name in BINARIES:
            shutil.copy2(target / "release" / name, bundle / name)
        shutil.copyfile("LICENSE", bundle / "LICENSE")
        metadata = json.loads(subprocess.check_output(
            ["cargo", "metadata", "--locked", "--format-version=1", "--all-features"]))
        expected = {(p["name"], p["version"]) for p in metadata["packages"]}
        sbom = subprocess.check_output(
            ["syft", "scan", "file:Cargo.lock", "-q", "-o", "spdx-json"],
            env={**os.environ, "SYFT_CHECK_FOR_APP_UPDATE": "false"},
        )
        check_sbom(json.loads(sbom), expected)
        (bundle / "sbom.spdx.json").write_bytes(sbom)
        allowed = sign(bundle, root)
        verify(bundle, allowed)
        smoke(bundle, root / "prefix")
        verify(bundle, allowed)
    print(f"Native dry run passed on {platform.system()} {platform.machine()}, "
          f"{len(expected)} Cargo packages checked, no publication")


if __name__ == "__main__":
    main()
