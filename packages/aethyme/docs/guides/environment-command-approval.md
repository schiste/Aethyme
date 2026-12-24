# Who approves environment commands

Last Updated: 2026-12-24

The commands of `.aethyme/environments.toml` run as you, **without approval by
default**. In a repository you did not write, read the file before `aethyme env
up`, or turn approval on in `.aethyme/config.toml`:

```toml
[environments]
require_approval = true
```

`true` on the default branch or in a checkout turns it on, so a session branch
cannot turn it off. Then approve in a terminal with `aethyme broker advanced
trust --repo <checkout>`, which shows every command first. A changed command,
`env`, `pass_env` or runtime needs a new approval. Stopping and destroying
never ask.

An approval covers command text, **not the scripts that text calls**, and the
setting does not protect against someone with full access to your user account.

A refused start runs nothing, exits 3 and carries
`environment_commands_not_approved`, or
`environment_approval_policy_unreadable` when the setting cannot be read. The
latter includes a configured default branch that does not resolve, with or
without the setting: run `git remote set-head origin -a`.
