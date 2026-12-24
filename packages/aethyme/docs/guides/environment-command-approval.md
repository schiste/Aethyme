# Who approves environment commands

Last Updated: 2026-12-24

`.aethyme/environments.toml` declares commands: `build`, `provision`, `start`,
`stop`, `destroy`, `template`, `template_destroy`, `activity_probe` and the
command health check. Aethyme runs them as you, through `sh -c`.

**By default they run without approval.** In a repository you did not write,
`aethyme env up` (and every other way of starting an environment) runs what its
file declares, under your account. Read the file first, or turn approval on.
This differs from `.aethyme/gates.toml` and `.aethyme/prepare.toml`, whose
commands never run before `aethyme broker advanced trust`.

## Turning approval on

In `.aethyme/config.toml` (or the `.yaml` or `.json` form):

```toml
[environments]
require_approval = true
```

The setting is read from the default branch's committed configuration, so a
session branch cannot turn it off. `true` in a checkout's or the main
checkout's file also turns it on, without a commit: that is how to require it
on your machine only, for instance for a repository you did not write.

Then approve, in a terminal:

```sh
aethyme broker advanced trust --repo <checkout>
```

It prints every command in full, with the `env`, `pass_env` and container
settings that go with it, and asks for confirmation. `advanced trust status`
shows the same without recording anything. It lists the file in the checkout,
the default branch's file, the files at `[[shared]]` and `[[prebuild]]` refs,
and the commands recorded for live environments.

## What an approval covers

One approval per component, covering its command texts, its `env` values,
`pass_env` names, runtime, engine, compose file, services, image and arguments.
Changing any of them needs a new approval. Other edits to the file (ports,
timeouts, idle times, caches) do not.

**It covers command text, not what the text calls.** `start =
"scripts/start.sh"` stays approved when the script changes, and a compose file
is named, not read.

## When it is not approved

Nothing is run and nothing is changed. The refusal names the setting, what
differs and the command to approve, exits 3, and carries a reason code in
`--json` output:

| Code | Meaning |
|---|---|
| `environment_commands_not_approved` | these commands have no approval on this machine |
| `environment_approval_policy_unreadable` | the setting or the approval record could not be read, so the start is refused |

The second covers an invalid `.aethyme/config`, a `require_approval` that is
not a boolean, an unknown key under `[environments]`, a Git failure and a
damaged record. A repository with no configuration file, remote or default
branch is simply not requiring approval.

`env up`, `env wake`, `env exec`, the proxy's wake on request, `env restart`,
a reconfigure and a shared redeploy check before running. The supervisor skips
an unapproved prebuild (result `not_approved`) or redeploy and says so once.

`env park`, `env down`, idle parking and the sweep of abandoned environments
never ask: they use the commands recorded when the environment was started, so
turning the setting on never strands a running environment. One consequence: a
redeploy that fails after approval, and whose previous revision was never
approved, cannot wake that previous revision until it is approved.
