---
name: lumeo-docx
description: "Work with Microsoft Word `.docx` files using the installed `lumeo-docx` command line: read, edit, create and combine documents, including tracked changes, comments, footnotes, fields, tables, lists, form fields, pictures, headers and footers. Use it for any Word task instead of installing or scripting another library."
---

# lumeo-docx for Word

Edit Word files only with `lumeo-docx`: never unzip the XML or rebuild the file with another library. Output: one line of JSON.

## Commands

```sh
lumeo-docx outline report.docx                  # stories, headings, counts
lumeo-docx read report.docx p12                 # also p3-p9, section:Heading, t2, t2/r1/c3, header1, footnote:2
lumeo-docx read report.docx revisions           # lists: comments notes fields bookmarks links tables controls data images numbering styles sections protection
lumeo-docx find report.docx "late returns"      # --story S, --match exact, --view original
lumeo-docx apply report.docx ops.json --out out/report.docx
lumeo-docx new out/memo.docx ops.json           # a blank document, then the ops
lumeo-docx schema docx insert_blocks set_footer # ops' fields, example, rules (several in one call)
```

`apply` runs all ops or none, verifies and saves to `--out` (or `--in-place`). Put every edit in one `apply`.

## Saying where

- An address: `p12` (the 12th paragraph of the body, cell paragraphs included), `p3-p9`, `t2`, `t2/r1/c3`, or in another story: `header1/p2`, `footnote:2`, `comment:4`.
- A text anchor: `{"text": "late returns", "in": "Borrowing"}`. `in` is a heading (its section) or the start of a paragraph; add `"occurrence": 2` or `"paragraph": "p14"` to pick one. Ops match the exact text (add `"match": "normalized"` to also match other case, spacing or quotes). `find` counts what an op would match and lists near-misses apart under `variants`: change those only if the task names them.
- An anchor must name exactly one place. Otherwise the refusal lists every candidate as a ready-to-run op: pick the one the task means.
- Text is the current text: pending deletions are never matched. `read original:p12` shows the text before pending changes.

## Ops

`?` = optional. Every op also takes `acknowledge_protection?` (only when the user authorised editing a document under Restrict Editing). `lumeo-docx schema docx OP [OP ...]` prints ops with an example: ask for all you need at once.

- Text: `replace_text {target, with, all?, track?}` rewrites only the characters that differ and keeps formatting. `insert_paragraph {before?|after?, text?|runs?, style?, like?, track?}`, `delete_paragraph {target? | from, to, inclusive, track?}`.
- Tracked changes: add `"track": {"author": "Rowan Hale", "date"?: "2031-03-02T09:00:00Z"}` to an edit to record it as a revision. `accept_revisions` / `reject_revisions {all? | author?, kind?, ids?, in?}`: the filter parts are ANDed and everything else stays pending. `compare {original, track}` applied to the revised file writes every difference as a tracked change.
- Comments: `add_comment {target, text, author, initials?, date?}`, `reply_comment {comment, ...}`, `resolve_comment {comment, resolved?}`, `edit_comment {comment, text? | append?}`, `delete_comment {comment, thread?}`.
- Notes: `add_note {kind: footnote|endnote, text, after?|before?}`, `edit_note {note, text}`, `delete_note {note}`. Never type note numbers: Word numbers notes by position.
- Fields: `insert_field {field, after?|before?, ...}` (PAGE, DATE, REF, TOC ...), `set_field_result {field, result}`, `update_fields_on_open`, `add_bookmark {target, name}`, `add_caption {target, label, text?}`, `insert_cross_reference {to, after?|before?}`.
- Tables: `set_cell {table, row, col, text}`, `insert_table_row {table, before?|after?, like?, cells?}`, `delete_table_row`, `insert_table_column`, `delete_table_column`, `merge_cells`, `split_cell`. `row` and `col` are the visual grid positions that `read t2` shows, not stored cell counts.
- Lists: `restart_numbering {target, start?}`, `continue_numbering {target}`, `set_list_level {target, level}`. Paragraph reads show each item's `label` ("3.", "(b)"); never type numbers into the text.
- Forms: `fill_control {tag? | title? | control_id?, value}`: a string, `true`/`false` for a checkbox, `YYYY-MM-DD` for a date, one of the listed items for a drop-down. `"filled": false` in `read controls` means not filled yet (its `text` is Word's grey prompt). Form protection allows `fill_control` as it is. Place every value the request gives: match it to a control by tag or title, or, when no name fits, by type and place in the form; never leave one out (`apply` lists fields still unfilled). A control bound to custom XML updates its data too; `read data` lists the stored values, the controls that show each, and where the same value is stored again; `set_custom_xml {xpath, value}` changes the data and every control bound to it.
- Pictures: `replace_image {image, path}`: `image` is an id from `read images` or the paragraph's text; a picture sharing its file with others gets its own copy.
- Hyperlinks and protection: `set_hyperlink_target {target, url}`, `set_protection {mode, enforce?}`.
- New content: `insert_blocks {blocks, after?|before?|at?}` with blocks such as `{"type":"heading","level":2,"text":"Opening hours"}`, a plain string for a paragraph, `{"type":"list","kind":"bullet","items":[...]}`, `{"type":"table","rows":[["Day","Hours"],["Monday","9-17"]]}`, `{"type":"page_break"}`. New content takes the document's own styles. Runs (`[{"text":"Note:","bold":true},{"text":" bring a card"}]`) can carry `link`, `footnote`, `comment` and `field`: a link or comment covers exactly its run's text and a note mark goes right after it, so put only those words in that run (spaces and other words in their own runs).
- Other documents: `insert_from {source, range?, after?|before?|at?, styles?, break?}` copies content with its styles, lists, pictures, notes and comments. `set_header` / `set_footer {text? | runs? | blocks?, type?: default|first|even}`, `copy_headers_footers {source}`. `source` is a path relative to the working directory.

```json
[{"op":"replace_text","target":{"text":"three weeks","in":"Borrowing"},"with":"four weeks","track":{"author":"Rowan Hale"}},
 {"op":"add_comment","target":{"text":"late returns"},"text":"Should the fine be waived for children?","author":"Ivo Brandt"},
 {"op":"insert_blocks","after":{"text":"Opening hours"},"blocks":[{"type":"list","kind":"bullet","items":["Closed on public holidays"]}]}]
```

## Before and after

- Read before you write: `outline`, then `read` the lists the task touches (`revisions`, `comments`, `fields`, `controls`, a table). Ops name things by what those lists show.
- Paragraph numbers shift after inserts and deletes: within one `apply`, prefer text anchors.
- `apply` prints what `changed` (your edits, and what followed from them as side effects) and `warnings`: read them.
- Refused (exit 2, nothing written): `{"refusal":{kind, where, why, options}}`. `where` names the op (`ops[1]`); `options` hold corrected ops: run one as it is rather than working around the refusal.
