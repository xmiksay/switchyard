import { authorizationsApi } from "@/api";
import type { AuthorizationView } from "@/api";
import { createResourceStore } from "./createResourceStore";

// Every write here (a draft too: the report lists a never-approved space draft) may move the
// expiry report (#77).
export const useAuthorizationsStore = createResourceStore("authorizations", authorizationsApi, {
  expiry: true,
  extend: ({ written }) => ({
    /** Ends the credential at once (credentials are not versioned); throws `ApiError`. */
    async revoke(slug: string): Promise<AuthorizationView> {
      const item = await authorizationsApi.revoke(slug);
      written(item);
      return item;
    },
  }),
});
