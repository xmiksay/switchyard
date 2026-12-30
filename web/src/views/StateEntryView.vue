<script setup lang="ts">
// One state entry (#81), named by `?partition=&namespace=&key=`: its metadata, its value (a
// `value` entry only — a `hash` entry never shows one) and, where the partition is writable, its
// edits (`StateEntryEdit`).
import { computed, ref, watch } from "vue";
import { useRoute, useRouter } from "vue-router";
import { stateApi } from "@/api";
import type { StateAddr, StateEntry, StatePartitionView } from "@/api";
import { useSessionStore } from "@/stores/session";
import PageHeader from "@/components/PageHeader.vue";
import DetailSection from "@/components/DetailSection.vue";
import FieldRow from "@/components/FieldRow.vue";
import LoadingState from "@/components/LoadingState.vue";
import ErrorState from "@/components/ErrorState.vue";
import StatusPill from "@/components/StatusPill.vue";
import DataViewer from "@/components/code/DataViewer.vue";
import StateEntryEdit from "@/components/state/StateEntryEdit.vue";
import { useViewLoad } from "@/composables/useViewLoad";
import { formatDateTime } from "@/lib/format";
import { relativeExpiry } from "@/lib/expiring";
import { invalidateLists } from "@/lib/freshness";
import { partitionLabel, queryString } from "@/lib/state";

const route = useRoute();
const router = useRouter();
const session = useSessionStore();
const addr = computed<StateAddr>(() => ({
  partition: queryString(route.query.partition) || "space",
  namespace: queryString(route.query.namespace),
  key: queryString(route.query.key),
}));
const entry = ref<StateEntry | null>(null);
const part = ref<StatePartitionView | null>(null);

const { error, load } = useViewLoad(
  (o) => Promise.all([stateApi.get(addr.value, o), stateApi.partitions(o)]),
  ([e, ps]) => {
    entry.value = e;
    part.value = ps.partitions.find((p) => p.partition === addr.value.partition) ?? null;
  },
);

// The view stays mounted across a query change of its path (another entry, back/forward).
watch(
  () => JSON.stringify(addr.value),
  () => {
    entry.value = null;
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
  <ErrorState v-if="error && !entry" :message="error" @retry="load()" />
  <LoadingState v-else-if="!entry" label="loading entry" />
  <div v-else class="flex flex-col gap-6">
    <DetailSection title="entry">
      <dl>
        <FieldRow label="partition">{{ part ? partitionLabel(part, session.me) : entry.partition }}</FieldRow>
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
      <DataViewer v-else :value="entry.value" null-label="null" />
    </DetailSection>

    <StateEntryEdit v-if="part?.writable" :entry="entry" :addr="addr" @saved="saved" @deleted="deleted" @reload="load()" />
    <p v-else class="text-xs text-ink-faint">Read-only for you: this partition is changed by {{ part?.kind === "space" ? "an admin" : "its draft's author or an admin" }}.</p>
  </div>
</template>
