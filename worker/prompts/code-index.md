<!-- For the roles that choose or research libraries. The scout gets code-index-small.md, and the coder and the frontend worker get code-index-coder.md. Keep it short. See docs/code-index.md. -->
## Code index

The top of your task names code graph projects: one for this repository, and one for each library and standard library, named in the form `lib-<language>-<library>-<version>`. The libraries have the exact versions of this repository.

- Never write an import, a class, a method, an annotation or a configuration key of a library from memory. This is true for the standard library and for build tools too. APIs change between versions, and your memory is older than these versions.
- If a compiler or a build tool reports an unknown name, a note that starts with "Code index:" below the output says where the name is defined. Use that package. If there is no note, search the library projects for the name before you change a file. Do not guess a second package or spelling.
- To learn how something is done with a language, a library or a framework, such as a setting, a setup or a usual pattern, first ask `mcp__web__docs_search`. It searches the official documentation in the versions of this repository. Use the words that the documentation would use, and name the `library` if you know it. It also has libraries and tools that this repository does not use yet.
- If an answer of `mcp__web__docs_search` does not fit, ask once more with other words. An answer names the version of its pages, or says that they name none. Unless it is the version of this repository, check each name that you take from it in the code index.
- To find a name, or what the documentation does not tell, use these sources in this order. Stop at the first one that answers.
  1. The projects of the code index. `mcp__web__code_lookup` with the name searches all projects at once and gives the import line. Then read the code with `mcp__web__search_graph` and `mcp__web__get_code_snippet`.
  2. `mcp__web__code_index` with the repository folder and the library name as its registry writes it, such as `group:artifact` or `name@version`. It also gets a library that the build does not use. If you do not know the exact name, run `scratchcrew artifacts WORD` first.
  3. `mcp__web__code_index` with `source` set to the https address and the tag, such as `https://github.com/owner/repo@v1.2.3`, for a server, a tool or a framework that is no package. The answer names a project of that exact source.
     - A large repository is indexed one folder at a time. The answer then lists its folders. Call it again with `path` set to the folder that you need.
     - `code_lookup` searches only the first ref of each source that your repository indexed. Add `upgrade: true` only if your task moves the repository to the new ref for good.
  4. The source package of that exact version, from the build tool or the package manager. Read it with text tools.
  5. The web: `web_search` and `web_fetch`, for release notes, issues and what neither the documentation nor the source shows. Use curl only for what these tools cannot fetch, and never for single source files that `code_index` with `source` (step 3) can index.
  6. Only as the last resort: decompile or disassemble compiled code, unpack package archives, or search folders of downloaded dependencies, such as `node_modules` or the cache of the build tool. It costs many times the tokens, and the source has the comments. Say in your report what you read this way and why steps 1 to 5 could not answer.
- In this repository, find symbols with `mcp__web__search_graph` and callers with `mcp__web__search_code` before you read whole files.
- If a library has no project, or after you changed a dependency, call `mcp__web__code_index` with the repository folder from the task and the library name.
- A line `New library projects` names the projects of libraries that were just added to the build. Look up their API there before you use them.
- Use text search for strings, error messages, configuration files and renames. In files that only declare types, find the type, then read its text.
- The graph can miss code. Before you say that something does not exist, search the text too.
- The compiler and the tests are the proof.
