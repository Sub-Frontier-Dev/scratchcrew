## Design

Precedent: none. The program is a new product.
Shape: a package `wcount` with one function that counts the words, and a command line that calls the function.
New: none

## Chosen values

none

## Task 1: Counting function

Role: senior, size M. It sets up the project and the function that the other tasks use.
Goal: `wcount/counting.py` has `top_words(text, limit)`, and `python3 -m unittest` runs its tests.
Read first: `goal.md`.
Constraints: Python standard library only. Do not write the command line.
Acceptance criteria:
1. `top_words("The the THE b a", 10)` returns `[("the", 3), ("a", 1), ("b", 1)]` (checklist C2, C3).
2. `top_words` returns at most `limit` pairs (checklist C1, C4).
3. `python3 -m unittest` passes with at least 3 tests.
Check: `python3 -m unittest`
Depends on: none.

## Task 2: Command line

Role: coder, size S. One small file that calls the function of task 1.
Goal: `python3 -m wcount FILE` prints the words, and `--top N` sets how many.
Read first: `wcount/counting.py`.
Use: `argparse` and `sys` from the standard library, and `top_words` of task 1.
Change: create `wcount/__main__.py` with `main(argv: list[str]) -> int`, and `tests/test_cli.py`.
Steps:
1. Read `wcount/counting.py`.
2. Write `main`: parse `FILE` and `--top N` (default 10), read the file, print each pair as `COUNT WORD`.
3. If the file does not exist, print a message to standard error and return 2.
4. Write the tests: a file with five words, `--top 2`, and a missing file.
Example: for a file that holds `b a a`, the output is `2 a` and `1 b`.
Acceptance criteria:
1. `python3 -m wcount sample.txt` prints at most ten lines of the form `COUNT WORD` (checklist C1).
2. `--top 2` prints two lines (checklist C4).
3. `python3 -m wcount missing.txt` exits with status 2 and prints to standard error (checklist C5).
Check: `python3 -m unittest tests.test_cli`
Depends on: Task 1.

## Task 3: Readme

Role: coder, size S. One short document. It does not need the command line code.
User documentation: yes
Goal: `README.md` shows how to run `wcount` and how to run its tests.
Read first: `goal.md`.
Use: Markdown.
Change: create `README.md`.
Steps:
1. Read `goal.md`.
2. Write the usage, with one example file and the output of `python3 -m wcount --top 2 sample.txt`.
3. Write how to run `python3 -m unittest`.
Example: the usage section shows `python3 -m wcount --top 2 sample.txt` and two output lines.
Acceptance criteria:
1. The README holds the command `python3 -m wcount` and the command `python3 -m unittest`.
Check: `grep -q 'python3 -m wcount' README.md && grep -q 'python3 -m unittest' README.md`
Depends on: Task 1.
