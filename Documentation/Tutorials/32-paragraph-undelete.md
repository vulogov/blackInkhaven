# 32 — Paragraph undelete

Inkhaven 1.2.7 adds a single-slot kill-ring for paragraph
deletions. `Ctrl+B U` restores the most-recently deleted
paragraph at its original position, with body, tags, status,
linked-paragraph cross-refs, and event timing intact.

The slot is **single-paragraph only** — branch deletes (a
chapter or book) are too consequential to undo without
explicit store-level support, so those clear the slot when
they fire.

## The flow

```
1. Cursor in tree pane on the paragraph you want gone.
2. Ctrl+D  →  delete-confirm modal.
3. Enter   →  paragraph removed; status bar reads:
                deleted paragraph `morning` (0 other nodes removed) ·
                Ctrl+B U to restore (new uuid — paragraph links to
                old id stay broken)
4. Realise you wanted that prose after all.
5. Ctrl+B U →  paragraph re-created at the same position;
                status bar reads:
                ↺ restored `morning` (new uuid abc123… —
                cross-refs to old uuid stay broken)
```

## What gets restored

The kill-ring stash captures everything needed to round-trip
the paragraph through one create (body, slug and position
together) plus `update_metadata`:

| Field | Restored | Notes |
| --- | --- | --- |
| `title` | ✓ | Verbatim. |
| `slug` | ✓ | File lands at the same on-disk path. |
| `content` (body bytes) | ✓ | Written with the create itself, before the node is stored (3.23); the restored node's word count is the body's. |
| `tags` | ✓ | Project-wide tag set is consulted again on apply. |
| `linked_paragraphs` | ✓ | The outgoing paragraph links the restored paragraph held. |
| `status` | ✓ | Napkin → Ready ring position preserved. |
| `target_words` | ✓ | Per-paragraph goal preserved. |
| `content_type` | ✓ | `hjson` / `typst` flag preserved. |
| `event` data | ✓ | Calendar timing + track + precision + linked paragraphs (timeline). |
| inline comments | ✓ | (3.23) The `<stem>.comments.json` sidecar is removed with the file and written back beside the restored one. |

The new paragraph gets a **fresh uuid**. Paragraph links from
elsewhere that pointed at the OLD uuid stay broken; the status
line is upfront about this. If you need the same uuid restored
(e.g. to keep an incoming paragraph link working), use the
snapshot-restore flow on the parent branch instead — that path
preserves identity but operates at branch granularity.

## If the restore fails (3.23)

A restore can fail — the paragraph's directory is gone or
read-only, the disk is full, something else now occupies the
path. Before 3.23 the stash was popped first, so a failed body
write left an empty paragraph in the tree and the prose in
neither place. Now the body is written as part of the create,
before the node is stored: a failure leaves nothing behind,
the stash stays at the front of the ring, and the status bar
says so:

```
undo: couldn't restore `morning`: <reason> — still in the
kill-ring, Ctrl+B U to retry
```

Fix the cause and press `Ctrl+B U` again. The picker
(`Ctrl+V Shift+U`) follows the same rule and puts the entry
back at its place in the list. If the paragraph was created
but its tags / status / links could not be written, the
restore counts as done (the prose is safe) and the status
names the metadata that did not come back.

## What clears the slot

- A subsequent single-paragraph delete (the new delete replaces
  the slot — only the most recent kill is restorable).
- Any branch delete (chapter / subchapter / book). Branch
  deletes can't be undone, so leaving an older single-¶ undo
  on offer would mislead.
- TUI restart. The kill-ring is session-local — it lives in
  `App.last_deleted: Option<DeletedParagraphStash>` and isn't
  persisted to `.session.json`.

## Position handling

The stash records the original parent, the sibling before the
paragraph and (3.23) the sibling after it. Restore uses:

```
InsertPosition::After(anchor_id)    when the sibling before still exists
InsertPosition::Before(before_id)   first child: the sibling after still exists
InsertPosition::End                 neither neighbour is there any more
```

So a paragraph deleted from anywhere in a chapter lands back in
the same slot, the first child included. Only when both
neighbours are gone too (a branch delete restored one paragraph
at a time) does it fall to the end of the child list.

## Use cases

- **Accidentally deleted the wrong paragraph in tree pane**.
  Hit Ctrl+B U before doing anything else.
- **Restructuring**: cut a paragraph from one chapter, navigate
  to another chapter, then restore. The new uuid means
  incoming paragraph links break; for restructure where you care
  about identity, use the Ctrl+V A link-pick flow plus
  re-targeting the link by hand.
- **Recovering from over-aggressive Ctrl+B Shift+1..7 status
  cycling triggering a delete**: doesn't apply — status
  cycling never deletes. The kill-ring fires for the explicit
  Ctrl+D modal flow only.

## Limits — by design

- **Single-slot.** Hit Ctrl+B U twice in a row: the second
  press is a no-op because the slot is now empty (we already
  used it). The status reads `nothing to restore`.
- **No branch undo.** Deleting a chapter is final; the slot
  is cleared. Use snapshots (F5 to annotate at risk, F6 to
  restore) for branch-level safety.
- **No cross-restart memory.** Restart the TUI and the slot
  is gone. For longer-term recovery, lean on the
  per-paragraph snapshot history (F6) or the project-level
  zip backup (`Ctrl+B Shift+B` or the on-exit auto-backup).

## See also

- [`20-snapshot-diff.md`](20-snapshot-diff.md) — F6 snapshot
  picker, the larger-grained recovery surface.
- [`29-snapshot-annotations.md`](29-snapshot-annotations.md) —
  F5 annotation prompt for naming recovery points before risky
  edits.
- [`10-backups-and-recovery.md`](10-backups-and-recovery.md) —
  project-level zip backups and the restore flow.
