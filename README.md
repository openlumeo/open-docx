# lumeo-docx

Lumeo Office for Word: a command line, an MCP server and a Python package that let AI agents edit
existing Word documents (.docx) without breaking them.

An agent sends JSON ops. `lumeo-docx` applies all of them or none, checks the result and saves it, and it
reports every change it made, including the ones that followed from the request. Parts of the file
that an edit does not need are written back byte for byte. When an op cannot be done safely, it is
refused with a reason written for a model and, when the fix is knowable, ready-to-run corrected ops.
It runs locally: no network calls, no telemetry.

What it covers: text replaced inside runs without losing formatting, paragraphs, tables, lists, headers and footers, tracked changes (made, accepted, rejected, or computed as a redline between two documents), comments and replies, footnotes and endnotes, fields, bookmarks, captions and cross-references, content controls, pictures and document composition.

## Why

Agents asked to change an Office file tend to unzip it and edit the XML, or to regenerate it with a
library that drops what it does not model. Both break real files: references go stale, formatting
and comments disappear, the application refuses to open the result or "repairs" it. lumeo-docx is built
for the other case: a person's existing file, where everything except the requested change must
stay as it was, and where the agent needs to know what its edit touched.

## Install from source

Needs a recent stable Rust (tested with 1.99 and 1.100).

```sh
git clone https://github.com/openlumeo/lumeo-docx && cd lumeo-docx
cargo install --path crates/lumeo-docx-cli   # the lumeo-docx command
cargo install --path crates/lumeo-mcp        # the lumeo-docx-mcp server
pip install ./crates/lumeo-py                # the Python package lumeo_docx (built with maturin)
```

Release binaries and wheels (`pip install lumeo-docx`) come with tagged releases.

## Quick start

```sh
cd "$(mktemp -d)"
lumeo-docx new memo.docx '[{"op":"insert_paragraph","before":"p1","text":"Harbour fees review","style":"Heading1"},{"op":"insert_paragraph","before":"p2","text":"Berth fees rise by 4% from March."},{"op":"delete_paragraph","target":"p3"}]'
lumeo-docx outline memo.docx                    # stories, headings, counts
lumeo-docx read memo.docx p2
lumeo-docx apply memo.docx '[{"op":"replace_text","target":{"text":"4%"},"with":"3%","track":{"author":"Reviewer"}},{"op":"add_comment","target":{"text":"March"},"text":"Confirm the date","author":"Reviewer"}]' --out memo-v2.docx
lumeo-docx read memo-v2.docx revisions          # the tracked change, as Word shows it
lumeo-docx apply memo.docx '[{"op":"replace_text","target":{"text":"fees"},"with":"charges"}]' --out x.docx
#   exit 2, nothing written: ambiguous_target, one ready-to-run op per occurrence
lumeo-docx schema docx replace_text add_comment # ops with an example and their rules
```

Output is one line of JSON; `--full` prints the complete report. Exit codes: 0 done, 2 refused
(nothing written), 1 usage or I/O error. The agent guide, [`docs/docx/SKILL.md`](docs/docx/SKILL.md), is the
whole manual for a model; give it to your agent as a skill.

## MCP server and Python

`claude mcp add lumeo-docx -- lumeo-docx-mcp` (or any MCP client, stdio). Tools: open, create, outline, read, find, explain, plan, commit, verify, undo, save, close, op_schema. The server's
instructions and tool descriptions carry the editing loop and how to act on each refusal.

```python
import lumeo_docx

doc = lumeo_docx.open("memo.docx")
doc.outline(budget=2000)
receipt = doc.commit([{"op": "replace_text", "target": {"text": "March"}, "with": "April"}], expect=doc.revision)
assert doc.verify()["passed"]
doc.save("memo-v3.docx")
```

Every failure raises `lumeo_docx.Refusal` with `kind`, `where_`, `why`, `retryable` and `options`. The MCP,
Python and Rust reference is [`docs/API.md`](docs/API.md).

## Benchmark: Paper's harness

Paper Instruments' published Office eval (Harbor + OpenCode, Paper's tasks and unmodified graders),
with Lumeo added as one more setup: 27 docx tasks x 5 models x 1 trial per setup, Paper's method.

| | Paper (paper-docx) | Lumeo (lumeo-docx) |
|---|---|---|
| Passed (5 models x 27 tasks x 1 trial) | 129/135 (95.6%) | 132/135 (97.8%) |
| Tokens, all graded trials | 45.1M | 15.9M (-65%) |
| Cost of the graded trials | $27.98 | $11.84 (-58%) |
| Trials that wrote raw package XML (.writestr) | 1 | 0 |

Paper's own post reports 96.3% (130/135) for its setup.

| Model | Paper | Lumeo |
|---|---|---|
| GLM-5.3-Flash | 25/27 | 27/27 |
| DeepSeek V4.1 Flash | 26/27 | 26/27 |
| GPT-5.6 Sol | 25/27 | 27/27 |
| Grok 4.6 | 26/27 | 26/27 |
| Opus 5 | 27/27 | 26/27 |

Each model ran each task once: the accuracy differences are not statistically significant. The
token and cost savings hold on every model.

- Nine tasks got engine or guide fixes from their own failures in earlier pilots; bench/harbor/FREEZE.md lists them.
- The build, guide and treatment were frozen before the five models ran (bench/harbor/FREEZE.md).

Method, scripts and records: [`bench/RESULTS.md`](bench/RESULTS.md).

## Head-to-head with Paper's library (no model)

From [`bench/office-h2h/DOCX-H2H.md`](bench/office-h2h/DOCX-H2H.md), on generated and corpus files:

- Speed and memory, 22 open-edit-save operations on 4 large documents: every edit correct on both sides; Lumeo's median wall time is 4.8-10.3x lower and its peak memory 2.2-3.2x lower.
- Edit traps (14 judged): Lumeo 14 right, 0 wrong. paper-docx 7 right, 6 refused where an edit was possible, 1 silently wrong (it changed the formatting of letters that did not change).
- Unsafe packages: Lumeo's `apply` refuses all 28 hostile variants at 10-12 MB. paper-docx accepts the 300 MB unreferenced zip bomb (peak memory 711-725 MB) and a document with an external-entity DOCTYPE. Lumeo's loss: its intake `check` accepts the three XML attacks (only `apply` refuses them).
- Preservation (one-word edit on 19 documents both could edit): the same parts and bytes changed. Lumeo refused 2 more documents, which enforce tracked changes; paper-docx wrote untracked edits into them.
- LibreOffice Writer opened the outputs equally well (a tie).
- Lumeo's other loss: on comment- and revision-heavy documents its reads are larger (16.3k and 8.4k characters against 6.7k and 3.5k).

## Repository layout

- `crates/lumeo-core`: the package layer (safe zip intake, byte-preserving save) and the agent contract
  (ops, receipts, refusals, verify).
- `crates/lumeo-docx`: the engine.
- `crates/lumeo-office`: opens a file as an editing session. `crates/lumeo-docx-cli`: the command line
  (binary `lumeo-docx`; the crate is `lumeo-docx-cli` because `lumeo-docx` is the engine).
  `crates/lumeo-mcp`: the MCP server. `crates/lumeo-py`: the Python package.
- `tests/corpus`: hostile packages, Paper's MIT eval fixtures for docx, and one xlsx and one pptx fixture that the shared tests open read-only.
- `bench`: the benchmark scripts, specs and records.

Gates: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
`cargo test --workspace`.

## Sibling repositories

The three repositories share one core and are exported from one source, so `lumeo-core` is the same in
each; parts of the shared source that serve the other formats are compiled out here.

- [`lumeo-xlsx`](https://github.com/openlumeo/lumeo-xlsx): Excel
- [`lumeo-docx`](https://github.com/openlumeo/lumeo-docx): Word (this repository)
- [`lumeo-pptx`](https://github.com/openlumeo/lumeo-pptx): PowerPoint

## License and credits

MIT OR Apache-2.0 (`LICENSE-MIT`, `LICENSE-APACHE`). Third-party material: `THIRD_PARTY_NOTICES.md`.

- [Paper Instruments](https://www.paperinstruments.com)' Office evals (MIT): the task fixtures in
  `tests/corpus/paper-evals/` (`LICENSE-paper-office-evals`), and the tasks and graders the benchmark
  runs. Lumeo Office is not a fork of Paper's libraries and contains none of their code.
