# Isolation

Workers are language models that run commands on your computer, and several of them work at the same time. The sandbox keeps them apart. Each worker that writes has its own copy of the repository, and each worker has its own `/tmp`, its own network and its own containers. This prevents most conflicts between workers, and between a worker and your own files. The lists below name the rest.

The sandbox is not a wall against a model that attacks on purpose. A model makes mistakes, and a web page or a file can contain text that tries to steer it. The sandbox closes the ways that a model takes by accident, and it makes an attack harder. It does not close every way for a model that looks for one, and this page names the ways that we know. If you do not trust a model or the text that it reads, run everything in [a container](container.md) or a virtual machine that holds only the project.

This page says what a worker can reach, how that works, and what the sandbox does not protect you from.

## The short version

| | A worker that writes code | A worker that only reads |
|---|---|---|
| Your home folder | hidden | hidden |
| Its own copy of the repository | read and write | read |
| Your checkout of the repository | read, without the files that git ignores | read |
| System folders such as `/usr` and `/etc` | read | read |
| Toolchains in your home folder, such as `~/.cargo/bin` or `~/.nvm` | read | read |
| `/tmp` | its own, until the worker ends | its own, empty for each command |
| The internet and your local network | open | open |
| Services on `localhost` of your computer | closed, except the ports that [layer 3](#3-a-network-for-each-worker) names | the same |
| Docker or Podman | closed, unless you allow it | closed, unless you allow it |

If scratchcrew cannot set up a part of this, it runs no command. It does not fall back to a run without protection.

## How it works

Four layers work together. They are normal Linux features, and none of them needs root.

```text
your computer
└── scratchcrew and crewhand           your user, outside the sandbox: model requests, git, merges
    └── a worker's command
        1. work tree       a separate copy of the repository, on its own branch
        2. bubblewrap      a file system view without your home folder
        3. pasta           a network of its own
        4. file checks     the same view for tools that read and write files
```

### 1. A work tree for each worker

A worker that writes never works in your checkout. It gets a [git work tree](https://git-scm.com/docs/git-worktree): a second folder of the same repository, on a branch of its own. Two workers cannot overwrite each other's files. A reviewer reads the work tree of the worker, or it works in a copy of its own that holds the change. scratchcrew removes the copy at the end. A worker that only reads and has no work tree, such as the planner or a researcher, reads your checkout in place and cannot write there. Such a worker can also read the files that git ignores, such as `.env`.

The git data of the repository is read-only for the worker, so it cannot commit, change branches or install a git hook. A reviewer still reads the code from before the change: its task names that commit, and `git show` and `git archive` only read the git data. scratchcrew does all git steps itself, outside the sandbox. In these steps it runs no hook, so a hook that your project keeps in the repository does not run at a merge. It also does not run when scratchcrew makes a work tree. For the steps that take the change of a worker, it reads no git settings from the folder of that worker. The code index can answer a worker from the graph of your checkout. Such an answer names only files of the work tree of that worker.

### 2. A file system without your home folder

Each command runs in [bubblewrap](https://github.com/containers/bubblewrap), the tool that Flatpak uses too. The command sees the system folders read-only and an empty folder where your home folder is. scratchcrew then puts back what a build needs: the toolchains, the folders of your `PATH`, and the work tree. The toolchains include the programs of pipx and uv. These can be in any folder, for example with `PIPX_HOME` or `UV_TOOL_DIR`, if a folder of your `PATH` has the link to the program. If a Python environment is on your `PATH`, its modules come back too: the file `pyvenv.cfg` and the folders `lib` and `lib64` beside `bin`. Other files in its folder stay hidden. It also puts back, read-only, what a worker and its tools read: the file `scratchcrew.toml`, the folder `providers` beside it, the lists of the code index and its copies of the libraries of this repository, the folders of the task file, the plan and the checklist, the program scratchcrew and its files for workers, and a certificate file that a variable such as `SSL_CERT_FILE` names. So write no key into `scratchcrew.toml`. Name the environment variable that holds it, as the settings `api_key_env` do.

These stay hidden, unless a setting or [a link on your `PATH`](#what-it-does-not-protect-you-from) shows them: SSH and GPG keys, browser profiles, your other projects, `~/.gitconfig`, and files that often hold passwords, such as `~/.npmrc` and `~/.m2/settings.xml`. The sockets of your desktop session and your SSH agent are hidden too. The commands do not get the API key of the model.

A command also has its own list of processes. It cannot see or stop yours.

### 3. A network for each worker

Each worker gets its own network, connected to the outside by [pasta](https://passt.top), which rootless Podman uses too. `localhost` is then private to that worker. Two workers can both start a server on port 8080, and neither can reach a database that you run on the `localhost` of your computer, unless one of the ports below leads to it.

scratchcrew connects only these ports of your `localhost` to that network:

- Each port of the setting `host_ports`.
- The port of a proxy that your proxy variables name on `localhost`. A worker can reach through such a proxy what the proxy can reach. The [web cache](web-tools.md#the-web-cache) of scratchcrew is such a proxy, and it refuses a request to an address of your computer.
- Port 53, if the name server of your computer listens on `localhost`.
- For a role with the container service, the range of ports that your system gives out by itself. The container service publishes the ports of containers there, so such a role can also reach each other program that listens on a port of that range.

A role that the setting `host_network` names has no network of its own and reaches every port of your `localhost`.

### 4. The file tools

crewhand runs tools such as `read` and `grep` in its own process, outside bubblewrap. So scratchcrew resolves all links in each path of such a call, and checks the path against the same view. It refuses a link in the work tree that leads to a hidden folder, such as `~/.ssh`.

## Download caches

Workers do not use your own caches, such as `~/.m2` or `~/.npm`. They share a separate set in `~/.cache/scratchcrew`, so they download most libraries only once. A worker that misbehaves can put a bad file into that shared set, and another worker can then use it. Your own builds cannot use it.

What a Maven or Gradle build installs itself stays apart for each worker. `mvn install` writes into a folder of its worker in the shared repository, which goes away with the worker. `publishToMavenLocal` of Gradle writes into the home folder of the worker. So no worker takes the Maven or Gradle build of another worker as a library. A build of one part of a project finds the other parts only in its own work tree, for example with `mvn -pl PART -am`, or in what its own worker installed. A check of the task starts without what the worker installed. Maven before 3.9 and an older Maven wrapper do not know this separation. They keep everything in the home folder of the worker, so they share no downloads.

NuGet packages stay apart for each work tree. Each work tree has a packages folder of its own, and NuGet only reads the shared set. A package that came from a public site gets a copy in the shared set when a worker ends, or when the code index lists the packages. A package from a folder stays with its work tree. So does a package from a feed on your own computer, in a container or in your local network. That covers a package that your project builds itself. So no work tree takes the NuGet package that a worker built in another one. After a work tree is gone, its packages folder goes away when the next worker starts. Workers that run at the same time each download a package that the shared set does not hold yet.

Each worker has a cache of Composer of its own, which goes away with the worker. Composer names an archive in its cache only by its address, and it takes the archive without a look at the content. An address such as `dist/lib.zip`, or one of a server on `localhost`, means another package in each work tree. In a shared cache, a worker would get the package that another worker built. So each worker downloads its Composer packages once.

A build file that reads a package through `$(NuGetPackageRoot)` finds only the packages that its own work tree downloaded. A package from the shared set is not there. The path property of a package, which `GeneratePathProperty` turns on, names the right place in both cases.

Rocks of LuaRocks are not shared. LuaRocks names its cache only after the address of a server, so with one shared cache a worker could get a rock that another worker built and served on the same local address. Each worker has the cache in its own home folder and downloads its rocks itself. What `luarocks make` and `luarocks install` write goes into the work tree or, with `--local`, into the folder `~/.luarocks`. Each work tree has a folder of its own there. It starts with a copy of the rocks in your `~/.luarocks`, without the settings and the key of LuaRocks. So a worker can use your rocks and install more, and it changes neither yours nor those of another work tree. A rock that you install later is not in the copy, and neither is a file that your user cannot read.

Ruby gems stay apart for each work tree too. `gem install` and `bundle install` write into a gem folder of the work tree, so a check or a later worker of the task finds the gems of an earlier one. A project that sets a path of its own for Bundler, such as `vendor/bundle`, keeps that path. Workers share no downloaded gem files, because a gem file does not say which server gave it. A project can tell Bundler to use a mirror, and Bundler then keeps the gems of the mirror under the name of rubygems.org. So the first `bundle install` in a new work tree downloads the gems that you did not install yourself. Gems that you installed yourself are visible to workers only if they lie in a folder that workers may read, such as the folder of a Ruby version manager.

The build tools of C and C++ share no downloads. CMake and Meson write their downloads into the work tree. Conan and vcpkg keep their packages in the home folder of the worker, so no worker takes a package that another one built. This has two effects. Each work tree downloads its libraries itself. And vcpkg works only from a folder that the worker can write, such as a copy in the project.

Do not set `MESON_PACKAGE_CACHE_DIR` or `VCPKG_DOWNLOADS` to one folder for all workers. Both tools find an archive there by its file name. Two libraries can have an archive with the same name, such as `1.0.0.tar.gz`. Meson then stops with an error. vcpkg takes the archive of the other library if the port does not check the hash.

A command that cleans a shared cache removes files that a build of another worker reads at that moment. Examples are `npm cache clean --force`, `go clean -modcache` and `mvn dependency:purge-local-repository`.

## What it does not protect you from

Read this list before you point workers at anything sensitive.

- The sandbox gives each worker a work environment of its own. It is no defense against a model that places a link on purpose to reach your files. A folder on your `PATH` is readable for workers, also if it is a link to another folder. The same holds for `pyvenv.cfg`, `lib` and `lib64` of a Python environment whose `bin` folder is on your `PATH`, or to whose program a link on your `PATH` leads. If such a folder is in a project, a change of the project can put a link there. A worker can then read the folder that the link leads to, also one of your home folder that is hidden otherwise, such as `~/.ssh`. To prevent this, keep the program folders of a checkout off your `PATH`. Look at the settings of tools such as direnv too, because they can add such folders.
- The web is open. If a text steers a worker, the worker can send out everything that it can read: the repository, files outside your home folder, and the toolchain folders.
- Workers can read data outside your home folder. Examples are `/srv`, `/mnt` and mounted drives. Hide them with the setting `hide`.
- Your local network is open. A worker can reach your router or a NAS as any program of yours can.
- A service that listens on all addresses of your computer is open to a worker through a second address of the computer, such as the one of a VPN or of the Docker bridge. A service that listens only on `localhost` is not.
- scratchcrew passes your environment variables on. It keeps every key that `scratchcrew.toml` names, and a few well-known ones, from the commands of a worker. Other secrets that you exported in your shell reach them. Start scratchcrew from a shell without them.
- Containers open the sandbox. A role that can use Docker or Podman can mount any folder of yours into a container. scratchcrew lets a worker change only the containers that the workers of its own work tree made, but it does not check what they mount. A worker can use and remove each image of the container service. scratchcrew refuses only a prune of images that names no label, and a prune of the build cache.
- Names in the container service are shared. Two workers that give a container, a volume or an image the same fixed name get the same thing, or an error. A volume with a fixed name is one volume for all workers and for you. Let a test choose its names itself, as Testcontainers does.
- The container service must have its socket on this computer. scratchcrew takes the socket that `DOCKER_HOST` names, or without that variable the usual socket of Docker or Podman, and puts a socket of its own in front of it for each worker. If `DOCKER_HOST` names a service on another computer, the workers get no container service. A `CONTAINER_HOST` of your own stays as it is, so the `podman` program of a worker then goes to the service that it names, without that socket in front.
- Containers of a worker have no host network. The commands of each worker have a network of their own, so that two workers can use the same port. A container with `--network=host` is on the network of the computer, where the worker's commands cannot reach it. scratchcrew refuses it and says what works: publish a port with `-p` and use `127.0.0.1`, or put the containers on one network of their own.
- Containers on Podman without root map your user to itself. Podman without root makes your user the root of a container, and each other user of the container a stranger to your files. A test that mounts a folder then fails where it passes with Docker: the user of the image cannot write the folder. So scratchcrew gives each container that a worker makes the user namespace `keep-id`: your user id is the same id inside. The container still starts as the user of its image, or as root if the image names none. This covers an image that starts as root and changes to a user id from a variable, and a container that is started with a user id. A pod gets the same user namespace, and the containers in it start the same way. A call that names a user namespace of its own stays as it is. The setting `containers_keep_user = false` of `[sandbox]` turns this off.
  - An image can then show a size that is too large. For a container with this user namespace, Podman can store a second copy of the top layer of the image, with other owners of the files. `podman images` and `podman image inspect` count that copy. So an image can show about its real size plus the size of its top layer, also after the container is gone. `podman save IMAGE | wc -c` gives about the size without the copy. A worker whose containers get this user namespace hears this in a note at its start.
- Your own hooks run outside the sandbox. A program of `[hooks]` in `scratchcrew.toml` runs as your user. Keep it where no worker can write, and do not let it run code of the repository. See [hooks of your own for workers](configuration.md#hooks-of-your-own-for-workers).
- Build files run on your side in one case. If you run `scratchcrew index --build` yourself, the build tool of the repository runs as your user, like any build that you start by hand.
- The build tool of the code index uses the network of your computer. When a worker starts, scratchcrew can run the build tool of the repository to find its libraries. That run has the file system of the sandbox, but not the network of a worker. So a build file can then reach the services on your `localhost`, also one that an earlier worker changed, for example when its reviewer starts. `SCRATCHCREW_BUILD=0` turns the build tool off.
- A worker can read the git data of the whole repository. That holds the branches with the work of the other workers, also work that is not finished. A worker cannot change them.
- scratchcrew runs git on your side for the code index, and it asks the work tree where its git folder is. A command can make a git folder of its own, name it in its work tree, and give it settings by which git starts a program. That program then runs outside the sandbox. The steps that take the change of a worker do not go by the work tree: they take the git folder from your repository.
- git runs the filters and the merge drivers of your own git settings on the files of a worker, when scratchcrew stages or merges a change or makes a work tree. An example is the filter of git-lfs. A filter that loads code from its current folder loads it from the work tree.
- It is a sandbox, not a virtual machine. All workers share the kernel of your computer. A hole in the kernel is a hole in the sandbox.
- You still merge the result. Read the change before you run it outside the sandbox.

If that is not enough, run everything in [a container](container.md) or a virtual machine that holds only the project.

## Change what workers can reach

All of this is in the table `[sandbox]` of `scratchcrew.toml`. [The configuration page](configuration.md) lists every setting.

```toml
[sandbox]
read = ["~/reference-project"]   # show this folder to the workers, read-only
hide = ["/srv", "/mnt"]          # hide more folders
host_ports = [5432]              # let the workers reach this port of your localhost
containers = ["coder"]           # this role may use Docker or Podman, see the list above
memory_max_mb = 8192             # stop a command that needs more memory
```

These rules help:

- A worker cannot ask for a folder that it needs. If a task names a file that the sandbox hides, scratchcrew does not start the worker and names the file. Put the file into the folder of the task file, or add its folder to `read`, and start the worker again. If the task file lies directly in a shared folder such as `/tmp` or `/var/tmp`, directly in your home folder or a folder above it, or at the top of a checkout, the worker can read only the task file of that folder, so use `read` there.
- A `task-reviewer` and a worker that continues a session start even if the sandbox hides a file that their task names. They get a note that names the file, because their text can quote another worker. A work tree of a worker never counts as such a file.
- Keep the plan and the notes of a run in a folder without secrets. Workers can read the folder that holds their task, and so can the reviewer of their work.
- Give containers only to the roles that run tests with them.

## Fedora and other systems with SELinux

Fedora, RHEL and similar systems ship SELinux rules for pasta. With these rules, scratchcrew cannot set up the network of a worker. The worker then does not start, and the error contains `Permission denied`.

We recommend that you run scratchcrew in [a container](container.md). This works on these systems without a change to SELinux.

If you do not want a container, let the workers share the network of your computer: `export SCRATCHCREW_SANDBOX_HOST_NETWORK=1`. The file system stays protected, but workers can then reach the services on your `localhost` and each other's ports.

## Check it

`scratchcrew doctor` runs a command in a real sandbox and makes a network like that of a worker. It says what is missing. The scripts `sandbox*.sh` in `worker/tests` test the rules of this page one by one.
