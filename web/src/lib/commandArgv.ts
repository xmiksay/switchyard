// The command form's argv checks — a mirror of `command::template` on the server, so a problem
// shows while typing. The server is the authority: it checks again on every write.
import type { PackCommandParam, PackParam } from "@/api";

export type Segment = { literal: string } | { param: string };

const NAME = /^[A-Za-z_][A-Za-z0-9_]*$/;

/** Splits an argv element into literals and `{param}`s (`{{`/`}}` are literal braces). */
export function parseElement(element: string): Segment[] | string {
  const out: Segment[] = [];
  let literal = "";
  for (let i = 0; i < element.length; i++) {
    const c = element[i];
    if ((c === "{" || c === "}") && element[i + 1] === c) {
      literal += c;
      i++;
    } else if (c === "{") {
      const end = element.indexOf("}", i);
      const name = end < 0 ? "" : element.slice(i + 1, end);
      if (!NAME.test(name)) return `"${element}": \`{\` must open a placeholder {name}`;
      if (literal) out.push({ literal });
      literal = "";
      out.push({ param: name });
      i = end;
    } else if (c === "}") {
      return `"${element}": unmatched \`}\``;
    } else {
      literal += c;
    }
  }
  if (literal || out.length === 0) out.push({ literal });
  return out;
}

/** `argv[0]`: a literal absolute normalized path — there is no PATH lookup. */
export function programProblem(program: string | undefined): string | null {
  if (!program) return "argv[0] must name a program";
  if (/[{}]/.test(program)) return "argv[0] must be a literal path, not a template";
  if (!program.startsWith("/")) return "argv[0] must be an absolute path";
  const parts = program.slice(1).split("/");
  if (parts.some((p) => p === "" || p === "." || p === "..")) {
    return "argv[0] must be normalized (no //, ., .. or trailing /)";
  }
  return null;
}

/** Every problem the server would refuse the argv/params pair for. */
export function argvProblems(argv: string[], params: PackCommandParam[]): string[] {
  const problems: string[] = [];
  const program = programProblem(argv[0]);
  if (program) problems.push(program);
  const used = new Set<string>();
  argv.slice(1).forEach((element, i) => {
    const segments = parseElement(element);
    if (typeof segments === "string") {
      problems.push(segments);
      return;
    }
    for (const s of segments) {
      if (!("param" in s)) continue;
      used.add(s.param);
      const p = params.find((p) => p.name === s.param);
      if (!p) problems.push(`argv[${i + 1}] names {${s.param}}, which is not a param`);
      else if (p.type === "string_array" && segments.length !== 1) {
        problems.push(`argv[${i + 1}]: string_array {${s.param}} must be a whole element`);
      }
    }
  });
  for (const p of params) {
    if (!used.has(p.name)) problems.push(`param ${p.name} is not used in argv`);
  }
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
