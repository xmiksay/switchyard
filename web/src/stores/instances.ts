import { instancesApi } from "@/api";
import { createResourceStore } from "./createResourceStore";

export const useInstancesStore = createResourceStore("instances", instancesApi);
