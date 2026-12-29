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

/** Every problem the server would refuse the script / params / variables / labels for. */
export function scriptProblems(
  script: string[],
  params: PackCommandParam[],
  env: Record<string, string>,
  vars: string[],
  labels: string[],
): string[] {
  const problems: string[] = [];
  if (script.length === 0) problems.push("the script needs at least one line");
  if (script.length > 200) problems.push("at most 200 lines");
  script.forEach((line, i) => {
    if (!line.trim()) problems.push(`line ${i + 1} is empty`);
    if (new TextEncoder().encode(line).length > 4096) problems.push(`line ${i + 1} is longer than 4096 bytes`);
  });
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

/** The editor's text as script lines: one per line, trailing blank lines dropped (a blank line
 * inside stays, so "line N is empty" points at the editor's line N). */
export function scriptLines(text: string): string[] {
  const lines = text.split("\n");
  while (lines.length > 0 && lines[lines.length - 1]!.trim() === "") lines.pop();
  return lines;
}
