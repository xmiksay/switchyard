<script setup lang="ts">
// Script state (#81): pick a partition — the space, your personal one, a draft layer of yours (an
// admin: every one) — then browse its keys and open one. Values are read one entry at a time; a `hash` entry
// never shows. Editing is offered where the partition is `writable` (the server decides anyway).
import { computed, ref } from "vue";
import { useRoute, useRouter } from "vue-router";
import { stateApi } from "@/api";
import type { StateAddr, StatePartitions } from "@/api";
import { useSessionStore } from "@/stores/session";
import PageHeader from "@/components/PageHeader.vue";
import LoadingState from "@/components/LoadingState.vue";
import ErrorState from "@/components/ErrorState.vue";
import StateKeyList from "@/components/state/StateKeyList.vue";
import StateNewKeyForm from "@/components/state/StateNewKeyForm.vue";
import { useViewLoad } from "@/composables/useViewLoad";
import { fieldClass, writeButtonClass } from "@/lib/formStyle";
import { entryRoute, partitionLabel, queryString } from "@/lib/state";
import { invalidateLists } from "@/lib/freshness";

const route = useRoute();
const router = useRouter();
const session = useSessionStore();
const data = ref<StatePartitions | null>(null);
const showForm = ref(false);

const { error, load } = useViewLoad(
  (o) => stateApi.partitions(o),
  (v) => (data.value = v),
);

const partition = computed(() => queryString(route.query.partition) || "space");
const current = computed(() => data.value?.partitions.find((p) => p.partition === partition.value) ?? null);

/** Another partition: its own filter and paging start afresh (its namespaces differ). */
function pick(next: string): void {
  showForm.value = false;
  void router.push({ query: next === "space" ? {} : { partition: next } });
}

function created(a: StateAddr): void {
  showForm.value = false;
  invalidateLists();
  void router.push(entryRoute(a));
}
</script>

<template>
  <PageHeader title="State" subtitle="What scripts stored with state_set — per partition, namespace and key.">
    <template #actions>
      <button v-if="current?.writable && !showForm" type="button" :class="writeButtonClass" @click="showForm = true">add key</button>
    </template>
  </PageHeader>

  <ErrorState v-if="error && !data" :message="error" @retry="load()" />
  <LoadingState v-else-if="!data" label="loading partitions" />
  <template v-else>
    <div class="mb-4 flex flex-wrap items-center gap-3 text-sm">
      <label for="state-partition" class="text-[11px] tracking-[0.1em] text-ink-faint uppercase">partition</label>
      <select
        id="state-partition"
        :value="partition"
        class="max-w-md"
        :class="fieldClass"
        @change="pick(($event.target as HTMLSelectElement).value)"
      >
        <option v-for="p in data.partitions" :key="p.partition" :value="p.partition">
          {{ partitionLabel(p, session.me) }} ({{ p.keys }})
        </option>
        <option v-if="!current" :value="partition">{{ partition }} (not available)</option>
      </select>
      <span v-if="current" class="text-xs text-ink-dim">
        {{ current.keys }} of {{ data.max_keys }} keys ·
        <span :class="current.writable ? 'text-write' : 'text-ink-faint'">{{ current.writable ? "you may change it" : "read-only for you" }}</span>
      </span>
    </div>
    <p v-if="current?.kind === 'draft'" class="mb-4 text-xs text-ink-faint">
      A draft layer holds what draft runs wrote; keys marked inherited are the space's, read through — changing one copies it into
      the layer, the space's own entry stays.
    </p>

    <StateNewKeyForm v-if="showForm && current" :partition="partition" @created="created" @cancel="showForm = false" />

    <p v-if="!current" class="border border-border px-3 py-6 text-center text-sm text-ink-dim">
      Partition <span class="font-mono">{{ partition }}</span> is not available to you (or its draft was decided).
    </p>
    <StateKeyList v-else :key="partition" :partition="partition" :draft="current.kind === 'draft'" />
  </template>
</template>
