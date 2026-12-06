# Paper's harness: Harbor + OpenCode (docx)

The scripts behind the model comparison in `../RESULTS.md`, as they ran.

- `make_lumeo_docx_treatment.py` builds the Lumeo setup from Paper's `02-paper-instruments` setup for the docx tasks. Its
  docstring lists exactly what differs from Paper's (the library layer of the task image, Paper's
  integrity check extended to the Lumeo build, the guide); every other file is compared with Paper's,
  byte for byte, and the script stops on any other difference.
- Runs: `docx_pilot.py` (capped pilot runner), `blog_docx_step1.sh` and `blog_docx_frontier.sh` (the five-model comparison), `docx_tamper_test.sh` (the treatment's integrity check must fail a tampered container); tables with `docx_table.py` and `blog_docx_table.py`. The frozen build and the disclosed fixes: `FREEZE.md`.
- `show_trial.py` and `token_breakdown.py` read one trial's agent log.

Needs Harbor (`uv tool install harbor`, 0.27.0 was used), Docker, Paper's eval repository (MIT) in
`PAPER_EVALS` (default `../paper-office-evals` next to this repository) and an OpenRouter key in
`OPENROUTER_API_KEY` for the paid runs. Harbor has no spending cap of its own.

Not runnable as-is from this repository: the scripts install a Linux build of the CLI and Python wheel
made by a builder image of the development repository (`bench/agent-ab/`, not exported), and they use
the names of that time (`lumeo-office`, `lumeo_office`). Job folders (`jobs/`), logs, builds and the
generated setups are not included.
