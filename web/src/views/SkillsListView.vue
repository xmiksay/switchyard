<script setup lang="ts">
// Skills (Fáze 7): a shared, versioned SKILL.md with files — agents load them into their
// workspace, endpoints offer them as MCP prompts.
import { onMounted } from "vue";
import { useRouter } from "vue-router";
import { useSkillsStore } from "@/stores/agents";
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
const router = useRouter();
onMounted(() => store.fetchList());

const columns: Column[] = [
  { key: "slug", label: "slug" },
  { key: "scope", label: "scope" },
  { key: "description", label: "description" },
  { key: "files", label: "files", class: "text-right" },
];

function open(row: SkillView): void {
  router.push(`/skills/${row.slug}/edit`);
}
</script>

<template>
  <PageHeader title="Skills" subtitle="SKILL.md shared by agents and offered as MCP prompts">
    <template #actions>
      <RouterLink to="/skills/new" :class="writeButtonClass">new skill</RouterLink>
    </template>
  </PageHeader>
  <LoadingState v-if="store.loading" label="loading skills" />
  <ErrorState v-else-if="store.error" :message="store.error" @retry="() => store.fetchList(true)" />
  <EmptyState v-else-if="store.items.length === 0" title="no skills defined" hint="A skill is a SKILL.md with files.">
    <RouterLink to="/skills/new" :class="writeButtonClass">new skill</RouterLink>
  </EmptyState>
  <DataTable v-else :columns="columns" :rows="store.items" :row-key="(r) => r.slug" @row-click="open">
    <template #cell-slug="{ row }"><span class="font-medium text-ink">{{ row.slug }}</span></template>
    <template #cell-scope="{ row }"><ScopeBadge :item="row" /></template>
    <template #cell-description="{ row }"><span class="text-xs text-ink-dim">{{ row.description }}</span></template>
    <template #cell-files="{ row }"><span class="text-ink-dim">{{ Object.keys(row.files ?? {}).length }}</span></template>
  </DataTable>
</template>
