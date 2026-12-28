# Installing Aethyme

Last Updated: 2026-12-28

The short version is in the [top-level README](../../../../README.md#install).
A release contains two programs that must have the same version: `aethyme` and
`aethyme-engine-cli`.

## Homebrew

```bash
brew install schiste/tap/aethyme
```

The formula covers Apple Silicon macOS and glibc Linux on x86-64 and arm64. The
release workflow updates it for every stable release. Update with
`brew upgrade aethyme`.

## Installer script

```bash
curl -fsSL https://github.com/schiste/Aethyme/releases/latest/download/install.sh | sh
```

It picks the archive for your platform, including the musl build where `ldd`
reports musl, and checks it against the release manifest's SHA-256.

### Signature checks

- With `cosign` (version 3) on `PATH`, the installer also verifies the release
  manifest's keyless Sigstore signature against this repository's release
  workflow, and stops if that fails.
- Without `cosign`, it prints a note and relies on the checksums.
- `--no-verify-signature` skips the signature check.
- For the strictest installation, download and review `install.sh`, then run it
  with `--require-signature`. It then fails when `cosign` is missing, and also
  checks the script itself against the signed manifest. `--verify-signature` is
  the older spelling of that option.

### Updates

Copies installed by the script update themselves in the background, checking at
most once every 10 minutes per host. Set `AETHYME_AUTO_UPDATE=off` to disable
that and update by hand:

```bash
aethyme update check
aethyme update plan
aethyme update execute --confirm <manifest-sha256>
```

After an update, run `aethyme upgrade plan --repo . --diff` in each enrolled
repository. Updating the programs and migrating a repository are separate steps.

## From source

```bash
cargo install --locked --path packages/aethyme/rust/crates/aethyme-cli
cargo install --locked --path packages/aethyme/rust/crates/aethyme-engine
```

Run both from a clone of the repository. `--locked` is required: without it Cargo
picks newer dependencies and the build can fail.

## Intel Macs

0.8.288 is the last version with a release build. An installed copy keeps
working, and `install.sh --version 0.8.288` from that release installs it. Build
newer versions from source.

## Linux on arm64

On arm64 Linux, only the glibc build exists; there is no arm64 musl archive,
so Alpine and other non-glibc arm64 systems are not supported. Every release
smoke-tests the arm64 archive on a native GitHub `ubuntu-24.04-arm` runner
(`broker quick-test` and a graph refresh) before it is published, and pull
requests that touch the installer, updater or release inputs also run the
installer, update, rollback, two-worktree and host-lock tests there. Rollback
works as on every other target: `aethyme update execute` keeps the previous
binary pair as the single rollback bundle, and a failed download, checksum,
staged smoke or activation leaves or restores the earlier pair.

## Windows

On Windows, download the `x86_64-pc-windows-msvc` zip and its Sigstore bundle
(`<zip>.sigstore.json`) from the same GitHub release, and verify the archive
before extracting the pair. The zip is signed on its own rather than listed in
`release-manifest.json`, which every released `aethyme update` validates and
which therefore lists tarballs only:

```powershell
$tag = "v<version>"   # replace with the release tag you downloaded
$archive = "aethyme-$tag-x86_64-pc-windows-msvc.zip"
cosign verify-blob --bundle "$archive.sigstore.json" --certificate-identity "https://github.com/schiste/Aethyme/.github/workflows/release.yml@refs/tags/$tag" --certificate-oidc-issuer https://token.actions.githubusercontent.com $archive
if ($LASTEXITCODE -ne 0) { throw "Windows release archive signature does not verify" }
$install = Join-Path (Join-Path $env:LOCALAPPDATA "Aethyme") "bin"
New-Item -ItemType Directory -Force -Path $install | Out-Null
Expand-Archive -LiteralPath $archive -DestinationPath $install -Force
$userPath = [Environment]::GetEnvironmentVariable("Path", "User")
$pathEntries = @($userPath -split ";" | Where-Object { -not [string]::IsNullOrWhiteSpace($_) })
if ($pathEntries -notcontains $install) {
  [Environment]::SetEnvironmentVariable("Path", ((@($pathEntries) + $install) -join ";"), "User")
}
```

Open a new terminal, then run aethyme --version and aethyme-engine-cli --version.
Native Explore and graph navigation work when the repository has committed
graph fragments under .aethyme/graph. Build the local store with
aethyme-engine-cli index --repo <path>. Windows phase 1 does not generate
committed fragments; generate them through the graph refresh workflow on a
supported platform and commit them first.
aethyme deploy --generated-only writes generated repository guidance. Broker
commands and broker-backed graph lifecycle operations are not yet supported on
Windows; use WSL2 for those workflows. See
[the Windows port notes](../architecture/windows-port.md)
for the phase boundary.
