<script setup lang="ts">
// Skills (Fáze 7): a shared, versioned SKILL.md with files — agents load them into their
// workspace, endpoints offer them as MCP prompts.
import ListFilters from "@/components/filters/ListFilters.vue";
import TagEditor from "@/components/tags/TagEditor.vue";
import { useListFilter, useTagFacet } from "@/composables/useListFilter";
import { scopeFacet, versionFacet } from "@/lib/facets";
import PageHeader from "@/components/PageHeader.vue";
import DataTable from "@/components/DataTable.vue";
import ScopeBadge from "@/components/ScopeBadge.vue";
import EmptyState from "@/components/EmptyState.vue";
import type { Column } from "@/lib/table";
import { skillsApi, type SkillView } from "@/api";
import { writeButtonClass } from "@/lib/formStyle";

const { filter, rows } = useListFilter((p, o) => skillsApi.page(p, o), {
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
  <ListFilters :filter="filter" label="loading skills">
    <template #empty>
      <EmptyState title="no skills defined" hint="A skill is a SKILL.md with files.">
        <RouterLink to="/skills/new" :class="writeButtonClass">new skill</RouterLink>
      </EmptyState>
    </template>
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
