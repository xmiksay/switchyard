import { externalAppsApi } from "@/api";
import { createResourceStore } from "./createResourceStore";

export const useExternalAppsStore = createResourceStore("externalApps", externalAppsApi);
