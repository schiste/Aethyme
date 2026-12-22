"""Local installer fixtures for the paired release rehearsal."""
import hashlib
import json
import tarfile

NAMES = ["aethyme", "aethyme-engine-cli"]
TARGETS = ["aarch64-apple-darwin", "x86_64-apple-darwin", "x86_64-unknown-linux-gnu",
           "aarch64-unknown-linux-gnu", "x86_64-unknown-linux-musl"]


def require(condition, label):
    if not condition:
        raise RuntimeError(label)


def digest(path):
    h = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            h.update(chunk)
    return h.hexdigest()


def pair(path):
    return {name: digest(path / name) for name in NAMES}


def release(root, source, expected, version, target, installer, base):
    require(all((source / n).is_file() and not (source / n).is_symlink() for n in NAMES),
            "expected regular payload files")
    require(pair(source) == expected, "payload differs from reviewed pair")
    exact = root / "releases/download" / ("v" + version)
    exact.mkdir(parents=True)
    name = f"aethyme-v{version}-{target}.tar.gz"
    archive = exact / name
    with tarfile.open(archive, "w:gz", compresslevel=1) as tar:
        for binary in NAMES:
            tar.add(source / binary, arcname=binary, recursive=False)
    checksum = digest(archive)
    # The installer requires a platform inventory. Only this host has an archive.
    artifacts = [dict(target=t, binaries=NAMES, archive=f"aethyme-v{version}-{t}.tar.gz",
                      sha256=checksum if t == target else "0" * 64,
                      size_bytes=archive.stat().st_size if t == target else 1) for t in TARGETS]
    manifest = dict(schema_version=1, release_channel="stable", version=version,
                    required_binaries=NAMES, source_sha=base, supported_platforms=TARGETS,
                    artifacts=artifacts, installer=dict(filename="install.sh", sha256=digest(installer),
                                                       size_bytes=installer.stat().st_size),
                    compatibility=dict(broker_storage=dict(current_schema=7, minimum_readable_schema=1),
                                       engine_protocol=1, minimum_git_version="2.38"))
    pointer = exact / "release-manifest.json"
    pointer.write_text(json.dumps(manifest, sort_keys=True))
    return pointer, archive
