import { authorizationsApi } from "@/api";
import { createResourceStore } from "./createResourceStore";

export const useAuthorizationsStore = createResourceStore("authorizations", authorizationsApi);
