# boat-build: plan

Build a boat saved snapshot from a Dockerfile, with a step cache sized to boat's per-snapshot pricing.
Unofficial and MIT-licensed; it uses only boat's public CLI and API. Planned 2026-11-28.

## Why

boat has "no custom image and no Dockerfile build" (docs FAQ). Its recipe is manual: set up a box,
`boat snapshot`, `boat new --from`. E2B (code SDK + `fromDockerfile`), Daytona (Dockerfile or code
builder) and Cursor (`.cursor/environment.json`) all describe environments in files. boat stores disks
only, so the closest model is Cursor's: install once, save the disk, run `start` on every boot.

## Decisions

| Topic | Decision |
|---|---|
| Language, release | Rust; reuse `../estimate`'s `release.yml`, npm launcher and curl/PowerShell installers (`npx boat-build`) |
| boat access | Shell out to the `boat` CLI (`--json`) behind a `Boat` trait. HTTP is used only for `/api/v1/saved-snapshots` (list/get/delete), which the CLI lacks |
| Auth | `BOAT_API_KEY`, else the CLI login in `~/.config/ascii/boat/config.json` (`api_url`, `token`; verified to work as Bearer on the API) |
| Input | Single-stage Dockerfile subset with `FROM boat` or `FROM boat:<saved-snapshot>`. Default file `Dockerfile.boat`, else `Dockerfile` |
| Cache | Chained step keys. Checkpoint after any step slower than `--checkpoint-after` (60 s) and after the final step. Rebuild from the longest saved prefix |
| Cache index | boat itself: names `bb-<project>-<key16>` (≤120 chars). No local state, so org teammates share the cache |
| Tags | `-t myapp` also saves the final box as plain `myapp`, usable by `boat new --from`, the SDK, CI and the dashboard |
| Base updates | Docker model: checkpoints keep their base until `--pull`, which rebuilds and replaces the same names. The fingerprint is not part of any key, because reading it needs a fresh box (one start) on every build. It is written to `/etc/boat-build/manifest.json` in each snapshot for traceability. There is no automatic "base changed" warning |
| Secrets | `RUN --mount=type=secret,id=x` with `--secret id=x,env=VAR\|src=path`. Staged in `/run` (tmpfs) for that step only, never on a command line, excluded from keys |
| CMD/ENTRYPOINT | `boat-build-start.service`: final USER/WORKDIR/ENV, `Restart=on-failure`, enabled. Runs on new, cold resume and fork |
| Build box | Always `--no-env --no-monitoring`. `--type` default `small`. Short `--ttl`, extended per step. Deleted on every exit path, including Ctrl-C |

## v1 scope

- `build`: `-f`, `-t`, `--secret`, `--build-arg`, `--no-cache`, `--pull`, `--type`, `--org`,
  `--checkpoint-after`, `--dry-run` (prints each step as cached or to run, and the checkpoints).
- `ls`: cache and tag snapshots with age, which tag uses each, and estimated $/day beyond the `allowance`.
- `prune`: keep the latest final per tag and its checkpoint chain, plus `--keep N`. Has `--dry-run`. Also runs after each build.
- Instructions: `FROM`, `RUN` (incl. secret mounts), `COPY`/`ADD` (local only, `--chown`), `ENV`, `ARG`,
  `WORKDIR`, `USER`, `CMD`/`ENTRYPOINT`, plus `.dockerignore`, a `# boat: checkpoint` comment, and `\` line continuations.
- Warned and skipped: `EXPOSE`, `VOLUME`, `LABEL`, `HEALTHCHECK`, `STOPSIGNAL`, `SHELL`.
- Errors: multi-stage builds, `ADD <url>`, `FROM` anything other than `boat[:name]`.
- Later: `.cursor/environment.json` (v1.1), `devcontainer.json`, then possibly multi-stage.

## Cache keys

```
k0 = H("boat-build/v1" | "" | "FROM" | base)      base = "boat" or "snap:<name>@<snapshot id>"
ki = H("boat-build/v1" | k(i-1) | kind | fields)  H = sha256 over length-prefixed fields (src/key.rs)
```

- RUN, CMD and ENTRYPOINT hash their source text as written, with continuations joined and the ends trimmed. Any
  edit triggers a rebuild, as in Docker. ENV, WORKDIR, USER and COPY hash their expanded values. ARG hashes
  its resolved value, so a changed `--build-arg` invalidates from that ARG on, which is more conservative than Docker.
- Comments are ignored, except `# boat: checkpoint`, which marks the step before it.
- Not supported in v1: heredocs (`RUN <<EOF`), the `escape` directive, and variables in `FROM`.
- The file digest is sha256 over sorted (path, mode, content) after `.dockerignore`. Secret values never
  enter a key.
- Checkpoints are named by step key, so a rebuild finds the highest `i` whose `bb-<project>-<k_i>` exists
  (one list call) and runs `boat new --from` on it.

## Build algorithm

1. Parse, then resolve ARG and ENV, then compute keys. List `bb-<project>-*` and find the longest saved prefix.
2. `--dry-run` stops here and prints the plan.
3. `boat new --no-env --no-monitoring --type T [--from checkpoint] --ttl 7200 --json`. Record the id for cleanup.
4. For each remaining step:
   - **RUN**: `boat exec <id> --timeout 0 -- <wrapper>`, streamed live. The wrapper does `cd WORKDIR`,
     `sudo -u USER`, sources `/etc/boat-build/env` and runs `bash -euo pipefail`. Exit code ≠ 0 fails the build.
   - **COPY/ADD**: tar the matching context locally, `boat scp` it to `/tmp`, extract with owner and mode, remove the tar.
   - **ENV/ARG/WORKDIR/USER**: update the build state. ENV also goes to `/etc/boat-build/env` and `/etc/profile.d/boat-build.sh`.
   - Time each step. If it took longer than `--checkpoint-after`, or carries `# boat: checkpoint`, run
     `boat stop`, save `bb-<project>-<k_i>`, then `boat resume`. A warm resume costs no start. Extend the TTL
     when the remaining time is under 30 min.
5. Final: write and enable the CMD unit, `sync`, save `bb-<project>-<k_n>`, and save the `-t` tag if given.
6. Delete the box. Prune. Print `boat new --from <tag>`.

## Modules (≤300 lines each)

| File | Responsibility |
|---|---|
| `main.rs` | clap commands, wiring |
| `dockerfile/lexer.rs` | logical lines: continuations, comments, `# boat: checkpoint`, parser directives |
| `dockerfile/words.rs` | Docker word processing: quotes, escapes, `$VAR`/`${VAR:-x}` expansion |
| `dockerfile/parse.rs` | instructions: JSON vs shell forms, flags (`--mount`, `--chown`), validation (supported, warned, errors) |
| `dockerfile/instr.rs` | `Instr`, `Step`, `Dockerfile` types |
| `key.rs`, `render.rs`, `error.rs` | length-prefixed key hashing; dry-run text output; error type with line numbers |
| `context.rs` | `.dockerignore` matching, file digests, tar for COPY |
| `plan.rs` | ARG/ENV resolution, key chain, checkpoint selection, dry-run rendering |
| `build.rs` | execute a plan against `dyn Boat`; cleanup guard |
| `step.rs` | RUN wrapper, COPY staging, secret staging (`/run/boat-build/secrets/<id>`) |
| `systemd.rs` | CMD/ENTRYPOINT unit generation |
| `boat/mod.rs` | `Boat` trait: `new`, `exec`, `scp`, `save`, `delete`, `extend`, `list_saved`, `delete_saved` |
| `boat/cli.rs` | `Boat` impl that calls the `boat` CLI |
| `boat/api.rs` | saved-snapshot HTTP (ureq) and auth discovery |
| `cache.rs` | names, `ls`, prune policy |

## Gotchas to design for

- Snapshots do not save `/tmp` or `~/.cache` (except two subfolders). Say so in the README, and stage COPY
  under `/tmp` only temporarily.
- A fork of a running box can miss writes since the last automatic snapshot (lifecycle audit), so
  checkpoints stop the box first (see Spike results).
- Saved snapshots are not available on the free trial (`403 trial_saved_snapshots_not_allowed`).
- boat's base image ships its own tools ahead of apt's on login-shell `PATH`. After `apt-get install nodejs` (22),
  `node --version` in a login shell still printed v24. Say so in the README; use absolute paths or set PATH.
- `boat exec` runs as `user` with passwordless sudo, so step scripts use `sudo -H -u <USER>`, and root is the default as in Docker.
- Every build costs one start, plus one per resume. Trial accounts are capped at 2 h TTL and get no `large`.
- `boat exec` doesn't count as activity, so the build box's TTL must be extended explicitly.
- Secrets: process monitoring records command lines, so secrets never appear on one, and `--no-monitoring`
  adds a second layer. Warn that a secret written to disk by the user's own RUN step will be saved.

## Spike results (2026-11-28, trial account, boxes deleted)

| # | Question | Result |
|---|---|---|
| S1 | Base fingerprint | No boat version file. Use sha256 of: `/etc/hetzner-build` (upstream image `Build SHA1` and date), `dpkg-query -W` list (1,970 pkgs), the step names in `/var/log/ascii-hardening.log`, and `uname -r`. Exclude `/opt/ascii-agent` (it self-upgrades) |
| S2 | Does saving a **running** box capture writes from 1 s earlier? | **Open.** Trial accounts get `403 trial_saved_snapshots_not_allowed`. Stop-then-fork captured everything, including a file written just before `stop` and a 50 MB file with a matching checksum |
| S3 | Different size from a saved snapshot | Proven for fork (`small` source → `--type default` fork has 4 vCPU). `new --from` is open (needs a paid account) |
| S4 | `boat scp` throughput | 200 MB in 2.3 s (~91 MB/s), checksum OK. No presigned upload needed |
| S5 | Saved-snapshot API | `GET /api/v1/saved-snapshots` works with the CLI token, even on trial. Returns `snapshots[]` and `allowance{included,free,used,extra,pricePerExtraDailyDollars}`. Entry fields are open (the list was empty) |
| S6 | `exec --timeout 0` | Piped output is JSONL: `attached{processId}`, `stdout{data}`, `stderr{data}`, `exit{exitCode,signal}`. Delivery lag is about 1 s. The CLI exit code equals the remote exit code. SIGINT makes the CLI exit with 130 and kills the remote process |

### Consequences

- **Preflight:** detect a trial account (`boat limits --json`) and refuse with the 403 message before
  creating a box. Say in the README that trial accounts cannot use boat-build.
- **Checkpoint method, default stop → save → resume.** A stop takes a complete final snapshot (proven), and
  a resume within 10 min gets the kept machine back without counting as a start (FAQ). Saving the running
  box directly is a later optimisation if S2 proves it fresh.
- `step.rs` parses the S6 JSONL events, which gives exact exit codes and separate stdout and stderr streams.
- Still to verify on a paid account: `new --from` across sizes, and stop → save → resume end to end.

### Spikes S7–S8 (2026-11-28, trial, boxes deleted)

- **`boat stop` returns while the stop is `pending`** (S8: completed after ~8 s on `small`). `CliBoat::stop` polls
  `boat stop ID --status STOP_ID` until `completed`, so no save races the stop's snapshot. `failing` keeps
  waiting (boat retries); `superseded` is an error. `tests/live.rs` (`--ignored`) checks this.
- A resume right after a stop is warm: 0.9 s, same `uptime -s`.
- `GET /snapshots/{id}/files?path=` is rooted at `/home/user`; system paths sit under `__system__/`
  (`__system__/etc/boat-build/manifest.json`). Snapshots also carry `.base-image-version` (a UUID), which differed
  on each of three boxes in five minutes, so hosts may run different base builds. Not yet used.

### Live save path (2026-11-28, paid account, everything deleted afterwards)

- `examples/node-app` as tag `bbuild-smoke`: cold build 461–481 s (198 s with `--no-save`, so stops and saves add
  ~4 min). An unchanged rebuild took 140 s just to re-save the tag; now 1 s with no box, because the tag's manifest
  already names the final. An edit to `server.js` rebuilt from the Node checkpoint in ~275 s. Boxes from the tag
  served the app via the CMD service as `user`.
- **S9: boat writes each streaming exec's stdout/stderr to `~/.ascii/processes/<pid>.{log,err.log}`**, even with
  `--no-monitoring`, and snapshots keep `/home`. Every step's output, including a printed secret, ended up in the
  snapshots. `save()` now runs `rm -rf ~/.ascii/processes` first (`step::scrub_exec_logs`). Short execs don't
  create it. A step that echoes its secret then left no trace in the checkpoint or the tag.
- When checking for leaks, never put the secret on a `sudo` command line: sudo logs it to `/var/log/auth.log`
  (that caused a false positive).

### From boat's OpenAPI (`docs.boat.dev/openapi/boat-v1.yaml`, read 2026-11-28)

- Saved names must match `^[a-z0-9][a-z0-9-]{0,62}$`, so `-t` follows that rule too. The cache names fit (≤60 chars).
- A save answers `202 saving` and finishes later (`ready`/`failed`). The build polls `GET /saved-snapshots/{name}`
  and deletes the box only after every save settles, including checkpoints taken before a failed step.
- Re-saving a name replaces it once the new save is ready, which is how tags, `--no-cache` and `--pull` update.
- Saving a running box "takes a fresh capture first", so S2 is answered by the docs. Checkpoints still stop first;
  saving the running box would skip the resume and is the later optimisation.
- `GET /saved-snapshots?namePrefix=bb-<project>-` is the cache lookup; `X-Boat-Org` scopes it to `--org`.
- `FROM boat:<name>` keys on the base's `snapshotId`, so re-saving the base invalidates the cache.

## Testing

- Unit: golden parser tests, key-chain stability (a changed byte in a COPY file changes keys from that step
  on), checkpoint selection, prune policy.
- `build.rs` runs against a `FakeBoat` that records calls, which covers resume-from-prefix, cleanup on
  failure and secret staging order.
- Live: `tools/smoke.sh` builds a three-step Dockerfile twice (second build fully cached), starts
  `boat new --from` the tag, checks the CMD service, then deletes everything. Run it manually or nightly
  with a CI key; it costs cents.

## Milestones

1. M0: spikes S1–S6, then update this plan.
2. M1: parser, plan and `--dry-run`, with no boat calls. **Done 2026-11-28**: `cargo test`, `examples/node-app`.
3. M2: `build` without cache, and cleanup. **Done 2026-11-28.** Added `--no-save` (runs every step, saves nothing;
   works on the trial) and `--keep-box`. Live-tested on `examples/node-app` with `--no-save`.
4. M3: checkpoints, cache lookup, tags. **Code done 2026-11-28** (FakeBoat tests; API dry-run checked live).
   A cached rebuild on boat still needs a paid account.
5. M4: secrets, CMD unit. **Done 2026-11-28**, live-tested on the trial with `--no-save`. Secrets travel by `boat scp`
   to `/dev/shm`, move to `/run/boat-build/secrets/<step>` (owned by the step user, mode 400) and are bind-mounted
   in `unshare --mount` for that step only (`src/secrets.rs`). `env=` without `target=` gives only the variable, as
   in BuildKit. A WORKDIR that USER creates belongs to that user, also as in BuildKit. The CMD unit runs with
   systemd's default PATH, which matches the sudo PATH RUN steps get.
6. M5: `ls`, `prune`. **Done 2026-11-28** (FakeBoat policy tests; live `ls` and `prune --dry-run` on an empty
   wallet). Each final's manifest lists its `chain`. `ls` and `prune` read it out of every saved snapshot through
   the file API, with no machine. Prune keeps every tag's chain and the `--keep N` newest finals per project (with
   their chains), and never touches a save in progress. **Decision change:** no automatic prune after each build,
   because it could delete a teammate's fresh checkpoints in the same project before their final is saved.
7. M6: README, release v0.1.0. **README, CI, release workflow, npm packages and installers written 2026-11-28**,
   checked locally (stub npm build, offline smoke). Not released: making the repo public, the `v0.1.0` tag and npm
   trusted publishing (each package must list this repo + `release.yml` on npmjs.com) wait for the user.
   `install.sh` installs into `~/.local/bin` rather than running once like estimate's.
