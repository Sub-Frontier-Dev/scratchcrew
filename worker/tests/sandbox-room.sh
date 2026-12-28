#!/usr/bin/env bash
# Tests the room of a worker that writes and its work tree with the wrapper bwrap-keep-tmp, with a
# fake home folder: the check of scratchcrew run, a .git that points elsewhere, a link on the way of a
# mount, and the variables of the room. Run it from any folder: worker/tests/sandbox-room.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=sandbox-lib.sh
. "$(dirname "$(realpath "$0")")/sandbox-lib.sh"

# The check of "scratchcrew run" runs in the same sandbox: no secret, but the work tree is writable. Like
# a task, it works in a work tree, whose git folder lies outside it. A check stops at its first
# failed command, so the reads of the secrets, which must fail, end in `|| true`.
git -C "$fake/work" init -q && git -C "$fake/work" -c user.name=t -c user.email=t@t commit -q --allow-empty -m start
git -C "$fake/work" worktree add -q "$fake/check"
out=$(cd "$fake/check" && env -u DOCKER_HOST -u CONTAINER_HOST HOME="$fake" XDG_RUNTIME_DIR="$dir/run" \
  "$scratchcrew" check --role coder "$fake/work" "$fake/check" "$secrets || true; echo checked >checked.txt; cat checked.txt" 2>&1) || true
! grep -q SECRET <<<"$out" || fail "the check of scratchcrew run reads a secret: $out"
grep -q '^checked$' <<<"$out" || fail "the check of scratchcrew run cannot write its work tree: $out"
# A check has no terminal, so it cannot type into the shell that started scratchcrew.
out=$(cd "$fake/check" && env -u DOCKER_HOST -u CONTAINER_HOST HOME="$fake" XDG_RUNTIME_DIR="$dir/run" \
  script -qec "'$scratchcrew' check --role coder '$fake/work' '$fake/check' '(: </dev/tty) 2>/dev/null && echo has-terminal || echo no-terminal'" /dev/null 2>&1) || true
grep -q no-terminal <<<"$out" || fail "a check reaches the terminal of its caller: $out"
# A check gets the container service if the settings give it to the role of the check, and else not.
mkdir "$dir/cfg" && printf '[sandbox]\ncontainers = ["coder"]\n' >"$dir/cfg/scratchcrew.toml"
# An older pasta cannot give a role with containers a network of its own.
! old_pasta "$scratchcrew" || printf 'host_network = ["coder"]\n' >>"$dir/cfg/scratchcrew.toml"
service() { # role
  (cd "$fake/check" && env -u CONTAINER_HOST HOME="$fake" XDG_RUNTIME_DIR="$dir/run" DOCKER_HOST="unix://$socket" SCRATCHCREW_CONFIG_DIR="$dir/cfg" \
    "$scratchcrew" check --role "$1" "$fake/work" "$fake/check" 'test -S "${DOCKER_HOST#unix://}" && echo service-seen || echo no-service' 2>&1) || true
}
grep -q service-seen <<<"$(service coder)" || fail "the check of a role with containers gets no container service: $(service coder)"
grep -q no-service <<<"$(service reviewer)" || fail "the check of a role without containers gets the container service: $(service reviewer)"
# A check whose sandbox cannot be set up as its role demands, here with a pasta that refuses "auto",
# runs nothing and says why, as a command that cannot start.
mkdir "$dir/old-pasta" && printf '#!/bin/sh\ncase "$*" in *auto*) echo "Invalid port specifier: auto" >&2; exit 1 ;; esac\nexec %s "$@"\n' "$(command -v pasta)" >"$dir/old-pasta/pasta"
chmod +x "$dir/old-pasta/pasta" && mkdir "$dir/cfg-own" && printf '[sandbox]\ncontainers = ["coder"]\n' >"$dir/cfg-own/scratchcrew.toml"
status=0
out=$(cd "$fake/check" && env -u CONTAINER_HOST HOME="$fake" PATH="$dir/old-pasta:$PATH" DOCKER_HOST="unix://$socket" SCRATCHCREW_CONFIG_DIR="$dir/cfg-own" \
  "$scratchcrew" check --role coder "$fake/work" "$fake/check" 'touch unchecked' 2>&1) || status=$?
[ "$status" = 126 ] && [ ! -e "$fake/check/unchecked" ] || fail "a check whose sandbox cannot be set up ran or failed as a check (status $status): $out"
grep -q '^scratchcrew-sandbox: .*so the check does not run' <<<"$out" && grep -q 'Update the package passt' <<<"$out" || fail "a check that cannot start does not say why: $out"
# A cache folder so deep that the container socket of a room cannot be bound: a check of a role with
# containers does not run without the service and says why. A check of another role runs.
deep=$dir/$(printf 'c%.0s' {1..90})
check_in_deep() { # role
  (cd "$fake/check" && env -u CONTAINER_HOST HOME="$fake" XDG_RUNTIME_DIR="$dir/run" DOCKER_HOST="unix://$socket" SCRATCHCREW_CONFIG_DIR="$dir/cfg" \
    SCRATCHCREW_CACHE_DIR="$deep" "$scratchcrew" check --role "$1" "$fake/work" "$fake/check" 'echo check-ran' 2>&1) || echo "status $?"
}
out=$(check_in_deep coder)
grep -q 'status 126' <<<"$out" && ! grep -q check-ran <<<"$out" && grep -q 'container socket of .* ended before it served' <<<"$out" || fail "a check without its container socket ran or does not say why: $out"
grep -q check-ran <<<"$(check_in_deep reviewer)" || fail "a check of a role without containers needs the container socket: $(check_in_deep reviewer)"
# Without a working bwrap, a check does not run at all.
mkdir "$dir/broken" && printf '#!/bin/sh\nexit 1\n' >"$dir/broken/bwrap" && chmod +x "$dir/broken/bwrap"
status=0
out=$(PATH="$dir/broken:$PATH" HOME="$fake" "$scratchcrew" check --role coder "$fake/work" "$fake/check" "touch unprotected" 2>&1) || status=$?
[ "$status" = 126 ] && [ ! -e "$fake/check/unprotected" ] || fail "a check runs without a sandbox (status $status): $out"
# A worker points the file .git of its work tree at the git folder of another repository. The
# sandbox shows the git folder of the repository all the same, and the other one stays hidden.
git init -q "$fake/other" && echo "OTHER-SECRET" >"$fake/other/.git/description"
git init -q --bare "$fake/check/.evil" && echo "$fake/other/.git" >"$fake/check/.evil/commondir"
printf 'gitdir: %s\n' "$fake/check/.evil" >"$fake/check/.git"
out=$(cd "$fake/check" && env -u DOCKER_HOST -u CONTAINER_HOST HOME="$fake" XDG_RUNTIME_DIR="$dir/run" \
  "$scratchcrew" check --role coder "$fake/work" "$fake/check" "cat $fake/other/.git/description" 2>&1) || true
! grep -q OTHER-SECRET <<<"$out" || fail "a work tree that points .git elsewhere shows that git folder: $out"
# A command left a link in the home folder of its room, on the way to the place where the next
# command gets a toolchain. bwrap would follow it, so the next command does not run.
room_home=$(dirname "$tmp")/home
mkdir -p "$fake/.cargo/bin"
box writes true >/dev/null
rm -rf "${room_home:?}/.cargo" && mkdir -p "$room_home/elsewhere" && ln -s elsewhere "$room_home/.cargo"
out=$(box writes "echo ran-through-link")
grep -q 'through the link' <<<"$out" && ! grep -q ran-through-link <<<"$out" || fail "a mount went through a link that a command made: $out"
rm "$room_home/.cargo"
# Each worker has its own Gradle home and registry of Gradle daemons in its own /tmp, so that its
# --stop does not stop the builds of other workers, and no build waits for a lock that a worker
# behind another network holds. A command can make the registry, also with the home folder shown
# read only.
room_scratchcrew() { HOME="$fake" SCRATCHCREW_CACHE_DIR="$fake/.cache/scratchcrew" "$scratchcrew" sandbox room "$@"; }
made=$(room_scratchcrew make "$fake/work")
room_env=$(room_scratchcrew env "$made" -- env)
repository=$(sed -n 's/^MAVEN_ARGS=.*-Dmaven.repo.local=\([^ ]*\).*/\1/p' <<<"$room_env")
installed=$(sed -n 's/^MAVEN_ARGS=.*-Daether.enhancedLocalRepository.localPrefix=\([^ ]*\).*/\1/p' <<<"$room_env")
[ "$repository" = "$fake/.cache/scratchcrew/workers/m2" ] && [[ $installed == installed/?* ]] || fail "what Maven installs has no folder of the room: $room_env"
mkdir -p "$repository/$installed/g/a"
# NuGet writes the packages folder of the work tree and only reads the folder that the workers
# share. A package that came from a site gets a copy there when the room goes. A package of a
# folder gets none, and the work tree keeps both for its next room.
packages=$(sed -n 's/^NUGET_PACKAGES=//p' <<<"$room_env")
shared=$(sed -n 's/^NUGET_FALLBACK_PACKAGES=//p' <<<"$room_env")
[[ $packages == "$fake/.cache/scratchcrew/workers/nuget-trees/"*/packages ]] && [ "$shared" = "$fake/.cache/scratchcrew/workers/nuget-shared" ] && [ -d "$packages" ] && [ -d "$shared" ] ||
  fail "NuGet has no packages folder of the work tree beside the shared one: $room_env"
mkdir -p "$packages/from.site/1.0.0" "$packages/from.folder/1.0.0"
echo '{"version": 2, "source": "https://api.nuget.org/v3/index.json"}' >"$packages/from.site/1.0.0/.nupkg.metadata"
echo "{\"version\": 2, \"source\": \"$fake/work/feed\"}" >"$packages/from.folder/1.0.0/.nupkg.metadata"
room_scratchcrew remove "$made"
[ ! -e "$made" ] || fail "a room stays after its removal: $made"
[ -f "$shared/from.site/1.0.0/.nupkg.metadata" ] && [ ! -e "$shared/from.folder" ] || fail "the shared NuGet folder holds the wrong packages: $(ls "$shared")"
[ -d "$packages/from.site/1.0.0" ] && [ -d "$packages/from.folder/1.0.0" ] || fail "the work tree lost its NuGet packages with a room: $(ls "$packages")"
# Composer names an archive in its cache by its address alone, so each worker has a cache of its own.
composer_cache=$(sed -n 's/^COMPOSER_CACHE_DIR=//p' <<<"$room_env")
[[ $composer_cache == "$made"/?* ]] || fail "the cache of Composer is not in the room of the worker: $room_env"
registry=$(sed -n 's/^GRADLE_OPTS=.*-Dorg.gradle.daemon.registry.base=//p' <<<"$room_env")
[[ $registry == /tmp/* ]] || fail "the registry of Gradle daemons is not in the /tmp of the worker: $room_env"
out=$(box writes "mkdir -p '$registry' && echo registry-made" SCRATCHCREW_SANDBOX_HOME=0)
grep -q registry-made <<<"$out" || fail "a command cannot make the registry of Gradle daemons: $out"
grep -qx "GRADLE_USER_HOME=/tmp/gradle-home" <<<"$room_env" || fail "the Gradle home is not the own one of the worker: $room_env"
grep -q "^MAVEN_ARGS=.*-Daether.syncContext.named.factory=file-lock" <<<"$room_env" || fail "Maven does not lock its shared repository by files: $room_env"
# What a Maven build installs itself gets a folder of its room in the repository, which goes with
# the room. A command can write there, also in a repository that it names itself.
[ ! -e "$repository/$installed" ] || fail "the folder of a room in the repository of Maven stays after the room: $repository/$installed"
own_env=$(room_scratchcrew env "$tmp" -- env)
own=$(sed -n 's/^MAVEN_ARGS=.*-Daether.enhancedLocalRepository.localPrefix=\([^ ]*\).*/\1/p' <<<"$own_env")
[[ $own == installed/?* ]] && [ "$own" != "$installed" ] || fail "two rooms share one folder for what Maven installs: $own"
out=$(box writes "for r in '$repository' /tmp/m2 m2-in-work; do mkdir -p \$r/$own/g/a && echo made-\$r; done")
[ "$(grep -c '^made-' <<<"$out")" = 3 ] || fail "a command cannot write what Maven installs: $out"
[ -d "$repository/$own/g/a" ] || fail "what Maven installs is not in the folder of its room in the repository"
rm -rf "$fake/work/m2-in-work"
own_cache=$(sed -n 's/^COMPOSER_CACHE_DIR=//p' <<<"$own_env")
out=$(box writes "mkdir -p '$own_cache/files' && echo composer-ok")
[ "$own_cache" != "$composer_cache" ] && grep -q composer-ok <<<"$out" || fail "a command has no cache of Composer of its own: $own_cache $out"
own_packages=$(sed -n 's/^NUGET_PACKAGES=//p' <<<"$own_env")
[ "$own_packages" = "$packages" ] || fail "two rooms of one work tree have two NuGet packages folders: $own_packages"
out=$(box writes "mkdir -p '$own_packages/own.package/1.0.0' && ls '$shared/from.site' '$own_packages/from.folder' && echo nuget-ok")
grep -q nuget-ok <<<"$out" && [ -d "$packages/own.package" ] || fail "a command cannot write its NuGet packages or read the shared ones: $out"
# The rooms of a work tree have one gem folder of RubyGems. A gem file that Bundler keeps in the home
# folder stays with its room, as another worker can have another server for the same gem.
gems=$(sed -n 's/^GEM_HOME=//p' <<<"$own_env")
[[ $gems == "$fake/.cache/scratchcrew/workers/gem-trees/"*/gems ]] && grep -qx "GEM_HOME=$gems" <<<"$room_env" || fail "two rooms of one work tree have two gem folders: $gems"
out=$(box writes "mkdir -p '$gems/gems/own-1.0' && mkdir -p ~/.bundle/cache/gems && echo gem >~/.bundle/cache/gems/public-1.0.gem && echo gems-ok")
grep -q gems-ok <<<"$out" && [ -d "$gems/gems/own-1.0" ] || fail "a command cannot write its gems: $out"
[ -z "$(find "$fake/.cache/scratchcrew/workers" -name 'public-1.0.gem')" ] || fail "a gem file of one worker reaches the others: $out"
# LuaRocks installs into the home folder with its option --local. The rooms of a work tree have one folder
# there, and a command changes nothing in the home folder of the user.
out=$(box writes "mkdir -p ~/.luarocks/share && echo own >~/.luarocks/share/own.lua && echo rocks-ok")
rocks=$(find "$fake/.cache/scratchcrew/rock-trees" -name own.lua)
grep -q rocks-ok <<<"$out" && [ -f "$rocks" ] && [ ! -e "$fake/.luarocks" ] || fail "a command has no rocks of its work tree: $out"
# TMPDIR of the room names its tmp at its own place, which the sandbox shows too: a temporary folder
# has a path that a service outside the sandbox finds, and /tmp holds the same folder.
grep -qx "TMPDIR=$tmp" <<<"$(room_scratchcrew env "$tmp" -- env)" || fail "TMPDIR is not the tmp of the room"
# shellcheck disable=SC2016  # the command expands in the sandbox
out=$(box writes 'd=$(mktemp -d); echo "made $d"; [ -d "/tmp/${d##*/}" ] && echo same-folder' TMPDIR="$tmp")
grep -q "made $tmp/tmp\." <<<"$out" && grep -q same-folder <<<"$out" || fail "a temporary folder is not at the place of the room: $out"
echo "ok: the room keeps its commands to their work tree and their own places, and gives them their variables"
