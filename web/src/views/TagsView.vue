<script setup lang="ts">
// The tag store (#53): every member reads it; an admin creates, edits and deletes tags, at once
// (not versioned). Deleting a tag blocks nothing — the objects carrying it simply stop showing it.
import { computed, ref } from "vue";
import { errorMessages, tagsApi } from "@/api";
import type { Tag } from "@/api";
import { useTagsStore } from "@/stores/tags";
import { useSessionStore } from "@/stores/session";
import { useListFilter } from "@/composables/useListFilter";
import { enumFacet } from "@/lib/facets";
import PageHeader from "@/components/PageHeader.vue";
import DetailSection from "@/components/DetailSection.vue";
import DataTable from "@/components/DataTable.vue";
import EmptyState from "@/components/EmptyState.vue";
import ConfirmButton from "@/components/form/ConfirmButton.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import ListFilters from "@/components/filters/ListFilters.vue";
import TagChip from "@/components/tags/TagChip.vue";
import TagForm from "@/components/tags/TagForm.vue";
import { ghostButtonClass, writeButtonClass } from "@/lib/formStyle";
import type { Column } from "@/lib/table";

const store = useTagsStore();
const session = useSessionStore();
const isAdmin = computed(() => session.me?.roles.includes("admin") ?? false);

/** `null`: no form; `"new"`: creating; a tag: editing it. */
const editing = ref<Tag | "new" | null>(null);
const errors = ref<string[]>([]);
const deleting = ref<string | null>(null);

// The page of the list; the store (every tag, for chips and pickers) does the writes.
const { filter, rows } = useListFilter((p, o) => tagsApi.page(p, o), {
  facets: [enumFacet<Tag>("colour", "colour", ["own", "default"])],
});

const columns = computed<Column[]>(() => [
  { key: "chip", label: "tag" },
  { key: "slug", label: "slug" },
  { key: "description", label: "description" },
  ...(isAdmin.value ? [{ key: "actions", label: "", class: "text-right" }] : []),
]);

async function remove(slug: string): Promise<void> {
  deleting.value = slug;
  errors.value = [];
  try {
    await store.remove(slug);
  } catch (e) {
    errors.value = errorMessages(e);
  } finally {
    deleting.value = null;
  }
}
</script>

<template>
  <PageHeader title="Tags" subtitle="Labels for orientation on every list — not part of any definition, never versioned.">
    <template #actions>
      <button v-if="isAdmin && editing === null" type="button" :class="writeButtonClass" @click="editing = 'new'">new tag</button>
    </template>
  </PageHeader>

  <ValidationErrors :errors="errors" />

  <DetailSection v-if="editing !== null" :title="editing === 'new' ? 'new tag' : `edit ${editing.slug}`">
    <TagForm :key="editing === 'new' ? '' : editing.slug" :tag="editing === 'new' ? undefined : editing" @done="editing = null" @cancel="editing = null" />
  </DetailSection>

  <ListFilters :filter="filter" placeholder="filter tags…" label="loading tags">
    <template #empty>
      <EmptyState
        title="no tags yet"
        :hint="isAdmin ? 'Create one, then pick it in any form or list row.' : 'An admin creates tags; you then pick them on the objects you edit.'"
      />
    </template>
    <DataTable :columns="columns" :rows="rows" :row-key="(t) => t.slug">
      <template #cell-chip="{ row }"><TagChip :tag="row" /></template>
      <template #cell-slug="{ row }"><span class="font-mono text-xs text-ink-dim">{{ row.slug }}</span></template>
      <template #cell-description="{ row }"><span class="text-xs text-ink-dim">{{ row.description || "—" }}</span></template>
      <template #cell-actions="{ row }">
        <span class="inline-flex gap-2">
          <button type="button" :class="ghostButtonClass" @click="editing = row">edit</button>
          <ConfirmButton label="delete" :pending="deleting === row.slug" @confirm="remove(row.slug)" />
        </span>
      </template>
    </DataTable>
  </ListFilters>
</template>
