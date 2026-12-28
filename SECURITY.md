# Security

scratchcrew runs AI workers on your computer in a sandbox. The sandbox keeps the workers apart, so that they do not disturb each other or your files by mistake. It is not a wall against a model that attacks on purpose. The page [isolation](docs/isolation.md) says what it does and what it leaves open.

## What counts

Report it in private if scratchcrew itself puts you at risk without a model that attacks. Examples:

- scratchcrew sends a key or a token to a place where it does not belong, or writes it into a file that workers read.
- A worker reads your home folder or your keys in normal work, with no trick.
- A program of scratchcrew that listens on the network answers a stranger.

## What does not count

A way for a model to leave the sandbox on purpose is no security problem of this project, because the sandbox does not promise to hold such a model. The page [isolation](docs/isolation.md#what-it-does-not-protect-you-from) names the ways that we know. If you find another one, or a way to close one, open an ordinary issue. A worker that disturbs another worker or your files by accident is an ordinary bug too, and we want to hear of it.

## How to report

Use a private security advisory of GitHub. Open the tab "Security" of the repository and choose "Report a vulnerability". Do not open a public issue for a problem of the kind above before it is fixed.

Say which version you used, what you did, and what you saw. A short script that shows the problem helps most. We answer as soon as we can, and we tell you when the fix is out.

The advisory stays private between you and the maintainers until we release a fix. If you put a secret into the repository, an issue or a pull request by mistake, tell the maintainers in the same way and replace the secret at once: the history of a public repository keeps it.
