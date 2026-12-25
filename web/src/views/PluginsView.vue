<script setup lang="ts">
// Plugins (roadmap Fáze 5): the built-in catalog joined with what is installed. Every member
// reads; installing, updating and uninstalling are an admin's (on the plugin's page).
import { onMounted, ref } from "vue";
import { ApiError, pluginsApi, type PluginSummary } from "@/api";
import PageHeader from "@/components/PageHeader.vue";
import StatusPill from "@/components/StatusPill.vue";
import LoadingState from "@/components/LoadingState.vue";
import EmptyState from "@/components/EmptyState.vue";
import ErrorState from "@/components/ErrorState.vue";
import { pluginBadges } from "@/lib/plugins";

const plugins = ref<PluginSummary[]>([]);
const loading = ref(true);
const error = ref<string | null>(null);

async function load(): Promise<void> {
  loading.value = true;
  error.value = null;
  try {
    plugins.value = await pluginsApi.list();
  } catch (e) {
    error.value = e instanceof ApiError ? e.message : "request failed";
  } finally {
    loading.value = false;
  }
}
onMounted(load);
</script>

<template>
  <PageHeader
    title="Plugins"
    subtitle="Built-in bundles of a service, its tools, hook presets and hooks. Installing proposes drafts, approved like any change."
  />
  <LoadingState v-if="loading" label="loading plugins" />
  <ErrorState v-else-if="error" :message="error" @retry="load" />
  <EmptyState v-else-if="plugins.length === 0" title="no plugins" hint="This build carries no plugins." />
  <div v-else class="grid gap-4 md:grid-cols-2">
    <RouterLink
      v-for="p in plugins"
      :key="p.slug"
      :to="`/plugins/${p.slug}`"
      class="flex flex-col gap-2 border border-border bg-surface p-4 hover:border-read"
    >
      <span class="font-medium text-ink">{{ p.slug }}</span>
      <span class="text-xs text-ink-dim">{{ p.description }}</span>
      <span class="flex flex-wrap gap-2">
        <StatusPill v-for="b in pluginBadges(p)" :key="b.label" :label="b.label" :tone="b.tone" />
      </span>
    </RouterLink>
  </div>
</template>
