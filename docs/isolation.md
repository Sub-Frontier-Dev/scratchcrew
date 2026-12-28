# Isolation

Workers are language models that run commands on your computer. A model makes mistakes, and a web page or a file can contain text that tries to steer it. So scratchcrew treats each command of a worker as a program that you do not trust.

This page says what a worker can reach, how that works, and what it does not protect you from.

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

The git data of the repository is read-only for the worker, so it cannot commit, change branches or install a git hook. A reviewer still reads the code from before the change: its task names that commit, and `git show` and `git archive` only read the git data. scratchcrew does all git steps itself, outside the sandbox. It never trusts git settings from the folder of a worker. The code index can answer a worker from the graph of your checkout. Such an answer names only files of the work tree of that worker.

### 2. A file system without your home folder

Each command runs in [bubblewrap](https://github.com/containers/bubblewrap), the tool that Flatpak uses too. The command sees the system folders read-only and an empty folder where your home folder is. scratchcrew then puts back what a build needs: the toolchains, the folders of your `PATH`, and the work tree. It also puts back, read-only, what a worker and its tools read: the file `scratchcrew.toml`, the folder `providers` beside it, the lists of the code index and its copies of the libraries of this repository, the folders of the task file, the plan and the checklist, the program scratchcrew and its files for workers, and a certificate file that a variable such as `SSL_CERT_FILE` names. So write no key into `scratchcrew.toml`. Name the environment variable that holds it, as the settings `api_key_env` do.

These stay hidden: SSH and GPG keys, browser profiles, your other projects, `~/.gitconfig`, and files that often hold passwords, such as `~/.npmrc` and `~/.m2/settings.xml`. The sockets of your desktop session and your SSH agent are hidden too. The commands do not get the API key of the model.

A command also has its own list of processes. It cannot see or stop yours.

### 3. A network for each worker

Each worker gets its own network, connected to the outside by [pasta](https://passt.top), which rootless Podman uses too. `localhost` is then private to that worker. Two workers can both start a server on port 8080, and neither can reach a database that you run on your computer, unless one of the ports below leads to it.

scratchcrew connects only these ports of your `localhost` to that network:

- Each port of the setting `host_ports`.
- The port of a proxy that your proxy variables name on `localhost`.
- Port 53, if the name server of your computer listens on `localhost`.
- For a role with the container service, the range of ports that your system gives out by itself. The container service publishes the ports of containers there, so such a role can also reach each other program that listens on a port of that range.

A role that the setting `host_network` names has no network of its own and reaches every port of your `localhost`.

### 4. The file tools

crewhand runs tools such as `read` and `grep` in its own process, outside bubblewrap. So scratchcrew resolves all links in each path of such a call, and checks the path against the same view. It refuses a link in the work tree that leads to `~/.ssh`.

## Download caches

Workers do not use your own caches, such as `~/.m2` or `~/.npm`. They share a separate set in `~/.cache/scratchcrew`, so they download each library only once. A worker that misbehaves can put a bad file into that shared set, and another worker can then use it. Your own builds cannot use it.

## What it does not protect you from

Read this list before you point workers at anything sensitive.

- The web is open. If a text steers a worker, the worker can send out everything that it can read: the repository, files outside your home folder, and the toolchain folders.
- Workers can read data outside your home folder. Examples are `/srv`, `/mnt` and mounted drives. Hide them with the setting `hide`.
- Your local network is open. A worker can reach your router or a NAS as any program of yours can.
- scratchcrew passes your environment variables on. It keeps every key that `scratchcrew.toml` names, and a few well-known ones, from the commands of a worker. Other secrets that you exported in your shell reach them. Start scratchcrew from a shell without them.
- Containers open the sandbox. A role that can use Docker or Podman can mount any folder of yours into a container. scratchcrew lets a worker change only the containers that the workers of its own work tree made, but it does not check what they mount. A worker can use and remove each image of the container service.
- Containers of a worker have no host network. The commands of each worker have a network of their own, so that two workers can use the same port. A container with `--network=host` is on the network of the computer, where the worker's commands cannot reach it. scratchcrew refuses it and says what works: publish a port with `-p` and use `127.0.0.1`, or put the containers on one network of their own.
- **Containers on Podman without root map your user to itself.** Podman without root makes your user the root of a container, and each other user of the container a stranger to your files. A test that mounts a folder then fails where it passes with Docker: the user of the image cannot write the folder. So scratchcrew gives each container that a worker makes the user namespace `keep-id`: your user id is the same id inside. The container still starts as the user of its image, or as root if the image names none. This covers an image that starts as root and changes to a user id from a variable, and a container that is started with a user id. A pod gets the same user namespace, and the containers in it start the same way. A call that names a user namespace of its own stays as it is. The setting `containers_keep_user = false` of `[sandbox]` turns this off.
  - An image can then show a size that is too large. For a container with this user namespace, Podman can store a second copy of the top layer of the image, with other owners of the files. `podman images` and `podman image inspect` count that copy. So an image can show about its real size plus the size of its top layer, also after the container is gone. `podman save IMAGE | wc -c` gives about the size without the copy. A worker whose containers get this user namespace hears this in a note at its start.
- **Your own hooks run outside the sandbox.** A program of `[hooks]` in `scratchcrew.toml` runs as your user. Keep it where no worker can write, and do not let it run code of the repository. See [hooks of your own for workers](configuration.md#hooks-of-your-own-for-workers).
- Build files run on your side in one case. If you run `scratchcrew index --build` yourself, the build tool of the repository runs as your user, like any build that you start by hand.
- The build tool of the code index uses the network of your computer. When a worker starts, scratchcrew can run the build tool of the repository to find its libraries. That run has the file system of the sandbox, but not the network of a worker. So a build file can then reach the services on your `localhost`, also one that an earlier worker changed, for example when its reviewer starts. `SCRATCHCREW_BUILD=0` turns the build tool off.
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
