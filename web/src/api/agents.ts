// `GET/POST/PUT/DELETE /api/agents[/{slug}]`, `/preview`, `/test` and `/api/skills[/{slug}]` —
// mirrors `src/server/api/agents.rs` (Fáze 7). Space ones are drafts until approved.
import { api, writePath } from "./client";
import type { ReadOpts, WriteOpts } from "./client";
import type { Creatable } from "./types";
import type { AgentArgs, AgentPreview, AgentSpec, AgentTestResult, AgentView, SkillSpec, SkillView } from "./types_agents";

const agent = (slug: string) => `/api/agents/${encodeURIComponent(slug)}`;
const skill = (slug: string) => `/api/skills/${encodeURIComponent(slug)}`;

export const agentsApi = {
  list: (opts?: ReadOpts): Promise<AgentView[]> => api.get("/api/agents", opts),
  get: (slug: string): Promise<AgentView> => api.get(agent(slug)),
  create: (slug: string, def: Creatable<AgentSpec>, opts?: WriteOpts): Promise<AgentView> =>
    api.post(writePath("/api/agents", opts), { slug, scope: "space", ...def }),
  update: (slug: string, def: AgentSpec, opts?: WriteOpts): Promise<AgentView> => api.put(writePath(agent(slug), opts), def),
  remove: (slug: string, opts?: WriteOpts): Promise<void> => api.delete(writePath(agent(slug), opts)),
  preview: (slug: string, args: AgentArgs): Promise<AgentPreview> => api.post(`${agent(slug)}/preview`, args),
  test: (slug: string, args: AgentArgs): Promise<AgentTestResult> => api.post(`${agent(slug)}/test`, args),
};

export const skillsApi = {
  list: (opts?: ReadOpts): Promise<SkillView[]> => api.get("/api/skills", opts),
  get: (slug: string): Promise<SkillView> => api.get(skill(slug)),
  create: (slug: string, def: Creatable<SkillSpec>, opts?: WriteOpts): Promise<SkillView> =>
    api.post(writePath("/api/skills", opts), { slug, scope: "space", ...def }),
  update: (slug: string, def: SkillSpec, opts?: WriteOpts): Promise<SkillView> => api.put(writePath(skill(slug), opts), def),
  remove: (slug: string, opts?: WriteOpts): Promise<void> => api.delete(writePath(skill(slug), opts)),
};
