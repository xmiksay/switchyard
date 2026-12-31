// The MCP grant write (revoke). The list is a paged view of its own (`McpClientsView`, #64),
// refreshed by the `invalidateLists` the revoke makes — the expiry report too (#77): revoking a
// grant ends the MCP client's connection.
import { defineStore } from "pinia";
import { grantsApi } from "@/api";
import { invalidateLists } from "@/lib/freshness";

export const useGrantsStore = defineStore("grants", () => {
  async function revoke(id: string): Promise<void> {
    await grantsApi.revoke(id);
    invalidateLists("write", { expiry: true });
  }

  return { revoke };
});
