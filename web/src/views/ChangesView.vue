<script setup lang="ts">
// Open change sets (roadmap 2c): every pending version, grouped into the sets an approver decides
// as a whole. Every member sees the drafts.
import { computed, onMounted, ref } from "vue";
import { changesApi, type ChangeSetView } from "@/api";
import PageHeader from "@/components/PageHeader.vue";
import DetailSection from "@/components/DetailSection.vue";
import LoadingState from "@/components/LoadingState.vue";
import EmptyState from "@/components/EmptyState.vue";
import ErrorState from "@/components/ErrorState.vue";
import { changeSetFacets, changeSetText, splitEntries } from "@/lib/changes";
import { updatedByLabel } from "@/lib/vars";
import { useSessionStore } from "@/stores/session";
import ListFilters from "@/components/filters/ListFilters.vue";
import { useListFilter } from "@/composables/useListFilter";
import { pluginLabel } from "@/lib/plugins";
import { formatDateTime } from "@/lib/format";
import { useLatestLoad } from "@/composables/useLatestLoad";
import { useRefreshOnReturn } from "@/composables/useRefreshOnReturn";

const sets = ref<ChangeSetView[]>([]);
// `load(true)`: a refresh when the tab comes back — keeps the sets shown, a failure included.
const { loading, error, load } = useLatestLoad(() => changesApi.list(), (v) => (sets.value = v), { loading: true });
onMounted(() => load());
useRefreshOnReturn(() => load(true));

const session = useSessionStore();
const { filter, rows } = useListFilter(computed(() => sets.value), {
  text: changeSetText,
  facets: changeSetFacets((id) => updatedByLabel(session.me, { updated_by: id })),
});
</script>

<template>
  <PageHeader
    title="Changes"
    subtitle="Pending versions of space objects, grouped into change sets. Production keeps running the approved versions until a set is approved."
  />

  <LoadingState v-if="loading" label="loading changes" />
  <ErrorState v-else-if="error" :message="error" @retry="() => load()" />
  <EmptyState v-else-if="sets.length === 0" title="nothing pending" hint="Every change to a space object shows up here as a draft." />
  <ListFilters v-else :filter="filter" placeholder="filter by slug or kind…">
    <DetailSection v-for="set in rows" :key="set.set_hash" :title="`change set · ${set.entries.length} version(s)`">
      <ul class="flex flex-col gap-1">
        <li v-for="e in splitEntries(set.entries).changed" :key="e.version_id" class="flex items-baseline gap-3 text-sm">
          <span class="w-24 text-xs text-ink-faint uppercase">{{ e.change }}</span>
          <span class="w-28 text-xs text-ink-faint">{{ e.kind }}</span>
          <span class="font-medium text-ink">{{ e.slug }}</span>
          <span v-if="pluginLabel(e)" class="text-xs text-read">{{ pluginLabel(e) }}</span>
          <span class="text-xs text-ink-faint">{{ formatDateTime(e.updated_at) }}</span>
        </li>
        <li v-if="splitEntries(set.entries).repinned.length > 0" class="text-xs text-ink-faint">
          + {{ splitEntries(set.entries).repinned.length }} re-pinned dependent(s)
        </li>
      </ul>
      <RouterLink
        :to="`/changes/${set.entries[0]?.version_id}`"
        class="mt-3 inline-block text-sm text-read hover:underline"
      >
        review →
      </RouterLink>
    </DetailSection>
  </ListFilters>
</template>
