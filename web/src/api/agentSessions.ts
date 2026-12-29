// `/api/agents/{slug}/sessions[/{id}[/messages|/stop]]` — mirrors `src/server/api/agent_sessions.rs`
// (Fáze 8). The transcript is the runs' live output (`runsApi.output` with `chat,input`).
import { api } from "./client";
import type { ReadOpts } from "./client";
import type { AgentArgs } from "./types_agents";
import type { MessageSent, SessionStarted, SessionSummary, SessionView } from "./types_agent_sessions";

const sessions = (slug: string) => `/api/agents/${encodeURIComponent(slug)}/sessions`;
const one = (slug: string, id: string) => `${sessions(slug)}/${encodeURIComponent(id)}`;

export const agentSessionsApi = {
  list: (slug: string, opts?: ReadOpts): Promise<SessionSummary[]> => api.get(sessions(slug), opts),
  start: (slug: string, args: AgentArgs): Promise<SessionStarted> => api.post(sessions(slug), args),
  get: (slug: string, id: string): Promise<SessionView> => api.get(one(slug, id)),
  send: (slug: string, id: string, text: string): Promise<MessageSent> =>
    api.post(`${one(slug, id)}/messages`, { text }),
  stop: (slug: string, id: string): Promise<void> => api.post(`${one(slug, id)}/stop`, {}),
};
