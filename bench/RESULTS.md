# Benchmark: Lumeo Office for Word on Paper's harness

## The comparison with a model (Paper's method)

Paper Instruments published an eval of its own Office libraries: Harbor runs each task in a Docker
container, the OpenCode agent does the work with a library and its guide (a "skill"), and Paper's
unmodified grader scores the output. Lumeo was added to that harness as one more setup next to Paper's
(`02-paper-instruments`): the same tasks, images, agent, graders and models, with the library layer and
the guide swapped. Each of Paper's five models ran each of Paper's 27 docx tasks once per setup,
as in Paper's post.

| | Paper (paper-docx) | Lumeo (lumeo-docx) |
|---|---|---|
| Passed (5 models x 27 tasks x 1 trial) | 129/135 (95.6%) | 132/135 (97.8%) |
| Tokens, all graded trials | 45.1M | 15.9M (-65%) |
| Cost of the graded trials | $27.98 | $11.84 (-58%) |
| Trials that wrote raw package XML (.writestr) | 1 | 0 |

Paper's own post reports 96.3% (130/135) for its setup. Tokens are input plus output as OpenCode reports them (cached input included); cost is
what OpenRouter reported.

Passed per model:

| Model | Paper | Lumeo |
|---|---|---|
| GLM-5.3-Flash | 25/27 | 27/27 |
| DeepSeek V4.1 Flash | 26/27 | 26/27 |
| GPT-5.6 Sol | 25/27 | 27/27 |
| Grok 4.6 | 26/27 | 26/27 |
| Opus 5 | 27/27 | 26/27 |

Each model ran each task once, so the differences in accuracy are not statistically significant.
The token and cost savings hold on every model.

Disclosures:

- Nine tasks got engine or guide fixes from their own failures in earlier pilots; bench/harbor/FREEZE.md lists them.
- The build, guide and treatment were frozen before the five models ran (bench/harbor/FREEZE.md).

The scripts that built the Lumeo setup and ran and tabulated the trials are in `harbor/` (see
`harbor/README.md` and `harbor/FREEZE.md`). The runs themselves (Harbor job folders with every agent transcript)
are not in this repository.

## The same tasks without a model

`office-h2h/run_docx_tasks.py` applies a fixed list of Lumeo ops to each of Paper's 27 docx tasks and grades the
output with the task's own grader, copied unmodified. With this repository's `lumeo-docx`, Lumeo passes 27/27.
The op lists were written by the engine's developers, with Paper's graders available
to them: they test what the engine can express, not what a model does with it.

```sh
cargo build --release -p lumeo-docx-cli
PAPER_EVALS=/path/to/paper-office-evals python3 -I bench/office-h2h/run_docx_tasks.py
```

`PAPER_EVALS` defaults to `../paper-office-evals` (next to this repository). The graders need Python 3.9 or newer, standard library only (`DOCX_GRADER_PYTHON` names one); the runner writes `office-h2h/results/docx-tasks.json`.

## The engines head to head (no model)

`office-h2h/DOCX-H2H.md` compares Lumeo with paper-docx directly, on generated and corpus
files. Highlights, losses included:

- Speed and memory, 22 open-edit-save operations on 4 large documents: every edit correct on both sides; Lumeo's median wall time is 4.8-10.3x lower and its peak memory 2.2-3.2x lower.
- Edit traps (14 judged): Lumeo 14 right, 0 wrong. paper-docx 7 right, 6 refused where an edit was possible, 1 silently wrong (it changed the formatting of letters that did not change).
- Unsafe packages: Lumeo's `apply` refuses all 28 hostile variants at 10-12 MB. paper-docx accepts the 300 MB unreferenced zip bomb (peak memory 711-725 MB) and a document with an external-entity DOCTYPE. Lumeo's loss: its intake `check` accepts the three XML attacks (only `apply` refuses them).
- Preservation (one-word edit on 19 documents both could edit): the same parts and bytes changed. Lumeo refused 2 more documents, which enforce tracked changes; paper-docx wrote untracked edits into them.
- LibreOffice Writer opened the outputs equally well (a tie).
- Lumeo's other loss: on comment- and revision-heavy documents its reads are larger (16.3k and 8.4k characters against 6.7k and 3.5k).

## A note on names

These records were written in Lumeo Office's development repository, from which this repository is
exported. There the command was `lumeo-office`, the Python package `lumeo_office`, and commit hashes in
the records refer to its history. The Harbor scripts in `harbor/` are kept as they ran, with those names.
