#!/bin/sh
# Step 1 of the blog-style Word comparison (Paper's method, https://www.paperinstruments.com/blog/introducing-paper-office):
# Paper's 27 docx tasks x {paper, lumeo} x 1 trial, on Harbor + OpenCode, for the two inexpensive models
# of Paper's five: GLM 5.3 Flash, then DeepSeek v4.1 Flash. 54 trials per model, 108 in all.
#
# Each model is its own docx_pilot.py run (job names docx-blog-<model>-<setup>-bN), so it can be resumed
# or re-run alone; a finished job is skipped. The OpenRouter key is taken from the environment, or from
# the macOS Keychain item "openrouter-api-key" when the environment has none (docx_pilot.py does that).
#
#   sh blog_docx_step1.sh            run both models
#   sh blog_docx_step1.sh --plan     print what would run; runs nothing
#   MODELS="deepseek" sh blog_docx_step1.sh    one model only
# Table afterwards: python3 -I blog_docx_table.py
set -eu
cd "$(dirname "$0")"
TASKS="$(ls 04-lumeo-docx/tasks | tr '\n' ' ')"
COUNT=$(ls 04-lumeo-docx/tasks | wc -l | tr -d ' ')
[ "$COUNT" -eq 27 ] || { echo "expected Paper's 27 docx tasks, found $COUNT" >&2; exit 2; }
for m in ${MODELS:-glm deepseek}; do
  case "$m" in
    glm) id="z-ai/glm-5.3-flash" ;;
    deepseek) id="deepseek/deepseek-v4.1-flash" ;;
    *) echo "unknown model $m (glm, deepseek)" >&2; exit 2 ;;
  esac
  echo "=== $m ($id): 27 tasks x paper, lumeo x 1 trial"
  CAP_USD="${CAP_USD:-3.00}" PILOT_PREFIX="docx-blog-$m" MODEL="$id" ATTEMPTS=1 DOCX_TASKS="$TASKS" \
    python3 -I docx_pilot.py "$@"
done
