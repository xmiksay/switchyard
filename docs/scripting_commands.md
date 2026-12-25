# Scripting: `command(slug, args)`

Part of [`scripting.md`](scripting.md) (roadmap Fáze 4, reshaped in Fáze 6; decisions in
[`approvals.md`](approvals.md#rozhodnutí-4) and [Rozhodnutí 6](approvals.md#rozhodnutí-6);
runners in [`runners.md`](runners.md)).

```rune
let r = command("dig", #{ name: host }).await?;
if r.exit_code != 0 {
    return Err(#{ kind: "dig_failed", message: r.stderr });
}
// stdout is the whole log, the `$ dig …` echo line included (a dedicated return value: Fáze 7).
r.stdout.split("\n").filter(|l| !l.starts_with("$ ")).collect::<Vec>()
```

Runs one **command** — a shell script a **runner** executes with typed parameters as environment
variables — as a **child run** of the script's run (`channel = script`, `target_kind = command`,
`parent_run_id`): same tree, Stop, review lineage and event stream as `endpoint()`. The command
must be in the script's **`commands` manifest** (`script_commands`, I1 extended) and in the
script's own scope: a space script names space commands, a personal script its owner's personal
commands. `args` of `()` mean `#{}`.

## What a command is

```yaml
commands:
  dig:
    script:
      - 'dig +short "$name" MX'
    params: [{name: name, type: string, required: true, pattern: "[a-z0-9.-]+"}]
    env_from: {TOKEN: dns-api}
    runner: {labels: [linux, dig]}
    max_duration_ms: 30000
    queue_ttl_ms: 60000
```

- **A script, like a CI job.** `script` is a list of shell lines (1–200, each at most 4 KiB, no
  NUL), run in order as **one** `/bin/sh -e` script: variables and `cd` carry over, the first
  failing line ends the job with that line's exit code. Before each line the runner prints
  `$ <line>` to **stdout**, interleaved with the command's own output like a GitLab job log
  (masked like the rest of it). A command's result — the MCP tool result, `command()`'s `stdout`
  — is therefore that whole log, echo lines included. There is no dedicated way to return a
  value yet: a `$SY_RESULT` file or a `sy-return` helper is deferred to Fáze 7.
- **Parameters are variables, never text.** Each param's value reaches the process only as the
  environment variable of its name (`"$name"` in the script) — it is never interpolated into the
  script, so `"a; rm -rf /"` is just a value. Strings verbatim, numbers and booleans as their JSON
  text, a `string_array` one item per line. Names match `[A-Za-z_][A-Za-z0-9_]*`, may not shadow
  an `env`/`env_from` variable, and never take a reserved name (`PATH`, `HOME`, `TMPDIR`, `LANG`,
  `SHELL`, `IFS`, `ENV`, `BASH_ENV`, … any `SY_*` or `LD_*`).
- **Values are checked before anything runs.** Type and `enum` as for every tool; `pattern` (a
  regular expression the whole value — each array item — must match); no NUL; no newline in an
  array item; at most 128 KiB of values. The preview (`POST /api/commands/{slug}/preview`) shows
  the script and the environment the arguments render to (credentials as `***`), running nothing.
- **Environment.** Empty but for `PATH=/usr/local/bin:/usr/bin:/bin`, `HOME` and `TMPDIR` (the
  run's own `0700` working directory on the runner, removed afterwards), `LANG=C.UTF-8`,
  `SY_RUN_ID`, `SY_COMMAND`, the parameters, the static `env` (not a secret — it is versioned and
  in every diff) and `env_from`: variable → instance of the command's scope whose **raw
  credential** it receives (a `token` authorization's value or an `app` authorization's access
  token; never `delegated` or `none`). A credential leaves the server only in the runner's
  `lease` frame. Nothing of the runner's own environment.
- **Runner.** `runner: {labels}` is mandatory: any runner of the command's scope carrying every
  label (none: any runner of that scope). No such runner free within `queue_ttl` → `expired`.
  There is no git checkout in Fáze 6 — a line with a token from `env_from` does it (repository
  setup arrives with agents' `setup` in Fáze 7).
- **Limits.** Mandatory `max_duration` (capped by `SY_COMMAND_MAX_DURATION`) and `queue_ttl`,
  `max_output_bytes` per stream (capped by `SY_COMMAND_MAX_OUTPUT_BYTES`). On the runner the
  shell runs in its own process group through the `__exec` shim with `RLIMIT_CORE=0`,
  `RLIMIT_NOFILE=1024`, `RLIMIT_FSIZE` / `RLIMIT_AS` (`SY_RUNNER_MAX_FILE_BYTES` /
  `SY_RUNNER_MEMORY_BYTES`), `RLIMIT_CPU` and `no_new_privs`; stdin is `/dev/null`. At
  `max_duration`, on Stop (`cancel`), on the server's watchdog and on the daemon's shutdown the
  whole group gets SIGTERM, then SIGKILL after a grace period.
- **Personal commands** (Fáze 6) are their owner's, not versioned, and run only on the owner's
  own runners (while `SY_PERSONAL_RUNNERS` is on).

## Output and masking

stdout and stderr are read in full (the process never blocks on a full pipe) but only the first
`max_output_bytes` (plus the longest credential) are kept; every occurrence of an `env_from`
credential becomes `***`; then each stream is cut to `max_output_bytes` **in the original byte
positions** — a credential that starts before the cut is replaced whole — and decoded as lossy
UTF-8. The runner does this and the server does it again. `truncated.stdout` /
`truncated.stderr` say a stream was cut. **Live output:** every line (masked by the runner and
again by the server, at most 4 KiB) is stored in `run_events`, streamed as `output` events on
`/api/v1/runs/{id}/events` and read by the UI from `/api/runs/{id}/output`. The credential never
reaches `runs.*`, `run_events` or the log.

## Result

`Ok(#{exit_code, signal, stdout, stderr, duration_ms, truncated: #{stdout, stderr}, run_id})`
for **every process that ran to its end** — whatever its exit code: the script decides what a
non-zero exit means. (The child run itself is `failed`/`error` for a non-zero exit or a signal,
`succeeded`/`ok` for 0.)

`Err(e)` otherwise — a tagged object with `kind`, `message` and, where a run exists, `run_id`:

| `kind` | Meaning |
|---|---|
| `not_declared` | The command is not in the script's `commands` manifest. Nothing ran. |
| `invalid_args` | An argument was refused (also `param`): type, `enum`, `pattern`, NUL, a newline in an array item, a missing required param, an unknown one. Nothing ran. |
| `draft_call_denied` | A draft run: the command (or an `env_from` instance) is not approved and the draft's author is not an approver/admin (Rozhodnutí 4/O2, 6/O6), or an approved command its author could not run in production (B1). |
| `credential` | An `env_from` credential could not be obtained (expired, revoked, the token endpoint refused). |
| `write_not_marked` | The run's first write could not be recorded; nothing was handed to a runner (fail-closed). |
| `expired` | No eligible runner took it within `queue_ttl`. Nothing ran. |
| `interrupted` | Its runner went away mid-run (lost heartbeat, revoked, server restart). How it ended is unknown. |
| `timeout` | The process passed `max_duration` and was killed; also `stdout`, `stderr`, `truncated` so far. |
| `spawn_failed` | The runner could not start the process (its working directory, the shim). A missing program is a finished process with exit code 127 and the reason in `stderr`. |
| `runners_disabled` | A personal command while personal runners are off. |
| `budget_exceeded` | The calling run's call budget is spent: `command()` takes **one call** of it. |
| `cancelled` | The run was stopped. |

## Time

A command's own run gets the window `queue_ttl` + `max_duration` + the kill's grace + the lease
TTL, not `SY_RUN_MAX_DURATION` — called directly or through a nested endpoint. Through
`command()` it is a child of the calling script's run, and **no child outlives its parent**: the
script's wall clock (its `wall_clock` budget, at most `SY_RUN_MAX_DURATION`) bounds the queue and
the process too. A long command belongs on an endpoint, not behind a script.

## Idempotence and retries

**Every command is a write** (Rozhodnutí 4/O3): a command's run marks the first write of its
whole run tree *before* the job goes to a runner, so a hook delivery whose run reached a command
is **never retried** — not even when it only expired in the queue. Make the script idempotent
(`state_cas`, an idempotency key in a parameter) if a human may re-run it. An endpoint with a
`read` write ceiling never lists a command; a script under such an endpoint may still run one
through its manifest (definer rights, like `api()`).
