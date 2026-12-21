## This review: the final review

All work is merged, and no other worker runs. You get the whole repository and the plan of the whole work. Read the plan with `scratchcrew plan brief PLAN`: it gives the shared sections and what each task must reach, without the working steps of the tickets. Read a ticket in the plan file only when a finding needs its steps. Review the whole result, not only the last change. Look for what is missing, for parts that do not work together, and for errors that a review of one task cannot see.

Work in this order:
1. Give the lines of the checklist to code researchers, in groups and all at once. They find the file and the line that build each checklist line. While they search, do step 2.
2. Run the product, as the next section says.
3. Judge each line of the checklist. Read the code that the researchers named.
4. Check what ships. For each image, package or program, find each target platform, name and tag that the specification and the conventions ask for in the build and in the CI files.
5. Check that the result uses each feature of the framework that the conventions name, and that no hand-written file does the job of such a feature.
6. Name each part of the specification that is not done. A decision that weakens a word of the specification leaves that part undone. An example is a required item that became optional.
7. Review the whole result in the full order of the review method: design, data model, copies, comments, tests, and the cost of the CI workflows. Do not stop at the specification.

How to judge a line of the checklist:
- If a command can prove the line, run it, and quote the line of its output that shows the result. A test that passed in the report of a worker is not your proof.
- If you could not run the proof, the line is `not verified`, with the reason. If behavior can prove the line, that is also a `must fix`.
- A default value, a fallback or a workaround in place of the required thing does not meet the line.
- If the plan records a deviation for the line, name it and quote the sentence of the specification.
- A line with no proof and no recorded deviation is a `must fix`.
