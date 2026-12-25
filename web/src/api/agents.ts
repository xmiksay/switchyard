// `GET/POST/PUT/DELETE /api/agents[/{slug}]`, `/preview`, `/test` and `/api/skills[/{slug}]` —
// mirrors `src/server/api/agents.rs` (Fáze 7). Space ones are drafts until approved.
import { api } from "./client";
import type { Creatable } from "./types";
import type { AgentArgs, AgentPreview, AgentSpec, AgentTestResult, AgentView, SkillSpec, SkillView } from "./types_agents";

const agent = (slug: string) => `/api/agents/${encodeURIComponent(slug)}`;
const skill = (slug: string) => `/api/skills/${encodeURIComponent(slug)}`;

export const agentsApi = {
  list: (): Promise<AgentView[]> => api.get("/api/agents"),
  get: (slug: string): Promise<AgentView> => api.get(agent(slug)),
  create: (slug: string, def: Creatable<AgentSpec>): Promise<AgentView> =>
    api.post("/api/agents", { slug, scope: "space", ...def }),
  update: (slug: string, def: AgentSpec): Promise<AgentView> => api.put(agent(slug), def),
  remove: (slug: string): Promise<void> => api.delete(agent(slug)),
  preview: (slug: string, args: AgentArgs): Promise<AgentPreview> => api.post(`${agent(slug)}/preview`, args),
  test: (slug: string, args: AgentArgs): Promise<AgentTestResult> => api.post(`${agent(slug)}/test`, args),
};

export const skillsApi = {
  list: (): Promise<SkillView[]> => api.get("/api/skills"),
  get: (slug: string): Promise<SkillView> => api.get(skill(slug)),
  create: (slug: string, def: Creatable<SkillSpec>): Promise<SkillView> =>
    api.post("/api/skills", { slug, scope: "space", ...def }),
  update: (slug: string, def: SkillSpec): Promise<SkillView> => api.put(skill(slug), def),
  remove: (slug: string): Promise<void> => api.delete(skill(slug)),
};
