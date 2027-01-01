#!/bin/sh
# Claude Code PostToolUse hook: a red-green-refactor reminder, not a gate.
#
# After Claude edits implementation code (.rs, .py, .ts outside a test folder), this checks
# whether any test has changed in the working tree: a changed or new test file, or an added
# #[test] in a Rust file. If none has, it exits 2 so Claude sees the reminder on stderr.
# The edit itself already happened; nothing is blocked or undone.
#
# Quiet when: jq or git is missing, the file isn't in a git repo, the file is a test, docs or
# config, or KYBER_TDD_NUDGE=0 is set (for a long refactor with tests already green).

[ "${KYBER_TDD_NUDGE:-1}" = 0 ] && exit 0
command -v jq >/dev/null 2>&1 || exit 0
command -v git >/dev/null 2>&1 || exit 0

input=$(cat)
file=$(printf '%s' "$input" | jq -r '.tool_input.file_path // empty')
[ -n "$file" ] || exit 0
root=${CLAUDE_PROJECT_DIR:-$(printf '%s' "$input" | jq -r '.cwd // empty')}
cd "$root" 2>/dev/null || exit 0
git rev-parse --is-inside-work-tree >/dev/null 2>&1 || exit 0
rel=${file#"$root"/}

is_test() {
  case "$1" in
    tests/* | */tests/* | test_*.py | */test_*.py | *_test.py | *_test.rs | *.test.ts) return 0 ;;
  esac
  return 1
}

is_code() {
  case "$1" in
    *.rs | *.py | *.ts) return 0 ;;
  esac
  return 1
}

is_test "$rel" && exit 0
is_code "$rel" || exit 0

# Changed, staged or untracked test files (porcelain: 2 status chars, a space, the path).
changes=$(git status --porcelain --untracked-files=all 2>/dev/null | cut -c4-)
for path in $changes; do
  is_test "$path" && exit 0
done

# Rust unit tests live next to the code: count an added #[test] or #[tokio::test].
if git diff HEAD -- '*.rs' 2>/dev/null | grep -Eq '^\+.*#\[(tokio::)?test'; then
  exit 0
fi
for path in $(git ls-files --others --exclude-standard -- '*.rs'); do
  grep -Eq '#\[(tokio::)?test' "$path" && exit 0
done

cat >&2 <<EOF
TDD check: $rel changed, but no test has changed yet in this working tree.
Kyber follows red-green-refactor (CLAUDE.md): write the failing test first, run it, and see it
fail for the expected reason before writing implementation code.
If this edit is the refactor step with tests already green, or changes no behavior (comments,
formatting, log text), say so in your reply and carry on.
EOF
exit 2
