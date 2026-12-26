#!/usr/bin/env bash
# Tests scratchcrew plan check on plans without a model.
# Run it from any folder: worker/tests/plan-check.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=lib.sh
. "$(dirname "$(realpath "$0")")/lib.sh"

# The plan check, on plans without a model.
ticket() { # number, role line, depends
  printf '## Task %s: t\n\nRole: %s\nGoal: g (C1).\nRead first: r\nUse: u\nChange: create `src/a%s.x`.\nSteps:\n1. s\nAcceptance criteria:\n1. a\nCheck: `true`\nDepends on: %s\n\n' "$1" "$2" "$1" "$3"
}
printf -- '- [ ] C1 one\n- [ ] C2 two\n' >"$dir/checklist.md"
# A plan for a checklist lists the values that it chooses.
values() { printf '## Design\n\nPrecedent: none, a new product\nShape: one base and its parts.\nNew: none\n\n## Chosen values\n\nnone\n\n'; }
{ values; ticket 1 coder none; ticket 2 senior 'Task 1' | sed 's/^Use: u$/Constraints: c/'; } >"$dir/good.md"
sed -i 's/Goal: g (C1)./Goal: g (C1, C2)./' "$dir/good.md"
"$scratchcrew" plan check "$dir/good.md" "$dir/checklist.md" >"$dir/out" || fail "a good plan has errors: $(cat "$dir/out")"
{ values; ticket 1 coder none; ticket 2 coder 'Task 1'; } >"$dir/good2.md"
sed '/^## Chosen values$/,/^none$/d' "$dir/good2.md" >"$dir/no-values.md"
sed '/^## Design$/,/^New: none$/d' "$dir/good2.md" >"$dir/no-design.md"
sed 's/^New: none$/New:\n- a router: it is cleaner/' "$dir/good2.md" >"$dir/no-demand.md"
sed -i '0,/Goal: g (C1)./s//Goal: g (C1, C2)./' "$dir/good2.md"
"$scratchcrew" plan check "$dir/good2.md" "$dir/checklist.md" >"$dir/out" || fail "a good coder plan has errors: $(cat "$dir/out")"
expect() { # file, text of the finding
  status=0
  "$scratchcrew" plan check "$1" "$dir/checklist.md" >"$dir/out" || status=$?
  [ "$status" = 3 ] || fail "$1: exit status $status, not 3"
  grep -qF "$2" "$dir/out" || fail "$1: no finding '$2' in: $(cat "$dir/out")"
}
{ ticket 1 coder none; ticket 2 coder 'Task 1'; } | sed '0,/^Use: u$/{/^Use: u$/d}' >"$dir/no-use.md"
expect "$dir/no-use.md" 'Task 1: no `Use:` field'
{ ticket 1 coder 'Task 2'; ticket 2 coder 'Task 1'; } >"$dir/cycle.md"
expect "$dir/cycle.md" 'Task 1: `Depends on` names task 2, which is not an earlier task.'
{ ticket 1 coder none; ticket 2 coder 'Task 7'; } >"$dir/unknown.md"
expect "$dir/unknown.md" 'Task 2: `Depends on` names task 7, which does not exist.'
expect "$dir/unknown.md" 'Checklist line C2 is named nowhere in the plan.'
{ ticket 1 tester none; } >"$dir/role.md"
expect "$dir/role.md" 'Task 1: no `Role:` line'
printf '# Plan\n\nNo tasks.\n' >"$dir/empty.md"
expect "$dir/empty.md" 'no section `## Task N`'
expect "$dir/no-values.md" 'no section `## Chosen values`'
expect "$dir/no-design.md" 'no section `## Design`'
expect "$dir/no-demand.md" 'quotes no sentence of the specification that demands it'
{ ticket 1 coder none; } | sed 's/^1\. s$/1. a\n2. b\n3. c\n4. d\n5. e\n6. f/' >"$dir/long.md"
"$scratchcrew" plan check "$dir/long.md" >"$dir/out" || true
grep -q 'warning: Task 1: has 6 steps' "$dir/out" || fail "no warning for 6 steps: $(cat "$dir/out")"
{ ticket 1 coder none; } | sed '/^Check: /d' >"$dir/no-check.md"
"$scratchcrew" plan check "$dir/no-check.md" >"$dir/out" || true
grep -q 'warning: Task 1: no `Check:` line' "$dir/out" || fail "no warning for a ticket without a check: $(cat "$dir/out")"
# A dash after a field name, a code block with a key like a field name, paths and options in
# descriptions: none of them is an error or counts as a changed file.
{ values; ticket 1 coder none; ticket 2 coder 'Task 1'; } | sed -e 's/^Change: create `src\/a[0-9]*.x`.$/Change — create these:\n- create `src\/a.x` next to `src\/b.x`, built with `-Dmode=x.y`.\n\n`ci\/c.yml`:\n```yaml\nsteps:\n  - run: make `d\/e.x`\n```/' >"$dir/forms.md"
sed -i '0,/Goal: g (C1)./s//Goal: g (C1, C2)./' "$dir/forms.md"
"$scratchcrew" plan check "$dir/forms.md" "$dir/checklist.md" >"$dir/out" || fail "the forms of a good plan give errors: $(cat "$dir/out")"
! grep -q . <<<"$(grep -v '^- shape:' "$dir/out")" || fail "the forms of a good plan give findings: $(cat "$dir/out")"
# A plan whose tasks run one after another gets an error, and a wide plan does not.
{ ticket 1 coder none; for i in 2 3 4 5 6; do ticket "$i" coder "Task $((i - 1))"; done; } >"$dir/chain.md"
sed -i '0,/Goal: g (C1)./s//Goal: g (C1, C2)./' "$dir/chain.md"
expect "$dir/chain.md" 'The longest chain of `Depends on` has 6 of 6 tasks: 1 -> 2 -> 3 -> 4 -> 5 -> 6.'
{ values; ticket 1 senior none | sed 's/^Use: u$/Constraints: c/'; for i in 2 3 4 5 6 7; do ticket "$i" coder 'Task 1'; done; ticket 8 coder 'Tasks 2, 3, 4, 5, 6 and 7'; } >"$dir/wide.md"
sed -i '0,/Goal: g (C1)./s//Goal: g (C1, C2)./' "$dir/wide.md"
"$scratchcrew" plan check "$dir/wide.md" "$dir/checklist.md" >"$dir/out" || fail "a wide plan has errors: $(cat "$dir/out")"
grep -qF -- '- shape: 8 tasks in 3 levels of 1, 6, 1 tasks. Roles: coder 7, senior 1.' "$dir/out" || fail "no shape line: $(cat "$dir/out")"
# A senior ticket with many files and a coder ticket of the size L get warnings.
{ ticket 1 'senior, size L' none | sed 's/^Use: u$/Constraints: c/; s/^Change: create `src\/a[0-9]*.x`.$/Change:\n- `a\/1.x`\n- `a\/2.x`\n- `a\/3.x`\n- `a\/4.x`\n- `a\/5.x`\n- `a\/6.x`\n- `a\/7.x`\n- `a\/8.x`\n- `a\/9.x`/'; ticket 2 'coder, size L' 'Task 1'; } >"$dir/big.md"
"$scratchcrew" plan check "$dir/big.md" >"$dir/out" || true
grep -q 'warning: Task 1: a senior ticket that changes 9 files' "$dir/out" || fail "no warning for a large senior ticket: $(cat "$dir/out")"
grep -q 'warning: Task 2: the size L. A coder ticket has at most the size M' "$dir/out" || fail "no warning for a large coder ticket: $(cat "$dir/out")"
! grep -q 'Task 1: the size' "$dir/out" || fail "a senior ticket of the size L got a warning: $(cat "$dir/out")"
# A join names its group in `Joins`, and its `Depends on` names the same tasks.
{ cat "$dir/wide.md"; printf 'Joins: Tasks 2 and 9\n'; } >"$dir/joins.md"
expect "$dir/joins.md" 'Task 8: `Joins` names task 9, which its `Depends on` does not name.'
awk '/^```text/{on=1; next} /^```/{on=0} on' "$here/../skills/planning/SKILL.md" >"$dir/example.md"
printf '## Task 2: t\n\nRole: coder.\nGoal: g\nRead first: r\nUse: u\nChange: c\nSteps:\n1. s\nAcceptance criteria:\n1. a\nDepends on: none\n\n' | cat - "$dir/example.md" >"$dir/example2.md"
"$scratchcrew" plan check "$dir/example2.md" >"$dir/out" || fail "the example ticket of the planning skill has errors: $(cat "$dir/out")"
echo "ok: the plan check finds the errors and warnings of plans, and passes good ones"
