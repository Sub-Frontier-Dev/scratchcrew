<!-- The notes of the code index after a tool call of a worker of crewhand. Each part starts with a
comment line that names it, and takes the values in braces. User: scratchcrew hook after-tool
(app/crates/index/src/index/notes.rs). -->
<!-- part how -->
To find a name, call mcp__web__code_lookup with the name. It searches all projects at once. Then read it with mcp__web__get_code_snippet, or with mcp__web__code_show if you have that tool in its place.
<!-- part order -->
Code index first. This command reads a library by hand. Find the name with mcp__web__code_lookup, then read it with mcp__web__get_code_snippet. A library without a project, or with only signatures, comes into the index with mcp__web__code_index, this folder and its registry name, such as group:artifact. Only if that fails, read the source package of that version with text tools. Decompile only as the last resort, and say why in your report.
<!-- part rebuilt -->
The build files changed, so the code index was built again.
{LINES}
{HOW}
<!-- part hand-first -->
Code index first. This command reads a library by hand, so it did not run. {NOTES}
{HOW} A library without a project comes into the index with mcp__web__code_index, this folder and its registry name, such as group:artifact. If the index cannot answer your question, send the same command again: it runs then.
<!-- part library-coming -->
Code index: the library {LIBRARY} comes into the index now. A later note names its project. Do not read its files by hand until then. {HOW}
<!-- part library -->
Code index: use the project {PROJECT} for the library {LIBRARY}, not the files. {HOW}
<!-- part library-unheld -->
Code index: the library {LIBRARY} did not come into the index, so the index cannot answer for it. Read its files by hand.
<!-- part library-not-here -->
Code index: the library {LIBRARY} did not come into the index, and scratchcrew finds no sources of it on this computer: {REASON}. So a read of its files by hand finds none here either. Look up its API with mcp__web__docs_search. While the way to the web is open, mcp__web__code_index with this folder and its registry name brings it from its package registry.
