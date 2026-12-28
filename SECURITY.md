# Security

scratchcrew runs AI workers on your computer and limits what they can reach. A hole in these limits is a security problem.

## What counts

If a worker can do one of these things, report it:

- Read something that the sandbox must hide, such as your home folder, your keys or the files of another project.
- Write outside its own work tree and its own temporary folders.
- Reach another worker.
- Reach a network port that must be closed.

## What does not count

We know the open points that the page [isolation](docs/isolation.md#what-it-does-not-protect-you-from) names. Examples are that the web is open to a worker, and that a role with the container socket can mount any folder of yours. A report that only repeats one of them is not a security problem, but a way to close one is welcome as an ordinary issue.

## How to report

Use a private security advisory of GitHub. Open the tab "Security" of the repository and choose "Report a vulnerability". Do not open a public issue for a hole that is not fixed yet.

Say which version you used, what you did, and what you saw. A short script that shows the problem helps most. We answer as soon as we can, and we tell you when the fix is out.

The advisory stays private between you and the maintainers until we release a fix. If you put a secret into the repository, an issue or a pull request by mistake, tell the maintainers in the same way and replace the secret at once: the history of a public repository keeps it.
