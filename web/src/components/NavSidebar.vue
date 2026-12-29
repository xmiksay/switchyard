<script setup lang="ts">
// The one nav every view must be reachable from — the brief's own gate against orphan routes.
interface NavItem {
  to: string;
  label: string;
}

const groups: { heading: string; items: NavItem[] }[] = [
  {
    heading: "definitions",
    items: [
      { to: "/services", label: "services" },
      { to: "/instances", label: "instances" },
      { to: "/authorizations", label: "authorizations" },
      { to: "/external-apps", label: "external apps" },
      { to: "/api-calls", label: "api calls" },
      { to: "/scripts", label: "scripts" },
      { to: "/commands", label: "commands" },
      { to: "/agents", label: "agents" },
      { to: "/skills", label: "skills" },
      { to: "/endpoints", label: "endpoints" },
      { to: "/plugins", label: "plugins" },
      { to: "/tags", label: "tags" },
    ],
  },
  {
    heading: "triggers",
    items: [
      { to: "/hooks", label: "hooks" },
      { to: "/schedules", label: "schedules" },
    ],
  },
  {
    heading: "activity",
    items: [
      { to: "/changes", label: "changes" },
      { to: "/runs", label: "runs" },
    ],
  },
  {
    heading: "account",
    items: [
      { to: "/tokens", label: "tokens" },
      { to: "/runners", label: "runners" },
      { to: "/vars", label: "variables" },
      { to: "/mcp-clients", label: "delegation" },
    ],
  },
  {
    heading: "system",
    items: [{ to: "/health", label: "health" }],
  },
];
</script>

<template>
  <nav class="flex h-full w-48 shrink-0 flex-col gap-6 border-r border-border bg-surface px-3 py-5">
    <RouterLink to="/" class="px-1 text-sm font-semibold tracking-[0.15em] text-ink uppercase">
      switchyard
    </RouterLink>
    <div v-for="group in groups" :key="group.heading" class="flex flex-col gap-1">
      <div class="px-1 text-[10px] tracking-[0.2em] text-ink-faint uppercase">{{ group.heading }}</div>
      <RouterLink
        v-for="item in group.items"
        :key="item.to"
        :to="item.to"
        class="px-2 py-1.5 text-sm text-ink-dim hover:bg-surface-raised hover:text-ink"
        active-class="!bg-surface-raised !text-read"
      >
        {{ item.label }}
      </RouterLink>
    </div>
  </nav>
</template>
