// Barrel for the admin API client. Views/stores import from "@/api" rather than reaching into
// individual resource files.
export * from "./client";
export * from "./types";
export * from "./types_runs";
export * from "./types_runs_tokens";
export * from "./types_commands";
export { servicesApi } from "./services";
export { instancesApi } from "./instances";
export { authorizationsApi } from "./authorizations";
export { externalAppsApi } from "./externalApps";
export { grantsApi } from "./grants";
export { apiCallsApi } from "./apiCalls";
export { scriptsApi } from "./scripts";
export { commandsApi } from "./commands";
export { endpointsApi } from "./endpoints";
export { tagsApi } from "./tags";
export { runsApi } from "./runs";
export { healthApi } from "./health";
export { meApi } from "./me";
export { tokensApi } from "./tokens";
export { changesApi } from "./changes";
export { hooksApi, schedulesApi } from "./triggers";
export { pluginsApi } from "./plugins";
export type * from "./plugins";
export type * from "./triggers";
export type * from "./changes";
export { runnersApi } from "./runners";
export type * from "./runners";
