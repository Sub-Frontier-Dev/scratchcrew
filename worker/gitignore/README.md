# Templates for .gitignore

These are the `.gitignore` templates of [github/gitignore](https://github.com/github/gitignore), at the commit in the file `COMMIT`. They are under the CC0 license in `LICENSE`. The harness keeps a copy, so that a worker in its sandbox needs no download.

`scratchcrew gitignore NAME...` joins the named templates in their order, then the templates that the file `global` names: common editors and systems. A later template can take back a rule of an earlier one with a line that starts with `!`. So name the language first and the build tool last, for example `scratchcrew gitignore Kotlin Gradle`. The base task of a plan makes the `.gitignore` of the project this way (see the planning skill). `scratchcrew` merges no file that `.gitignore` ignores, so a log or a cache of a build tool never reaches the change of a task. A task that needs such a file adds a `!` line for it.

To update the copy, put the `.gitignore` files of a newer commit of github/gitignore here, with their folders, and write that commit into `COMMIT`. Change `global` to give every project other editors or systems.
