# Write the change map

The map follows `<root>/schema/change-map.schema.json`. You write it; `overview-me validate` checks it against git and prints every line, deletion or move that no node covers, and every edge citation that is not there.

## Nodes

- **caption**: one line per node, at most 120 characters (`validate` checks this), in simple technical English with no marketing words. Say what changed and why. Do not start it with the symbol name.
- Group nodes by reason to change. Put a type-only change with the function it serves and use one node for the same edit at several places. Aim for 8–15 nodes on a PR of about 20 files. On a change too large to read stop by stop, make one node per module or folder.
- **lane**: the part of the system the node belongs to, named for what it is (not `src`). Use at most 5 lanes, each 1–24 characters, the same name for every node in that part, and the module names of the codebase overview when one exists. Use the same lane names in the page's flow diagrams.
- **risk**: `read` (holds logic a reviewer must read) or `skim` (mechanical: renames, formatting, generated code, docs). When in doubt, `read`; always `read` for auth, permissions, money, migrations and data deletion.
- **sites**: head-side line ranges; the main site (the function body) first. Every added or changed line of text must sit inside exactly one node's sites. A deletion-only hunk is covered by a site on the line before it.
- **renames**, **deletions**: every listed move and every deleted non-test file sits in exactly one node. Fold it into the node whose change explains it, or keep its own node with a caption that says why. Treat a move into a test path as suspect.

## Edges

- **edges**: a node calls, imports or sends to another node. Add one only for a reference you read. `kind` is `calls` for a call, a request or an event, `uses` for anything shared, such as a type, a setting or an attribute, and `implements` for an interface. Give at least one `at` citation as `path:line`, and make sure every cited line exists at head. `validate` warns if no line names a changed identifier owned by the target node or the last segment of its symbol (after `::`, `.` or `/`). An HTTP request, event, CLI call, CSS selector or inline script can be reached without its name: leave that warning. `validate` also warns when none of the `at` lines can name the target's code, for example when they cite a property, key or local of the same name. Check the code to confirm the edge.
- A map with `path` covers only the changes under that path; use it to split a huge change into areas.

## Tour

- **tour**: every node id once, in reading order: the contract or shape the reader needs first, then callees before callers.
