# Scripting: `command(slug, args)`

Part of [`scripting.md`](scripting.md) (roadmap Fáze 4; decisions in
[`approvals.md`](approvals.md#rozhodnutí-4)).

```rune
let r = command("dig", #{ name: host, kind: "MX" }).await?;
if r.exit_code != 0 {
    return Err(#{ kind: "dig_failed", message: r.stderr });
}
r.stdout.split("\n")
```

Runs one **command** — a program on the server with a typed argv and an empty environment — as a
**child run** of the script's run (`channel = script`, `target_kind = command`, `parent_run_id`):
same tree, Stop, review lineage and event stream as `endpoint()`. The command must be in the
script's **`commands` manifest** (`script_commands`, I1 extended). Commands live in the space
only, so only a space script has one; a personal script reaches a command through `endpoint()`
on an endpoint that lists it (its owner's `call`). `args` of `()` mean `#{}`.

## What a command is

- **argv, no shell.** `argv[0]` is a literal absolute normalized path (no `PATH` lookup).
  Every other element is a literal or text with `{param}` placeholders: a value fills only its
  own element and is **never split** — `"a b; rm -rf /"` stays one argument. A `string_array`
  param must be a whole element and expands into one element per item. An element naming an
  optional param without a value (and without a default) is **dropped** — `--limit={n}` is the
  shape that makes that useful. `{{` / `}}` are literal braces.
- **Values are checked before anything runs.** Type and `enum` as for every tool; `pattern` (a
  regular expression the whole value must match); no NUL; and a value that would **start** its
  element with `-` is refused unless the param sets `allow_dash` — a caller can never turn an
  operand into an option. At most 64 elements and 128 KiB after rendering. The argv preview
  (`POST /api/commands/{slug}/argv`) renders exactly this, running nothing.
- **Environment.** Empty but for `PATH=/usr/local/bin:/usr/bin:/bin`, `HOME` and `TMPDIR` (the
  run's own `0700` working directory `{SY_COMMAND_WORKDIR}/{run_id}`, removed afterwards),
  `LANG=C.UTF-8`, the command's static `env` (not a secret — it is versioned and in every diff;
  no `LD_*`) and its `env_from`: variable → instance whose **raw credential** it receives (a
  `token` authorization's value or an `app` authorization's access token; never `delegated` or
  `none`). Nothing of the server's own environment.
- **Limits.** Mandatory `max_duration` (capped by `SY_COMMAND_MAX_DURATION`) and `queue_ttl`,
  `max_output_bytes` per stream (capped by `SY_COMMAND_MAX_OUTPUT_BYTES`). The process runs in
  its own process group with `RLIMIT_CORE=0`, `RLIMIT_NOFILE=1024`, `RLIMIT_FSIZE`
  (`SY_COMMAND_MAX_FILE_BYTES`), `RLIMIT_AS` (`SY_COMMAND_MEMORY_BYTES`), `RLIMIT_CPU` and
  `no_new_privs`; stdin is `/dev/null`. At `max_duration`, on Stop, on the watchdog and on server
  shutdown the whole group gets SIGTERM, then SIGKILL after a grace period; whatever the program
  left running in its group is killed when it exits.
- **Queue.** At most `SY_MAX_COMMANDS` (default 4) processes at once; a run waits `queued` up
  to its `queue_ttl`, then ends `expired` without spawning anything.

## Output and masking

stdout and stderr are read in full (the process never blocks on a full pipe) but only the first
`max_output_bytes` (plus the longest credential) are kept; every occurrence of an `env_from`
credential becomes `***`; then each stream is cut to `max_output_bytes` **in the original byte
positions** — a credential that starts before the cut is replaced whole, so not even a prefix of
it survives — and decoded as lossy UTF-8. `truncated.stdout` / `truncated.stderr` say a stream
was cut. The credential never reaches `runs.*` (`output_redacted`, `errors`, `exec`), the log or
the argv.

## Result

`Ok(#{exit_code, signal, stdout, stderr, duration_ms, truncated: #{stdout, stderr}, run_id})`
for **every process that ran to its end** — whatever its exit code: the script decides what a
non-zero exit means. (The child run itself is `failed`/`error` for a non-zero exit or a signal,
`succeeded`/`ok` for 0.)

`Err(e)` otherwise — a tagged object with `kind`, `message` and, where a run exists, `run_id`:

| `kind` | Meaning |
|---|---|
| `not_declared` | The command is not in the script's `commands` manifest. Nothing ran. |
| `invalid_args` | An argument was refused (also `param`): type, `enum`, `pattern`, a leading `-`, NUL, a missing required param, an unknown one. Nothing ran. |
| `draft_call_denied` | A draft run: the command (or an `env_from` instance) is not approved and the draft's author is not an approver/admin (Rozhodnutí 4/O2), or an approved command its author could not run in production (B1). |
| `credential` | An `env_from` credential could not be obtained (expired, revoked, the token endpoint refused). |
| `write_not_marked` | The run's first write could not be recorded; the process was not started (fail-closed). |
| `expired` | No free slot within `queue_ttl`. Nothing ran. |
| `timeout` | The process passed `max_duration` and was killed; also `stdout`, `stderr`, `truncated` so far. |
| `spawn_failed` | The server could not start the process (its working directory, the shim). A missing program is a finished process with exit code 127 and the reason in `stderr`. |
| `budget_exceeded` | The calling run's call budget is spent: `command()` takes **one call** of it. |
| `cancelled` | The run was stopped. |

## Time

A command's own run gets the window `queue_ttl` + `max_duration` + the kill's grace, not
`SY_RUN_MAX_DURATION` — called directly or through a nested endpoint. Through `command()` it is a
child of the calling script's run, and **no child outlives its parent**: the script's wall clock
(its `wall_clock` budget, at most `SY_RUN_MAX_DURATION`) bounds the queue and the process too. A
long command belongs on an endpoint, not behind a script.

## Idempotence and retries

**Every command is a write** (Rozhodnutí 4/O3): a command's run marks the first write of its
whole run tree *before* the process starts, so a hook delivery whose run reached a command is
**never retried** — not even when it only expired in the queue. A command whose effect is safe
to repeat still counts as a write; make the script idempotent (`state_cas`, an idempotency key in
the argv) if a human may re-run it. An endpoint with a `read` write ceiling never lists a command;
a script under such an endpoint may still run one through its manifest (definer rights, like
`api()`).
