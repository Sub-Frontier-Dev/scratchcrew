# Code index

The code index gives agents a code graph of your repository and of the libraries that it uses. A code graph is a database of classes, functions and calls. With it, an agent reads the signature of a library call in the exact version of the project. It does not write the call from memory.

The graphs come from [codebase-memory-mcp](https://github.com/DeusData/codebase-memory-mcp). For each language, a [provider](providers.md) finds the libraries and their sources.

## What it is good for

- Reading the signature of a library call at the version that the project uses.
- Finding where a type is defined, with its import line.
- Seeing who calls a function.
- Reading the standard library, the build tool and its plugins.

A graph saves tokens, but it does not replace reading code, text search or tests. The role prompts say this to the agents.

## Install and build

The index needs the graph program, version 0.12.2 or newer. Install the tested release:

```bash
scratchcrew graph install
```

It checks the SHA-256 of the download and puts the program into `~/.local/bin`. `scratchcrew` also finds the program on `PATH` or in `SCRATCHCREW_GRAPH_BIN`. `scratchcrew status` shows the version that it found.

Build the index in a repository:

```bash
scratchcrew index --build
```

The command prints the project names of the libraries. With `--build`, a provider can run the build tool of your repository, for example Gradle. This runs the build files of the project. Without `--build`, scratchcrew only reads files.

Build the index again after a change of a build file. scratchcrew does this before each worker starts, unless an index for the same files exists. See [what the start of a worker takes over](#what-the-start-of-a-worker-takes-over). A worker does it after a command that changed a build file. `scratchcrew run` and `scratchcrew take` do it when a change that they merge holds a build file.

### What the start of a worker takes over

A worker works in a new work tree. Its files are the files of your checkout, so scratchcrew builds no second index for them. The start of a worker takes over two things:

- The code graph. The worker reads the graph of your checkout while both folders hold the same files. scratchcrew compares the two folders with git before and after each answer. An answer names the files of the work tree, never those of your checkout. At the first lookup after the worker changed a file, or after your checkout changed, scratchcrew builds the graph of the work tree and answers from it. If that build takes longer than a lookup may wait, the answer says that the index is still being built. That is another answer than "nothing found".
- The list of libraries. The start takes the list that an earlier index of the repository made for the same build files with the same providers. A change of a build file in the work tree builds the list again.

If the graph of your checkout is older than its files, the first start builds it again. The starts beside it wait for that one build. A start does not wait for a whole build of the index of your checkout, such as `scratchcrew index`. It then builds its own graph.

A start builds its own index in these cases:

- Your checkout holds a change that is not staged, or a file that git does not track and that no `.gitignore` names.
- The work tree starts from other files than your checkout has. The copy of a reviewer is such a work tree, because it holds the change.
- A submodule of your checkout or of the work tree holds files.
- For the list: no earlier list fits the build files, or a build of now could make a better list. That is the case if a provider failed for the earlier list and no second build for the same build files failed in the same way, if it was made without the build tool while this start may run it, or if it was made while the [way to the web was closed](web-tools.md#when-the-web-does-not-answer) and that way is open now.

A library that had no sources when the list was made stays without them for the workers that take the list over. After you changed something outside the build files that brings sources, such as a new toolchain, run `scratchcrew index --build` in the repository. The next starts take that list.

The event log says for each start what it took over. See [Monitoring](monitoring.md).

A project can build in a container image of its own, so that the libraries lie in the image and not on your computer. For such a project, a provider can read the libraries out of the image. See [Libraries in the image of a build](providers.md#libraries-in-the-image-of-a-build).

## Look something up

| Command | Result |
|---|---|
| `scratchcrew find NAME` | The projects and files that define a type or an annotation, with the import line |
| `scratchcrew lookup NAME` | A search in all projects of the repository at once, in any case, and for a part of a name. Definitions come first, then text. |
| `scratchcrew artifacts WORD` | The exact names of the libraries that the platform of a Gradle or Maven build manages |

Agents get the same lookups as tools of the `scratchcrew` server: `code_lookup`, `code_find`, `code_show`, `code_callers` and `code_search`. `code_index` and `code_libraries` build and list projects. They never run a build tool.

Direct libraries and standard libraries are indexed at once. In the background, scratchcrew also indexes the libraries next to them, such as the `-spi` and `-common` modules of a framework extension, and the libraries that a direct library uses. A worker does not wait for this.

## Documentation

Code shows what a library can do. Its documentation shows how it is meant to be used. scratchcrew downloads the official documentation of the languages and direct libraries of a repository, splits it into sections and makes a search index of it. Agents ask it with the tool `docs_search`, and you can too:

```bash
scratchcrew docs "retry a failed request"
scratchcrew docs --library "react 18" "keep a value between two renders"
```

An answer shows the best sections with their address and their version. If the pages describe another version than the one that your project uses, the answer says so. `--section ID` prints one whole section.

A job in the background does the download, once for each version of a documentation. A project with two versions of a library can search both, or one of them with a version in `--library`. All versions of a documentation share one index. It holds a section that did not change between two versions only once, so a patch release takes almost no space. To run the job yourself, use `scratchcrew index --docs`. After that, a search needs no network, and no question leaves your computer, unless you switch on [context7](#context7).

An agent can also ask for something that your project does not use yet, such as a library that a plan could choose. It names it in `--library`, and scratchcrew fetches the documentation before it answers:

| Name | Meaning |
|---|---|
| `zod`, `io.javalin:javalin`, `react 18` | A library, as its package registry writes it, with or without a version. scratchcrew asks the registries of the languages of your project. |
| `npm:zod`, `python:redis` | The same in a certain registry: `npm`, `python`, `rust`, `go`, `maven` or `nuget`. |
| `postgresql`, `docker`, `bash` | A tool or a language that DevDocs has. |
| `https://github.com/OWNER/REPOSITORY@v1.2.3` | Any public repository, for a server or a tool that is no package. |

An answer waits at most 110 seconds for this. After that, the download goes on, and a later question finds it. The documentation then belongs to your repository like the others.

The pages come from the first source that has them:

1. [DevDocs](https://devdocs.io), an open collection of documentations, if it has the minor version that the project uses.
2. The repository of the library, at the tag of the version. Without such a tag, it is the newest state, and an answer says so. scratchcrew reads Markdown, AsciiDoc and reStructuredText, and the example code that a page takes from other files.
3. DevDocs in another version.
4. The Javadoc archive, for a Java library without sources.
5. The official website that the package names. Many websites describe only their newest version, and an answer says so.
6. The text at the top of the repository, or a short text in its documentation folder.

scratchcrew finds the pages of a website in its sitemap, in its files for language models (`llms.txt` and `llms-full.txt`), or through its links. If the website has pages for several versions, it takes those that fit your project. A website without versions is read again after 30 days, when a job next needs it. It reads at most 1500 pages, four at a time, and keeps to the `robots.txt` of the website. It cannot read a website that shows its text only with scripts.

The comments in the code stand next to the definitions in the code index, so there is no second index of them.

Most packages name their repository or their website. For the others, scratchcrew has a [list](../app/crates/docs/src/sources.toml). To add your own entries, write a file `docs.toml` in the same form into your settings folder, usually `~/.config/scratchcrew`. Your entries come first. An entry looks like this:

```toml
[[docs]]
for = ["npm:acme-shop"]
website = "https://docs.shop.example/guide/"
```

An address must not hold a user or a password. scratchcrew refuses such an entry, because it has no setting for the login of a website.

### context7

[context7](https://context7.com) is a service with the documentation of many libraries. scratchcrew can ask it about a library for which no other source has more than a short text. This is off by default, because a service of others then learns something about your project. You choose how much:

| `context7` | What scratchcrew does | What context7 learns |
|---|---|---|
| `"off"` | Nothing. | Nothing. |
| `"sites"` | It asks where the documentation is, and then reads that repository or website itself. | The names of these libraries. |
| `"full"` | It also asks for an answer if the index has nothing about a library that an agent names. The answer says that it comes from context7. | Also the questions about these libraries. |

```toml
[docs]
context7 = "sites"
```

Before scratchcrew sends a name, it checks that the public registry has this library. So the name of an internal package never goes to context7. The check itself sends the name to the registry, such as npm or Maven Central. For Go, scratchcrew sends nothing if `GOPRIVATE`, `GONOPROXY` or another module proxy is set.

context7 works without a key, but then it allows only a small number of requests. With a key in the variable `CONTEXT7_API_KEY`, it allows more. scratchcrew keeps each answer for 30 days, so it asks a question only once. Workers never get the key.

### What a search finds

The search looks for words, not for their meaning. A question with the words of the documentation finds more than one with other words.

## Add a library or a source repository

An agent can ask for any library by the name of its package registry, with or without a version:

```bash
scratchcrew index --library io.quarkus:quarkus-smallrye-openapi-deployment
```

If the build does not use the library, or has only its signatures, the provider gets it from its registry. Without a version, it takes the version of the repository, such as a lock file or a platform. Else it takes the newest stable version. A provider downloads source packages. It never runs code of a package.

With `--json`, the command prints what became of each library in place of the text: one JSON object with an entry for each name. Its `outcome` is `held` with the projects, `not_here` with the reason when no sources of it are on your computer, or `failed` with the reason. The notes of the workers read it.

Some code is not a package, such as the server whose HTTP API your client calls. Index its source repository at a tag, a branch or a commit:

```bash
scratchcrew index --source https://github.com/OWNER/REPOSITORY@v1.2.3
```

The tool `code_index` does the same with the argument `source`. For a large repository, `--folder PATH` indexes one folder of it. A short commit hash does not work as a ref. Give the full hash.

A lookup searches at most one ref of each source, so that its answer never comes from a version that your repository does not use. The first ref that your repository indexes is the one that counts. Move to a new ref for good with `--upgrade`. A source that another repository on this computer indexed stays out of the lookups of your repository, until your repository indexes it too.

Source repositories are safe to read:

- Only `https` addresses work, and the host must have public addresses only.
- Git runs without your settings and passwords, so a private repository fails.
- scratchcrew never runs code of the repository. The copy leaves out `.git`, `node_modules`, `vendor`, binary files, large files and links.
- Each git command and each copy has a time and size limit.

## Clean up

Each version of a library and each ref of a source is a project of its own, with a copy of its files in `~/.cache/scratchcrew`. The index grows over time.

```bash
scratchcrew clean                          # list the projects, their size and their users
scratchcrew clean --unused --dry-run       # say what --unused would remove
scratchcrew clean --unused                 # remove what no repository uses
scratchcrew clean --library io.quarkus:quarkus-core:3.38.0
scratchcrew clean --source https://github.com/OWNER/REPOSITORY@v1.2.3
```

Without a version or a ref, `--library` and `--source` mean all of them. A library that a repository still lists stays, unless you add `--force`. `scratchcrew clean` removes only projects that scratchcrew made. A graph that you made yourself stays.

After you upgrade a framework, run `scratchcrew index` in the repository first. Then `scratchcrew clean --unused` removes the old versions. This also removes documentation that no repository uses.

## During a task

Small models often do not ask the index by themselves. So a hook, `scratchcrew hook after-tool`, adds notes after tool calls of a worker. It needs no request from the model:

- After a command that changed a build file, it builds the index again and names the new library projects.
- If a command reports an unknown type, it runs `scratchcrew find` and adds the answer.
- The first time that a worker reads a library by hand, such as with a decompiler or in the folder of downloaded dependencies, the command does not run. The worker gets the project to use instead, and the note that the same command runs if it sends it again. The index cannot answer every question, for example one about a file of a library that is no code.
- If the index cannot answer for such a command, the command runs at once. The index cannot answer in two cases. The library of the command could not come into the index, for example because its source cannot be downloaded. Or the command names no library, and the index holds no library of the repository apart from a standard library.
- After such a command has run, a note names the project to use instead. A library that is not in the index yet comes into it then. If that takes more than a few seconds, the worker goes on, and a later note names the project, or says that the library did not come into the index.
- A note that says that a library did not come into the index tells the worker to read its files by hand only if they can be on your computer. If no sources of the library are on your computer, for example because they lie only in the image of a build that cannot be read, the note says so and names the reason. It then names the documentation search and the package registry as the ways that are left.
- If a command downloads library code, it names the `code_index` call that replaces the download.

The same note appears when a worker downloads library code through `web_fetch`. With the optional [web cache](web-tools.md#the-web-cache), a script that downloads library code gets a refusal that names the same call.

## What the index covers

| Language | In the list of the build | On request, from the registry |
|---|---|---|
| Java, Kotlin | Compile and run time libraries, build plugins, the JDK, the API of Gradle or Maven | Maven Central, Google, the Gradle plugin portal, and the repositories of the build files |
| JavaScript, TypeScript | Installed packages, the types of TypeScript | The npm registry |
| Python | Packages of `.venv` in the repository, else the packages that pip of the build reports | PyPI |
| Rust | Crates of `Cargo.lock`, the standard library | crates.io |
| Go | Modules of `go.mod` in the module cache, the standard library | The module proxy |
| C#, F# | Packages of `project.assets.json`, decompiled | nuget.org, decompiled |

Where a library has no sources, a provider writes signature files. They show the public classes and functions without bodies or comments. A new language needs one new provider. See the [provider contract](providers.md).

## Who gets which tools

The planner, the senior, the reviewers and the researchers get all code tools. The coder and the frontend worker get the ones that find and read code, and not those that list projects or query the structure of a graph. The scout gets four short tools and `code_lookup`. The researcher gets none, because it works on the web. The file [roles.toml](../worker/prompts/roles.toml) sets this with the entry `code`.

A worker sees the code index of its own repository only.

## Limits

- Do not give library questions to a very small model. The `code-researcher` is the role for them.
- The graph can miss code. Where a part of a file does not parse, its definitions and calls can be missing. An answer that depends on such a file names the file and the lines, so that the agent reads them. Signature files are the exception: they are declarations without bodies, which are in the graph, and they get no such note.
- In TypeScript type files, the methods of an interface are not separate entries. Find the interface, then search its text.
- Decompiled and signature files show no comments.
- Private package registries do not work, unless a variable names one.
- A repository that moved to a new address fails, because git follows no redirect.
- Copies of source repositories stay until you run `scratchcrew clean`.
- For a worker, the build tool runs in the sandbox of that worker, with the settings of its role, such as the container service. If you run `scratchcrew index --build` yourself, it runs as your user, like any build that you start by hand.
- The graph program needs much memory for a large folder, such as a standard library or a whole source repository. Large jobs wait for a free slot, and the program runs under a memory limit. `SCRATCHCREW_INDEX_BIG_JOBS` and `SCRATCHCREW_INDEX_MEMORY_MB` change both. See [configuration](configuration.md#environment-variables).
- The `go` and `dotnet` providers ran only on small sample projects.

## Turn it off

Set `SCRATCHCREW_INDEX=0`. Then scratchcrew builds no index, and no worker gets one. Set `SCRATCHCREW_BUILD=0` to let the providers read files only and never run a build tool.
