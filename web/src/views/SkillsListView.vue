<script setup lang="ts">
// Skills (Fáze 7): a shared, versioned SKILL.md with files — agents load them into their
// workspace, endpoints offer them as MCP prompts.
import { computed, onMounted } from "vue";
import { useSkillsStore } from "@/stores/agents";
import ListFilters from "@/components/filters/ListFilters.vue";
import TagEditor from "@/components/tags/TagEditor.vue";
import { useListFilter, useTagFacet } from "@/composables/useListFilter";
import { scopeFacet, versionFacet } from "@/lib/facets";
import PageHeader from "@/components/PageHeader.vue";
import DataTable from "@/components/DataTable.vue";
import ScopeBadge from "@/components/ScopeBadge.vue";
import LoadingState from "@/components/LoadingState.vue";
import EmptyState from "@/components/EmptyState.vue";
import ErrorState from "@/components/ErrorState.vue";
import type { Column } from "@/lib/table";
import type { SkillView } from "@/api";
import { writeButtonClass } from "@/lib/formStyle";

const store = useSkillsStore();
onMounted(() => store.fetchList());

const { filter, rows } = useListFilter(computed(() => store.items), {
  text: (r: SkillView) => [r.slug, r.description],
  facets: [useTagFacet<SkillView>(), scopeFacet<SkillView>(), versionFacet<SkillView>()],
});

const columns: Column[] = [
  { key: "slug", label: "slug" },
  { key: "scope", label: "scope" },
  { key: "description", label: "description" },
  { key: "files", label: "files", class: "text-right" },
  { key: "tags", label: "tags" },
];

function rowTo(row: SkillView): string {
  return `/skills/${row.slug}/edit`;
}
</script>

<template>
  <PageHeader title="Skills" subtitle="SKILL.md shared by agents and offered as MCP prompts">
    <template #actions>
      <RouterLink to="/skills/new" :class="writeButtonClass">new skill</RouterLink>
    </template>
  </PageHeader>
  <LoadingState v-if="store.loading" label="loading skills" />
  <ErrorState v-else-if="store.error" :message="store.error" @retry="() => store.fetchList()" />
  <EmptyState v-else-if="store.items.length === 0" title="no skills defined" hint="A skill is a SKILL.md with files.">
    <RouterLink to="/skills/new" :class="writeButtonClass">new skill</RouterLink>
  </EmptyState>
  <ListFilters v-else :filter="filter">
  <DataTable :columns="columns" :rows="rows" :row-key="(r) => r.slug" :row-to="rowTo">
    <template #cell-slug="{ row }"><span class="font-medium text-ink">{{ row.slug }}</span></template>
    <template #cell-scope="{ row }"><ScopeBadge :item="row" /></template>
    <template #cell-description="{ row }"><span class="text-xs text-ink-dim">{{ row.description }}</span></template>
    <template #cell-files="{ row }"><span class="text-ink-dim">{{ Object.keys(row.files ?? {}).length }}</span></template>
    <template #cell-tags="{ row }">
      <TagEditor kind="skill" :object-key="row.slug" :tags="row.tags" :item="row" />
    </template>
  </DataTable>
  </ListFilters>
</template>
