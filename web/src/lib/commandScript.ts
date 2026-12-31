// The command form's checks — a mirror of `command::check` on the server, so a problem shows
// while typing. The server is the authority: it checks again on every write.
import type { PackCommandParam, PackParam } from "@/api";

const PARAM = /^[A-Za-z_][A-Za-z0-9_]*$/;
const LABEL = /^[a-z0-9][a-z0-9._-]{0,31}$/;
const RESERVED = new Set([
  "PATH", "HOME", "TMPDIR", "LANG", "SHELL", "USER", "LOGNAME", "PWD", "OLDPWD", "IFS", "ENV",
  "BASH_ENV", "CDPATH", "PS4", "SHELLOPTS", "POSIXLY_CORRECT",
]);

/** A variable name no command may set or take as a parameter. */
export function isReserved(name: string): boolean {
  const upper = name.toUpperCase();
  return RESERVED.has(upper) || upper.startsWith("SY_") || upper.startsWith("LD_");
}

const MAX_LINES = 200;
const MAX_LINE_BYTES = 4096;
const NO_LINES = "the script needs at least one line";
const tooLong = (n: number) => `line ${n} is longer than ${MAX_LINE_BYTES} bytes`;
const bytes = (line: string) => new TextEncoder().encode(line).length;

/** The problems of a script kept as a list (one row per item), numbered by row. */
export function scriptItemProblems(script: string[]): string[] {
  const problems: string[] = [];
  if (script.length === 0) problems.push(NO_LINES);
  if (script.length > MAX_LINES) problems.push(`at most ${MAX_LINES} lines`);
  script.forEach((line, i) => {
    if (!line.trim()) problems.push(`line ${i + 1} is empty`);
    if (bytes(line) > MAX_LINE_BYTES) problems.push(tooLong(i + 1));
  });
  return problems;
}

/** The problems of a script edited as text, numbered by editor line. Blank lines are dropped by
 * `scriptLines`, so they are no problem. */
export function scriptTextProblems(text: string): string[] {
  const lines = text.split("\n");
  const kept = lines.filter((l) => l.trim() !== "").length;
  const problems: string[] = [];
  if (kept === 0) problems.push(NO_LINES);
  if (kept > MAX_LINES) problems.push(`at most ${MAX_LINES} lines`);
  lines.forEach((line, i) => {
    if (bytes(line) > MAX_LINE_BYTES) problems.push(tooLong(i + 1));
  });
  return problems;
}

// `<<EOF`, `<<-EOF`, `<< 'EOF'`, `<<"EOF"` — not the here-string `<<<`, and not a shift inside an
// arithmetic expansion or command (`$((a<<b))`, `((a<<=1))`), which is cut out before the test.
const HEREDOC = /(^|[^<])<<-?\s*(['"]?)[A-Za-z_][A-Za-z0-9_]*\2/;
// A line continues when it ends in an unescaped `\` (an odd run of them), trailing whitespace or a
// `\r` after it included: `\ ` there is almost always a continuation with a stray space, and
// `echo \\` (an escaped backslash) still ends the command.
const CONTINUES = /(^|[^\\])(\\\\)*\\\s*$/;

/** `line` without its arithmetic: `$((…))` outside single quotes (a double quote expands it),
 * `((…))` outside any quotes — a bare quoted `((` is text. */
function withoutArithmetic(line: string): string {
  let out = "";
  let quote: string | null = null;
  for (let i = 0; i < line.length; i++) {
    const c = line.charAt(i);
    if (quote === '"' && line.startsWith("$((", i)) {
      const end = line.indexOf("))", i + 3);
      if (end < 0) return out + line.slice(i);
      i = end + 1;
    } else if (quote) {
      if (c === "\\" && quote === '"') {
        out += line.slice(i, i + 2);
        i++;
        continue;
      }
      if (c === quote) quote = null;
      out += c;
    } else if (c === "\\") {
      out += line.slice(i, i + 2);
      i++;
    } else if (c === "'" || c === '"') {
      quote = c;
      out += c;
    } else if (line.startsWith("((", i)) {
      const end = line.indexOf("))", i + 2);
      if (end < 0) return out + line.slice(i);
      i = end + 1;
    } else {
      out += c;
    }
  }
  return out;
}

/** The editor lines that read as continuing onto the next one — a trailing `\` or a heredoc —
 * which the text editor's one-line-one-item rule splits apart: the runner runs (and echoes) each
 * item on its own, so the next line is never part of it. Numbered by editor line. */
export function splitItemWarnings(text: string): string[] {
  const warnings: string[] = [];
  text.split("\n").forEach((line, i) => {
    const n = i + 1;
    if (CONTINUES.test(line)) {
      warnings.push(`line ${n} ends with \\, but each line runs as a separate item: the next line does not continue it`);
    }
    if (HEREDOC.test(withoutArithmetic(line))) {
      warnings.push(`line ${n} starts a heredoc, but each line runs as a separate item: the lines after it are not its body`);
    }
  });
  return warnings;
}

/** A script with an item spanning lines (a heredoc, a multi-line `if … fi`): one line per item in
 * a text editor would split it, so it is edited as a list. */
export function hasMultiLineItem(script: string[]): boolean {
  return script.some((line) => line.includes("\n"));
}

/** Every problem the server would refuse the params / variables / labels for. */
export function variableProblems(
  params: PackCommandParam[],
  env: Record<string, string>,
  vars: string[],
  labels: string[],
): string[] {
  const problems: string[] = [];
  const seen = new Set<string>();
  for (const p of params) {
    if (!PARAM.test(p.name)) problems.push(`param ${p.name || "(empty)"} must match [A-Za-z_][A-Za-z0-9_]*`);
    else if (isReserved(p.name)) problems.push(`param ${p.name} is a reserved variable name`);
    if (seen.has(p.name)) problems.push(`param ${p.name} is declared twice`);
    seen.add(p.name);
    if (p.name in env) problems.push(`param ${p.name} has the name of an env variable`);
  }
  for (const name of vars) {
    if (name in env || params.some((p) => p.name === name)) problems.push(`vars: ${name} is also set by env or a param`);
  }
  for (const name of [...Object.keys(env), ...vars]) {
    if (!/^[A-Z_][A-Z0-9_]*$/.test(name)) problems.push(`variable ${name} must match [A-Z_][A-Z0-9_]*`);
    else if (isReserved(name)) problems.push(`variable ${name} is reserved`);
  }
  for (const l of labels) if (!LABEL.test(l)) problems.push(`runner label ${l} must match [a-z0-9][a-z0-9._-]{0,31}`);
  return problems;
}

/** A command's params as the plain local params the args form and schema preview take. */
export function asPackParams(params: PackCommandParam[]): PackParam[] {
  return params.map((p, i) => ({
    name: p.name,
    location: "local",
    type: p.type,
    required: p.required ?? false,
    default: p.default,
    enum_values: p.enum_values,
    description: p.description,
    position: i,
  }));
}

/** The editor's text as script lines: one per line, blank and whitespace-only lines dropped (a
 * command's line may not be empty, but a blank line in the editor is only a separator). */
export function scriptLines(text: string): string[] {
  return text.split("\n").filter((l) => l.trim() !== "");
}
