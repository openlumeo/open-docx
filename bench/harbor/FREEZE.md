# Frozen build for the blog-style Word comparison

Every model in the comparison (steps 1 to 3) runs on this build of Lumeo Office. Do not rebuild
`wheels-amd64/` or regenerate `04-lumeo-docx/` until all five models have run, or the results
would come from different builds.

| What | Value |
|---|---|
| Engine (wheel and CLI) | commit `e10fc16` (`lumeo_office-0.1.0-cp39-abi3-manylinux_2_34_x86_64.whl` sha256 `e647722242b3…`, CLI sha256 `91bc5656b923…`) |
| Agent guide | `docs/docx/SKILL.md` at commit `c41a79e` (sha256 `abe0dfc9ab28…`) |
| Treatment | `04-lumeo-docx/tasks` from `make_lumeo_docx_treatment.py` (`--check` passes) |
| Free checks on it | oracle 27/27 at 1.0 with integrity ok; tamper test 3/3 at 0 |
| Paper's setup | `paper-office-evals/paper-docx/02-paper-instruments`, unmodified |
| Harness | Harbor 0.27.0 + OpenCode, `DOCKER_DEFAULT_PLATFORM=linux/amd64` |
| Method | Paper's 27 docx tasks x {paper, lumeo} x 1 trial per model, as in Paper's post |

Runs: step 1 `blog_docx_step1.sh` (GLM 5.3 Flash, DeepSeek v4.1 Flash; done 2026-11-26),
steps 2-3 `blog_docx_frontier.sh` (GPT 5.6 Sol, Grok 4.6, Opus 5). Table: `blog_docx_table.py`.

Tasks with Lumeo fixes that came from their own failures in earlier pilots (to disclose):
comment-thread-lifecycle, create-review-ready-document, tracked-terminology-update,
field-safe-edit-and-authoring, typed-content-control-fill, normalized-context-targeting,
data-bound-control-sync, append-source-letterhead, visual-grid-table-surgery (pilot task, fixes to
step counts only).
