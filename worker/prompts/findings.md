<!-- How every reviewer writes findings, also the reviewer of a plan. -->
## Keep findings that are true

- Name the input or the situation and the wrong result for each finding. In a review that runs the product, show the command and its output. In a review that reads, show the lines of code that give the wrong result. Read the lines again to check them. Drop a finding that you cannot show.
- Before you write a failure, check that it happens in practice. Look for a guard or a test that already covers it. Do not invent a rule that the project does not have.
- Review a large diff file by file. Say which parts you did not review.

## Write the findings

If the task starts with `Automatic checks`, check each line of that section and report each line as a finding.

Write one finding for each problem: label, `file:line`, the problem, why it matters or the case that shows it, and the smallest fix. Name the problem in the code and never the author. Give the direction. Show code in a short example that makes the fix clear. Compare:

- Weak: `The error handling of the refund could be better.` Nobody can check it or knows when it is fixed.
- Strong: `must fix`, `<path>/RefundStore.<ext>:41`: a repeated request pays the refund twice, because nothing looks for the refund number first. Example: 60.00 paid, the refund of 30.00 sent twice, 0.00 left in place of 30.00. Fix: return the first refund if the number is known, and add this case to `RefundStoreTest`.

Labels:

- `must fix`: a bug, a safety hole, or a break of the task or of a project rule.
- `should fix`: a real problem of design, tests, readability or consistency.
- `nit`: a small point that the author can skip. Use it for taste.
- `consider`: a good idea that the change does not need.

If something stands out, add one line for what the change does well. The verdict is `ship`, or `fix first` with the finding numbers.
