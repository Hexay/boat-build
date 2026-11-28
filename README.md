# boat-build

**Dockerfile builds for [boat](https://boat.dev).** Write a Dockerfile, get a saved snapshot that every new box
starts from, with a Docker-style step cache so rebuilds only redo what changed.

![boat-build rebuilding an app after an edit, then booting a box from the result](docs/demo.gif)

boat runs full Linux VMs from a single base image. Customising it by hand means setting up a box, `boat snapshot`
it, and `boat new --from` the name. boat-build turns that into a file you can commit.

## Quick start

```dockerfile
# Dockerfile.boat
FROM boat
RUN apt-get update && apt-get install -y postgresql-client
WORKDIR /srv/app
COPY package.json package-lock.json ./
RUN --mount=type=secret,id=npm,target=/root/.npmrc npm ci
COPY . .
USER user
CMD ["node", "server.js"]
```

```sh
boat-build build . -t myapp --secret id=npm,src=$HOME/.npmrc
boat new --from myapp       # boots with everything installed, and runs CMD as a service
```

Change a file and build again: steps before the change come from the cache. Nothing changed means nothing runs
and no box starts.

## Install

You need the [boat CLI](https://docs.boat.dev), logged in (`boat login`) or with `BOAT_API_KEY` set.

```sh
npm i -g boat-build                 # or: npx boat-build build .
curl -fsSL https://raw.githubusercontent.com/Hexay/boat-build/main/install.sh | sh
cargo install --git https://github.com/Hexay/boat-build
```

Windows: `irm https://raw.githubusercontent.com/Hexay/boat-build/main/install.ps1 | iex`

## Commands

```sh
boat-build build [DIR] -t TAG       # build, save, and point TAG at the result
boat-build build . --dry-run        # plan, cache hits and checkpoints; starts nothing
boat-build build . --no-save        # run every step, save nothing (works on the free trial)
boat-build build . -t TAG --no-wait # exit once the final saves start; TAG is ready about 2 minutes later
boat-build ls                       # tags, builds and checkpoints, with age and which tag uses each
boat-build prune --keep 2           # delete what no tag needs, keeping the 2 newest builds per project
```

`boat-build <command> --help` lists every flag (`-f`, `--build-arg`, `--secret`, `--org`, `--keep-box`,
`--no-cache`, `--checkpoint-after`, …).

## How it works

1. Every step gets a cache key that covers it and everything before it. COPY keys cover file contents and modes,
   after `.dockerignore`.
2. boat-build finds the longest prefix already saved as `bb-<project>-<key>` and starts one build box from it, with
   `--no-env --no-monitoring` so none of your boat secrets or repos are on it.
3. It runs the remaining steps with live output. After a slow step (over 60 s) or one marked `# boat: checkpoint`,
   it stops the box, starts saving a checkpoint from it, and carries on in a fork of it, so the build never waits
   for a checkpoint save (each takes boat about two minutes).
4. It saves the final snapshot and the tag together, waits until boat reports every save ready, and deletes its
   boxes. They are deleted on failure and Ctrl-C too. With `--no-wait`, a background helper does that wait and
   the deleting instead; `prune` deletes any stopped box it left behind after an hour.

The cache is boat's own saved-snapshot list, so teammates sharing an `--org` share it.

## Dockerfile support

| Instruction | Notes |
|---|---|
| `FROM boat`, `FROM boat:<snapshot>` | Building on a saved snapshot keys on its id, so re-saving the base invalidates the cache |
| `RUN` | Shell or exec form, as the current `USER` (root by default) |
| `RUN --mount=type=secret` | `id`, `target`, `env`, `required`; values from `--secret id=X,src=PATH` or `id=X,env=VAR` |
| Heredocs | `RUN <<EOF`, `<<-EOF`, `<<'EOF'`, several per line, `RUN python3 <<EOF`, a `#!` script, `COPY <<EOF /path` |
| `COPY`, `ADD` (local files) | `--chown`, `--chmod`, globs, Docker's destination rules |
| `ADD <url>` | Downloaded by boat-build on your machine, then uploaded; `--checksum=sha256:…` is verified |
| `ADD` of a local tar | Unpacked like Docker: plain, gzip, bzip2 or xz, named directly (a glob's matches are copied as files) |
| `ENV`, `ARG`, `WORKDIR`, `USER` | Docker's variable expansion and `--build-arg`; a new `WORKDIR` belongs to the current `USER` |
| `SHELL` | Applies to later shell-form `RUN`, `CMD` and `ENTRYPOINT`; changing it rebuilds from there |
| `CMD`, `ENTRYPOINT` | Become `boat-build-start.service`, started on every boot as the final `USER`, restarted on failure |
| `# escape=` | `\` or `` ` `` |
| Skipped with a warning | `EXPOSE`, `VOLUME`, `LABEL`, `HEALTHCHECK`, `STOPSIGNAL`, `--mount=type=cache` and `type=tmpfs` |
| Not supported | Multi-stage builds, `COPY --from`, `ADD` from git, other base images |

The final `ENV` is also written to `/etc/profile.d`, and `/etc/boat-build/manifest.json` records the build.

`ADD <url>` without `--checksum` downloads the file on every build, `--dry-run` included, and keys the step on its
content: a changed file rebuilds from that step, an unchanged one stays cached. With `--checksum` the key is the
checksum, so a cached build downloads nothing. A cache mount's files are not kept apart from the snapshot as in
Docker: the step writes to the target directly, and they end up in the snapshot (see [docs/plan.md](docs/plan.md)).

## Secrets

Secret values go to RAM on the build box and are bind-mounted at their target for that one step only. They never
reach a command line, a cache key or the disk, so no snapshot contains them unless your step writes one to a file.
Printing one is fine too: boat keeps every command's output under `~/.ascii/processes`, and boat-build deletes the
build's records before each save.

## Things to know

- **The free trial can't save snapshots.** Use `--no-save` there to check a Dockerfile.
- Snapshots keep `/home`, `/etc`, `/usr`, `/opt`, `/root`, `/srv`, `/var` and new top-level folders, not `/tmp` or
  `~/.cache`. Install into kept paths.
- boat's base image puts its own tools first on a login shell's `PATH`. RUN steps and the CMD service use the
  standard `PATH`, but your interactive shell may still pick boat's copy (say, its Node 24 over your Node 22). Use
  absolute paths or set `ENV PATH`.
- Cached steps keep the base image they were built on, as in Docker. `--pull` or `--no-cache` rebuilds everything.
- Each saved snapshot past your plan's included ones costs $0.056 a day; `boat-build ls` shows the total. Don't
  `prune` while a teammate is mid-build in the same project: their new checkpoints don't belong to a build yet.
- Every build counts as one machine start toward boat's rate limit, plus one per checkpoint (the fork).

## Status

v0.1, unofficial and MIT-licensed; it only uses boat's public CLI and API. Tested against a fake boat in CI and
live on boat: cold builds with checkpoints, cached and partial rebuilds, the CMD service, `ls`/`prune`, and secrets
leaving no trace in snapshots. Design notes and experiments: [docs/plan.md](docs/plan.md). Issues welcome.
