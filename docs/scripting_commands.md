# Scripting: `command(slug, args)`

Part of [`scripting.md`](scripting.md) (roadmap Fáze 4, reshaped in Fáze 6 and 7; decisions in
[`approvals.md`](approvals.md#rozhodnutí-4), [Rozhodnutí 6](approvals.md#rozhodnutí-6) and
[Rozhodnutí 7](roadmap.md#rozhodnutí-7); runners in [`runners.md`](runners.md)).

```rune
// The command's script ends with `dig +short "$name" | jq -R -s 'split("\n")' > "$SY_RESULT"`
// and its output_schema is {"type": "array", "items": {"type": "string"}}.
match command("dig", #{ name: host }).await {
    Ok(addresses) => addresses,
    Err(e) if e.kind == "exit" => Err(#{ kind: "dig_failed", message: e.stderr }),
    Err(e) => Err(e),
}
```

Runs one **command** — a shell script a **runner** executes with typed parameters as environment
variables — as a **child run** of the script's run (`channel = script`, `target_kind = command`,
`parent_run_id`): same tree, Stop, review lineage and event stream as `endpoint()`. The command
must be in the script's **`commands` manifest** (`script_commands`, I1 extended) and in the
script's own scope: a space script names space commands, a personal script its owner's personal
commands. `args` of `()` mean `#{}`.

A command can also be defined, previewed and test-run over the MCP control plane
(`command.create`, `command.preview`, `command.test`; a space one only as a draft).

## What a command is

```yaml
commands:
  dig:
    script:
      - 'dig +short "$name" MX'
    params: [{name: name, type: string, required: true, pattern: "[a-z0-9.-]+"}]
    vars: [DNS_TOKEN]
    runner: {labels: [linux, dig]}
    max_duration_ms: 30000
    queue_ttl_ms: 60000
```

- **A script, like a CI job.** `script` is a list of shell lines (1–200, each at most 4 KiB, no
  NUL), run in order as **one** `/bin/sh -e` script: variables and `cd` carry over, the first
  failing line ends the job with that line's exit code. Before each line the runner prints
  `$ <line>` to **stdout**, interleaved with the command's own output like a GitLab job log
  (masked like the rest of it). That log stays in the run's detail; it is never the result.
- **The result is `$SY_RESULT` (Fáze 7).** The script writes its value as **strict JSON** to the
  file `"$SY_RESULT"` (`printf '"ok"' > "$SY_RESULT"`, `jq … > "$SY_RESULT"`). After a zero exit
  it is parsed and validated against the command's mandatory **`output_schema`** (JSON Schema,
  draft 2020-12): that value is what every caller gets — the MCP tool result (`outputSchema` +
  `structuredContent` for an object schema), `/api/v1` and `command()`. No file is `null`
  (fine for `{}`); invalid JSON, a file over `max_output_bytes` or a value the schema refuses
  is `output_schema_violation`. Secrets are masked in the parsed value
  (`command::output::finish_json`) only when every occurrence of each in the file lies wholly
  inside a string or key — then the result stays valid JSON (`"token abc***"`). A secret that
  touches a number or the structure (`{"id": 901234567}` beside a secret `01234567`, a secret
  across a string's edge) masks the file's **text**, as any other output: `{"id": 9***}` is no
  longer JSON, and the run fails `output_schema_violation` rather than store a number that still
  shows part of a secret. A value that is itself a number, or shorter than 8 bytes, is never
  masked (#72, below), so `PORT=443` leaves every `443` of a result as it is.
- **State (Fáze 7).** `state: {read: [ns/key…], write: [ns/key…]}` declares the script-state keys
  it uses (in the hash, shown at approval). A read key arrives as the variable
  `SY_STATE_<NS>_<KEY>` (upper-cased, other characters `_`; its JSON; unset when absent; a
  `hash` entry cannot be read; all read keys come from one snapshot). A write is a line
  `ns/key=<JSON>` in the file `"$SY_STATE"` (`ns/key=` deletes; the last line per key wins),
  applied **only when the run succeeded**, in one transaction, and refused whole as
  `state_conflict` when a key the run also read changed meanwhile (CAS), as `state_invalid` for
  an undeclared key or bad JSON. A draft writes its version's layer.
- **Setup (Fáze 7).** `setup` steps run first in the run's workspace (`$SY_WORKSPACE`, the
  script's cwd): `checkout` (`url` — https, its origin the `auth` instance's; `ref` static or
  `{param: x}` with a `pattern`; `path`; `depth`; `auth` a `token`/`app` instance whose token
  reaches only that `git`; `username`) and `run` (shell lines, `cwd`, `env`, `vars`,
  `max_duration_ms`; the params as variables). A failing step is `setup_failed`.
- **Parameters are variables, never text.** Each param's value reaches the process only as the
  environment variable of its name (`"$name"` in the script) — it is never interpolated into the
  script, so `"a; rm -rf /"` is just a value. Strings verbatim, numbers and booleans as their JSON
  text, a `string_array` one item per line. Names match `[A-Za-z_][A-Za-z0-9_]*`, may not shadow
  an `env` variable or a name in `vars`, and never take a reserved name (`PATH`, `HOME`, `TMPDIR`, `LANG`,
  `SHELL`, `IFS`, `ENV`, `BASH_ENV`, … any `SY_*` or `LD_*`).
- **Values are checked before anything runs.** Type and `enum` as for every tool; `pattern` (a
  regular expression the whole value — each array item — must match); no NUL; no newline in an
  array item; at most 128 KiB of values. The preview (`POST /api/commands/{slug}/preview`) shows
  the script and the environment the arguments render to (credentials as `***`), running nothing.
- **Environment.** Empty but for `PATH=/usr/local/bin:/usr/bin:/bin`, `HOME` and `TMPDIR` (the
  run's own `0700` working directory on the runner, removed afterwards), `LANG=C.UTF-8`,
  `SY_RUN_ID`, `SY_COMMAND`, the parameters, the static `env` (not a secret — it is versioned and
  in every diff) and the **scope variables** named in `vars` (Fáze 12): secrets of the command's
  own scope — the space's for a space command, the owner's for a personal one — set by a human
  in the UI (Variables, `/api/vars`; write-only, sealed, not versioned). Only the names are in
  the definition (in the hash and every diff; `[A-Z_][A-Z0-9_]*`, not reserved, not a param or
  an `env` name). A variable that is not set refuses the run (`missing_var`) before anything is
  written or dispatched. A value leaves the server only in the runner's `lease` frame. Nothing
  of the runner's own environment.
- **Runner.** `runner: {labels}` is mandatory: any runner of the command's scope carrying every
  label (none: any runner of that scope). No such runner free within `queue_ttl` → `expired`.
  A git checkout is a `setup` step (its instance's token reaches only `git`).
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
`max_output_bytes` (plus the longest credential) are kept; every occurrence of a scope
variable's value or a setup credential becomes `***` — also as a JSON string writes it (a value
with a `"`, `\`, a newline or another control character, such as a PEM key, printed through
`jq`). Only a value of at least 8 bytes that is no number is masked (`command::output::is_maskable`,
#72): a number (`443`, `3.14`) or a shorter value shows as it is everywhere, and saving such a
scope variable answers a warning; then each stream is cut to `max_output_bytes` **in the original byte
positions** — a credential that starts before the cut is replaced whole — and decoded as lossy
UTF-8. The runner does this and the server does it again. `truncated.stdout` /
`truncated.stderr` say a stream was cut. **Live output:** every line (masked by the runner and
again by the server, at most 4 KiB) is stored in `run_events`, streamed as `output` events on
`/api/v1/runs/{id}/events` and read by the UI from `/api/runs/{id}/output`. The credential never
reaches `runs.*`, `run_events` or the log.

## Result

`Ok(value)` — the `$SY_RESULT` value checked against `output_schema` (Rozhodnutí 7/Q7) — for a
successful run (zero exit, a conforming result, its state writes applied).

`Err(e)` otherwise — a tagged object with `kind`, `message` and, where a run exists, `run_id`:

| `kind` | Meaning |
|---|---|
| `not_declared` | The command is not in the script's `commands` manifest. Nothing ran. |
| `invalid_args` | An argument was refused (also `param`): type, `enum`, `pattern`, NUL, a newline in an array item, a missing required param, an unknown one. Nothing ran. |
| `draft_call_denied` | A draft run: the command (or a setup instance) is not approved and the draft's author is not an approver/admin (Rozhodnutí 4/O2, 6/O6), or an approved command its author could not run in production (B1). |
| `credential` | A setup instance's credential could not be obtained (expired, revoked, the token endpoint refused). |
| `missing_var` | A variable the command (or a setup `run` step) names in `vars` is not set in its scope; nothing ran. |
| `write_not_marked` | The run's first write could not be recorded; nothing was handed to a runner (fail-closed). |
| `expired` | No eligible runner took it within `queue_ttl`. Nothing ran. |
| `interrupted` | Its runner went away mid-run (lost heartbeat, revoked, server restart). How it ended is unknown. |
| `exit` | The process ended with a non-zero exit code or a signal; also `exit_code`, `signal`, `stdout`, `stderr`. |
| `output_schema_violation` | `$SY_RESULT` is not JSON, too large, or the schema refuses it. |
| `setup_failed` | A setup step failed; the script never ran. |
| `state_conflict` / `state_invalid` / `state` | A `$SY_STATE` key changed since it was read / an undeclared key or bad JSON / a read key could not be read. Nothing was written. |
| `draft_layer_gone` | A draft run's draft was decided or taken over by another author (#84) before its state was read or its `$SY_STATE` applied. Nothing was written. |
| `timeout` | The process passed `max_duration` and was killed; also `stdout`, `stderr` so far. |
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

A command's run marks the first write of its whole run tree *before* the job goes to a runner —
whatever the command declares — so a hook delivery whose run reached a command is **never
retried**, not even when it only expired in the queue. Make the script idempotent (`state_cas`,
an idempotency key in a parameter) if a human may re-run it.

## Declared access (issue #52)

A command **declares** `access: read | write` (absent: `write`). `read` is the author's claim
that it changes nothing anywhere (`uname`, `df`, `dig`, `ping`, a report) — the approver reads
the shell and vouches for it; it is in the version hash, so changing it is a reviewed change.
One ceiling rule: an endpoint with a `read` write ceiling lists only a `read` command (anything
else is refused on save and approval with a validation error, `endpoints.<slug>: command "<x>" is
declared "write", above this endpoint's write_ceiling "read"`; the endpoint's plan fails
`above_ceiling`, formerly `command_above_ceiling`), and a script declared `read` names only `read`
commands (refused on save the same way; plan error `read_script_names_write_command`) — and should
a run reach one anyway, `command()` of a `write` one fails `not_declared`, like a method above the
ceiling. A `write` script may run either, its manifest being definer rights. The tool's MCP
`readOnlyHint` is the declaration.
