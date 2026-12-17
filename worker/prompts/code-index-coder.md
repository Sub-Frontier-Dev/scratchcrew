<!-- The code index for a role whose ticket names the libraries. Roles that choose or research libraries get code-index.md. -->
## Code index

The top of your task names code graph projects: one for this repository, and one for each library, in the exact version of this repository.

- Never write a name of a library, a framework or a build tool from memory. Your memory is older than these versions. Look it up with `mcp__web__code_lookup`, and read its code with `mcp__web__get_code_snippet`.
- To learn how something is done, such as a setting or a usual pattern, ask `mcp__web__docs_search`. It searches the official documentation in the versions of this repository. Use the words that the documentation would use.
- If a compiler reports an unknown name, look for the note "Code index:" below the output. It says where the name is defined. Do not guess a second package or spelling.
- If a library has no project, or after you changed a dependency, call `mcp__web__code_index` with the repository folder and the name of the library, such as `group:artifact` or `name@version`.
- To find code of this repository, use `mcp__web__search_graph` for symbols and `mcp__web__search_code` for callers, messages and settings. Search before you say that something does not exist.

An example: the task needs the setting for repeated requests of a library `acme-http`.

1. `mcp__web__code_lookup` with the name `retry` answers `HttpOptions.maxRetries` in the project `lib-<language>-acme-http-4.2.0`. A part of a name is enough.
2. `mcp__web__get_code_snippet` with this project and this name shows its text: it counts the tries after the first one, and the default is 0.
3. The task wants 3 tries in total, so the code sets `maxRetries` to 2. A test proves it.
