// How a run's recorded inputs (#51) read on its page: the server's markers in free text, each
// setup step's state while the run goes and after it ended, and where the params landed in an
// agent's prompt. The record is the server's — this only reads it.
import { INPUT_CONTAINS_SECRET, INPUT_STATE, INPUT_TRUNCATED } from "@/api";
import type { RunSetupInput, RunStatus } from "@/api";
import { renderTemplate } from "./paramForm";
import { runIsLive } from "./tone";

export type InputMarker = "secret" | "truncated" | "state";

export const MARKER_LABELS: Record<InputMarker, string> = {
  secret: "hidden: contains a secret",
  truncated: "truncated",
  state: "script state",
};

/** A recorded text without the server's marker, and which marker it had. `env`: an environment
 * value, the only place a script-state variable (`<state>`) can stand. */
export function markedText(v: string, env = false): { text: string; marker: InputMarker | null } {
  if (v === INPUT_CONTAINS_SECRET) return { text: "", marker: "secret" };
  if (env && v === INPUT_STATE) return { text: "", marker: "state" };
  if (v.endsWith(INPUT_TRUNCATED)) return { text: v.slice(0, -INPUT_TRUNCATED.length), marker: "truncated" };
  return { text: v, marker: null };
}

export type StepTone = "ok" | "error" | "live" | "muted";

/** One line per setup step: how it ended, or — without a result — that it is still to come
 * while the run is live (the first one "running…" once the run runs), "not run" once it ended. */
export function setupStepStates(steps: RunSetupInput[], status: RunStatus): { label: string; tone: StepTone }[] {
  const live = runIsLive(status);
  const current = status === "running" ? steps.findIndex((s) => !s.result) : -1;
  return steps.map((s, i) => {
    const r = s.result;
    if (!r) {
      if (!live) return { label: "not run", tone: "muted" };
      return i === current ? { label: "running…", tone: "live" } : { label: "pending", tone: "muted" };
    }
    if (r.timed_out) return { label: "timed out", tone: "error" };
    if (r.exit_code === null) return { label: "failed to start (or killed by a signal)", tone: "error" };
    return { label: `exit ${r.exit_code}`, tone: r.exit_code === 0 ? "ok" : "error" };
  });
}

export interface PromptPart {
  text: string;
  /** The param substituted here, else null. */
  param: string | null;
}

/** The recorded prompt cut where the params were substituted: the run's own template (its
 * definition snapshot) re-rendered with its `vars`, and highlighted only when that reproduces
 * the prompt's start exactly — an override, a continued session's message, a masked value or a
 * truncated prompt shows it plain rather than guess. */
export function promptParts(
  prompt: string,
  template: string | null,
  vars: Record<string, unknown>,
  skill: string | null,
): PromptPart[] {
  const plain = [{ text: prompt, param: null }];
  if (template === null) return plain;
  const parts: PromptPart[] = skill ? [{ text: `/${skill} `, param: null }] : [];
  let last = 0;
  for (const m of template.matchAll(/\{\{([\s\S]*?)\}\}/g)) {
    const at = m.index ?? 0;
    const name = (m[1] ?? "").trim();
    parts.push({ text: template.slice(last, at), param: null });
    parts.push({ text: renderTemplate(`{{${name}}}`, vars), param: name });
    last = at + m[0].length;
  }
  parts.push({ text: template.slice(last), param: null });
  const head = parts.map((p) => p.text).join("");
  if (!parts.some((p) => p.param !== null) || !prompt.startsWith(head)) return plain;
  parts.push({ text: prompt.slice(head.length), param: null });
  return parts.filter((p) => p.text !== "");
}

/** `definition_snapshot.agent.spec.prompt_template`, when the snapshot has one. */
export function snapshotTemplate(snapshot: unknown): string | null {
  const t = (snapshot as { agent?: { spec?: { prompt_template?: unknown } } } | null)?.agent?.spec?.prompt_template;
  return typeof t === "string" ? t : null;
}
