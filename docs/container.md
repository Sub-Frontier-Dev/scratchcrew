# Run everything in a container

This is the setup that we recommend. scratchcrew, the workers, Claude Code and the search service all run inside one container. The container has a Fedora base with Podman inside it. It is easy to use, and we tested this setup extensively.

On your computer, you need Docker or Podman, and git. Any Linux distribution works. To build the image yourself, you also need `cargo` and `jq`.

The commands on this page use `podman`. With Docker, write `docker` in place of `podman`. Where more differs, the page says so. We tested these commands extensively with Podman, and in a shorter test with Docker.

A container has three advantages:

- It works the same on every Linux distribution, also where SELinux stops the normal setup.
- A worker that breaks out of its own [sandbox](isolation.md) still sees only what is in the container, not your home folder.
- To remove it all, you delete one container and one volume.

With Podman, the container is rootless. It runs as your user and has no more rights than you have. The usual Docker service runs as root, so a container of it is not rootless.

If you prefer to install scratchcrew on your system, go to [Install without a container](getting-started.md#install-without-a-container).

## 1. Install Podman or Docker

For Podman, these commands are examples. For Docker, follow [Install Docker Engine](https://docs.docker.com/engine/install/).

| System | Command |
|---|---|
| Fedora | `sudo dnf install podman git` |
| Debian, Ubuntu | `sudo apt install podman git` |
| Arch | `sudo pacman -S podman git` |

We tested this with Podman 6. Version 5 probably works too. Ubuntu 24.04 ships version 4.9, which nobody tested. To see your version, run `podman --version`.

## 2. Get the code

Put both repositories next to each other. The last command needs `cargo` and `jq`.

```bash
git clone https://github.com/Sub-Frontier-Dev/scratchcrew
git clone https://github.com/Sub-Frontier-Dev/crewhand
git -C crewhand checkout "$(scratchcrew/deploy/crewhand-ref.sh)"
```

The script prints a commit or a tag of crewhand, which it reads from `app/Cargo.toml`. We build and test this state of scratchcrew with it. A release of scratchcrew names a tag of crewhand in its file `crewhand.ref`.

## 3. Build the image

```bash
cd scratchcrew
podman build -t scratchcrew-box --build-context crewhand=../crewhand -f deploy/box/Containerfile .
```

Docker does not read the file `.containerignore`. Before you build with Docker, run `cp .containerignore .dockerignore`. Else your local build output and settings can get into the image.

The first build downloads Fedora packages and compiles two Rust programs. This takes several minutes.

Each release of scratchcrew also has this image, built from its tag. To use it, skip the build and write `ghcr.io/sub-frontier-dev/scratchcrew:VERSION` in place of `scratchcrew-box` in the commands below. VERSION is the tag without its `v`.

## 4. Start the container

Replace `~/projects/my-app` with the repository that the workers will work on:

```bash
podman run -it --name scratchcrew \
  --userns=keep-id:uid=1000,gid=1000 \
  --security-opt label=disable \
  --security-opt unmask=ALL \
  --security-opt seccomp=unconfined \
  --device /dev/net/tun --device /dev/fuse \
  -p 127.0.0.1:8899:8899 \
  -v scratchcrew-home:/home/dev \
  -v ~/projects/my-app:/work/my-app \
  scratchcrew-box
```

With Docker, use this command:

```bash
docker run -it --name scratchcrew \
  --security-opt label=disable \
  --security-opt systempaths=unconfined \
  --security-opt seccomp=unconfined \
  --security-opt apparmor=unconfined \
  --device /dev/net/tun --device /dev/fuse \
  -p 127.0.0.1:8899:8899 \
  -v scratchcrew-home:/home/dev \
  -v ~/projects/my-app:/work/my-app \
  scratchcrew-box
```

This command is for the usual Docker service, not for rootless Docker. The user in the container has the id 1000. Your project folder works only if your own user has this id too. The command `id -u` shows it. We have not tested these options on a system with AppArmor, such as Ubuntu. To see if the sandbox of the workers starts there, run `scratchcrew doctor` in the container after the [settings](getting-started.md#settings).

You are now in a shell inside the container. The next step is [Settings](getting-started.md#settings).

The options do this:

| Option | Why |
|---|---|
| `--userns=keep-id:...` | Podman only. Files that the workers write belong to you |
| `--security-opt label=disable` | SELinux does not block the project folder. It has no effect on other systems. |
| `--security-opt unmask=ALL`, `seccomp=unconfined` | The workers get their own sandbox inside the container, and these options let the container make one. Docker names the first one `systempaths=unconfined`. |
| `--security-opt apparmor=unconfined` | Docker only. AppArmor does not limit the container. |
| `--device /dev/net/tun` | Each worker gets its own network |
| `--device /dev/fuse` | Podman works inside the container, for the search service and for tests that need containers |
| `--device /dev/dri/renderD129` (optional) | One render node of your graphics card, for the [real browsers](#real-browsers) |
| `--group-add keep-groups` (optional) | Lets the container use a node that belongs to a group of your user, such as `render`. Docker takes the [number of the group](#real-browsers). |
| `-p 127.0.0.1:8899:8899` | Opens the web page about a run to your browser. Use it with `scratchcrew dash --listen 0.0.0.0:8899`. |
| `-v scratchcrew-home:/home/dev` | Settings, logins and caches stay when you delete the container |

The `--security-opt` options make the wall between the container and your computer thinner than that of a default container. With Podman, it is still an ordinary rootless container: without a hole in the kernel, a program in it can do no more than your user, and it sees only the folders that you mounted. With the usual Docker service, the wall depends on a service that runs as root. For a stronger wall, use a virtual machine and do the same steps there.

## Every day

| You want to | Command |
|---|---|
| Open a second shell | `podman exec -it scratchcrew bash --login` |
| Stop | leave the first shell with `exit` |
| Start again | `podman start -ai scratchcrew` |
| Delete the container, keep settings | `podman rm scratchcrew` |
| Delete the settings and caches too | `podman volume rm scratchcrew-home` |

After a restart, run `scratchcrew up` and `scratchcrew serve` again.

To work on another repository, delete the container and start it again with another `-v` line. Your settings stay in the volume.

To update, go to the folder that holds both repositories and get their new state:

```bash
git -C scratchcrew pull
git -C crewhand fetch
git -C crewhand checkout "$(scratchcrew/deploy/crewhand-ref.sh)"
```

Then build the image again, delete the container and start it again.

## A model server on your computer

Inside the container, `127.0.0.1` means the container. To reach a server such as Ollama that listens on `127.0.0.1` of your computer, add this option to `podman run`:

```text
--network pasta:--map-host-loopback,169.254.1.3
```

Then use `http://169.254.1.3:11434/v1` as `base_url`. The workers can reach that address too, and with it every service on the `localhost` of your computer. If you do not want that, let the model server listen on your network address instead, and use `http://host.containers.internal:11434/v1`.

Docker has no such network option. Let the model server listen on an address that containers can reach, add `--add-host=host.docker.internal:host-gateway` to `docker run`, and use `http://host.docker.internal:11434/v1`.

## More tools for your project

The image has compilers and tools for Rust, C, C++, Python and Node.js. For another language, install its toolchain into the home folder, for example with [SDKMAN](https://sdkman.io) for Java or [mise](https://mise.jdx.dev) for many languages. It then stays in the volume, and the workers see it. For a system package, add it to `deploy/box/Containerfile` and build again.

## Real browsers

The web tools can use real browsers that draw with your graphics card. Each browser runs in a container of its own inside this one. They work with an AMD or Intel card. scratchcrew does not support NVIDIA cards. Without browsers, web search and page reading still work.

If you have no such card, make sure that `scratchcrew.toml` has the line `browsers = []`, and skip the rest of this section.

To use the browsers, give the container one render node of your card. A render node is a device file of the card, such as `/dev/dri/renderD129`.

1. On your computer, find the node of your AMD or Intel card:

   ```bash
   grep -H . /sys/class/drm/renderD*/device/vendor
   ```

   The vendor `0x1002` is AMD and `0x8086` is Intel. In `/sys/class/drm/renderD129/device/vendor`, the node is `/dev/dri/renderD129`. The number can change after a restart on a computer with two cards. If the browsers stop working, look again.

2. Delete the container and start it again with one more line in `podman run`:

   ```text
     --device /dev/dri/renderD129 \
   ```

   Run `ls -l /dev/dri/renderD129`. If others have no `rw` right (`crw-rw----`), add `--group-add keep-groups \` as well. With Docker, add `--group-add "$(stat -c %g /dev/dri/renderD129)" \` in its place. Your user must be in the group that owns the node.

3. In the container, remove the line `browsers = []` from `scratchcrew.toml` if it is there. Then run `scratchcrew up`. The first run builds the browser image, which takes several minutes and about 2 GB in the volume.

4. Run `scratchcrew status`. Both browsers must show `up`.

The option `--device` for the card has a cost for your safety. The programs in the container can then talk to the graphics driver of your kernel, and a bug in that driver could let one of them break out. The container sees only this one node of the card. The browsers load pages from the internet, so each has its own container without your settings, logins and keys.
