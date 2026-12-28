# Troubleshooting

Start with `scratchcrew doctor`. It tests the programs, the configuration, the sandbox, the model servers and the services of scratchcrew, and names the fix for each problem.

## The worker does not start

### `pasta could not connect the namespace of the network` or `no own network for the command`

The sandbox could not give the worker or the command a network of its own. pasta is the program that makes the connection to this network. If the message contains `Permission denied`, SELinux blocks pasta. This is the normal case on Fedora and RHEL. Run scratchcrew in [a container](container.md), or let the workers share the network of your computer: `export SCRATCHCREW_SANDBOX_HOST_NETWORK=1`. [Isolation](isolation.md#fedora-and-other-systems-with-selinux) says what you give up.

### `bwrap: setting up uid map: Permission denied` or `Operation not permitted`

The system does not let normal users make namespaces, which the sandbox needs. A worker can still start, but it can run no command. Ubuntu 24.04 and newer do this through AppArmor. Run scratchcrew in [a container](container.md), or allow namespaces for all programs of the system:

```bash
echo 'kernel.apparmor_restrict_unprivileged_userns = 0' | sudo tee /etc/sysctl.d/60-userns.conf
sudo sysctl --system
```

### `this version of pasta cannot forward the published ports of containers`

Only roles that use Docker or Podman need this. Debian 13 and Ubuntu 24.04 ship a pasta that is too old for it. Run scratchcrew in [a container](container.md), or install a newer `passt` package.

### `the container socket of ... did not start` or `ended before it served`

A role that uses Docker or Podman runs no command without its container socket, the connection to the container service. The end of the message says why the socket is missing. `path must be shorter than SUN_LEN` means that the path of the cache folder is too long for a socket. In this case, set `SCRATCHCREW_CACHE_DIR` to a folder with a shorter path.

### `cannot start the harness crewhand`

scratchcrew does not find the program crewhand, which runs each worker. Install it from your clone of its repository with `cargo install --locked --path crewhand`, or set `CREWHAND_BIN` to the full path of the program.

### The error names codebase-memory-mcp

This is the program of the code index, and it is missing or too old. Run `scratchcrew graph install`. To work without the code index, set `export SCRATCHCREW_INDEX=0`.

### `the task names files that the sandbox of the ... worker hides`

Workers do not see your home folder. The message lists the hidden files. Put each file into the folder of the task file, or add its folder to `read` in the table `[sandbox]` of `scratchcrew.toml`. Then start the worker again. If a worker continues a session, it starts in any case, and scratchcrew prints a warning that names the files.

## The worker starts and fails

### A connection error

The model server does not answer. Make sure that `base_url` in `scratchcrew.toml` is correct. Inside the container, `127.0.0.1` is the container and not your computer. See [A model server on your computer](container.md#a-model-server-on-your-computer).

### 401 or 403

The key is wrong, or the variable that `api_key_env` names is not set in this shell. The server can also refuse the model for your plan or your budget. If this happens in a run, no worker starts on that endpoint until you allow it again. See [when a model server refuses the account](running-a-plan.md#when-a-model-server-refuses-the-account).

### The worker forgets its task or stops in the middle

The context of the server is often smaller than `context_window` says. Set both to the same size. We recommend 128,000 tokens or more.

### The report shows text such as `<function name=...>`

The model writes tool calls as plain text. The server needs the right tool call parser or chat template for this model. Look into the documentation of your model server, or use another model.

### All workers are slow

The server gets more requests at once than it can serve. Set `parallel` of the roles to the number of requests that it serves at the same time.

## After a crash or a lost network

A run survives a crash of the computer, a full memory and a lost network. The folder of the run holds the state of each task, and scratchcrew keeps the work of each worker.

1. Run `scratchcrew status`. If a part is `DOWN`, start it with `scratchcrew up` or `scratchcrew serve`.
2. Run `scratchcrew workers`. It marks the lost workers, whose process is gone.
3. Go on with `scratchcrew run plan.md --resume`. If the session and the work tree of a lost worker are left, the worker goes on in that session. Else its step starts again with a new worker.
4. The orchestrator, the agent that leads the run, also needs the network. If it ended too, continue its session, for Claude Code with `claude --resume`, and tell it what happened. It reads the rest from `scratchcrew wait`.

If a worker gets no answer from the model server, it ends, and the run starts no new worker on that endpoint for a while. The first pause is one minute. Each further pause is longer, up to 15 minutes, or as long as the server asked. The task goes on after the pause, and this does not count as a try. If this happens more than six times in a row, the task is an escalation, which means that it waits for a decision. Retry it with `--retry N`. The log of the run names the cause of each failure.

The tests and builds of the workers fill the memory, not scratchcrew. If little memory is free, `scratchcrew run` starts fewer jobs, but a test process can still grow after its start. Swap on a disk gives the room for such a peak. If the kernel stopped a check, the check runs once more without a worker, and a second stop in a row is an escalation. See [when the machine stops a check](running-a-plan.md#when-the-machine-stops-a-check).

### Containers of workers are left, although no worker runs

A worker removes its containers and volumes at its end, and the next worker that uses containers removes what a stopped worker left. Each container and volume has the label `scratchcrew.room` with the folder of its worker. A label without a full path comes from an older version, and scratchcrew does not remove what has such a label. List what is left, and remove what you do not need. With Docker, write `docker` in place of `podman`:

```sh
podman ps -a --filter label=scratchcrew.room --format '{{.ID}} {{.Names}} {{.Label "scratchcrew.room"}}'
podman volume ls --filter label=scratchcrew.room
podman rm -f -v CONTAINER
podman volume rm VOLUME
```

## Other problems

### `scratchcrew up` says `no usable AMD or Intel card`

The browsers need an AMD or Intel graphics card. If scratchcrew runs [in a container](container.md#real-browsers), start that container with the option `--device` for the card. If you have no such card, set `browsers = []` in `scratchcrew.toml`. Web search and page reading work without the browsers.

### `scratchcrew up` says `cannot open /dev/dri/...`

Your user has no right to use the card. On your computer, join the group that owns the node of the card (`ls -l /dev/dri`). If scratchcrew runs in a container, start that container with `--group-add keep-groups` too.

### Web search gives nothing

Look at the output of `scratchcrew status`. If SearXNG, the search server, is `DOWN`, run `scratchcrew up` and wait some seconds. If your network address sends too many searches, a search engine can block it for a while.

### A Maven build takes an old version of a part of your own project

The workers share one Maven repository for their downloads, in `~/.cache/scratchcrew/workers/m2`. What a build installs itself goes into a folder of its worker, not to the top of that repository. If an artifact of your own project lies at the top, Maven 3.9 takes it in place of the code of the work tree. Remove the folder of the group of your project there, at a time when no worker runs.

### The disk fills up

`scratchcrew clean --unused` removes the libraries of the code index that no repository uses, and the graphs of repositories and work trees whose folder is gone. The folder `~/.cache/scratchcrew` holds only things that scratchcrew can make again. As long as a worker runs, do not delete that folder.

If none of this helps, open an issue with the output of `scratchcrew doctor` and the last lines of the error. An issue is public, so look for keys, host names and private paths in the text first and take them out.
