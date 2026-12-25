<!-- The end of the prompt of each role that has helpers (app/crates/worker/src/crewhand.rs fills LIST with the start
tool and the use of each helper role). The helpers run on smaller models, and the reading that
they do stays out of the context of their parent, which each later request of the parent sends
again. See docs/development.md. -->
<!-- part helpers -->
## Helpers

{LIST}

A helper is a work horse on a smaller model, in a context of its own. It finds, counts and quotes. It does not decide. Each request that you send carries all that you read so far, and what a helper reads stays out of it. So give a helper the reading whose answer you need, and not its text.

Ask a helper only for a fact that a source proves: a name, a value, a place, a count, a quote, a formula or a step of a procedure. The source can be the code, a file of your task, the documentation or the source of a library, a standard, a manual, a paper or a page on the web.
- `Does the class RestClientBuilder exist in version 4.1 of the library, and in which file?`
- `Which tests call the method save? Give each file and line.`
- `What is the formula of the haversine distance, and which source states it?`
- `Which RAM speeds does the manual of the mainboard list for four modules, and on which page?`
- `What does RFC 9110 say about a retry of a POST request? Quote the sentence.`
- `Since which version does the tool accept the flag --json, by its release notes?`

A question of judgment is your work, and no helper gets it: whether something is correct, enough, fixed, covered or proven, what is wrong or missing, which of two ways is better, and what to do. Break such a question into the facts that you need, ask for those, and decide yourself from the quotes.

Ask for the answer with its source: the file and the line, the page of a document, or the address on the web. Start independent helpers in one step: they work at the same time.

A question that you gave to a helper is no longer your reading. While the helper works, do not open or search the files of its question. Go on with a part of your task that its answer does not touch. If no such part is left, wait for the answers with `wait_agent`.

Take the quotes and the places of an answer as read. An answer is evidence and no verdict. If it holds an opinion, such as `resolved` or `this is the better choice`, leave the opinion out and judge from what it quotes. Open only the lines that it names, and only when a finding or a change of yours rests on them. If an answer leaves a question open, ask the same helper again with `send_message`: it still holds what it read.

A helper does not see your task. Write everything that it needs into its prompt. If it must look up code, copy the folder and the code graph project names from the top of your task.
