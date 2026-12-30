<script setup lang="ts">
// Plugins (roadmap Fáze 5): the built-in catalog joined with what is installed. Every member
// reads; installing, updating and uninstalling are an admin's (on the plugin's page), and so is
// tagging an installed plugin (#53; `TagEditor` only offers the edit to an admin).
import { pluginsApi, type PluginSummary } from "@/api";
import ListFilters from "@/components/filters/ListFilters.vue";
import TagEditor from "@/components/tags/TagEditor.vue";
import { useListFilter, useTagFacet } from "@/composables/useListFilter";
import { enumFacet } from "@/lib/facets";
import PageHeader from "@/components/PageHeader.vue";
import StatusPill from "@/components/StatusPill.vue";
import EmptyState from "@/components/EmptyState.vue";
import { pluginBadges } from "@/lib/plugins";

const { filter, rows } = useListFilter((p, o) => pluginsApi.page(p, o), {
  facets: [
    useTagFacet<PluginSummary>(),
    enumFacet<PluginSummary>("installed", "installed", ["installed", "not installed"]),
    enumFacet<PluginSummary>("pending", "pending approval", ["pending", "none"]),
  ],
});
</script>

<template>
  <PageHeader
    title="Plugins"
    subtitle="Built-in bundles of a service, its tools, hook presets and hooks. Installing proposes drafts, approved like any change."
  />
  <ListFilters :filter="filter" placeholder="filter plugins…" label="loading plugins">
    <template #empty>
      <EmptyState title="no plugins" hint="This build carries no plugins." />
    </template>
  <div class="grid gap-4 md:grid-cols-2">
    <!-- The tag editor sits beside the link, never inside it: a button in an <a> navigates. -->
    <div v-for="p in rows" :key="p.slug" class="flex flex-col gap-2 border border-border bg-surface p-4 hover:border-read">
      <RouterLink :to="`/plugins/${p.slug}`" class="flex flex-col gap-2">
        <span class="font-medium text-ink">{{ p.slug }}</span>
        <span class="text-xs text-ink-dim">{{ p.description }}</span>
        <span class="flex flex-wrap gap-2">
          <StatusPill v-for="b in pluginBadges(p)" :key="b.label" :label="b.label" :tone="b.tone" />
        </span>
      </RouterLink>
      <TagEditor v-if="p.installed" kind="plugin" :object-key="p.slug" :tags="p.tags" :item="{}" />
    </div>
  </div>
  </ListFilters>
</template>
