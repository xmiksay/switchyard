import { commandsApi } from "@/api";
import { createResourceStore } from "./createResourceStore";

export const useCommandsStore = createResourceStore("commands", commandsApi);
