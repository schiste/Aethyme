# Area notes: knowledge reading and publishing

Last Updated: 2026-12-24

## Reading a published quote

`search`, `read`, `brief` and automatic delivery check a quote against its file
and withhold changed text. Today `export`, `search-batch` and editorial
`inspect` return the stored text unchecked.

Area: `aethyme-engine/src/explore/knowledge/freshness.rs`, its callers, and
`explore/knowledge/collections.rs` for `export`.

- Where the check runs, moved text gets new lines, and unreadable text is
  withheld like changed text.

- Only cited rows that quote a source file are checked. A link in the path, a
  missing file or one over 1 MiB reads as `changed`.
- Repeated text resolves to the copy nearest the old lines.
- Unprompted delivery keeps only public, declared records, at most three.
- A read variable set to anything but `1` turns that read off. The repository
  setting applies only when the variable is unset, and never grants writes.

Proof: `explore/knowledge/freshness/tests.rs`,
`moved_text_is_followed_and_changed_text_is_withheld`;
`knowledge_service/switch/tests.rs`.
No cited test covers "never grants writes" or the unchecked `export`.
Detail: `knowledge_service/switch.rs`.

## Publishing quotes the commit

`knowledge publish` quotes the current commit, not your edits, and leaves a
published passage whose text changed as it was until `--refresh <id>` names it.

Area: `aethyme-engine/src/knowledge_service/publish*`, `covered*`, and the
catalogue store in `aethyme-graph-storage/src/knowledge*`.

- It runs curation in a throwaway clone and copies the result back, manifest
  last, under a writer lock that does not wait: a second writer must retry.
- A passage that only moved, once and whole, follows its text. One that
  changed, or moved and now appears more than once, is listed under
  `needs_decision`.
- A selection that would reword an approved record is refused.
- It refuses the broker-managed main checkout. Use a session worktree.
- `knowledge coverage` writes nothing and needs no switch. A file counts only
  when a catalogued record's `governs` names it or a parent ending in `/`.

Proof: `aethyme-cli/tests/knowledge_publish_cli.rs`,
`previews_confirms_and_leaves_approved_records_alone`;
`knowledge_publish_previews_cli.rs`,
`a_moved_passage_follows_its_text_and_a_changed_one_is_left_and_listed`.
Detail: module comments of `publish.rs` and `publish/drift.rs`.
