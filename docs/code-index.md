# Code index

The code index gives agents a code graph of your repository and of the libraries that it uses. A code graph is a database of classes, functions and calls. With it, an agent reads the signature of a library call in the exact version that the project uses, so it does not write the call from memory.

The graphs come from [codebase-memory-mcp](https://github.com/DeusData/codebase-memory-mcp). For each language, a [provider](providers.md) finds the libraries and their sources.

## What it is good for

With the code index, an agent can:

- Read the signature of a library call at the version that the project uses.
- Find where a type is defined, with its import line.
- See who calls a function.
- Read the standard library, the build tool and its plugins.

A graph saves tokens, but it does not replace reading code, text search or tests. The prompts of the roles say this to the agents.

## Install and build

The index needs codebase-memory-mcp in version 0.12.2 or newer. This document calls it the graph program. To install the release that scratchcrew was tested with, run:

```bash
scratchcrew graph install
```

The command compares the SHA-256 of the download with the one that the release names, and puts the program into `~/.local/bin`. `scratchcrew` looks for the program in `SCRATCHCREW_GRAPH_BIN` first, then on `PATH`, then in that folder. `scratchcrew status` shows the version that it found.

To build the index, run this command in a repository:

```bash
scratchcrew index --build
```

In the graph program, each repository and each library is a project with a name. The command prints the names of the library projects. With `--build`, a provider can run the build tool of your repository, for example Gradle. This runs the build files of the project. Without `--build`, scratchcrew reads files and never runs the build tool.

After a change of a build file, scratchcrew builds the index again at these times:

- Before each worker starts, unless an index for the same files exists. See [what the start of a worker takes over](#what-the-start-of-a-worker-takes-over).
- During the work of a worker, after a command that changed a build file or a file that a library is made from, such as a patch. The same holds if the code then uses a library from outside that no build file names, such as a system library of C.
- In `scratchcrew run` and `scratchcrew take`, if the change that they bring into the repository holds a build file, a file that a library is made from, or code that uses such a library for the first time.

If you change a build file yourself, you can also run the command again.

### What the start of a worker takes over

A worker works in a new work tree. Its files are the files of your checkout, which is the folder of the repository that you work in. So scratchcrew does not build the same index twice. The start of a worker takes over the code graph and the list of libraries.

The worker reads the graph of your checkout while both folders hold the same files. scratchcrew compares the two folders with git before and after each answer. An answer names the files of the work tree, never those of your checkout. After the worker changes a file, or after your checkout changes, the next lookup builds the graph of the work tree and answers from it. If that build takes longer than a lookup can wait, the answer says that the index is still being built. That is another answer than "nothing found".

The list of libraries comes from an earlier index of the repository, which scratchcrew made for the same build files with the same providers. If a build file in the work tree changes, scratchcrew builds the list again. It also builds the list for each work tree if the lock file of the project does not say which content a package has, such as a package from a folder outside of the repository. Another work tree can then have other code of that package. The same holds for a Lua project with installed rocks, because LuaRocks does not note where a rock came from. The list of a worker then has the rocks of its own work tree and those of `~/.luarocks`. A worker can still ask for another rock by its name.

You or a worker can also edit an installed package of npm, Python or Composer, for example to find a fault. A patch of the project can do the same. The edited package then gets a version of its own with a mark of its content, and no other work tree reads it. scratchcrew sees an edit in these ways:

- For Python, the installation notes a checksum of each file. A file with another checksum or a missing file is an edit.
- For npm and Composer, a file with source code that is newer than the installation is an edit. A native module that was compiled later is none.
- A patch file of patch-package names its package.
- If the installed packages are in your commits, the times of their files say nothing, because Git writes all files of a checkout at once. Each of these packages always has a mark of its content, so each work tree has its own list.

Some projects have versions that only a build tool can tell, such as those of Gradle, Maven, .NET and some projects of Python. A work tree without a build of its own takes the libraries of the last build of the repository. If its build files changed since that build, the list and the answers of a lookup say which libraries can have another version. They also name the version that the project wants, if a build file of .NET or a lock file or a requirements file of Python names exactly one. A value that each build writes into a build file, such as a build number, does not count as a change. Another value in the same line counts. If a build changes a value that `scratchcrew` does not know as such a value yet, `scratchcrew` runs the build a second time. So it can tell the value from an edit that you make while the build runs. A build that adds lines to a build file, or removes some, runs twice each time.

A work tree can also have an installation or a lock file that is older than an edit of its build files, for example a `node_modules` folder after a change of `package.json`. The index then keeps the libraries that are installed or locked, because these are the ones on the disk. The list and the answers of a lookup name each library whose version the build files no longer allow. `scratchcrew` compares the versions and not the times of the files, so a comment in a build file, or a range that still allows the version, gives no such hint. A range that a program computes, that has a condition, or that `scratchcrew` cannot read gives no hint either. If several files ask for one library, there is a hint only if none of them allows the version. For Python, a request that stands only in a group without a lock file, or only in a file such as `requirements-dev.txt`, gives no hint, because an installation often leaves these out. To get rid of the hint, install the libraries with the package manager of the project and run `scratchcrew index`.

scratchcrew looks only at the files of the work tree. A project can include a build from another folder, such as with `includeBuild("../rules")` in Gradle. A change there does not ask for a new list. Run `scratchcrew index --build` after such a change.

If Gradle or Maven does not get a library, the list names the library with the reason, for example that no repository has it. A later build of the index tries again after some minutes, and `scratchcrew index --build` tries again at once. If one server gives no answer, such as the server of a company without its VPN, only the libraries that no other server has are missing. If the build gets no library at all, for example because no server answers, it counts as failed. Other work trees then keep the libraries of the last build that worked.

If the new work tree does not have such a package or rock yet, scratchcrew takes over the other libraries of the earlier list, and only that one is missing. An installation in the work tree changes no build file, so the package stays missing until the next build of the index, such as `scratchcrew index`. A worker can ask for the package by its name before that.

If the graph of your checkout is older than its files, the first start builds it again, and the starts beside it wait for that one build. If a whole build of the index of your checkout runs, such as `scratchcrew index`, a start does not wait for it. It builds its own graph.

A start also builds its own graph in these cases:

- Your checkout holds a change that is not staged, or a file that git does not track and that no `.gitignore` names.
- The work tree starts from other files than your checkout has. The copy of a reviewer is such a work tree, because it holds the change.
- A submodule of your checkout or of the work tree holds files.

A start builds its own list of libraries if no earlier list fits the build files, or if a new build can make a better list than the earlier one. That is the case if one of these statements is true:

- A provider failed for the earlier list, and no second build for the same build files failed in the same way.
- scratchcrew made the earlier list without the build tool, and this start can run it.
- scratchcrew made the earlier list while the [way to the web was closed](web-tools.md#when-the-web-does-not-answer), and that way is open now.
- The cache no longer holds a library of the earlier list.
- The code of the work tree uses a name from outside that no build file names and that the earlier list does not cover, such as the header of a system library of C.

If a library had no sources when scratchcrew made the list, it stays without them for the workers that take the list over. If you change something outside the build files that brings sources, such as a new toolchain, run `scratchcrew index --build` in the repository. The next starts take that list.

The event log says for each start what it took over. See [Monitoring](monitoring.md).

A project can build in a container image of its own, so that the libraries lie in the image and not on your computer. For such a project, a provider can read the libraries from the image. See [Libraries in the image of a build](providers.md#libraries-in-the-image-of-a-build).

## Look something up

| Command | Result |
|---|---|
| `scratchcrew find NAME` | The projects and files that define a type or an annotation, with the import line |
| `scratchcrew lookup NAME` | The places of a name in all projects of the repository. A part of the name is enough, and capital letters do not matter. Definitions come first, then text. |
| `scratchcrew artifacts WORD` | The exact names of the libraries that the platform of a Gradle or Maven build manages |

Agents get lookups as tools of the `scratchcrew` server. `code_lookup` gives the same as `scratchcrew lookup`. The [role](#who-gets-which-tools) decides whether an agent also gets the tools of the graph program or, in their place, the short tools `code_find`, `code_show`, `code_callers` and `code_search`. `code_index` builds projects and `code_libraries` lists them. They never run a build tool.

A direct library is one that the project itself names. scratchcrew indexes the direct libraries and the standard libraries at once. Then a job in the background goes on. It first indexes the libraries that [another library brings](#libraries-that-bring-others), and then the libraries next to the direct ones, such as the `-spi` and `-common` modules of a framework extension, and the libraries that a direct library uses. A worker does not wait for this.

### Libraries that bring others

A project often names one library and uses the code of others through it. A library brings the libraries whose names it gives out as its own, and all that it uses if it has no code of its own. Examples without own code are `rails`, a starter of Spring Boot and a metapackage of Composer. `vue` has code of its own and also gives out the names of `@vue/runtime-dom`, so it brings this one and not its other dependencies.

The libraries that a direct library brings count as direct ones too, as if the project named them. The job in the background indexes them first. If one of them also brings others, scratchcrew goes on with the libraries behind that one.

For npm packages and Rust crates, scratchcrew reads which names a library gives out. In the other languages, only a library without code brings others.

There is a limit for each project, so that a large project does not fill the index. If a project reaches the limit, each library that brings others gets a share of it. A lookup still searches the other libraries for the name, and indexes the ones that define it.

A lookup does not wait for its turn in the job. If a library can hold the name and is not indexed yet, the lookup indexes it at once. A library that the search cannot look into, such as one that is not downloaded, counts as one that can hold the name. For a common name, it indexes only the best ones. Those that declare the name come first, and the others take no place from them. A name with its module in front, such as `codec.Reader`, starts with the library of this name. If the job indexes this library at the moment, the lookup waits for it. If that takes too long, the answer says that the library is being indexed now, and the same lookup finds the name soon. A lookup also searches the libraries that no job indexes. This search ends after a few seconds, and the answer says how many libraries are left. The next lookup of the name goes on with them. Each answer names the libraries that are still on their way, and those that the index cannot get, such as one without sources. It also counts the related libraries that the [setting](configuration.md#environment-variables) `SCRATCHCREW_INDEX_RELATED` keeps out. A job that was stopped goes on with the next lookup or the next `scratchcrew index`. If the job fails, only `scratchcrew index` or a lookup that does not find its name starts it again. The list of `scratchcrew index` shows the libraries that are still on their way.

A platform or a BOM (a list of versions for a build) brings nothing, because it only sets the versions of other libraries.

## Documentation

Code shows what a library can do. Its documentation shows how to use it. scratchcrew downloads the official documentation of the languages and direct libraries of a repository, splits it into sections and makes a search index of it. Agents search it with the tool `docs_search`, and you can too:

```bash
scratchcrew docs "retry a failed request"
scratchcrew docs --library "react 18" "keep a value between two renders"
```

An answer shows the best sections with their address and their version. If the pages describe another version than the one that your project uses, the answer says so. `--section ID` prints one whole section. The search looks for words, not for their meaning, so a question with the words of the documentation finds more than one with other words.

A job in the background downloads each version of a documentation once. If a project has two versions of a library, a search covers both, or only the version that you name in `--library`. All versions of a documentation share one index. It holds a section that did not change between two versions only once, so a patch release takes almost no space. To run the job yourself, use `scratchcrew index --docs`. After that, a search needs no network, and no question leaves your computer, unless you turn on [context7](#context7).

An agent can also ask for something that your project does not use yet, such as a library that a plan can choose. The agent names it in the input `library` of the tool, as you do in `--library`, and scratchcrew fetches the documentation before it answers:

| Name | Meaning |
|---|---|
| `zod`, `io.javalin:javalin`, `react 18` | A library, as its package registry writes it, with or without a version. scratchcrew asks the registries of the languages of your project. |
| `npm:zod`, `python:redis` | The same in a certain registry: `npm`, `python`, `rust`, `go`, `maven`, `nuget`, `composer`, `luarocks` or `rubygems`. |
| `postgresql`, `docker`, `bash` | A tool or a language that DevDocs has. [DevDocs](https://devdocs.io) is an open collection of documentations. |
| `https://github.com/OWNER/REPOSITORY@v1.2.3` | Any public repository, for a server or a tool that is no package. |

An answer waits at most 110 seconds for this. After that, the download goes on, and a later question finds the documentation. It then belongs to your repository like the others.

Most packages name their repository or their website. For the others, scratchcrew has a [list of sources](../app/crates/docs/src/sources.toml). To add your own entries, write a file `docs.toml` in the same form into your settings folder, usually `~/.config/scratchcrew`. Your entries come first. An entry looks like this:

```toml
[[docs]]
for = ["npm:acme-shop"]
website = "https://docs.shop.example/guide/"
```

An address must not hold a user or a password. If one does, scratchcrew refuses the whole file, because it has no setting for the login of a website.

The pages come from the first source that has them. If the list of sources names a website for the library, that website comes first. Then the order is:

1. DevDocs, if it has the minor version that the project uses.
2. The repository of the library, at the tag of the version. If there is no such tag, scratchcrew takes the newest state, and an answer says so. scratchcrew reads Markdown, AsciiDoc and reStructuredText, and the example code that a page takes from other files.
3. DevDocs in another version.
4. The Javadoc archive, for a Java library without sources.
5. The official website that the package names. Many websites describe only their newest version, and an answer says so.
6. The text at the top of the repository, or a short text in its documentation folder.

scratchcrew finds the pages of a website in its sitemap, in its files for language models (`llms.txt` and `llms-full.txt`), or through its links. If the website has pages for several versions, scratchcrew takes those that fit your project. If a website has no versions, scratchcrew reads it again after 30 days, when a job next needs it. It reads at most 1500 pages, four at a time, and obeys the `robots.txt` of the website. It cannot read a website that shows its text only with scripts.

The comments in the code stand next to the definitions in the code index, so there is no second index of them.

### context7

[context7](https://context7.com) is a service with the documentation of many libraries. scratchcrew can ask it about a library for which no other source has more than a short text. This is off by default, because it tells a service of others something about your project. You choose how much:

| `context7` | What scratchcrew does | What context7 learns |
|---|---|---|
| `"off"` | Nothing. | Nothing. |
| `"sites"` | It asks where the documentation is, and then reads that repository or website itself. | The names of these libraries. |
| `"full"` | It also asks for an answer if the index has nothing about a library that an agent names. The answer says that it comes from context7. | Also the questions about these libraries. |

```toml
[docs]
context7 = "sites"
```

Before scratchcrew sends a name to context7, it makes sure that the library is a public one. So the name of an internal package never goes there. How it finds this out depends on whether your project has the library:

- For a library that your project has, scratchcrew sends nothing to find it out. It needs a [proof on this computer](#which-libraries-count-as-public) that the library is public. Without one, scratchcrew sends nothing to context7 about this library.
- For any other library, which you or an agent named, scratchcrew sends the name to the public registry of its language, such as npm or Maven Central. If the registry has the library, the name can go to context7. For Go, scratchcrew sends nothing if `GOPRIVATE`, `GONOPROXY` or another module proxy is set.

context7 works without a key, but then it allows only a small number of requests. With a key in the variable `CONTEXT7_API_KEY`, it allows more. scratchcrew keeps each answer for 30 days, and an answer that found nothing for 7 days. In that time it does not ask the same question again. Workers never get the key.

## Add a library or a source repository

You can index any library by the name of its package registry, with or without a version. An agent does the same with the tool `code_index`.

```bash
scratchcrew index --library io.quarkus:quarkus-smallrye-openapi-deployment
```

If the build does not use the library, or has only its signatures, the provider gets it from its registry. Without a version, it takes the version of the repository, for example from a lock file or a platform. If the repository names none, it takes the newest stable version. A provider downloads the source package of a library, or its compiled package if there are no sources. It never runs code of a package.

With `--json`, the command prints what became of each library in place of the text. It prints one JSON object with the list `libraries`, which has an entry for each name. In an entry, the field `reached` holds the `outcome`:

- `held`, with the `projects` that hold the library.
- `not_here`, with the `reason`, if no sources of the library are on your computer, or if the index found no library of this name.
- `failed`, with the `reason`, if the sources are on your computer but did not come into the index, or if the index gave no answer.

The [notes of the workers](#during-a-task) read this object.

Some code is not a package, such as the server whose HTTP API your client calls. Index its source repository at a ref, which is a tag, a branch or a commit:

```bash
scratchcrew index --source https://github.com/OWNER/REPOSITORY@v1.2.3
```

The tool `code_index` does the same with the input `source`. If the repository is large, index one folder of it with `--folder PATH`, or with the input `path` of the tool. A short commit hash does not work as a ref. Give the full hash.

A lookup searches at most one ref of each source, so its answer never comes from a version that your repository does not use. The first ref that your repository indexes is the one that counts. To move to a new ref for good, add `--upgrade`. If another repository on this computer indexed a source, that source stays out of the lookups of your repository until your repository indexes it too.

Source repositories are safe to read:

- Only `https` addresses work, and the host must have public addresses only.
- Git runs without your Git configuration and [without your logins](#logins), so a private repository fails.
- scratchcrew never runs code of the repository. The copy leaves out `.git`, `node_modules`, `vendor`, `third_party`, binary files, large files and links.
- Each git command has a time limit. The download and the copy have a size limit.

## Private packages

### Logins

What scratchcrew downloads itself, it downloads without any login of yours. This holds for files from package servers and for Git repositories, in all languages. It also holds for the packages of Conan and vcpkg, because scratchcrew starts these downloads for the index. The project names the packages, and a worker can change the project. So a login would let a worker read each package that you can read.

A package behind a login comes into the index after you installed it in the project, for example with `composer install` or `bundle install`. Until then, the list names it as missing and says why.

A build tool of the project, such as Gradle, Maven, `dotnet`, Go, pip, CMake, Meson or xmake, uses your own settings and logins, as in a build by hand. In the sandbox of a worker, the files with them are hidden, unless `read` of [`[sandbox]`](configuration.md#sandbox) names them.

An address can hold a login itself, as in `https://user:password@host`. If you write such an address into `GOPROXY`, into a [variable of scratchcrew](providers.md#libraries-from-a-package-registry) or as a Maven repository into a build file, scratchcrew uses it as it is. It leaves the login out of lists, errors and texts for workers, and it does not send it on to another host. In every other place, scratchcrew refuses an address with a login.

### Which libraries count as public

The name of a private package can tell something about your work. So if a library of your project is not known to be public, scratchcrew asks no public registry about it, and no service such as context7. It looks only at the files on this computer and at the package servers that the project itself names.

The proof must be on this computer. An address in your user settings or in a variable can lead the build tool to a server of your company, and many lock files do not show that. So a file that names no server proves nothing.

| Tool | A library counts as public if | Libraries of a usual project without a proof |
|---|---|---|
| npm, Yarn 1, Bun | the lock file or the installation names the address of the npm registry | None, unless npm leaves the addresses out of the lock file (`omit-lockfile-registry-resolved`) |
| pnpm | the installation notes the npm registry, or the cache of pnpm holds an answer of the npm registry with the checksum of the lock file | None, while the cache is there |
| Yarn 2 and newer | Never, because Yarn does not note the registry | All |
| uv, Poetry, `pylock.toml` | the lock file names PyPI | None |
| pip, Pipenv | the cache of pip, Pipenv or uv holds the package from PyPI with the same source files | Each package that this computer did not download from PyPI, and each one that a requirements file names without an exact version |
| PDM | Never, because scratchcrew reads no server from its lock file | All |
| Cargo | the local index of crates.io has the checksum of `Cargo.lock` | None after a build on this computer, all if you build only in a container |
| Go | this computer asked the public checksum database about this version | All modules, if you cloned a project with a complete `go.sum`. Go asks the database only when it adds a module to `go.sum`. |
| NuGet | the installed package names nuget.org as its source | None |
| Composer | the lock file or the installation has the mark of Packagist, and the package does not come from a server of `composer.json` or from a mirror | None |
| Bundler | `Gemfile.lock` names rubygems.org, and the public list of all gems has the name | None after a build of the index |
| LuaRocks | the public list of luarocks.org has the rock | None after a build of the index |
| Maven, Gradle | the build uses only well-known public repositories, or it notes that the library came from one of them | None after a build of the index |
| CMake, Meson, xmake, Conan, vcpkg | Never, because there is no registry for all libraries | All |

A name counts as one of your project also if it only stands in the text of a build file or a lock file. Upper and lower case do not matter, and the characters `-`, `_` and `.` count as the same. So a public library that a build file names needs a proof too. Without one, the error names the file and says what helps: install the dependencies, run `scratchcrew index --build`, or index the public source repository of the library. The last way sends the name to no registry. A lock file can also hold the manifests of the packages. A name in the manifest of a public package, such as an optional dependency, is public already and needs no other proof. If scratchcrew cannot read a build file, no name without a proof goes to a public registry.

scratchcrew reads the build files, lock files, lists of requirements and project settings of all languages that it supports, the files that these name, and the text files that decided the list of libraries. They count in each folder of the repository that Git does not ignore, also before you add them to Git, and in a folder behind a link if a build file names it. A name that stands only in another kind of file, such as a script or the configuration of a tool that scratchcrew does not know, can go to a public registry.

Some build files are programs, and they can put a name together or read it from another place. Only a build tells such a name. So run `scratchcrew index --build` in a new project before you or an agent asks for its libraries. Until then, scratchcrew takes such a name for one that the project does not have, and the question can reach a public registry.

A mirror of a public registry can have other files under the same version. So if nothing proves where a package comes from, its version in the index has a mark of its content, as in `2.1.3#fd21b7f31c7c`. Repositories and work trees with the same content share one copy. A package of npm with an alias, as in `"ui": "npm:lib@1.0.0"`, always has such a mark and never counts as public, because another package can have the alias as its name.

Two proofs have a limit:

- npm can replace the address of the npm registry in a lock file by the registry of your settings. So if a mirror keeps that address, or if somebody writes it into the lock file by hand, a private package can look public.
- The files that uv unpacked into its cache are hidden from a worker, because they can belong to other projects. In the sandbox of a worker, this cache proves a package by its name and its version alone.

A library without a proof works like any other in the index if its sources are on this computer. It loses only two things: the help of context7, and the download of missing sources from the public registry.

These places learn something about your project:

| Who | What it learns |
|---|---|
| The package servers that the project names | The names of the packages that scratchcrew gets from them |
| The public registry of a language | The names of public libraries, and each name that you or an agent asks for and that the project does not have. So a private name can get there if somebody asks for a package that the project does not use. |
| The host of a source repository or of a documentation | That scratchcrew reads this repository or website |
| context7, only if you turn it on | The [names of public libraries, and questions about them](#context7) |

## Clean up

Each version of a library and each ref of a source is a project of its own, with a copy of its files in `~/.cache/scratchcrew`. The index grows over time.

```bash
scratchcrew clean                          # list the projects, their size and their users
scratchcrew clean --unused --dry-run       # say what --unused would remove
scratchcrew clean --unused                 # remove what no repository uses
scratchcrew clean --library io.quarkus:quarkus-core:3.38.0
scratchcrew clean --source https://github.com/OWNER/REPOSITORY@v1.2.3
```

Without a version or a ref, `--library` and `--source` mean all of them. A library that a repository still lists stays, unless you add `--force`. The same is true for a source that a repository on this computer indexed. `scratchcrew clean` removes only projects that scratchcrew made. A graph that you made yourself stays.

After you upgrade a framework, run `scratchcrew index` in the repository first. Then `scratchcrew clean --unused` removes the old versions. It also removes documentation that no repository uses, and downloads that an earlier version of scratchcrew left and that nothing reads any more.

## During a task

Small models often do not ask the index by themselves. So scratchcrew gives each worker two hooks, which are programs that run before or after a tool call. `scratchcrew hook before-tool` can stop a command before it runs, and `scratchcrew hook after-tool` adds notes to the result of a call. Neither needs a request from the model:

- After a command that changed a build file or another file that the list depends on, the hook builds the index again and names the new library projects.
- If a command reports an unknown type, the hook runs `scratchcrew find` and adds the answer.
- The first time that a worker reads a library by hand, such as with a decompiler or in the folder of downloaded dependencies, the command does not run. The worker gets the name of the project to use instead. It also learns that the same command runs if it sends it again, because the index cannot answer every question, for example one about a file of a library that is no code.
- If the index cannot answer for such a command, the command runs at once. There are two such cases. In the first case, the library of the command could not come into the index, for example because scratchcrew cannot download its source. In the second case, the command names no library, and the index holds no library of the repository apart from a standard library.
- After such a command ran, a note names the project to use instead. If the library is not in the index yet, the hook brings it in. If that takes more than a few seconds, the worker goes on, and a later note names the project, or says that the library did not come into the index.
- If a library did not come into the index, the note tells the worker to read its files by hand only if they can be on your computer. If no sources of the library are on your computer, for example because they lie only in the image of a build that scratchcrew cannot read, the note says so and gives the reason. It then names the two ways that are left, the documentation search and the package registry.
- If a command downloads library code, a note names the `code_index` call that replaces the download.

A worker that downloads library code through `web_fetch` gets the same note. With the optional [web cache](web-tools.md#the-web-cache), a script that downloads library code gets a refusal that names the same call.

## What the index covers

| Language | In the list of the build | On request, from the registry |
|---|---|---|
| Java, Kotlin | Compile and run time libraries, build plugins, the JDK, the API of Gradle or Maven | Maven Central, Google, the Gradle plugin portal, and the repositories of the build files |
| JavaScript, TypeScript | Installed packages that the project names, the types of TypeScript | The npm registry |
| Python | Packages of `.venv` in the repository and the standard library of its Python, else the packages that pip of the build reports | PyPI |
| Rust | Crates of `Cargo.lock`, the standard library | crates.io |
| Go | Modules of `go.mod` with the code that the build takes, the standard library | The module proxy |
| C#, F# | Packages of `project.assets.json` and the reference libraries of .NET, decompiled | nuget.org, decompiled |
| PHP | Packages of `composer.lock`, also those for development, and signature files of PHP and its extensions | Packagist |
| Lua | Rocks of `luarocks.lock`, else the rocks that LuaRocks installed for the project, and signatures of the standard library of Lua or LuaJIT | luarocks.org |
| Ruby | Installed gems of `Gemfile.lock`, the standard library, the built-in classes from their signatures | rubygems.org |
| C, C++ | The headers of the compiler and of the C library, libraries that CMake, Meson, Conan or vcpkg downloads, headers of the packages that xmake installed and of system libraries | None |

If a Java or Kotlin library has no sources, the provider writes signature files. They show the public and protected classes and functions without bodies or comments. The names of the parameters are not known, so the files call them `p1`, `p2` and so on. A name of Kotlin or Scala that Java does not accept gets another form, and a comment in its line has the real one. A new language needs one new provider. See the [provider contract](providers.md).

For Maven, the provider reads the libraries from the pom files and downloads their archives. So a Maven project with several modules needs no build and no `mvn install` first. A module of the project itself is not in the list of libraries, because the index has its code from the repository.

## Who gets which tools

The planner, the senior, the reviewers, the researcher and the code researcher get `code_lookup`, `code_index`, `code_libraries`, `docs_search` and all tools of the graph program. The coder and the frontend worker get the same, but without the tools of the graph program that list projects or query the structure of a graph. The scout gets the four short tools and `code_lookup`. The scout has no `docs_search`. The file [roles.toml](../worker/prompts/roles.toml) sets this with the entry `code`.

A worker cannot read the code index of another repository. It sees the index of its own repository, and it can name any source repository that scratchcrew indexed, because those are public.

## Limits

- Do not give library questions to a very small model. The `code-researcher` is the role for them.
- The graph can miss code. If a part of a file does not parse, its definitions and calls can be missing, and so can the class around it. An answer that depends on such a file names the file and the lines, so that the agent reads them.
- A class or a file can have several functions with one name and different parameters. The graph has one entry for them, with the lines of the last one. Read the file for the others.
- In TypeScript type files, the methods of an interface are not separate entries. To see them, find the interface, then search its text.
- Decompiled files and the signature files of Java and Kotlin show no comments.
- The signature files of PHP describe all versions of PHP and many extensions at once. A mark such as `@since 8.4` or `@removed 8.0` says which versions have a function. The index also holds functions that the PHP of your project does not have.
- A package of npm, PHP, Python or Go that comes from a folder of the repository is not in the list of libraries, because the index has its code from the repository.
- A rockspec can compute its dependencies with Lua code. scratchcrew does not run that code, so without a lock file and without installed rocks it lists no rocks of such a project. It then says so.
- The signatures of the standard library of Lua come from the Lua language server. The first `scratchcrew index --build` in a Lua project downloads them from GitHub.
- In C and C++, two folders of the compiler can have a header with the same name. For example, `stdlib.h` of the C++ library gets most of its content from `stdlib.h` of the C library. The index has the first one as `stdlib.h`, and the other one with the end of its folder in front, such as `usr/include/stdlib.h`. A program includes both with `#include <stdlib.h>`. A lookup shows this line below a name of the standard library, also for a header that is only for other headers. A few of these headers do not say which one a program includes, and their names come without the line.
- In C and C++, a header often only declares a function: it gives the name, the parameters and the result, and the code is in another file. The graph has no entry for such a function, so a search for definitions does not find it. This concerns most functions of system libraries, because only their headers are on the computer. A lookup of the name then searches the text of all files. It shows the best lines first, with file and line number: a line that declares the name comes before one that only uses it. It also says how many more files hold the name. The agent opens the header at that line and reads the declaration and its comment there.
- The index does not find the libraries of a project that uses the build tool Bazel. See [Bazel](providers.md#bazel) for what works in its place.
- The index keeps one copy of each version of a library. It keeps a package that is no release of the public registry apart, if the package manager writes down where the package came from. For Python, only the files `uv.lock`, `poetry.lock` and `pylock.toml` name the package index of a package. Without one of them, scratchcrew takes a package from another index, or from a folder of archives (`--find-links`), for one of PyPI. pnpm and Yarn do not write down a registry that only your user settings name. Gradle does not write down which repository a release came from, and the index does not look at the note of Maven about it. That includes a Maven repository in a folder of the project, with an address such as `file://${project.basedir}/repo`. Two such packages with the same name and version share one copy.
- scratchcrew gets no package from a private registry that only your user settings name, unless [a variable](providers.md#libraries-from-a-package-registry) names it too. Install such a package in the project first. For PHP, [a server in `composer.json`](providers.md#private-composer-servers) works too. scratchcrew uses [no login](#logins).
- If a repository moved to a new address, the old address fails, because git follows no redirect.
- Copies of source repositories stay until you run `scratchcrew clean`.
- For a worker, the build tool runs in the [sandbox](isolation.md) of that worker, with the settings of its role, such as the container service. At the start of a worker, it uses the network of your computer. If you run `scratchcrew index --build` yourself, it runs as your user, like any build that you start by hand.
- The graph program needs much memory for a large folder, such as a standard library or a whole source repository. Large jobs wait for a free slot, and the program runs under a memory limit. `SCRATCHCREW_INDEX_BIG_JOBS` and `SCRATCHCREW_INDEX_MEMORY_MB` change both. See [configuration](configuration.md#environment-variables).
- The `go`, `dotnet`, `php`, `lua` and `c` providers ran only on small sample projects.
- Ruby code can define methods while it runs. Rails does this for the columns and relations of a model. The graph holds only what the code writes down, so such a method is in no graph.
- An edit of an installed package changes no build file. So the index has the edited code only after the next build of the index, such as `scratchcrew index`. A package of npm or Composer counts as the release, and other work trees can read its code, if no patch file names it and the times of its files do not tell the edit. This is so for an edit in the first minute after the installation, for a file that somebody only removed, and for a copy of the folder without the times of the files.

## Turn it off

To turn the code index off, set `SCRATCHCREW_INDEX=0`. Then scratchcrew builds no index, and no worker gets one. If the providers must only read files and never run a build tool, set `SCRATCHCREW_BUILD=0`. Other [variables](configuration.md#environment-variables) turn off only the documentation or only the related libraries.
