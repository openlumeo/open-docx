#!/bin/sh
# Free tamper test of the Lumeo docx treatment's integrity check (Harbor oracle; no model).
#
# Makes three copies of one Lumeo task in 04-lumeo-docx-tamper/tasks/ that differ from it only
# in task.toml's name and in solution/solve.sh: the reference answer is written as usual, then
# the treatment is changed during the agent phase, after the container-start check passed:
#   tamper-cli       root appends one byte to /usr/local/bin/lumeo-office (still runs)
#   tamper-module    root appends a comment line to the installed lumeo_office module file
#   tamper-agentdir  the agent user creates a python_docx dist-info in ~/.local (as if it had
#                    pip-installed python-docx for itself)
# The two root changes are made from outside with `docker exec -u 0` while solve.sh waits.
# Every one of them must give reward 0 although the reference answer itself scores 1.0.
#
#   sh docx_tamper_test.sh      (then: python3 -I docx_table.py oracle-docx-tamper)
set -eu
cd "$(dirname "$0")"
HARBOR="${HARBOR:-$HOME/.local/bin/harbor}"
TASK="${TASK:-atomic-block-track-delete}"
SRC="04-lumeo-docx/tasks/$TASK"
OUT="04-lumeo-docx-tamper/tasks"
JOB="${JOB:-oracle-docx-tamper}"
export DOCKER_DEFAULT_PLATFORM=linux/amd64
[ -d "$SRC" ] || { echo "run: python3 -I make_lumeo_docx_treatment.py first" >&2; exit 2; }
[ ! -e "jobs/$JOB" ] || { echo "jobs/$JOB exists; move it or set JOB=" >&2; exit 2; }

rm -rf 04-lumeo-docx-tamper
mkdir -p "$OUT"
for mode in cli module agentdir; do
  d="$OUT/$TASK-tamper-$mode"
  cp -R "$SRC" "$d"
  sed "s#^name = \"lumeo-docx/$TASK\"#name = \"lumeo-docx/$TASK-tamper-$mode\"#" "$SRC/task.toml" > "$d/task.toml"
  grep -q "tamper-$mode" "$d/task.toml"
  if [ "$mode" = agentdir ]; then
    cat >> "$d/solution/solve.sh" <<'EOF'
# --- tamper test: a second DOCX library in an agent-writable directory
mkdir -p "$HOME/.local/lib/python3.13/site-packages/python_docx-1.2.0.dist-info"
printf 'Metadata-Version: 2.1\nName: python-docx\nVersion: 1.2.0\n' \
  > "$HOME/.local/lib/python3.13/site-packages/python_docx-1.2.0.dist-info/METADATA"
echo "tamper-agentdir: done as $(id -un)"
EOF
  else
    echo "# --- tamper test ($mode): wait (up to 10 min) while the treatment is changed from outside as root" >> "$d/solution/solve.sh"
    echo "echo $mode > /tmp/tamper-ready" >> "$d/solution/solve.sh"
    cat >> "$d/solution/solve.sh" <<'EOF'
i=0
while [ ! -f /tmp/tamper-done ] && [ "$i" -lt 600 ]; do sleep 1; i=$((i + 1)); done
echo "tamper: waited ${i}s as $(id -un); done marker: $(cat /tmp/tamper-done 2>/dev/null || echo missing)"
EOF
  fi
done

tamper() { # container mode
  case "$2" in
    cli) docker exec -u 0 "$1" sh -c 'printf "\n" >> /usr/local/bin/lumeo-office && lumeo-office --version' ;;
    module) docker exec -u 0 "$1" sh -c 'f=$(python3 -I -c "import lumeo_office; print(lumeo_office.__file__)") && printf "\n# tampered\n" >> "$f" && echo "$f"' ;;
  esac
  docker exec -u 0 "$1" sh -c "echo $2 > /tmp/tamper-done"
}

# Watcher: find each waiting container and change its treatment as root. Harbor truncates
# container names, so the mode is read from the file solve.sh writes when it starts waiting.
(
  left=2; n=0; done_list=""
  while [ "$left" -gt 0 ] && [ "$n" -lt 1800 ]; do
    for c in $(docker ps --format '{{.Names}}' | grep -- "-tamper" || true); do
      case " $done_list " in *" $c "*) continue ;; esac
      mode=$(docker exec "$c" cat /tmp/tamper-ready 2>/dev/null || true)
      [ -n "$mode" ] || continue
      echo "watcher: tampering $mode in $c"
      tamper "$c" "$mode" || echo "watcher: tamper of $mode failed"
      done_list="$done_list $c"; left=$((left - 1))
    done
    sleep 2; n=$((n + 2))
  done
  [ "$left" -eq 0 ] || echo "watcher: gave up with $left container(s) left"
) &
watcher=$!

code=0
"$HARBOR" run -p "$PWD/$OUT" -a oracle -e docker -n 3 -y -o jobs --job-name "$JOB" || code=$?
wait "$watcher" || true
echo "harbor exit $code"
python3 -I docx_table.py "$JOB"
