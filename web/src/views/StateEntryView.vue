<script setup lang="ts">
// One state entry (#81), named by `?partition=&namespace=&key=`: its metadata, its value (a
// `value` entry only — a `hash` entry never shows one) and, where the entry says it is `writable`,
// its edits (`StateEntryEdit`). A 404 — the key is gone, or its draft layer was decided — shows
// that it no longer exists.
import { computed, ref, watch } from "vue";
import { useRoute, useRouter } from "vue-router";
import { stateApi } from "@/api";
import type { StateAddr, StateEntry } from "@/api";
import PageHeader from "@/components/PageHeader.vue";
import DetailSection from "@/components/DetailSection.vue";
import FieldRow from "@/components/FieldRow.vue";
import LoadingState from "@/components/LoadingState.vue";
import ErrorState from "@/components/ErrorState.vue";
import StatusPill from "@/components/StatusPill.vue";
import DataViewer from "@/components/code/DataViewer.vue";
import HighlightedPre from "@/components/code/HighlightedPre.vue";
import StateEntryEdit from "@/components/state/StateEntryEdit.vue";
import { useViewLoad } from "@/composables/useViewLoad";
import { formatDateTime } from "@/lib/format";
import { relativeExpiry } from "@/lib/expiring";
import { invalidateLists } from "@/lib/freshness";
import { exactValueText, isGone, partitionName, queryString } from "@/lib/state";

const route = useRoute();
const router = useRouter();
const addr = computed<StateAddr>(() => ({
  partition: queryString(route.query.partition) || "space",
  namespace: queryString(route.query.namespace),
  key: queryString(route.query.key),
}));
const entry = ref<StateEntry | null>(null);
const exactText = computed(() => (entry.value ? exactValueText(entry.value) : null));
const gone = ref(false);

const { error, load } = useViewLoad(
  (o) => stateApi.get(addr.value, o),
  (e) => {
    entry.value = e;
    gone.value = false;
  },
  { onError: (e) => (gone.value = isGone(e)) },
);

function lost(): void {
  gone.value = true;
  entry.value = null;
  invalidateLists();
}

// The view stays mounted across a query change of its path (another entry, back/forward).
watch(
  () => JSON.stringify(addr.value),
  () => {
    entry.value = null;
    gone.value = false;
    void load();
  },
);

const back = computed(() => ({ to: addr.value.partition === "space" ? "/state" : `/state?partition=${encodeURIComponent(addr.value.partition)}`, label: "state" }));

function saved(e: StateEntry): void {
  entry.value = e;
  invalidateLists();
}

function deleted(): void {
  invalidateLists();
  void router.push(back.value.to);
}
</script>

<template>
  <PageHeader :title="`${addr.namespace} / ${addr.key}`" subtitle="script state entry" :back="back" />
  <div v-if="gone" class="border border-border px-3 py-6 text-center text-sm text-ink-dim" data-test="gone">
    This entry no longer exists — it was deleted, expired, or its draft layer was decided.
    <RouterLink :to="back.to" class="text-read hover:underline">back to state</RouterLink>
  </div>
  <ErrorState v-else-if="error && !entry" :message="error" @retry="load()" />
  <LoadingState v-else-if="!entry" label="loading entry" />
  <div v-else class="flex flex-col gap-6">
    <DetailSection title="entry">
      <dl>
        <FieldRow label="partition">{{ partitionName(entry.partition) }}</FieldRow>
        <FieldRow label="namespace" mono>{{ entry.namespace }}</FieldRow>
        <FieldRow label="key" mono>{{ entry.key }}</FieldRow>
        <FieldRow label="mode"><StatusPill :label="entry.mode" :tone="entry.mode === 'hash' ? 'partial' : 'neutral'" /></FieldRow>
        <FieldRow label="version" mono>{{ entry.version }}</FieldRow>
        <FieldRow label="expires">
          <template v-if="entry.expires_at">{{ relativeExpiry(entry.expires_at, Date.now()) }} · {{ formatDateTime(entry.expires_at) }}</template>
          <template v-else>never</template>
        </FieldRow>
        <FieldRow label="updated">{{ formatDateTime(entry.updated_at) }}</FieldRow>
        <FieldRow v-if="entry.inherited" label="origin">inherited — the space's entry, read through this draft layer</FieldRow>
      </dl>
    </DetailSection>

    <DetailSection title="value">
      <p v-if="entry.mode === 'hash'" class="text-sm text-ink-dim" data-test="hash-hidden">
        A hash entry's value is never shown — a script checks it with <span class="font-mono">state_compare</span>. Replace or delete it.
      </p>
      <template v-else-if="exactText !== null">
        <p class="mb-2 text-xs text-ink-faint">Shown as JSON, exactly: it holds integers beyond JavaScript's precision.</p>
        <HighlightedPre :segments="[{ text: exactText, lang: 'json' }]" class="border border-border bg-surface" data-test="exact-value" />
      </template>
      <DataViewer v-else :value="entry.value" null-label="null" />
    </DetailSection>

    <StateEntryEdit v-if="entry.writable" :entry="entry" :addr="addr" @saved="saved" @deleted="deleted" @reload="load()" @gone="lost" />
    <p v-else class="text-xs text-ink-faint">Read-only for you: the space's state is changed by an admin.</p>
  </div>
</template>
