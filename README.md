# boat-build

Build [boat](https://boat.dev) saved snapshots from a Dockerfile, with a Docker-style step cache.

boat runs full Linux VMs from one base image and has no Dockerfile builds. Its manual recipe is to set up a
box, `boat snapshot` it, and `boat new --from` the name. boat-build turns that recipe into a file:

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
boat new --from myapp          # every box starts with the result, and runs CMD on boot
```

Unofficial; MIT. It only uses boat's public CLI and API.

## Install

Needs the [boat CLI](https://docs.boat.dev), logged in (`boat login`) or with `BOAT_API_KEY` set.

```sh
npm i -g boat-build            # or: npx boat-build build .
curl -fsSL https://raw.githubusercontent.com/Hexay/boat-build/main/install.sh | sh
cargo install --git https://github.com/Hexay/boat-build
```

Windows: `irm https://raw.githubusercontent.com/Hexay/boat-build/main/install.ps1 | iex`.

## How a build works

1. boat-build parses the Dockerfile and gives every step a cache key, chained like Docker's: a step's key covers
   the step and everything before it. COPY keys cover the files' contents and modes, after `.dockerignore`.
2. It looks for the longest prefix already saved as `bb-<project>-<key>` and starts one build box from it
   (`--no-env --no-monitoring`, so none of your boat secrets or repos are on it).
3. It runs the remaining steps with live output. After a step slower than `--checkpoint-after` (60 s), or one
   followed by `# boat: checkpoint`, it stops the box, saves a checkpoint and resumes; a warm resume takes about
   a second and counts as no new start.
4. At the end it saves the final snapshot, and the tag if you gave `-t`, waits until boat reports them ready, and
   deletes the box. The box is deleted on failure and Ctrl-C too.

A rebuild with nothing changed starts no box at all (or one, only to save the tag). The cache lives in boat's own
saved-snapshot list, so teammates in an `--org` share it.

`--dry-run` shows the plan, the keys, which steps are cached and where checkpoints go, without starting
anything. `--no-save` runs every step and saves nothing, which works on the free trial and is the way to check
a Dockerfile.

## Dockerfile support

| | |
|---|---|
| `FROM boat`, `FROM boat:<saved-snapshot>` | Building on a saved snapshot keys on its artifact id, so re-saving the base invalidates the cache |
| `RUN` | Shell form via `/bin/sh -c`, exec form as argv, as the current `USER` (root by default) |
| `RUN --mount=type=secret` | `id`, `target`, `env`, `required`; values from `--secret id=X,env=VAR` or `id=X,src=PATH` |
| `COPY`, `ADD` (local files) | `--chown`, `--chmod`, globs, Docker's destination rules, `.dockerignore` |
| `ENV`, `ARG`, `WORKDIR`, `USER` | Docker's variable expansion; `--build-arg`; a new `WORKDIR` belongs to the current `USER` |
| `CMD`, `ENTRYPOINT` | An enabled `boat-build-start.service` that runs on every boot, as the final `USER`, with `Restart=on-failure` |
| Skipped with a warning | `EXPOSE`, `VOLUME`, `LABEL`, `HEALTHCHECK`, `STOPSIGNAL`, `SHELL`, `--mount=type=cache` |
| Errors | Multi-stage builds, `COPY --from`, `ADD <url>`, `ADD` of an archive, other `FROM` images, heredocs, the `escape` directive |

Secrets are uploaded to RAM on the box and bind-mounted at their target in a private mount namespace for that one
step. They never appear on a command line, in a cache key or on the box's disk, so no snapshot holds them, unless
your own step writes one to a file. Printing one is safe: boat records every exec's output under
`~/.ascii/processes`, and boat-build deletes the build's records before each save.

The final `ENV` is also written to `/etc/profile.d`, and `/etc/boat-build/manifest.json` records the build.

## Managing the cache

```sh
boat-build ls                  # tags, finished builds and checkpoints, with age, size, and which tag uses each
boat-build prune --dry-run     # what would go
boat-build prune --keep 2      # keep everything a tag needs plus the 2 newest builds per project
```

Each saved snapshot beyond your plan's included ones costs $0.056 a day (boat's price); `ls` shows the total.
`prune` never touches a save in progress, but run it when no teammate is mid-build in the same project: their
fresh checkpoints belong to no finished build yet.

## Things to know

- **The free trial cannot save snapshots** (`trial_saved_snapshots_not_allowed`). Use `--no-save` there.
- Snapshots keep `/home`, `/etc`, `/usr`, `/opt`, `/root`, `/srv`, `/var` and new top-level folders, but not
  `/tmp` or `~/.cache`. Install into kept paths.
- boat's base image puts its own tools ahead of apt's on login shells' `PATH`. RUN steps and the CMD service use
  the standard `PATH`, so they see what you install; your interactive shell may still run boat's copy (for
  example its Node 24 over an apt Node 22). Use absolute paths, or set `ENV PATH`.
- `--pull` and `--no-cache` rebuild every step and replace the cached names. Without them, cached steps keep the
  base image they were built on, as in Docker.
- Every build counts one machine start against boat's rate limit; checkpoint resumes do not.

## Status

v0.1. Parsing, planning, every boat call and the cache logic are covered by tests against a fake boat. Live on boat:
a cold build with a checkpoint (~8 min for `examples/node-app`), an unchanged rebuild (1 s, no box), a rebuild from
the checkpoint after an edit, boxes from the tag running the CMD service, `ls`/`prune`, and a step that prints its
secret leaving no trace in the checkpoint or the tag. Please open an issue with the output if something misbehaves.
Design notes and the experiments behind them: [docs/plan.md](docs/plan.md).
