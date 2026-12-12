#!/usr/bin/env bash
# Create an ICM task folder from the template.
#
# Usage:  pi/icm/new-task.sh <task-id> "<title>" "<request>"
# Output: $KYBER_TASKS_DIR/task-<id>/   (default ~/kyber/tasks)
#
# Only {{TASK_ID}}, {{TITLE}} and {{REQUEST}} are filled here. The other
# placeholders are filled by you or, from step 6, by the Pi worktree runner.
set -euo pipefail

ID="${1:?task id}"
TITLE="${2:?title}"
REQUEST="${3:?request text}"
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DEST="${KYBER_TASKS_DIR:-$HOME/kyber/tasks}/task-$ID"

[[ "$ID" =~ ^[A-Za-z0-9._-]+$ ]] || { echo "task id: letters, digits, . _ - only"; exit 1; }
[[ -e "$DEST" ]] && { echo "exists: $DEST"; exit 1; }

mkdir -p "$(dirname "$DEST")"
cp -R "$HERE/template" "$DEST"

# Substitute with python so titles/requests containing / & | are safe.
python3 -I - "$DEST" "$ID" "$TITLE" "$REQUEST" <<'PY'
import pathlib, sys
dest, tid, title, request = sys.argv[1:5]
subs = {"{{TASK_ID}}": tid, "{{TITLE}}": title, "{{REQUEST}}": request}
for p in pathlib.Path(dest).rglob("*.md"):
    s = p.read_text()
    for k, v in subs.items():
        s = s.replace(k, v)
    p.write_text(s)
PY

echo "$DEST"
