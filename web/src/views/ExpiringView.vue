<script setup lang="ts">
// Expiring (#66): what already expired or expires within 30 days — your tokens, authorization
// credentials, runner tokens and MCP clients; an admin also sees the space's. Each row links to the
// kind's own page to renew it and revokes through the kind's own route. Things without an expiry
// are never listed. The nav badges read the same store. Relative times and buckets follow the
// server's clock while the page stays open (`useServerClock`).
import { computed, onMounted, ref } from "vue";
import { errorMessages } from "@/api";
import type { ExpiringItem } from "@/api";
import { useExpiringStore } from "@/stores/expiring";
import PageHeader from "@/components/PageHeader.vue";
import DataTable from "@/components/DataTable.vue";
import LoadingState from "@/components/LoadingState.vue";
import EmptyState from "@/components/EmptyState.vue";
import ErrorState from "@/components/ErrorState.vue";
import StatusPill from "@/components/StatusPill.vue";
import ConfirmButton from "@/components/form/ConfirmButton.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import ListFilters from "@/components/filters/ListFilters.vue";
import { useLocalFilter } from "@/composables/useListFilter";
import { fieldFacet, scopeFacet } from "@/lib/facets";
import { formatDateTime } from "@/lib/format";
import { BUCKET_LABELS, KIND_LABELS, bucketAt, canRevoke, itemTone, relativeExpiry, renewLinks, rowHighlight, rowKey as key } from "@/lib/expiring";
import { useServerClock } from "@/composables/useServerClock";
import type { Column } from "@/lib/table";

const store = useExpiringStore();
onMounted(() => void store.fetch());

const now = useServerClock(() => (store.report ? { serverNow: store.report.now, receivedAt: store.receivedAt } : undefined));
// Each row in its bucket at the ticking `now`, so its pill, highlight and `due` facet move on too.
const items = computed(() => (store.report?.items ?? []).map((i) => ({ ...i, bucket: bucketAt(i.expires_at, now.value) })));
const errors = ref<string[]>([]);
const busy = ref<string | null>(null);

const { filter, rows } = useLocalFilter(items, {
  text: (i: ExpiringItem) => [i.name, i.id],
  facets: [
    fieldFacet<ExpiringItem>("due", "due", (i) => BUCKET_LABELS[i.bucket]),
    fieldFacet<ExpiringItem>("kind", "kind", (i) => KIND_LABELS[i.kind]),
    scopeFacet<ExpiringItem>(),
  ],
});

async function revoke(item: ExpiringItem): Promise<void> {
  busy.value = key(item);
  errors.value = [];
  try {
    await store.revoke(item);
  } catch (e) {
    errors.value = errorMessages(e);
  } finally {
    busy.value = null;
  }
}

const columns: Column[] = [
  { key: "name", label: "name" },
  { key: "kind", label: "kind" },
  { key: "scope", label: "scope" },
  { key: "expires_at", label: "expires" },
  { key: "actions", label: "" },
];
</script>

<template>
  <PageHeader title="Expiring" subtitle="What expired or expires within 30 days. Items without an expiry are not listed." />
  <ValidationErrors :errors="errors" />
  <LoadingState v-if="store.loading" label="loading expiring items" />
  <ErrorState v-else-if="store.error && !store.loaded" :message="store.error" @retry="store.fetch()" />
  <EmptyState v-else-if="items.length === 0" title="nothing expires soon" hint="Nothing of yours expired or expires within 30 days." />
  <ListFilters v-else :filter="filter" placeholder="filter by name…">
    <DataTable :columns="columns" :rows="rows" :row-key="key" :row-class="rowHighlight">
      <template #cell-name="{ row }">
        <span class="font-mono text-ink">{{ row.name }}</span>
        <span v-if="row.draft" class="ml-2 text-xs text-ink-faint">(draft)</span>
      </template>
      <template #cell-kind="{ row }">
        {{ KIND_LABELS[row.kind] }}<span v-if="row.authorization_kind" class="text-ink-faint"> · {{ row.authorization_kind }}</span>
      </template>
      <template #cell-expires_at="{ row }">
        <div class="flex flex-col gap-1">
          <span class="flex items-center gap-2">
            <StatusPill :label="BUCKET_LABELS[row.bucket]" :tone="itemTone(row)" />
            <span class="text-ink">{{ relativeExpiry(row.expires_at, now) }}</span>
          </span>
          <span class="text-xs text-ink-faint">{{ formatDateTime(row.expires_at) }}</span>
          <span v-if="row.kind === 'mcp_client'" class="text-xs text-ink-faint">renews when the client signs in again</span>
        </div>
      </template>
      <template #cell-actions="{ row }">
        <span class="flex flex-wrap items-center justify-end gap-3">
          <RouterLink v-for="link in renewLinks(row)" :key="link.label" :to="link.to" class="text-xs text-read hover:underline">
            {{ link.label }}
          </RouterLink>
          <ConfirmButton v-if="canRevoke(row)" label="revoke" :pending="busy === key(row)" @confirm="revoke(row)" />
        </span>
      </template>
    </DataTable>
  </ListFilters>
</template>
