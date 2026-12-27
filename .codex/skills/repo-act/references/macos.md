# Repo Act lessons: macOS paths, filenames and listeners

- For path-identity fixture failures on macOS, inspect the inherited `TMPDIR`
  and its canonical path. Reproduce the exact named cases at the unchanged
  base, then rerun with an existing writable canonical temporary root (for
  example `TMPDIR=/private/tmp`). Preserve both logs and the effective argv;
  a successful environment-only rerun does not classify other failures or
  justify weakening path assertions or marking the full gate passed.
- When a fixture needs raw filename bytes, do not assume Unix APIs mean the host
  filesystem accepts every byte sequence. Keep the portable behavior under test
  on every platform; gate invalid-byte cases to an explicitly supporting target
  or probe that capability. Do not blanket-ignore creation errors or weaken
  production path checks to make an unsupported fixture pass.
- For macOS MCP listener-verification failures, compare an ephemeral loopback
  listener against host-wide `netstat` and group-scoped `lsof` using counts only;
  check command exit status and stderr without logging connection details. Test
  both the normal and authorized elevated environment: elevation alone does not
  prove `netstat` can see the host socket table. Check that the TCP rows include
  the test listener: a nonempty general listing may contain no TCP sockets.
  An empty or incomplete global listing is unverified, not evidence that all
  listeners are owned; do not replace
  it with group-only `lsof`, which may omit other processes.
