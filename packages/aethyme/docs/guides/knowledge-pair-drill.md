# Offline installer and rollback drill for Knowledge R9

Last Updated: 2026-12-20

This developer check exercises the repository's `install.sh` and the real
`aethyme update bootstrap` command with two reviewed development pairs of
the **same version**. It is separate from signed production qualification,
the synthetic generation transaction and the paired workload evaluation.
It cannot authorize deployment or certify a cross-version migration.

## Inputs and containment

Use a prepared Aethyme checkout, an existing broker session scratch directory,
Python 3.9+, Git, jq, curl and the installer's native platform tools. Run as
a regular user. The archive directory must contain regular executable files
named `aethyme` and `aethyme-engine-cli` in both `baseline/` and `bin/`.
Its reviewed `candidate.json` must include the base Git commit in `base`,
`target`, `version`, and the two filename-to-SHA-256 maps `baseline_sha256`
and `binary_sha256`. Both files must differ between builds. Obtain the
expected metadata digest independently from the trusted build record.
Only use trusted local builds and a reviewed installer. An isolated home
does not sandbox arbitrary binaries.

Set `AETHYME_SESSION_SCRATCH_DIR` to the absolute `scratch_dir` reported
by the broker, `ARCHIVE` to the reviewed directory and `METADATA_SHA256`
to its expected metadata digest. Use a new report filename on each run.

```sh
: "${AETHYME_SESSION_SCRATCH_DIR:?}" "${ARCHIVE:?}" "${METADATA_SHA256:?}"
report="$(mktemp "$AETHYME_SESSION_SCRATCH_DIR/pair-report.XXXXXX")"
nice -n 16 python3 -B packages/aethyme/scripts/knowledge_pair/rehearse.py \
  --archive "$ARCHIVE" --metadata-sha256 "$METADATA_SHA256" \
  --installer "$PWD/install.sh" > "$report" &&
  jq -e '.verified and (.activation_allowed == false)' "$report"
```

All installation paths, temporary files, home directories, configuration
and caches live under one new private temporary directory. The harness
creates a local Git Playground with no remotes. It repacks the reviewed
binaries into local archives and provides fixture manifests over `file://`.
Only the host target exists. Other entries are placeholders required by
the installer contract. Signature checking is explicitly disabled for
these locally generated fixtures only. Archive digest checks stay enabled.
Never publish the fixture manifests or substitute them for signed releases.

## Evidence and recovery

1. Install the earlier pair. Verify both public paths select the same
   managed bundle, its stored manifest digest matches and both executable
   hashes and version strings match. Check disabled behavior before opting
   into a private two-domain enrollment inside the Playground.
2. Corrupt the candidate archive by one bit and require checksum refusal.
   Restore the byte. Hold the installation lock during another attempt and
   require a busy-writer refusal. After each failure verify the original
   bundle, authored files, revision, identity evidence, uncommitted edit,
   untracked file and unrelated installation file.
3. Retry after releasing the lock. Verify the candidate and the retained
   previous pair. For rollback, run the same installer against the original
   archive and original manifest. Check that the original bundle becomes
   current again and the candidate becomes previous. Repeat the inventory
   checks and confirm the default remains disabled.

Stop on any unexpected exit, missing evidence or digest mismatch. Preserve
the report. Investigate the failed step and rerun in a new scratch fixture.
The runner removes its disposable installation on normal return or handled
failure. A hard interruption can leave scratch data behind. Inspect ownership
and any running updater before using the broker's normal scratch cleanup.
Never redirect this tool at an existing installation.

`aethyme.pair-rehearsal/v1` records installer and metadata digests, step
durations in milliseconds, exit codes, verification outcome and the five
K6 capability probes' M0 coverage where available. Nonzero exits are
expected for disabled-operation probes and the two injected failures.
An expected refusal requires its diagnostic and a positive exit status.
The runner records a timeout separately with a null exit code and stops the
isolated process group after 900 seconds for the installer or 180 seconds
for a probe. A timeout cannot pass a refusal check. A null coverage sample
is unknown. The wall times cover subprocess calls,
including local archive transfer, extraction and checks. They exclude
fixture preparation and outer inventory checks. One run cannot establish
a latency distribution. Disk high-water is unmeasured.

Still required before activation are signed artifacts, a previous production
upgrade, real version skew and client compatibility, interrupted and low-space
recovery, sessions spanning the switch, graph rebuild and regenerated clients,
independent workload and resource gates, reviewer sign-off and authorized
canary observations. This check grants no authority to deploy.
