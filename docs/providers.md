# Language providers

A provider knows one language or package system. It tells `scratchcrew` which libraries a repository uses, and where their sources are. The rest of `scratchcrew` knows no language. It copies the sources, builds a code graph of each library once, and tells the agents the names. See the [code index](code-index.md).

Ten providers come with `scratchcrew`. Their code is in `app/crates/providers/src`. You can add one for another language as a program of your own.

| Provider | Languages | Standard library version | Libraries |
|---|---|---|---|
| `rust` | Rust | That of a [version manager](#version-managers), else `rust-toolchain.toml`, else the default toolchain | `Cargo.lock` |
| `jvm` | Java, Kotlin | A [version manager](#version-managers), `.sdkmanrc`, `.java-version`, the Gradle toolchain or `pom.xml`, in this order, else the Java of the build | Gradle or Maven, their plugins and their own API |
| `node` | JavaScript, TypeScript | The packages `typescript`, `@types/node` and `@types/bun` of the project | `node_modules`, and what npm, pnpm, Yarn or Bun wrote about the origin of each package |
| `python` | Python | The Python of `.venv` | `.venv`, else `pip inspect` of the build, with the Python of a [version manager](#version-managers) if there is one. The lock files name the package index of each package |
| `go` | Go | That of a [version manager](#version-managers), unless the `toolchain` and `go` lines of `go.mod` and `go.work` ask for a newer one. Without one, these lines and the installed Go. | `go.mod`, `go.work`, the module cache and the vendor folder |
| `dotnet` | C#, F# | `TargetFramework`, from the reference pack of the .NET SDK or of nuget.org. The SDK of a [version manager](#version-managers) comes first. | `project.assets.json`, decompiled with `ilspycmd` |
| `php` | PHP | `config.platform.php` of `composer.json`, else the lowest version that `require.php` allows, else that of a [version manager](#version-managers), else the version in `.php-version`, `.phpenv-version` or `.phpbrewrc`, else the installed PHP | `composer.lock` and the vendor folder |
| `lua` | Lua, LuaJIT | The settings of LuaRocks, `luarocks.lock`, `.luarc.json` or the installed rocks, in this order, else a [version manager](#version-managers), else the `lua` line of the rockspec. The signatures come from the Lua language server. | `luarocks.lock`, else the rocks that LuaRocks installed |
| `ruby` | Ruby | That of a [version manager](#version-managers), else `.ruby-version`, else the Ruby that the lock file names, else the Ruby on `PATH` | `Gemfile.lock` and the installed gems |
| `c` | C, C++ | The headers of GCC or Clang, as the build calls it | FetchContent and CPM of CMake, the wraps of Meson, the packages of Conan 2 and vcpkg, and the headers of the packages of xmake and of system libraries |

If a project asks for a version that this computer does not have, the provider says so. It does not use another version. There are two exceptions. The signature files of PHP describe all versions at once. For Ruby, `Gemfile.lock` can name a version that is not installed while another one of the same series is, such as 3.4.8 for 3.4.7. The provider then uses that one, and the list says so.

## Version managers

[mise](https://mise.jdx.dev) and [asdf](https://asdf-vm.com) install and choose the versions of many languages. If a project uses one of them, the providers take the version that it runs in the folder of the project. They also take it if no shell of the manager is active and `PATH` has another version. Such a choice counts before a file for one language, such as `.ruby-version` or `rust-toolchain.toml`, because both managers do the same in their usual configuration.

The providers read the files of the managers in the order of mise, and start neither manager. mise refuses many files unless you trust them, and the sandbox of a worker does not show mise what you trust. The files are the same in both places, so the list is the same for you and for a worker. The providers read:

- The files of mise in the folder of the project: `mise.toml`, `mise/config.toml`, the folder `mise/conf.d`, and the same names below `.mise` and `.config`, also with a dot before `mise.toml`. If only asdf is on the computer, they do not count.
- Their local form, such as `mise.local.toml`, which counts before them.
- The files for an environment, such as `mise.ci.toml`, if `.miserc.toml` names the environment.
- The lock files of mise, such as `mise.lock`. An entry counts only for the version that it was made for.
- `.tool-versions` of asdf, which mise reads too. It counts after the files of mise.

If the code of a language is in a subfolder, the nearest folder with a choice counts. If a repository has several Ruby projects, the choice of the uppermost one counts. For Java, Rust, .NET and Python, only the folder of the repository counts. If a file names only the start of a version, such as `3.4`, the provider takes the version that is installed. If the version is not installed, the list says so. scratchcrew installs no version for a manager, and trusts no file for you.

Some choices come from outside of these files. The providers do not know the global configuration of mise or asdf, a file above the repository, or variables such as `MISE_ENV` and `ASDF_RUBY_VERSION`, because these belong to your computer or to one shell.

Some versions are not the name of an installation. Only mise itself can compute a value with a template, such as `{{ vars.ruby }}`. A path or a branch, such as `path:../ruby` or `ref:master`, can lead to any program, and the providers start none of the project. In these cases the list says that the version is not known.

A choice such as `system` names no version, so the next place in the table counts. For Ruby and PHP this is the installed program, and a file such as `.ruby-version` does not count. The same holds for `latest` if no version is installed, and for a tool that the settings of mise turn off. If `PATH` has the shims of a manager, `system` can give the global version of that manager.

## What the providers need

- `jvm`: a JDK with the sources file `src.zip`, and Gradle, Maven 3.6.3 or newer, or their wrapper. With [SDKMAN](https://sdkman.io), and with `SCRATCHCREW_BUILD_IN` set (see [Calls](#calls)), it installs a missing JDK (Temurin) or build tool. It does not change your default version. If a build file of Gradle names a repository in a folder beside the work tree, such as `../repo`, only the build of the same work tree gives the libraries of that folder.
- `rust`: `cargo`, if the project builds in a container image. See [Libraries in the image of a build](#libraries-in-the-image-of-a-build).
- `python`: a virtual environment in the folder `.venv` or `venv` of the project. The rest of this document writes `.venv` for both. For a project without one, it needs a `python3` or `python` in the build, version 3.8 or newer. See [Libraries in the image of a build](#libraries-in-the-image-of-a-build).
- `go`: Go. See [Go modules](#go-modules).
- `dotnet`: the .NET SDK, and `dotnet tool install -g ilspycmd`. If the newest version does not install on your SDK, add `--version` with an older one.
- `node`: the packages that npm 7 or newer, pnpm, Yarn or Bun installed in `node_modules`. If the provider cannot read where a package came from, the package counts as one of its work tree. Examples are all packages of Yarn with the setting `nodeLinker: pnpm`, because Yarn then leaves no state in `node_modules`, and a package for which `bun.lock` and the state of another package manager name two sources.
- `php`: the packages that `composer install` put into the vendor folder. It never runs Composer, because Composer runs plugins and scripts of the project. Without a vendor folder, it uses the archives in the cache of Composer. A [private server](#private-composer-servers) can give the packages too. PHP has its functions in C, so their signatures and descriptions come from the package `jetbrains/phpstorm-stubs`. The provider uses the release that the project installs. If the project does not install it, the first `scratchcrew index --build` downloads the newest release from Packagist and keeps it.
- `lua`: nothing. The provider reads the files of LuaRocks and does not run it. If a rockspec allows several versions of Lua, the version of the installed `lua` or `luajit` counts, else the newest version that the rockspec allows.
- `ruby`: Ruby and the installed gems of the project. See [Ruby](#ruby).
- `c`: GCC or Clang. In a build of the index it also needs CMake, Meson, Conan 2, vcpkg or xmake, if the project uses one of them. It finds vcpkg through the variable `VCPKG_ROOT`, in the folder `vcpkg` of the project, or on `PATH`. See [C and C++](#c-and-c).

## Go modules

A Go build does not always take the published code of a module. A line `replace` in `go.mod` or `go.work` can put a folder or another module in its place, a workspace builds its own modules from their folders, and a vendor folder holds a copy of each module. The provider follows the rules of Go for this, so the index has the code that the build takes. The library keeps the name that your code imports.

- Another version of the same module is a usual library with that version.
- Another module gets a mark after its version, such as `v2.0.0#0a1b2c3d4e5f`. The mark stands for the module and for its hash in `go.sum`.
- A folder outside of the repository belongs to its work tree. The mark stands for the files in the folder, so two work trees with other code in it do not read the code of each other. The index takes the folder only if workers may read it. The setting `read` of the [sandbox](configuration.md#sandbox) allows that.
- A folder of the repository is no library, because the index has its code from there.
- A module in the vendor folder also belongs to its work tree, and its mark stands for the files of the copy.

## Lua projects

A rockspec, a lock file and the manifest of an installed rock are Lua code. The provider never runs them. It reads the fields that hold plain values, and it skips functions between the fields. A value that the code computes counts as unknown.

The provider looks for a rockspec or a `luarocks.lock` in the repository. In the top folder, it also knows a project by the folder of installed rocks, by the settings folder `.luarocks` or by the file `.luarc.json` of the Lua language server. A rockspec in a subfolder also uses the installed rocks and the settings of the folders above it in the repository, and the nearest ones count first. A repository that only has Lua files gets no entry, because nothing in it says where its modules come from.

With a lock file, the list has the rocks of that file, and those that only the rockspec names, such as rocks for tests. Without one, it has the rocks that LuaRocks installed into a folder of the project, such as `lua_modules`, and those that the rockspec names. The provider also finds a rock that the rockspec or the lock file names in `~/.luarocks`, `/usr/local` or `/usr`. It does not list other rocks from there, because they can belong to another project.

Many distributions install Lua modules without the files of LuaRocks, so nothing says which rock a module belongs to. If a rock of the project is not installed as a rock, the list has all these modules as one library, `modules-of-usr` for the folder `/usr/share/lua` and `modules-of-usr-local` for `/usr/local/share/lua`.

`luarocks make` installs the code of a folder under the version of its rockspec, so two work trees can have different code of `helper 1.0-1`. The list adds a mark of the installed Lua files to the version of each installed rock, and the index then keeps both. The same holds for a version in development from luarocks.org, such as `scm-1`, whose author can upload new code under the same version.

A rock with only compiled modules has no Lua code in the list. `scratchcrew index --library NAME` gets its C code from its source rock. Some rocks have only a rockspec on luarocks.org. Their code then comes from the address in the rockspec, which is a Git repository or a file. The provider does not run the rockspec, which is a Lua program. It works out an address that depends only on constant values of the file. If it cannot get the code, the answer gives the reason and the address.

Luau, the language of Roblox, has another package system. The provider does not cover it.

## Ruby

A `Gemfile` and a gemspec are programs, so the `ruby` provider runs neither of them. It also never runs `bundle install`. It reads the gems and their versions from `Gemfile.lock` or `gems.locked`. If a `Gemfile` evaluates another file and names it directly, a change of that file asks for a new list too. The provider cannot follow a name that comes from a pattern such as `Dir.glob` or from the variable of a loop. After a change of such a file, run `bundle install`, because a change of the lock file always asks for a new list. If a project has no such file, the provider says so, and the index still gets the standard library. The provider asks the installed Ruby where its library and its gems are. For this question, Ruby loads no gem. JRuby works in the same way, and a gem that has a build for Java comes in that build.

The provider looks for the sources of each gem in the folder that the settings of Bundler name, in `vendor/bundle`, in `GEM_HOME` and `GEM_PATH`, in the gem folders of the Ruby on `PATH`, and in those of each Ruby that rbenv, rvm, asdf, mise, chruby or ruby-install keeps.

A build of the index gets each direct gem of rubygems.org from there into the cache of `scratchcrew`, unless the same gem is installed in a folder that no command of the project writes. An installed gem is the same if its gem file has the checksum that rubygems.org gives. It can be another one if your settings name a mirror of rubygems.org. A new work tree has its gems in the index before `bundle install`. This installs nothing, and your project does not see these files. An indirect gem comes only if a command of the project installed it, or on request.

Some gems have no code of their own and only bring other gems, such as `rails`. If your `Gemfile` names one, the index gets the gems that it uses too. See [Libraries that bring others](code-index.md#libraries-that-bring-others).

A gem of another gem server or of a Git repository never comes from rubygems.org, because the gem of that name there can be another one. A direct gem of another server comes from the server that the lock file names. If the lock file names several servers for it, it needs the checksum of the gem too. If the server does not give the gem, the list has the reason, and the gem has no sources until `bundle install` brings it. This also holds for each gem of a Git repository. A gem in a folder outside of the repository is in the list without sources. If a gem is a part of the repository, it is no library, because the index has its code already.

A plain version, such as `1.2.0`, stands for the content that rubygems.org has. Each other gem has a mark after its version, such as `1.2.0#0a1b2c3d4e5f`, so two projects with other code under one name and version do not read the code of each other. The mark is the start of the revision for a gem of a Git repository, else the start of its checksum in the lock file or of its installed gem file, else a number of the place that the gem comes from. The mark also stands for the work tree if nothing says which content a gem has. This holds for a gem in a folder, a gem of another gem server without a checksum in the lock file, and a gem in a folder that commands of the project write, if the provider did not get it from rubygems.org.

The index gets the Ruby files of a gem and no C code, also for a gem with a compiled extension. It leaves out the tests of a gem.

The standard library of Ruby comes in two parts:

- `ruby-std` has the Ruby files that come with Ruby.
- `ruby-core` has the classes that are compiled into Ruby, such as `String`, and the compiled parts of the standard library, such as `StringIO`. Ruby comes with signature files for them, in the gem `rbs`. The provider writes each class and method of these files as Ruby code, with the comments and the types. The methods have no bodies. Some distributions have the gem `rbs` in a package of its own, and JRuby does not have it. A build of the index then gets the gem from rubygems.org. For a Ruby that is newer than your version of `scratchcrew`, it gets the newest signatures that it knows, and the list says so.

## C and C++

C and C++ have no registry and no lock file that all projects share. So the `c` provider reads what a build leaves behind.

A project counts as C or C++ if it has code in one of the two languages and a build file of CMake, Meson, Conan, vcpkg, autotools, xmake or premake, or the compile database `compile_commands.json`. Other languages also use Make, SCons and qmake. So a build file of these tools counts only if it builds C or C++ code. For Make, a command must start a compiler, or a rule must need an object or a program that Make builds from a C or C++ file. A command that only removes or formats such files does not count. The provider reads the build file and runs nothing for this. Bazel is not supported. See [Bazel](#bazel).

The provider gives these libraries:

- **The standard library.** The provider asks the compiler where it looks for headers. The entry `std` holds the headers of the compiler, of its C++ library and of the C library.
- **Downloaded libraries, with their sources.** CMake downloads them with FetchContent or [CPM](https://github.com/cpm-cmake/CPM.cmake), and Meson with its wrap files. The name is `owner/name` of the repository, such as `fmtlib/fmt`. The short name `fmt` works too. The index leaves out folders with tests and benchmarks.
- **Other downloads of CMake.** `ExternalProject_Add` downloads a library only when the project is compiled. The provider compiles nothing, so the list says that the library is missing and names the command for it. After you build the project in a folder of the work tree, the provider takes the sources from there. For `file(DOWNLOAD)`, the provider takes a header, or the folder into which the build file unpacks the archive. If it does not find the sources, the entry says so.
- **Packages of Conan 2 and vcpkg.** A build of the index gets their sources. See [Conan and vcpkg](#conan-and-vcpkg).
- **Packages of xmake, with their headers only.** They must be installed. See [xmake](#xmake).
- **System libraries, with their headers only.** The provider lists a library if the code of the project includes one of its headers. Most of these headers only declare their functions, so a function has no entry of its own in the code graph. A lookup names the header, and a text search in it shows the declaration. See the [limits of the code index](code-index.md#limits).

The compile database `compile_commands.json` names the compiler of the project and its folders of headers. Meson writes it into the build folder, and CMake does so with the setting `CMAKE_EXPORT_COMPILE_COMMANDS`. For a project with a plain Makefile, a tool such as [Bear](https://github.com/rizsotto/Bear) can write it. For xmake, the command is `xmake project -k compile_commands`. See [xmake](#xmake) for its packages. The provider takes the newest one in the project. Without one, it takes the compiler of the variable `CXX` or `CC`, else the usual one on `PATH`. A compiler that is not on this computer gives an entry without sources. The provider never uses another one in its place.

Many system libraries share the folder `/usr/include`. The provider uses these rules to find out which header belongs to which library:

- A library that adds a folder of its own to the search path has the headers in that folder. Its file for pkg-config names the folder.
- For any other header, the provider asks the database of the distribution which package has the file. It reads the databases of dpkg, RPM, pacman and apk. So it also finds a library without a file for pkg-config, such as Boost, and one whose header has another name, such as `bzlib.h` of bzip2.
- Without such a database, a library has the headers and the folders with its own name, such as `zlib.h` for `zlib`. If two libraries can have a header, or if none has its name, no entry has it.

A version of C or C++ does not name one content. A build can patch a library, and two folders can hold two builds of one version. So each version ends in a mark of its content, such as `11.0.2#1f31bb72b13e`. If another work tree with the same build files can have other content, the library has the field `of_tree`. Examples are an archive in the project, a branch and a patch. The field `inputs` names the files of the project that a library is made from, such as an archive.

A project can change a library after its download with any command. So the mark always comes from the sources as the build left them. Between two builds, the list keeps these sources. If the project changed since the last build, the libraries have the field `other_build`, and the list says which command brings the new sources. For that, the provider looks at the build files, at each file of the project that ends in `.patch` or `.diff`, and at the files that the notes of the build tool name for a download. It does not look into hidden folders and folders of a build. If another file changes the sources, for example a patch with another ending or a header that a script copies, only the next `scratchcrew index --build` sees the change. That command always configures the project and downloads each changed library again. If the configuration of the project itself writes a build file with new content each time, such as one with a time stamp, the libraries have this field also after each build.

A new work tree takes over the answer of another one with the same rule. While the way to the web is closed, a changed library cannot come again, so its old sources and the hint stay.

In a build of the index, the provider configures the project with `cmake` or `meson setup`. It compiles nothing. The build folder and the downloads lie in `SCRATCHCREW_STATE`, so the work tree does not change. Each work tree has a build folder of its own there, and only the newest ones stay. If you set `CPM_SOURCE_CACHE` or `MESON_PACKAGE_CACHE_DIR`, the build takes downloads from that folder and writes nothing into it. It does not take a library that the project patches, because the folder can hold it with another patch.

If the project has a build folder and did not change after that build, the provider reads that one and configures nothing. The build folder can have any name. The list then has the sources that you compile, also for `scratchcrew index --build`. CMake does not apply a patch again that changed, and it says nothing about it. If a build file or a patch changed after your build, the list keeps its sources and says so, and `scratchcrew index --build` makes a build of its own. The first time that the provider reads your build, only the times of the files can show such a change. From then on it compares their content, so it also sees a file that is gone and an older file in the place of another one. If you configure it again, `scratchcrew` builds the list of libraries again, and a work tree without this folder gets its own list. It finds the downloads of that build also outside the project, for example in the folder that `FETCHCONTENT_BASE_DIR` names, and keeps a copy of them that a worker can read.

CMake, Meson, xmake, Conan and vcpkg run code of the project. So the provider starts them only in a build of the index, and the same holds for a compiler that is not in a folder of `PATH`. A folder of headers in the project counts only if no link leads out of the project.

CMake, Meson and xmake are the build tools of the project. The provider starts them with your own settings and logins, as if you start the build by hand. For the packages of Conan and vcpkg, [another rule](#conan-and-vcpkg) holds.

### Conan and vcpkg

A build of the index asks the package manager for the sources of all packages. It compiles no package. Before that build, the provider lists what the project itself says:

- For Conan, `conan.lock` names each package with its version, but it does not hold the sources.
- For vcpkg, the folder `vcpkg_installed` holds the headers of the installed packages.
- A build folder of CMake that you configured with one of the two gives the headers of its packages.

A package can have other content for the same version, because its recipe can patch the sources. So the revision of the recipe in Conan, and the port version in vcpkg, are a part of the mark after the version. All work trees share a package only if the build files fix its content. For Conan, `conan.lock` does that. For vcpkg, a baseline in `vcpkg.json` or `vcpkg-configuration.json` does. An overlay port of the project always belongs to its work tree.

If you have a Conan folder with a profile, the provider takes its settings, its list of servers and its packages. It writes nothing into your folder. Each work tree has a Conan folder in `SCRATCHCREW_STATE`, with links to the packages that you have. A recipe or a source that you do not have goes there, so another work tree downloads it again.

The provider downloads the packages of Conan and vcpkg itself, and it uses [no login](code-index.md#logins) for that. This holds for a login in your Conan folder, in a variable, in `~/.netrc` and in the settings of Git. If a package lies behind a login, run `conan install` or `vcpkg install` first. The provider then lists the headers that this installation brought.

Git runs without your Git configuration for these packages. If you need a proxy, set it in a variable such as `https_proxy`.

In the sandbox of a worker, your Conan folder is hidden. There, each work tree has a Conan folder of its own, and it can only get packages from the public server. A package that the lock file fixes comes from the build of the index that you started.

If a package is not built on this computer, CMake cannot use it. The provider then lets CMake go on without the packages, so that the other downloads of the project still come. This needs CMake 3.15 or newer. If CMake fails before the end of the build files, the entry `dependencies` names the reason and the command that builds the packages.

### xmake

xmake gives a package only after it installed it, and it compiles most packages for that. The provider never starts such an installation. In a build of the index, it asks xmake which packages the project needs:

- For an installed package, the list has its headers. This also holds for a package that xmake gets from Conan or vcpkg.
- For any other package, the list has an entry without sources. The entry names the command that installs the packages, which is `xmake f -y`.
- For a package that xmake takes from the system, the rule for system libraries holds.

xmake runs in `SCRATCHCREW_STATE`, in a folder of links to the project. So the project and your folder of installed packages do not change. For the first question, xmake downloads its list of packages. After that, it also answers without the web.

In the sandbox of a worker, your folder of installed packages is hidden. A worker gets the headers that a build of the index in the same repository already found, if the version of the package is the same. A package that the project itself defines is not shared in this way, because its content can differ in each work tree. So install the packages and build the index before you start workers.

If the project has a compile database that xmake wrote, the provider also reads the installed packages from it before a build of the index. If the project has build files of CMake or Meson in the same folder, the provider uses those and does not start xmake.

### Bazel

The provider does not know the build tool [Bazel](https://bazel.build). It does not read `MODULE.bazel`, `WORKSPACE` or `BUILD` files, and it does not run Bazel. If a project has only the build files of Bazel, the provider lists no libraries for it, also not the standard library. The code of the project itself is still in the index.

These ways work in its place:

- If the project has a compile database `compile_commands.json`, the provider lists the standard library and the system libraries that the code includes. Bazel does not write this file itself, but there are separate tools that make it from a Bazel project.
- An agent can index the source repository of a library with the tool `code_index`. It sets `source` to the address and the tag, such as `https://github.com/fmtlib/fmt@11.0.2`. The files of Bazel usually name the version. By hand, `scratchcrew index --source` does the same.
- An agent can search the text of the files that Bazel downloaded, if they are in a folder that it can read.

## Libraries in the image of a build

Some projects build only in a container image. The image holds the toolchain and the downloaded libraries. On your computer, the build command, such as `cargo` or `python3`, is a small program that runs the real tool in the image. The cache folder of the build tool on your computer is then empty.

The `rust` and the `python` providers can read the libraries from such an image. In a build of the index, each one asks the build command where each library lies, and saves the answer. The `rust` provider runs `cargo metadata --locked --offline`.

The `python` provider runs `python3 -I -m pip inspect`, or `python` if there is no `python3`. It does this only for a project without `.venv`. If that Python has no pip, such as one in a virtual environment that uv makes, the provider asks the same Python for its installed packages with `importlib.metadata` of the standard library. Both answers name the folder with the metadata of each package. The provider then reads the file `RECORD` of each package, which lists its files.

If the answer names a folder that your computer does not have, the folder lies in an image. The provider then asks the container service for the images, newest first, and takes the first one that has that folder. It gives each such library the [field](#fields-of-a-library) `fetch`. The call `fetch` makes a container of the image and never starts it. The call copies the library out of the container, makes sure that the copy is the library of the same name and version, and removes the container.

A crate is one folder. A Python package owns several entries in its folder of packages, such as folders, single files and its part of a namespace folder that it shares with other packages. The call copies only those entries. Only the plain files of the copy count, and the index keeps only the files that the provider names in `include`.

This works for a role that has the container service (see [Roles that need containers](configuration.md#roles-that-need-containers)), and for a build that you start by hand. No program of the image runs, and scratchcrew pulls no image. The provider accepts only an image id as the service prints it, and each call of the container program has a time limit.

If no image has the folder or if the copy fails, the library has no sources. The first message of a worker then says `in the image of the build, could not be read` with the reason. If the build command fails, each provider keeps the answer of an earlier build. Without an earlier answer, the `rust` provider lists the crates without sources, and the `python` provider names the reason in the note of the library `dependencies`.

The code that reads an image is in `app/crates/providers/src/image.rs`. The code that finds the image of a build, gives a library the field `fetch` and copies it out is in `app/crates/providers/src/build_image.rs`. Both know no build tool, so a provider of another language can use them with its own question to its build tool and its own check of the copy.

## Add a language

Put an executable program into the folder `providers` of your `scratchcrew` settings folder, usually `~/.config/scratchcrew/providers`. You can write it in any language. If it has the name of a provider of `scratchcrew`, it replaces that provider.

A provider runs on your computer with your rights. Before you add a provider, read it, also if an agent wrote it. `scratchcrew` never takes a provider from the repository that it indexes.

### Calls

`scratchcrew` starts each provider, also those that come with it, as a process of its own in the folder `/`. To try one of those by hand, set `SCRATCHCREW_STATE` and `SCRATCHCREW_CACHE` to empty folders and run `scratchcrew provider NAME CALL`.

| Call | Task |
|---|---|
| `PROVIDER list FOLDER` | Print one JSON object for each library of the repository in `FOLDER`, each on its own line. Print nothing for a repository without this language. |
| `PROVIDER fetch KEY TARGET` | Write the sources of one library into `TARGET`. Only a library with the field `fetch` needs this call. |
| `PROVIDER resolve FOLDER NAME [VERSION]` | Get one library from its package registry, whether the repository uses it or not. Print its JSON object, as `list` does. |
| `PROVIDER related FOLDER` | Print the libraries next to the direct ones, as `list` does: other modules of the same library, and the libraries that a direct one uses, one level. Give each the field `near`. Print nothing if your language has none. |
| `PROVIDER related FOLDER LIBRARY...` | Print only the libraries that these libraries use, one level, each with the field `near`. Each `LIBRARY` is a JSON object with the `ecosystem`, `name`, `version` and `source` of a library from your list. Leave out the libraries that the project names itself. `scratchcrew` ignores a printed library whose `near` is none of these names. |
| `PROVIDER origins FOLDER` | Print where each direct library comes from, for its [documentation](code-index.md#documentation). Print one JSON object for each library, with `ecosystem`, `name`, `version`, and if known `repository` (the https address of its code), `pages` (the address of its documentation) and `archive` (an archive with the HTML pages of its API). |
| `PROVIDER origin FOLDER NAME [VERSION]` | Print the same object for one library, whether the repository uses it or not. The name is that of `resolve`. |
| `PROVIDER public ECOSYSTEM NAME VERSION` | Print `true` if the public registry of this ecosystem has the library, else `false`. The name is that of `origins`. scratchcrew sends only such names to a service such as [context7](code-index.md#context7). If you are not sure, print `false`. `scratchcrew` never makes this call for a library that your list has, because the question tells its name to the registry. There, the [field](#fields-of-a-library) `public` answers. |
| `PROVIDER caches` | Print the folders of packages that you read sources from, one full path on each line, such as `~/.cargo/registry`. `scratchcrew` copies a library only from a place that workers see or from such a folder. |
| `PROVIDER uses FOLDER` | Print the names that the code uses from outside and that no build file names, one on each line. An example is a header of a system library. If the code of a work tree has other names than the code of the list that it takes over, `scratchcrew` builds the list again. Print nothing if each library of your language is in a build file. |
| `PROVIDER build-files` | Print the name patterns of the build files of your language, one on each line, such as `*.gradle.kts` or `Cargo.toml`. A `*` stands for any text. If only the folder tells what a file is, put the name of the folder in front, as in `.luarocks/config-5.*.lua` or `requirements/*.txt`. For files in any folder below one folder, write `**`, as in `buildSrc/**/*.kt`. `scratchcrew` builds the index again when a change holds such a file. For your provider, a build file counts up to four folders deep, but not in the folders `node_modules`, `build`, `target`, `out`, `dist`, `bin` and `obj`. For a provider that comes with `scratchcrew`, a build file counts in each folder that the provider reads, also if Git ignores the folder. Only a `package.json` or a lock file of JavaScript in an ignored folder does not count, unless a workspace names the folder, because many tools copy a `package.json` into their output. For example, `composer.json` in `build/tools` counts, because the provider `php` lists the packages of this project. During `scratchcrew run`, that build runs beside the run. The next workers start at once, and the run ends only after the build ends. |

A provider that comes with `scratchcrew` leaves out the folders into which build tools usually copy or download build files. Examples are `bin/Debug/net8.0/package.json` of .NET and the folder `_deps` of CMake. So a build of the project does not look like a change of its build files. The folder of a build can also have a free name, such as `cmake-build-debug`. So a provider leaves out each folder with a file that only a build tool writes, such as `CMakeCache.txt` or `pyvenv.cfg`. If you build in the folder of the project itself, the build files of the project still count. Composer can install packages into each folder of the repository. So `scratchcrew` reads the list of installed packages in the vendor folder of each project, and leaves out their folders.

The start of a worker calls `list` if no earlier index of the repository has a list for the same build files and the same providers, if that list has a library with the field `of_tree`, or if the call `uses` gives other names than for that list. So name each file that changes your list. If its name tells its use, put a pattern into `build-files`, because only a pattern finds a new file. If a build file gives it its name, put it into the field `reads` of the list. scratchcrew also looks into these files before a public registry learns a name. If the call `build-files` fails, scratchcrew sends no name out that lacks a proof. See [what the start of a worker takes over](code-index.md#what-the-start-of-a-worker-takes-over).

If your provider does not know a call, print nothing and exit with status zero. `scratchcrew` then skips it. If your provider fails, exit with a status other than zero. As the last line of standard output, print an object with the reason, such as `{"failed": "the registry gave no answer"}`. The reason can have more than one line, with `\n` between them. Without this object, `scratchcrew` shows the last lines of standard error, which can also hold log lines. The other providers still run. If your call `list` fails while it can run the build tool, `scratchcrew` keeps the reason and calls `list` again without `SCRATCHCREW_BUILD_IN`. Then print what the computer has already. If a call takes longer than 30 minutes, `scratchcrew` stops it.

| Variable | Meaning |
|---|---|
| `SCRATCHCREW_STATE` | Folder for results of this repository. All work trees of a repository share it. |
| `SCRATCHCREW_CACHE` | Folder for results that all repositories share |
| `SCRATCHCREW_BUILD_IN` | If set, you can run the build tool in this folder |
| `SCRATCHCREW_BUILD_AT_ONCE` | If set, a person asked for this build. Run it, whatever your last build said. |

Without `SCRATCHCREW_BUILD_IN`, only read files. The call `resolve` also downloads from its registry. Agents can start these calls, so do not run the build tool, a script of the repository or a program that the repository names.

For workers, `scratchcrew` runs a provider in the [sandbox](isolation.md) of a worker that writes. By hand, a provider runs without the sandbox. In the sandbox, these rules hold:

- The home folder is hidden, except for the toolchains and the folders that your call `caches` names. These are read-only.
- Your provider can write to `SCRATCHCREW_STATE`, `SCRATCHCREW_CACHE`, `SCRATCHCREW_BUILD_IN`, the target of `fetch` and the shared caches of the build tools.
- The git folder of the repository is read-only, also for a work tree that keeps it elsewhere. So a build file that asks git for the branch or a tag gets its answer.
- The network works.

Each such run has a room, which holds its own `/tmp` and `/var/tmp`. If you print a path below one of them, it means the room of that run, and `scratchcrew` keeps the sources before it removes the room.

A build tool such as Gradle keeps a cache of its own in the room of each worker, at a path below `/tmp`. The room of a call gets that cache only if your call `caches` names a folder in it, because `scratchcrew` must copy the whole cache into the room. If you name a folder below `/tmp` or `/var/tmp`, it is always the one of the room. A folder of the computer with the same path stays hidden.

For the call `build-files`, `scratchcrew` starts no process for a provider that comes with it. It starts a provider that you add, with no folder of packages in view.

### Libraries from a package registry

`scratchcrew index --library NAME` and the tool `code_index` first look for `NAME` in the lists of the providers. If no library of the list has this name, or the library has only signatures, or its sources are missing, `scratchcrew` calls `resolve`. If a list has the name and does not call it `public`, `scratchcrew` asks only the provider of that list. If no list has the name, but a build file does, it asks only the providers of this file. Else it asks the providers that found libraries in the repository. If none did, it asks all providers. With `--provider PROVIDER`, the command asks only that one.

`NAME` has the form of the registry. A caller can write a version after an `@` or after a space, for each provider. A provider that comes with `scratchcrew` gets such a version apart from the name. A provider that you add gets a version after an `@` as a part of `NAME`, and it gets `VERSION` only for a version after a space.

| Provider | Forms of `NAME` | Registry |
|---|---|---|
| `jvm` | `group:artifact[:version]` or `group:artifact[@version]`, a short name that the build or its platforms know, a Gradle plugin id | Maven Central, the repositories in the build files, Google, the Gradle plugin portal |
| `node` | `name[@version]`, `@scope/name[@version]` | npmjs |
| `python` | `name[@version]`, `name[==version]`, or a well-known import name such as `yaml` | PyPI |
| `rust` | `name[@version]` | crates.io |
| `go` | `module[@version]`, or a package path in the module, also after the version, as in `golang.org/x/text@v0.14.0/language` | The module proxy of `GOPROXY` |
| `dotnet` | `Name[@version]`, `Name/version` | nuget.org |
| `php` | `vendor/name[@version]` | The Composer servers in `composer.json`, Packagist |
| `lua` | `name[@version]`, `user/name[@version]`. A version without its revision, such as `3.1.0` for `3.1.0-1`, means the newest revision. | luarocks.org |
| `ruby` | `name[@version]` | rubygems.org |
| `c` | None, as there is no registry for all libraries | None |

Without a version, the provider takes the version of the repository: a lock file, a requirements file, `go.mod`, a .NET project file, the last build, a platform or a version catalog. If the repository names none, the provider takes the newest stable version. A library that is already on this computer needs no download.

The version can have the mark that the list of libraries shows, such as `1.0-1#3f2a9c`. A version without a mark takes any content of this version. A version with a mark takes only that content.

These are the rules for `resolve`. The last three hold for `related` too:

- If the caller asks for a version with a mark, and you have another content or none, exit with a status other than zero. Never print another content in its place.
- If `NAME` does not have the form of your registry, print nothing and exit with status zero. Then `scratchcrew` asks the other providers.
- If the registry does not have the library, exit with a status other than zero and say what you tried, with the address.
- If the repository has the library, and nothing on this computer proves that it is public, ask no public registry about it. See [which libraries count as public](code-index.md#which-libraries-count-as-public).
- Do not run the build tool. Read the files of the repository, and download only from the registry.
- Never run code of the downloaded package. Unpack only plain files, and no path that leaves the target folder. Such a path is no error. The build tool of the project can install the other files of that archive, so they belong into the index.
- Keep downloads in `SCRATCHCREW_CACHE`. If the registry gives a checksum, compare the download with it.

#### Private Composer servers

A `composer.json` can name Composer servers of its own in the field `repositories`, such as one that Satis built. The provider `php` gets a package from such a server if the vendor folder does not have it. The address of the archive comes from `composer.lock`. Without a lock file, the provider asks the servers in the order of `composer.json`.

- If a server is on this computer or in a private network, name its host in [`allow_hosts`](configuration.md). Without that, the provider does not open it, because a worker can change `composer.json` and `composer.lock`. The rule holds for each redirect too.
- scratchcrew uses [no login](code-index.md#logins), also none that Composer has. If a server asks for one, run `composer install`. The provider then reads the package from the vendor folder.
- An archive without a checksum and without a commit is not downloaded, because nothing says which content is the right one. Run `composer install` for such a package too.
- Packagist does not learn the name of a package that can be private. It gets no question about a package that the project has from another place, or that no lock file explains. If a server gives no answer, or if `composer.json` turns Packagist off, no question about any other package goes to Packagist either.

The code of such a package goes only into the index. It does not go into the cache that all workers share.

These variables set the registries. A value of `SCRATCHCREW_MAVEN_REPOSITORIES` replaces the whole list. Put spaces between the addresses. A `file://` address works too.

A server that you name here can have private packages. So a package from it does not count as public, its version gets a mark of its content, and its name does not go to a service such as [context7](code-index.md#context7). scratchcrew keeps the downloads of each server apart. If your servers are copies of the public registries, set `SCRATCHCREW_REGISTRIES_ARE_PUBLIC=1`.

| Variable | Default |
|---|---|
| `SCRATCHCREW_MAVEN_REPOSITORIES` | Maven Central, the repositories of the build files, Google, the Gradle plugin portal |
| `SCRATCHCREW_NPM_REGISTRY` | `https://registry.npmjs.org` |
| `SCRATCHCREW_PYPI_URL` | `https://pypi.org` |
| `SCRATCHCREW_CRATES_INDEX` | `https://index.crates.io` |
| `GOPROXY` | `https://proxy.golang.org` |
| `SCRATCHCREW_NUGET_URL` | `https://api.nuget.org/v3-flatcontainer` |
| `SCRATCHCREW_PACKAGIST_URL` | `https://repo.packagist.org` |
| `SCRATCHCREW_LUAROCKS_URL` | `https://luarocks.org` |
| `SCRATCHCREW_RUBYGEMS_URL` | `https://rubygems.org` |
| `SCRATCHCREW_REGISTRIES_ARE_PUBLIC` | Not set. `1`: each server in a variable of this table is a copy of its public registry. This does not hold for `GOPROXY`. |

Some addresses come from a file of a project or of a package, such as a gem server in `Gemfile.lock` or the repository in a rockspec. The built-in providers follow such an address only if it leads to a public host, also after a redirect. `scratchcrew` gives each provider the variable `SCRATCHCREW_ALLOW_HOSTS`, a JSON list of the hosts of the setting [`allow_hosts`](configuration.md), and these hosts count as well. So a server in your own network needs an entry there.

If a server of a Java build gives no answer or refuses a file, the libraries of the other servers stay in the list. These limits come from the build tools:

- Maven waits very long for a server that accepts the connection and then never answers. The build then ends with its time limit and counts as failed. The list gives the reason.
- If a server gives Maven no answer, Maven leaves out each server of the same host, also one with another port.
- If a server gives Gradle a server error for one library, such as the status 500, Gradle does not ask this server again in the same build. The other libraries of this server then come without code, unless the cache of Gradle has them.
- The build runs again without a server that failed. The build tool then asks the other servers of the build files for the libraries of that server, so these servers can learn their names.
- If a server refuses Maven one library, one more call gets the other libraries of that server. There is no such call if the folder `.mvn` of the project has options for Maven, because Maven does not read them for it. There is also none if a mirror stands in for a server of the build, such as one of your Maven settings, because the call could then reach another mirror, and none for a library with a `SNAPSHOT` version. These libraries then come without code, unless the local repository has them.

While the [way to the web is closed](web-tools.md#when-the-web-does-not-answer), a provider gets the variable `SCRATCHCREW_WEB_CLOSED`. Its value is the JSON of the cause, with the list `reached` of the sites that answered before. The built-in providers then ask no registry, except a site of that list, and fail at once. A provider of your own can do the same.

The built-in providers also start no program that downloads by itself, because such a program does not say which sites it asks:

| Provider | While the way to the web is closed |
|---|---|
| `jvm` | Gradle and Maven run offline and take only what their caches hold. For Maven, the caches must also hold the dependency plugin that the provider uses, from an earlier build of the index. If a wrapper must download its build tool first, it does not run, and SDKMAN installs nothing. If a build fails offline, it does not run again while the way stays closed, unless the build files change. |
| `go` | `go mod download` does not run. The modules in the module cache still count. |
| `dotnet` | `dotnet restore` does not run, because it has no offline mode. The packages of the last restore still count. |
| `c` | CMake and Meson configure the project without downloads. Conan and vcpkg take only what this computer has. If a library is missing, this fails, and it does not run again while the way stays closed, unless the build files change. |

After the way opens again, a provider no longer gets the variable, and its next call downloads as before.

### Fields of a library

| Field | Needed | Meaning |
|---|---|---|
| `ecosystem` | Yes | Short name, such as `rust` or `nuget` |
| `name` | Yes, unless the entry has `unlisted` | Library name. Use `std` for the standard library. |
| `version` | No | Exact version that the project uses. If the same version can have other content in another work tree, add `#` and a mark of the content, such as `1.0-1#3f2a9c`. A request finds the library with and without the mark. |
| `direct` | No | `true`: the project names the library itself. `scratchcrew` indexes these at once. |
| `standard` | No | `true` for a library that comes with the language |
| `source` | No | Full path of a folder or a zip archive with the sources |
| `languages` | No | Files whose names do not say their language, such as the C++ header `optional`. An object with the language as the key, as the graph program names it, and a list of paths below `source`, such as `{"cpp": ["optional"]}`. |
| `parts` | No | Only these folders and files below `source` |
| `include` | No | Only files with these name endings. Without it, `scratchcrew` takes each text file. |
| `exclude` | No | Folder names to leave out |
| `fetch` | No | A key. To get the sources, `scratchcrew` gives it to the call `fetch`. |
| `missing` | No | Why there are no sources |
| `guessed` | No | `true` if nothing names this version of a standard library before the build runs. `scratchcrew` then waits for the build before it indexes the library. |
| `download` | No | What brings the sources over the web, such as a command of the build tool. `scratchcrew` adds it to `missing` only while the way to the web is open. |
| `signatures` | No | `true`: the sources are signature files from compiled code, or headers without the code. `scratchcrew` then tries `resolve` for the real sources when an agent asks for the library. A lookup also searches the text of these files. |
| `names` | No | Other names of the library, such as the import names of a Python package |
| `manages` | No | Names of libraries that a build can add, such as those of a platform, each as `group:artifact:version`. `scratchcrew artifacts` searches them. An entry with this list is no library itself. |
| `import` | No | The line that imports a name of this library, with the marks below. A lookup shows it for each type. |
| `import_skip` | No | How many folders at the start of a file path are not part of the import path, such as 1 for `src` of a Rust crate |
| `imports` | No | An object for files whose path does not say their import line, such as the headers of C. Each key is an import line, and its value is the list of the files that it brings, as paths below `source` or below the folder of `fetch`. A lookup shows the line for each name of these files. |
| `imports_of_names` | No | An object for names that several files define, or that a file defines for other files only, such as `size_t` of C. Each key is an import line, and its value is the list of the names that it brings. Write a dot behind each namespace, as in `std.size_t`. A lookup shows this line and not the one of the file. |
| `of_tree` | No | `true`: another work tree of the repository with the same build files can have other content for this library, because the build files name no checksum or commit of it. Then no other work tree takes over this library, and `scratchcrew` indexes it again when one of its files changes. Give the library a `version` with a mark of its content or of its work tree, because the index keeps one copy of each version. |
| `inputs` | No | The files and folders of the work tree that this library is made from and that are no build files, such as a patch. Each is a path below the work tree. If one of them changes, `scratchcrew` builds the list again. A library with this field counts as one with `of_tree`. |
| `reads` | No | The files and folders of the work tree that decide the list and that `build-files` cannot name, because a build file gives them their name. An example is a file with versions that a build file imports. Each is a path below the work tree, and it can be one that does not exist yet. If the content of one of them changes, `scratchcrew` builds the list again. Another work tree takes over the list only if it has the same content there. An entry can have this field and no `name`. Then it is no library itself. |
| `other_build` | No | An object: the version comes from a build of other build files or patches, because this work tree has no build of its own or changed after it. Its field `named` is the version that the build files name now, if they name exactly one. Its field `is_own` is `true` if the work tree itself has this version, in an installation or a lock file that is older than its build files. The list and the lookups then say that the version can be wrong. |
| `public` | No | `true`: a file on this computer proves that the library comes from the public registry of the language. If no file names a registry, that is no proof. A library with a mark of its content can have this field too, because it speaks only of the name. An example is a release that somebody edited in the work tree. Without this field, `scratchcrew` sends the name of the library to no other provider and to no service such as [context7](code-index.md#context7). |
| `unlisted` | No | Names of libraries that the files of the repository have and your list lacks, such as one that is not installed. In an entry without `public`, each of them counts as a name that nothing proves to be public. Put the names with a proof into another entry, which has `public`. An entry can have this field and no `name`. Then it is no library itself. |
| `near` | No | Only for `related`: the name of the library that this one belongs to |
| `passes_on` | No | The names of the other libraries whose names this one gives out as its own, such as with `export * from`. An empty list says that there are none. Do not set it if you do not know. Then `scratchcrew` looks whether the library has code of its own. |
| `without_code` | No | `true`: the library is complete and has no code of its own, such as a package that only brings others. Do not set it if you do not know, for example because the library is not installed. If a library has files, `scratchcrew` finds out itself whether they hold code. |

The marks of `import` come from the path of the file that defines the name. The path starts below the sources of the library:

| Mark | Meaning | Example for `io/demo/Core.java` |
|---|---|---|
| `{name}` | The name | `Core` |
| `{folder}`, `{folder::}`, `{folder/}`, `{folder\}` | The folders of the file, joined with `.`, `::`, `/` or `\` | `io.demo` |
| `{module}`, `{module::}`, `{module/}`, `{module\}` | The folders and the file name without its extension, but without a file name such as `mod`, `lib`, `__init__` or `index` | `io.demo.Core` |
| `{module=NAME}` | The same as `{module}`, but only the file name `NAME` is left out | `io.demo.Core` |

Examples: `import {folder}.{name};` for Java and Kotlin, `use serde::{module::}::{name};` for Rust, `from {module} import {name}` for Python, `require("{module=init}")` for Lua, `import "example.org/lib/{folder/}"` for Go, `use Monolog\{folder\}\{name};` for PHP.

`scratchcrew` indexes a library with the same `ecosystem`, `name` and `version` once for all repositories. So a version must name one content. A package that is no release of the public registry, such as a fork, a patched package or one from a folder, needs a version of its own. The providers that come with `scratchcrew` add a mark of its commit, its checksum or its work tree, as in `1.0.0#0123456789ab`.

If a library publishes no sources, write signature files. A signature file holds the public classes and functions without their bodies. It must be valid for the grammar of its language, because the code graph loses each line that does not parse, and often the lines around it. The `jvm` provider does this. The `dotnet` provider writes the C# code that its decompiler gives.

This is an example of a line:

```json
{"ecosystem":"go","name":"example.org/lib","version":"v1.2.0","direct":true,"source":"/path/to/lib@v1.2.0","include":[".go"]}
```
