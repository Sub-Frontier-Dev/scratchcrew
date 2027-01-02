<!-- The descriptions of the web tools and the code index tools, the descriptions of their arguments, and the
short answers of the tool server. Each part starts with a comment line that names it, and takes the values in
braces. User: the tool server (app/crates/serve/src/lib.rs). -->
<!-- part tool-and-the-browser-did-not -->
{REASON}, and the browser did not help: {E}
<!-- part tool-host-challenged -->
this site recently showed a challenge that did not clear. A person must solve it at {VIEWER} before web_fetch can read it again. Use search results and other sources for now.
<!-- part tool-give-library-or-source-not -->
give library or source, not both
<!-- part tool-is-not-a-work-tree -->
{DISPLAY} is not a work tree of the repository of this worker
<!-- part tool-this-repository-has-no-index -->
this repository has no index yet. Call code_index.
<!-- part tool-cut-here-ask-for-less -->
(cut here, ask for less)
<!-- part tool-nothing-in-code-lookup-searches -->
Nothing in {PROJECT}. code_lookup searches all projects of the repository at once.
<!-- part tool-give-question-what-you-want -->
give question: what you want to know, in plain words
<!-- part tool-the-graph-program-does-not -->
The graph program does not know this project. It may not be indexed yet.
<!-- part tool-give-repo-the-full-path -->
give repo: the full path of a folder in the repository
<!-- part tool-find-a-class-function-or -->
Find a class, function or annotation in all code graph projects of your repository at once: its libraries first, then the repository. Any case, and a part of the name is enough. Gives the project, the file and the import line.
<!-- part tool-a-name-such-as-quarkustest -->
a name such as QuarkusTest, without package
<!-- part tool-full-path-of-a-folder -->
full path of a folder in the repository, to search its own project too
<!-- part tool-search-the-official-documentation-of -->
Search the official documentation of the languages and libraries of your repository, in their versions. Good for how something is done: guides, settings and examples. For the exact signature of a name, use code_lookup.
<!-- part tool-what-you-want-to-know -->
what you want to know, with the words that the documentation would use, such as: retry a failed payment request
<!-- part tool-only-the-documentation-of-this -->
only the documentation of this library, language or tool, such as python or react. Add the version if the project uses several: react 18. One that the project does not use works too, such as postgresql, npm:zod, com.google.guava:guava or https://github.com/owner/repository@v1.2.3. Its first question can take two minutes
<!-- part tool-the-id-of-a-section -->
the id of a section from an earlier answer, to read all of it. Then no question is needed.
<!-- part tool-full-path-of-a-folder-2 -->
full path of a folder in the repository. A worker does not need it.
<!-- part tool-find-classes-and-functions-in -->
Find classes and functions in a code graph project, with signatures.
<!-- part tool-name-or-regular-expression -->
name or regular expression
<!-- part tool-show-the-source-of-one -->
Show the source of one class or function.
<!-- part tool-full-name-from-code-find -->
full name from code_find
<!-- part tool-show-who-calls-a-function -->
Show who calls a function and what it calls.
<!-- part tool-find-text-in-the-files -->
Find text in the files of a code graph project.
<!-- part tool-search-the-web-returns-numbered -->
Search the web. Returns numbered results with title, address and a short text.
<!-- part tool-to-default -->
1 to 20, default 8
<!-- part tool-for-example-en-or-de -->
for example en or de
<!-- part tool-read-one-web-page-as -->
Read one web page as Markdown. Uses a real browser by itself when the site needs one. If you look for one name on a long page, set find. A file, such as source code, comes with line numbers: read a part of it with offset and limit.
<!-- part tool-full-address-with-http-or -->
full address with http or https
<!-- part tool-character-to-start-at-for -->
character to start at, for long pages
<!-- part tool-show-only-the-places-with -->
show only the places with this word or phrase, with their positions
<!-- part tool-first-line-from-the-answer -->
first line, from 1. The answer then numbers its lines
<!-- part tool-list-the-code-graph-projects -->
List the code graph projects of a repository and of its libraries.
<!-- part tool-full-path-of-a-folder-3 -->
full path of a folder in the repository
<!-- part tool-build-the-code-graphs-of -->
Build the code graphs of a repository again. With library, also index that library or standard library. A library that the build does not use, or has only as signatures, comes from its package registry. With source, index a public source repository at a tag, branch or commit as its own project, for example a server or tool that is not a package.
<!-- part tool-full-path-of-a-folder-4 -->
full path of a folder in the repository. Not needed with source.
<!-- part tool-name-as-in-its-registry -->
name as in its package registry or lock file, version optional, such as serde@1.0.200, owner/package@2.1.0 or group:artifact:1.4.0. The project name of a library of the build works too, such as that of a standard library
<!-- part tool-https-address-of-a-public -->
https address of a public git repository, ref optional: https://github.com/owner/repo@v1.2.3. Without a ref, the default branch.
<!-- part tool-with-source-one-folder-of -->
with source: one folder of the repository, such as core/runtime. A large repository is indexed one folder at a time.
<!-- part tool-with-source-the-repository-moves -->
with source: the repository moves to this ref for good, so code_lookup searches it in place of the ref that the repository used before. Without it, the first ref that the repository indexed stays the one that code_lookup searches.
<!-- part tool-web-tools-and-the-code -->
Web tools and the code index. Use web_search to find pages and web_fetch to read them. Use the browser tools only to click or type on a page. Use code_libraries and code_index for the code graphs of a repository and its libraries.
