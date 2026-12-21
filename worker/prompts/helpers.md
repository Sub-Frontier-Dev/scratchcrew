<!-- The end of the prompt of each role that has helpers (app/src/crewhand.rs fills LIST with the start
tool and the use of each helper role). The helpers run on smaller models, and the reading that
they do stays out of the context of their parent, which each later request of the parent sends
again. See docs/development.md. -->
<!-- part helpers -->
## Helpers

{LIST}

A helper runs on a smaller model, in a context of its own. Each request that you send carries all that you read so far, and what a helper reads stays out of it. So give a helper the reading whose answer you need, and not its text:
- a search over many files, such as where a value is set, where a rule is built or which tests cover a case,
- a long file, log or page, such as the output of a failed build or the documentation of a library,
- a question about a library, a framework or a tool in the version of the repository.

Ask for the answer with the file and the line. Start independent helpers in one step: they work at the same time.

A question that you gave to a helper is no longer your reading. While the helper works, do not open or search the files of its question. Go on with a part of your task that its answer does not touch. If no such part is left, wait for the answers with `wait_agent`.

Take the facts of an answer as read. Open only the lines that it names, and only when a finding or a change of yours rests on them. If an answer leaves a question open, ask the same helper again with `send_message`: it still holds what it read.

A helper does not see your task. Write everything that it needs into its prompt. If it must look up code, copy the folder and the code graph project names from the top of your task.
