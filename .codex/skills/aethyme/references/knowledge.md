# Product knowledge

Short, reviewed notes about how this product behaves, quoted from tracked
Markdown and tied to the source files they explain. An agent is shown a note
when its task matches or it touches a tied path.

## When to set it up

- The owner asks for it, or agents keep rediscovering the same behaviour.
- Knowledge is off by default. Writing and publishing notes does not turn it
  on, and only the owner decides to turn it on.

## Steps

Work in a broker session worktree when the repository uses the broker.

1. **See what is missing.** `aethyme knowledge coverage` (add `--json` for
   fields, or directories to report only those). It counts files and lines of
   tracked source that no record governs, by directory, most changed first.
2. **Write an area note.** One Markdown file per area, for example
   `docs/knowledge/<area>.md`. Any committed docs folder works, as long as no
   part of the path starts with a dot: use the one the repository already has.
   Commit it: quotes come from the commit.
3. **Select the passages** in `.aethyme/knowledge/selection.json`:

   ```json
   {"domain": "product",
    "documents": [
      {"slug": "queue-limit", "kind": "requirement", "title": "Queue limit",
       "path": "docs/knowledge/queue.md", "first": 3, "last": 9,
       "language": "en"}]}
   ```

   - `domain` and `slug` are short lowercase names joined with hyphens.
   - `kind`: `document` (default), `concept`, `capability`, `component`,
     `decision` or `requirement`. Only the last two can be approved. Use
     `requirement` for a rule the product must keep, which the owner may make
     binding, and `document` for a description of how something works.
     Choose first: a published record's kind cannot change.
   - A passage is 1 to 80 lines and at most 4096 bytes of a tracked `.md`
     file of at most 256 KiB, outside dot directories. Comments in Rust or
     other source code cannot be cited: write the rule in Markdown. One
     selection holds at most 512 documents in at most 512 KiB, counting the
     ids that publishing adds, and 16 subdomains. `aethyme knowledge coverage`
     shows how many documents are used. A request to `curate` or over MCP
     stays at 64 documents and 64 KiB.
   - Omit `id` for a new record. Publishing fills it in. Keep the ids and
     every existing entry afterwards: a removed entry stays published and is
     no longer refreshed.
4. **Have the claims disproved. Required.** Someone other than the author,
   another agent or a person, tries to disprove each claim from the code,
   first sentences first: "never", "only", "every" and "always" that have
   exceptions, missing conditions, tests that do not prove the claim. In our
   first real batch this found about 25 wrong or misleading claims in 140;
   checking that the named files and tests exist found none.
5. **Publish.** It needs both variables and `--allow-write`:

   ```sh
   export AETHYME_KNOWLEDGE_K6=1 AETHYME_KNOWLEDGE_K2=1
   aethyme knowledge publish --allow-write
   aethyme knowledge publish --allow-write --confirm <digest>
   git add -f .aethyme/knowledge
   ```

   The first call writes nothing and prints the excerpts, the changes and a
   digest. Read them, then confirm. Published excerpts are public: never
   quote a secret or private data. The catalogue revision is found for you.
   The temporary clone is made in the session scratch directory, which sits
   beside the worktree, not inside it. Old shard files the manifest no longer
   names stay in place. An interrupted run can leave `.publish-*` files in
   `.aethyme/knowledge`: check `git status` before committing.
6. **Tie records to paths** in `.aethyme/knowledge/delivery.json`, using the
   ids from the selection. Publishing does not do this: every new record needs
   its own `governs` entry. List only paths the note really describes.

   ```json
   {"schema_version": 1,
    "governs": {"requirement_queue-limit_XXXXXXXXXX": {"paths": ["src/queue/"]}}}
   ```

   A path is a file, or a directory ending in `/`. No patterns. `gates` may
   name gates from `.aethyme/gates.toml`. `"people_only": ["docs/x.md"]`
   keeps records from a source out of unprompted delivery.
7. **Check.** `aethyme knowledge coverage` shows the new total (it rejects an
   invalid `delivery.json`). Then
   `AETHYME_KNOWLEDGE_K4=1 AETHYME_KNOWLEDGE_K6=1 aethyme knowledge brief "<a likely task>"`
   should cite the note. Commit the note, the catalogue and the rules together.
8. **Turn it on**, only when the owner asks: `[knowledge]` with
   `enabled = true` in `.aethyme/config.toml`, merged to the default branch.

## Writing a good note

- The first sentence is what an agent sees. Unprompted delivery shows about
  220 characters of one record, 150 each of two, 100 each of three, and
  drops headings. `brief` shows about 180. Put the rule first.
- Keep titles under 64 characters; longer ones are cut in delivery.
- Check every claim against the code before publishing it.
- Describe what the product does today, not plans or history.
- Do not invent rules. If the code and the intent disagree, say so to the
  owner instead of writing either as fact.

## Drafts and approved records

A published record is a draft: advisory, and labelled as such. A requirement
or decision becomes binding only when the owner approves its wording with a
typed answer. **An agent never approves its own records**, and never types or
runs the answer for the owner.

1. `aethyme knowledge ask <record-id>` (one to three ids, with
   `AETHYME_KNOWLEDGE_K6=1`).
2. Show its message to the owner word for word.
3. The owner answers. Then `aethyme knowledge apply`.

## Keeping it current

- A change to behaviour updates its note in the same change.
- `source_check` in a brief says whether a quote is `current`, `moved` or
  `changed`. A changed quote is withheld until republished.
- `publish` follows a passage that only moved. One whose text changed, or
  appears twice, stays as published and is listed: commit the note, check
  `first` and `last`, and preview with `--refresh <id>`.
- `publish` refuses a selection that would reword an approved record. Ask the
  owner first; replacing approved wording goes through `knowledge curate` and
  a new approval.
- Run `coverage` again after large changes.
