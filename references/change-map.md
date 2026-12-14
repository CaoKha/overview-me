# Write the change map

The map follows `<root>/schema/change-map.schema.json`. You write it; `overview-me validate` checks it against git and prints every line, deletion or move that no node covers, every cited test that is not there, and every computed field it expects.

## Criteria

- **criteria**: what this change claims to do, from the PR description and the spec parts it implements.
  - Use ids `REF-1`, `REF-2`, …
  - Add a `specRef` of `"<spec path>#<heading-slug>"` when a spec section covers the criterion.
- **status**: `implemented`; `partial` (some of the logic lives outside this diff: name the place in the criterion text); or `missing` (the change claims it, but no code does it). Only claim what the diff shows.
- **tests**: per criterion, the tests whose assertions prove it, as `{ file, line, name }` from the changed or existing test files.
  - Read the test before you list it.
  - A test that only calls the code does not count.
  - From its declaration to the next test declaration or the end of the file, a direct test names a changed code identifier or the last segment of the symbol of a node linked to the criterion. A test can prove the criterion end to end without naming the linked code. In that case, `validate` warns and Claims and proof labels the test `(indirect)`. This check is skipped when the linked nodes have no code identifiers, as in a docs-only change.
  - If no test checks the claim, leave `tests` empty. The criterion then shows as untested, which is the point.

## Nodes

- **caption**: one line per node, under 120 characters, in simple technical English with no marketing words. Say what changed and why. Do not start it with the symbol name.
- **node.criteria**: the criteria the node implements. Leave it empty for a node that only touches comments, and never link a criterion to such a node.
- Group nodes by reason to change. Put a type-only change with the function it serves and use one node for the same edit at several places. Aim for 8–15 nodes on a PR of about 20 files. On a change too large to read stop by stop, make one node per module or folder.
- **lane**: the part of the system the node belongs to, named for what it is (not `src`). Use at most 5 lanes, each 1–24 characters, the same name for every node in that part, and the module names of the codebase overview when one exists. Use the same lane names in the page's flow diagrams.
- **risk**: `read` (holds logic a reviewer must read) or `skim` (mechanical: renames, formatting, generated code, docs). When in doubt, `read`; always `read` for auth, permissions, money, migrations and data deletion.
- **sites**: head-side line ranges; the main site (the function body) first. Every added or changed line must sit inside exactly one node's sites. A deletion-only hunk is covered by a site on the line before it.
- **renames**, **deletions**: every listed move and every deleted non-test file sits in exactly one node. Fold it into the node whose change explains it, or keep its own node with a caption that says why. Treat a move into a test path as suspect.
- Never set `touchedByTest` by hand. It is a computed hint, and the validator says what it must be.

## Edges

- **edges**: a node calls, imports or sends to another node. Add one only for a reference you read. Give at least one `at` citation as `path:line`, and make sure every cited line exists at head. `validate` warns if no line names a changed identifier owned by the target node or the last segment of its symbol (after `::`, `.` or `/`). An HTTP request, event or CLI call can reach the target without naming it. `validate` also warns when none of the `at` lines can name the target's code, for example when they cite a property, key or local of the same name. Check the code to confirm the edge.
- A map with `path` covers only the changes under that path; use it to split a huge change into areas.

## Tour

- **tour**: every node id once, in reading order: the contract or shape the reader needs first, then callees before callers.

## Callouts

- **callouts**: code that behaves in a way a careful reader could miss, as `{ tag, node, file, line, note }`.
  - `tag`: `breaking` (changes a contract an existing caller, user or stored data relies on), `security` (touches auth, input checks, secrets or permissions), `migration` (needs a deploy order, a backfill or a data change), `race` (depends on timing or ordering between concurrent work), `perf` (changes the cost of a hot path, a query or a loop), or `subtle` (anything else that is easy to misread).
  - `node`, `file`, `line`: the node it is about, and a line inside one of that node's sites.
  - `note`: one sentence that says what a reader could miss and when it matters.
- At most 5, most important first. Fewer is better: callouts lose their value when there are many. Leave the list empty when nothing qualifies.
- Each callout must be confirmed in the code. If you are not sure, put it under Open questions in the page instead.
- A callout explains behaviour. It is not a bug report or a verdict on the change.
