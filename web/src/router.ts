import { createRouter, createWebHistory, type RouteRecordRaw } from 'vue-router'

// Login and OAuth consent are server-rendered, so they are deliberately absent here: the SPA
// has no auth views at all and a 401 is answered by redirecting to /login (see api/client.ts).
//
// Every route below must have a nav entry in components/NavSidebar.vue — no orphan routes.
const routes: RouteRecordRaw[] = [
  { path: '/', name: 'home', component: () => import('@/views/HomeView.vue') },

  { path: '/services', name: 'services', component: () => import('@/views/ServicesListView.vue') },
  {
    path: '/services/new',
    name: 'service-new',
    component: () => import('@/views/ServiceFormView.vue'),
    props: { mode: 'create' },
  },
  {
    path: '/services/:slug',
    name: 'service-detail',
    component: () => import('@/views/ServiceDetailView.vue'),
    props: true,
  },
  {
    path: '/services/:slug/edit',
    name: 'service-edit',
    component: () => import('@/views/ServiceFormView.vue'),
    props: (route) => ({ mode: 'edit', slug: route.params.slug }),
  },

  { path: '/instances', name: 'instances', component: () => import('@/views/InstancesListView.vue') },
  {
    path: '/instances/new',
    name: 'instance-new',
    component: () => import('@/views/InstanceFormView.vue'),
    props: { mode: 'create' },
  },
  {
    path: '/instances/:slug/edit',
    name: 'instance-edit',
    component: () => import('@/views/InstanceFormView.vue'),
    props: (route) => ({ mode: 'edit', slug: route.params.slug }),
  },

  { path: '/authorizations', name: 'authorizations', component: () => import('@/views/AuthorizationsListView.vue') },
  {
    path: '/authorizations/new',
    name: 'authorization-new',
    component: () => import('@/views/AuthorizationFormView.vue'),
    props: { mode: 'create' },
  },
  {
    path: '/authorizations/:slug/edit',
    name: 'authorization-edit',
    component: () => import('@/views/AuthorizationFormView.vue'),
    props: (route) => ({ mode: 'edit', slug: route.params.slug }),
  },

  { path: '/external-apps', name: 'external-apps', component: () => import('@/views/ExternalAppsListView.vue') },
  {
    path: '/external-apps/new',
    name: 'external-app-new',
    component: () => import('@/views/ExternalAppFormView.vue'),
    props: { mode: 'create' },
  },
  {
    path: '/external-apps/:slug/edit',
    name: 'external-app-edit',
    component: () => import('@/views/ExternalAppFormView.vue'),
    props: (route) => ({ mode: 'edit', slug: route.params.slug }),
  },

  { path: '/mcp-clients', name: 'mcp-clients', component: () => import('@/views/McpClientsView.vue') },

  { path: '/plugins', name: 'plugins', component: () => import('@/views/PluginsView.vue') },
  {
    path: '/plugins/:slug',
    name: 'plugin-detail',
    component: () => import('@/views/PluginDetailView.vue'),
    props: true,
  },

  { path: '/changes', name: 'changes', component: () => import('@/views/ChangesView.vue') },
  {
    path: '/changes/:versionId',
    name: 'change-set',
    component: () => import('@/views/ChangeSetView.vue'),
    props: true,
  },

  { path: '/api-calls', name: 'api-calls', component: () => import('@/views/ApiCallsListView.vue') },
  {
    path: '/api-calls/new',
    name: 'api-call-new',
    component: () => import('@/views/ApiCallFormView.vue'),
    props: { mode: 'create' },
  },
  {
    path: '/api-calls/:slug',
    name: 'api-call-detail',
    component: () => import('@/views/ApiCallDetailView.vue'),
    props: true,
  },
  {
    path: '/api-calls/:slug/edit',
    name: 'api-call-edit',
    component: () => import('@/views/ApiCallFormView.vue'),
    props: (route) => ({ mode: 'edit', slug: route.params.slug }),
  },

  { path: '/scripts', name: 'scripts', component: () => import('@/views/ScriptsListView.vue') },
  {
    path: '/scripts/new',
    name: 'script-new',
    component: () => import('@/views/ScriptFormView.vue'),
    props: { mode: 'create' },
  },
  {
    path: '/scripts/:slug',
    name: 'script-detail',
    component: () => import('@/views/ScriptDetailView.vue'),
    props: true,
  },
  {
    path: '/scripts/:slug/edit',
    name: 'script-edit',
    component: () => import('@/views/ScriptFormView.vue'),
    props: (route) => ({ mode: 'edit', slug: route.params.slug }),
  },

  { path: '/commands', name: 'commands', component: () => import('@/views/CommandsListView.vue') },
  {
    path: '/commands/new',
    name: 'command-new',
    component: () => import('@/views/CommandFormView.vue'),
    props: { mode: 'create' },
  },
  {
    path: '/commands/:slug',
    name: 'command-detail',
    component: () => import('@/views/CommandDetailView.vue'),
    props: true,
  },
  {
    path: '/commands/:slug/edit',
    name: 'command-edit',
    component: () => import('@/views/CommandFormView.vue'),
    props: (route) => ({ mode: 'edit', slug: route.params.slug }),
  },

  { path: '/agents', name: 'agents', component: () => import('@/views/AgentsListView.vue') },
  { path: '/agents/new', name: 'agent-new', component: () => import('@/views/AgentFormView.vue'), props: { mode: 'create' } },
  { path: '/agents/:slug', name: 'agent-detail', component: () => import('@/views/AgentDetailView.vue'), props: true },
  {
    path: '/agents/:slug/sessions/:id',
    name: 'agent-session',
    component: () => import('@/views/AgentSessionView.vue'),
    props: true,
  },
  {
    path: '/agents/:slug/edit',
    name: 'agent-edit',
    component: () => import('@/views/AgentFormView.vue'),
    props: (route) => ({ mode: 'edit', slug: route.params.slug }),
  },
  { path: '/skills', name: 'skills', component: () => import('@/views/SkillsListView.vue') },
  { path: '/skills/new', name: 'skill-new', component: () => import('@/views/SkillFormView.vue'), props: { mode: 'create' } },
  {
    path: '/skills/:slug/edit',
    name: 'skill-edit',
    component: () => import('@/views/SkillFormView.vue'),
    props: (route) => ({ mode: 'edit', slug: route.params.slug }),
  },

  { path: '/endpoints', name: 'endpoints', component: () => import('@/views/EndpointsListView.vue') },
  {
    path: '/endpoints/new',
    name: 'endpoint-new',
    component: () => import('@/views/EndpointFormView.vue'),
    props: { mode: 'create' },
  },
  {
    path: '/endpoints/:slug',
    name: 'endpoint-detail',
    component: () => import('@/views/EndpointDetailView.vue'),
    props: true,
  },
  {
    path: '/endpoints/:slug/edit',
    name: 'endpoint-edit',
    component: () => import('@/views/EndpointFormView.vue'),
    props: (route) => ({ mode: 'edit', slug: route.params.slug }),
  },
  {
    path: '/endpoints/:slug/plan',
    name: 'endpoint-plan',
    component: () => import('@/views/EndpointPlanView.vue'),
    props: true,
  },

  { path: '/tags', name: 'tags', component: () => import('@/views/TagsView.vue') },
  { path: '/runs', name: 'runs', component: () => import('@/views/RunsView.vue') },
  {
    path: '/runs/:id',
    name: 'run-detail',
    component: () => import('@/views/RunDetailView.vue'),
    props: true,
  },

  {
    path: '/errors',
    component: () => import('@/views/ErrorsView.vue'),
    children: [
      { path: '', name: 'errors', redirect: { name: 'errors-state' } },
      { path: 'state', name: 'errors-state', component: () => import('@/views/ErrorsStateView.vue') },
      { path: 'events', name: 'errors-events', component: () => import('@/views/ErrorsEventsView.vue') },
    ],
  },

  { path: '/memory', name: 'memory', component: () => import('@/views/MemoryView.vue') },
  { path: '/state', name: 'state', component: () => import('@/views/StateView.vue') },
  { path: '/state/entry', name: 'state-entry', component: () => import('@/views/StateEntryView.vue') },

  { path: '/health', name: 'health', component: () => import('@/views/HealthView.vue') },

  { path: '/tokens', name: 'tokens', component: () => import('@/views/TokensListView.vue') },
  { path: '/expiring', name: 'expiring', component: () => import('@/views/ExpiringView.vue') },
  { path: '/runners', name: 'runners', component: () => import('@/views/RunnersView.vue') },
  { path: '/vars', name: 'vars', component: () => import('@/views/VarsView.vue') },

  { path: '/hooks', name: 'hooks', component: () => import('@/views/HooksListView.vue') },
  {
    path: '/hooks/new',
    name: 'hook-new',
    component: () => import('@/views/HookFormView.vue'),
    props: { mode: 'create' },
  },
  {
    path: '/hooks/:slug',
    name: 'hook-detail',
    component: () => import('@/views/HookDetailView.vue'),
    props: true,
  },
  {
    path: '/hooks/:slug/edit',
    name: 'hook-edit',
    component: () => import('@/views/HookFormView.vue'),
    props: (route) => ({ mode: 'edit', slug: route.params.slug }),
  },
  { path: '/schedules', name: 'schedules', component: () => import('@/views/SchedulesListView.vue') },
  {
    path: '/schedules/new',
    name: 'schedule-new',
    component: () => import('@/views/ScheduleFormView.vue'),
    props: { mode: 'create' },
  },
  {
    path: '/schedules/:slug',
    name: 'schedule-detail',
    component: () => import('@/views/ScheduleDetailView.vue'),
    props: true,
  },
  {
    path: '/schedules/:slug/edit',
    name: 'schedule-edit',
    component: () => import('@/views/ScheduleFormView.vue'),
    props: (route) => ({ mode: 'edit', slug: route.params.slug }),
  },
]

export const router = createRouter({ history: createWebHistory(), routes })
