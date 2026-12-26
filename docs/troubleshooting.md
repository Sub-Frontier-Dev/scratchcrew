# Troubleshooting

Start with `scratchcrew doctor`. It checks every part of the setup and names the fix.

## The worker does not start

**`scratchcrew-sandbox: no own network for the command`, or pasta says `Permission denied`.** SELinux blocks it. This is the normal case on Fedora and RHEL. Run scratchcrew in [a container](container.md), or let the workers share the network of your computer: `export SCRATCHCREW_SANDBOX_HOST_NETWORK=1`. [Isolation](isolation.md#fedora-and-other-systems-with-selinux) says what you give up.

**`bwrap: setting up uid map: Permission denied` or `Operation not permitted`.** The system does not let normal users make namespaces. Ubuntu 24.04 and newer do this through AppArmor. Run scratchcrew in [a container](container.md), or allow it for all programs of the system:

```bash
echo 'kernel.apparmor_restrict_unprivileged_userns = 0' | sudo tee /etc/sysctl.d/60-userns.conf
sudo sysctl --system
```

**`this version of pasta cannot forward the published ports of containers`.** Only roles that use Docker or Podman need this. Debian 13 and Ubuntu 24.04 ship a pasta that is too old for it. Run scratchcrew in [a container](container.md), or install a newer `passt` package.

**`the container socket of ... did not start` or `ended before it served`.** A role that uses Docker or Podman gets no command run without its container socket. The end of the message says why. `path must be shorter than SUN_LEN` means that the path of the cache folder is too long for a socket: set `SCRATCHCREW_CACHE_DIR` to a shorter folder.

**`crewhand` is not found.** Install it with `cargo install --locked --path crewhand`, or set `CREWHAND_BIN` to the full path of the program.

**The error names codebase-memory-mcp.** Run `scratchcrew graph install`. To work without the code index, set `export SCRATCHCREW_INDEX=0`.

## The worker starts and fails

**A connection error.** The model server does not answer. Check `base_url` in `scratchcrew.toml`. Inside the container, `127.0.0.1` is the container and not your computer: see [A model server on your computer](container.md#a-model-server-on-your-computer).

**401 or 403.** The key is wrong, or the variable that `api_key_env` names is not set in this shell.

**The worker forgets its task or stops in the middle.** The context of the server is often smaller than `context_window` says. Set both to the same size. We recommend 128,000 tokens or more.

**The report shows text such as `<function name=...>`.** The model writes tool calls as plain text. The server needs the right tool call parser or chat template for this model. Look into the documentation of your model server, or take another model.

**All workers are slow.** The server gets more requests at once than it can serve. Set `parallel` of the roles to the number of requests that it serves at the same time.

## After a crash or a lost network

A run survives a crash of the computer, a full memory and a network that was gone. The state of each task is in the folder of the run, and the work of each worker is kept.

1. Run `scratchcrew status`. Start what is down, with `scratchcrew up` and `scratchcrew serve`.
2. Run `scratchcrew workers`. It marks the workers that were lost.
3. Go on with `scratchcrew run plan.md --resume`. A worker that was lost goes on in its own session, if its session and its work tree are left. Else its step starts again with a new worker. A worker that got no answer of the model server ends, and the run starts no new worker on that endpoint for a while: one minute first, then longer, up to 15 minutes, or as long as the server asked. The task goes on after the pause, and this does not count as a try. Only after six such ends is the task an escalation, which you retry with `--retry N`. The log of the run names the cause of each failure.
4. The lead agent may have ended too, as it also needs the network. Continue its session, for Claude Code with `claude --resume`, and tell it what happened. It reads the rest from `scratchcrew wait`.

If the memory was full: the tests and builds of the workers use it, not scratchcrew. `scratchcrew run` starts fewer jobs when little memory is free, but a test process can still grow after its start. Swap on a disk gives the room for such a peak. A check that the kernel stopped runs once more without a worker, and a second stop in a row is an escalation. See [when the machine stops a check](running-a-plan.md#when-the-machine-stops-a-check).

**Containers of workers are left, although no worker runs.** A worker removes its containers and volumes at its end, and the next worker removes what a stopped worker left. Each one has the label `scratchcrew.room` with the folder of its worker. A label without a full path comes from an older version, and scratchcrew does not remove those. List what is left, and remove what you do not need. With Docker, write `docker` in place of `podman`:

```sh
podman ps -a --filter label=scratchcrew.room --format '{{.ID}} {{.Names}} {{.Label "scratchcrew.room"}}'
podman volume ls --filter label=scratchcrew.room
podman rm -f -v CONTAINER
podman volume rm VOLUME
```

## Other problems

**The task names a file that the worker cannot find.** Workers do not see your home folder. Add the folder to `read` in the table `[sandbox]` of `scratchcrew.toml`, and start the worker again.

**`scratchcrew up` says that there is no usable graphics card.** The browsers need an AMD or Intel card. If scratchcrew runs [in a container](container.md#real-browsers), start that container with the option `--device` for the card. Without a card, set `browsers = []` in `scratchcrew.toml`. Web search and page reading work without them.

**`scratchcrew up` says that it cannot open the render node.** Your user has no right to use the card. On your computer, join the group that owns the node (`ls -l /dev/dri`). If scratchcrew runs in a container, start that container with `--group-add keep-groups` too.

**Web search gives nothing.** Look at `scratchcrew status`. If SearXNG is `DOWN`, run `scratchcrew up` and wait some seconds. Search engines also block an address for a while when it asks too often.

**The disk fills up.** `scratchcrew clean --unused` removes libraries of the code index that no repository uses. The folder `~/.cache/scratchcrew` holds only things that scratchcrew can make again. Delete it only when no worker runs.

If none of this helps, open an issue with the output of `scratchcrew doctor` and the last lines of the error. An issue is public, so look for keys, host names and private paths in the text first and take them out.
