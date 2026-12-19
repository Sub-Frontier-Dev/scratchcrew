#!/usr/bin/env bash
# Tests the automatic checks. jscpd is optional: without it, the copy test is skipped.
# Run it from any folder: worker/tests/checks.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=lib.sh
. "$(dirname "$(realpath "$0")")/lib.sh"

# The checks as scratchcrew delegate runs them: scratchcrew names the change once, and both checks read it.
# Arguments: the work tree, the repository and more arguments of scratchcrew change.
run_checks() {
  "$scratchcrew" change "$1" --repo "$2" "${@:3}" >"$dir/change.json"
  { python3 "$checks/comments.py" "$1" "$dir/change.json"; python3 "$checks/copies.py" "$1" "$dir/change.json"; } >"$dir/out"
}
commit() { git -C "$1" -c user.name=test -c user.email=test@localhost commit -qm "$2" "${@:3}"; }

# The comment check knows comments that start with two dashes.
mkdir -p "$dir/lua/src"
git -C "$dir/lua" init -q
commit "$dir/lua" start --allow-empty
{ for i in $(seq 1 20); do echo "-- note $i: this was changed in iteration 2"; done; for i in $(seq 1 20); do echo "local v$i = $i"; done; } >"$dir/lua/src/a.lua"
run_checks "$dir/lua" "$dir/lua"
grep -q 'src/a.lua: 50% of the lines are comments' "$dir/out" || fail "the comment check missed dash comments: $(cat "$dir/out")"

# A new folder with more files than a worker writes is build output, and the checks skip it.
mkdir -p "$dir/lua/out/gen"
for i in $(seq 1 201); do cp "$dir/lua/src/a.lua" "$dir/lua/out/gen/f$i.lua"; done
run_checks "$dir/lua" "$dir/lua"
! grep -q 'out/gen/' "$dir/out" || fail "the comment check read build output: $(head -3 "$dir/out")"
grep -q 'src/a.lua' "$dir/out" || fail "the comment check lost the real file: $(cat "$dir/out")"
rm -rf "$dir/lua/out"

# The copy check keeps the copies that touch a changed file.
if command -v jscpd >/dev/null; then
  for name in b c; do
    for i in $(seq 1 12); do printf 'local function f%s(items)\n  return items[%s] + %s * 2\nend\n' "$i" "$i" "$i"; done >"$dir/lua/src/$name.lua"
  done
  git -C "$dir/lua" add src/b.lua
  commit "$dir/lua" b
  run_checks "$dir/lua" "$dir/lua"
  grep -q 'src/b.lua:.* and src/c.lua:\|src/c.lua:.* and src/b.lua:' "$dir/out" || fail "the copy check missed a copy: $(cat "$dir/out")"
else
  echo "skip: jscpd is not installed, so the copy check is not tested"
fi

# A task starts from the staged work of other tasks. The checks judge only the lines that the task
# wrote: not the staged files of other tasks, and not the lines of a file that the task left as they
# were. Its worker and its review, a copy of one commit on its start, get the same findings.
repo=$dir/scope
mkdir -p "$repo/src"
git -C "$repo" init -q
header() { for i in $(seq 1 10); do echo "local m$i = require(\"lib.module$i\")"; done; }
same() { for i in $(seq 1 "$1"); do printf 'local function f%s(items)\n  return items[%s] + %s * 2\nend\n' "$i" "$i" "$i"; done; }
{ header; echo 'local function first(x) return x + 1 end'; } >"$repo/src/u.lua"
{ header; echo 'local function second(y) return y * 3 end'; } >"$repo/src/v.lua"
# One file is mostly comments and one is all code. The task adds code to the first and comments to the second.
{ for i in $(seq 1 40); do echo "-- note $i"; done; for i in $(seq 1 10); do echo "local n$i = $i"; done; } >"$repo/src/notes.lua"
for i in $(seq 1 60); do echo "local c$i = $i"; done >"$repo/src/code.lua"
git -C "$repo" add -A && commit "$repo" start
same 12 >"$repo/src/o1.lua"; same 12 >"$repo/src/o2.lua"
echo '-- see Task 2 of the plan' >"$repo/src/seed.lua"
git -C "$repo" add -A
staged=$(git -C "$repo" -c user.name=test -c user.email=test@localhost commit-tree "$(git -C "$repo" write-tree)" -p HEAD -m "scratchcrew: staged changes")
git -C "$repo" worktree add -q -b scratchcrew/task "$dir/task" "$staged"
git -C "$repo" config branch.scratchcrew/task.crewbase "$staged"
echo 'local function third(z) return z - 7 end' >>"$dir/task/src/u.lua"
for i in $(seq 1 30); do echo "local m$i = $i"; done >>"$dir/task/src/notes.lua"
for i in $(seq 1 20); do echo "-- step $i"; echo "local s$i = $i"; done >>"$dir/task/src/code.lua"
{ echo '-- plays at T1, T2 and T3 in rows R1 and R2'; echo '-- see Task 4 of the plan'; echo '-- as Review 2 asked'; echo 'local t = 1'; } >"$dir/task/src/t.lua"
own() {
  ! grep -q 'seed.lua\|o1.lua.* and src/o2\|v.lua' "$dir/out" || fail "$1 judged lines that the task did not write: $(cat "$dir/out")"
  ! grep -q 'src/notes.lua: ' "$dir/out" || fail "$1 counted comments that the task did not write: $(cat "$dir/out")"
  grep -q 'src/code.lua: 50% of the lines are comments' "$dir/out" || fail "$1 missed the comments that the task wrote: $(cat "$dir/out")"
  ! grep -q 'src/t.lua:1: ' "$dir/out" || fail "$1 took names of time points or rows for task numbers: $(cat "$dir/out")"
  for line in 2 3; do grep -q "src/t.lua:$line: " "$dir/out" || fail "$1 missed a comment that names a task or a review: $(cat "$dir/out")"; done
}
run_checks "$dir/task" "$repo"
own "the checks of a worker"
if command -v jscpd >/dev/null; then
  same 4 >>"$dir/task/src/t.lua"
  run_checks "$dir/task" "$repo"
  grep -q 'src/t.lua:.* and src/o[12].lua:\|src/o[12].lua:.* and src/t.lua:' "$dir/out" || fail "the copy check missed a copy that the task wrote: $(cat "$dir/out")"
fi
git -C "$dir/task" add -A && commit "$dir/task" task
git -C "$repo" worktree add -q --detach "$dir/review" scratchcrew/task
run_checks "$dir/review" "$repo" --base "$(git -C "$dir/review" rev-parse HEAD~1)"
own "the checks of a review"

# A comment that names a line of the checklist points to the plan. Only names that the task or its
# plan gives count, as C1 can also be a name of the project.
printf '%s\n' '-- C7: a second play makes a new row' '-- the note C4 in the scale of C' '-- C70 is a color' 'local c = 1 -- plain' >"$dir/task/src/names.lua"
"$scratchcrew" change "$dir/task" --repo "$repo" >"$dir/change.json"
python3 "$checks/comments.py" "$dir/task" "$dir/change.json" C7 C12 >"$dir/out"
grep -q 'src/names.lua:1: ' "$dir/out" || fail "the comment check missed the name of a checklist line: $(cat "$dir/out")"
! grep -q 'src/names.lua:[23]: ' "$dir/out" || fail "the comment check took another name for a checklist line: $(cat "$dir/out")"

# A checklist name in the code itself: the name of a test, a variable, a text that a script prints.
# A name inside another word is none.
printf '%s\n' 'fun `C12 movie is recorded under both ids`() {}' 'val colorC7x = "#C7C7C7"' 'val port = 8012' >"$dir/task/src/NamesTest.kt"
printf '%s\n' '#!/bin/sh' 'APP_C7="app-c7-$$"' 'echo "==> the configuration file (C12)"' 'echo "MAC70 and XC12"' >"$dir/task/src/names.sh"
"$scratchcrew" change "$dir/task" --repo "$repo" >"$dir/change.json"
python3 "$checks/comments.py" "$dir/task" "$dir/change.json" C7 C12 >"$dir/out"
for line in 'src/NamesTest.kt:1: a name or a text of the code holds C12' 'src/names.sh:2: a name or a text of the code holds C7' 'src/names.sh:3: a name or a text of the code holds C12'; do
  grep -qF "$line" "$dir/out" || fail "the comment check missed a checklist name in the code, $line: $(cat "$dir/out")"
done
! grep -qE 'src/NamesTest.kt:[23]: |src/names.sh:4: ' "$dir/out" || fail "the comment check took a part of another word for a checklist name: $(cat "$dir/out")"
python3 "$checks/comments.py" "$dir/task" "$dir/change.json" >"$dir/out"
! grep -q 'a name or a text' "$dir/out" || fail "without names of the plan, no code line is a finding: $(cat "$dir/out")"

echo "ok: the comment check and the copy check work"
