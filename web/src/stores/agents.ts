import { agentsApi, skillsApi } from "@/api";
import { createResourceStore } from "./createResourceStore";

export const useAgentsStore = createResourceStore("agents", agentsApi);
export const useSkillsStore = createResourceStore("skills", skillsApi);
