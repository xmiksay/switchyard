<script setup lang="ts">
// The Errors section (#67): what is broken now (`state`, gone once fixed) and what failed
// (`events`, gone with retention) — two pages under one header. Nothing to acknowledge. Opening
// the section re-reads the nav badge's counts, which the tabs show too.
import { useErrorsStore } from "@/stores/errors";
import PageHeader from "@/components/PageHeader.vue";

const errors = useErrorsStore();
void errors.fetch();

const tabs = [
  { name: "errors-state", label: "state", count: () => errors.counts.state, hint: "broken now" },
  { name: "errors-events", label: "events", count: () => errors.counts.events, hint: "failed recently" },
];
</script>

<template>
  <PageHeader title="Errors" subtitle="What is broken now and what failed. Nothing to dismiss: state clears once fixed, events expire with retention." />
  <nav class="mb-4 flex gap-1 border-b border-border text-sm" aria-label="errors">
    <RouterLink
      v-for="tab in tabs"
      :key="tab.name"
      :to="{ name: tab.name }"
      class="-mb-px border-b-2 border-transparent px-3 py-1.5 text-ink-dim hover:text-ink"
      exact-active-class="!border-read !text-read"
      :title="tab.hint"
    >
      {{ tab.label }} <span class="text-xs tabular-nums text-ink-faint">{{ tab.count() }}</span>
    </RouterLink>
  </nav>
  <RouterView />
</template>
