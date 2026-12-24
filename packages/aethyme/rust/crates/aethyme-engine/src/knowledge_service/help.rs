//! Usage for the operations that change something. It needs no switch and reads
//! nothing, so asking how never answers "denied".

pub(super) fn usage(args: &[String]) -> Option<&'static str> {
    if !args.iter().skip(1).any(|a| a == "--help" || a == "-h") {
        return None;
    }
    Some(match args.first()?.as_str() {
        "coverage" => {
            "Usage: aethyme knowledge coverage [--json] [<directory> ...]

Read only. Reports which tracked source files and lines a record governs through
.aethyme/knowledge/delivery.json, and the uncovered directories ranked by how
many of the last 200 first-parent merges (commits without merges) touched them.
Source means a tracked code file that is not a test, fixture, generated or
vendored file, by path or by linguist-generated / linguist-vendored. Also
reports how many of the documents one publish takes are used."
        }
        "publish" => {
            "Usage: aethyme knowledge publish --allow-write [--refresh <id> ...] [--json]
       aethyme knowledge publish --allow-write --confirm <digest> [--json]

Publishes .aethyme/knowledge/selection.json from the current commit. Without
--confirm it previews the excerpts and changes and prints a digest. With it,
it applies that candidate and writes the selection, shards and manifest here
for you to commit. Needs AETHYME_KNOWLEDGE_K6=1 and AETHYME_KNOWLEDGE_K2=1.
It never approves a record and refuses to change an approved one. A selection
holds at most 512 documents in at most 512 KiB.
A published passage that moved takes its new lines. One whose text changed, or
appears more than once, is left as published and listed until --refresh names
its id. The catalogue revision is found for you."
        }
        "enroll" => {
            "Usage: aethyme knowledge enroll --allow-write <domain> [subdomain ...]

Creates the first private domains of an empty catalogue in an isolated clone.
Needs AETHYME_KNOWLEDGE_K6=1 and AETHYME_KNOWLEDGE_K2=1."
        }
        "curate" => {
            "Usage: aethyme knowledge curate --allow-write <revision> <preview|candidate-revision>

Reads a selection from stdin in an isolated clone. Needs
AETHYME_KNOWLEDGE_K6=1 and AETHYME_KNOWLEDGE_K2=1. `knowledge publish` does
the clone and the two calls for you."
        }
        "mint-id" => {
            "Usage: aethyme knowledge mint-id --allow-write <revision> <kind> <slug>

Prints an unreserved record ID and changes nothing. Needs an isolated clone,
AETHYME_KNOWLEDGE_K6=1 and AETHYME_KNOWLEDGE_K2=1."
        }
        "ask" => {
            "Usage: aethyme knowledge ask <record-id> ...\n\nPrints the approval question to show the owner."
        }
        "approve" | "reject" => {
            "Usage: aethyme knowledge approve|reject <number> ...\n\nRecords the owner's answer. The owner runs it, never an agent."
        }
        "apply" => {
            "Usage: aethyme knowledge apply\n\nApplies the owner's typed approvals in this checkout."
        }
        "editorial" => {
            "Usage: aethyme knowledge editorial\n\nReads one host-authorized proposal preview or confirmation from stdin."
        }
        _ => return None,
    })
}
