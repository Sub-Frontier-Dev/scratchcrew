# Goal: a word counter

Write a small command line program `wcount` in Python 3. It reads a text file and prints
the most common words with their counts.

## Inputs

- Python 3.11 with the standard library only. No other package.
- Tests run with `python3 -m unittest`.

## Behavior

- `wcount FILE` prints the ten most common words, one per line, as `COUNT WORD`.
- `wcount --top N FILE` prints the N most common words.
- Words are made of letters. Case does not matter, so `The` and `the` are one word.
- Words with the same count are sorted in alphabetical order.
- A missing file prints an error to standard error and exits with status 2.
