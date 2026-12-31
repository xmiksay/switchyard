<script setup lang="ts">
// An agent's memory changes (#65) under the list contract (#64): search over file and briefs, the
// `kind` and `unread` facets and the server's paging, in the URL under `mem_` (the agent page's
// own query). A row opens its before/after diff below the table. A writer acknowledges what they
// reviewed — the selected rows, or every unread change up to the newest unread one listed
// (`through_id`: the log is newest first, so on the first page that is every unread change as the
// list was read — never one logged after it, which nobody has seen); an acknowledgement is global,
// not per person, and records who and when. "All unread" acknowledges every file and kind, so it is
// offered only while nothing but `unread=true` filters the list — a kind or a search would hide
// unread changes it would acknowledge unseen; selected rows stay available.
import { computed, ref } from "vue";
import { agentMemoryApi, errorMessages } from "@/api";
import type { MemoryChangeView } from "@/api";
import { useSessionStore } from "@/stores/session";
import ListFilters from "@/components/filters/ListFilters.vue";
import DataTable from "@/components/DataTable.vue";
import EmptyState from "@/components/EmptyState.vue";
import StatusPill from "@/components/StatusPill.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import MemoryChangeDiff from "./MemoryChangeDiff.vue";
import { useListFilter } from "@/composables/useListFilter";
import { listFacet } from "@/lib/facets";
import { formatDateTime } from "@/lib/format";
import { CHANGE_KIND_TONES, byLabel, userLabel } from "@/lib/memory";
import { checkboxClass, ghostButtonClass, primaryButtonClass } from "@/lib/formStyle";
import type { Column } from "@/lib/table";

const LIST = "agents/{slug}/memory/changes";
const props = defineProps<{ slug: string; canWrite: boolean }>();
const emit = defineEmits<{ acknowledged: [] }>();
const session = useSessionStore();

const { filter, rows } = useListFilter((p, o) => agentMemoryApi.changes(props.slug, p, o), {
  facets: [listFacet(LIST, "kind"), listFacet(LIST, "unread", "unread")],
  prefix: "mem_",
});

const selected = ref<Set<number>>(new Set());
const opened = ref<number | null>(null);
const errors = ref<string[]>([]);
const busy = ref(false);

const columns: Column[] = [
  ...(props.canWrite ? [{ key: "select", label: "" }] : []),
  { key: "at", label: "at" },
  { key: "file", label: "file" },
  { key: "kind", label: "kind" },
  { key: "brief", label: "brief" },
  { key: "by", label: "by" },
  { key: "acknowledged", label: "acknowledged" },
];

function toggle(id: number): void {
  const next = new Set(selected.value);
  if (!next.delete(id)) next.add(id);
  selected.value = next;
}

async function ack(body: () => Promise<{ ids: number[] } | { through_id: number } | null>): Promise<void> {
  errors.value = [];
  busy.value = true;
  try {
    const which = await body();
    if (which) await agentMemoryApi.ack(props.slug, which);
    selected.value = new Set();
    emit("acknowledged");
  } catch (e) {
    errors.value = errorMessages(e);
  } finally {
    busy.value = false;
  }
}

const ackSelected = () => ack(async () => ({ ids: [...selected.value] }));
// The newest unread change the person has seen: the loaded rows' highest unread id, fixed when the
// list loads — not read again on click, which would take in a change logged since.
const newestSeen = computed(() =>
  rows.value.reduce<number | null>((max, r) => (r.acknowledged || (max !== null && max >= r.id) ? max : r.id), null),
);
// Any filter but `unread=true` (a search, a kind) hides changes `through_id` would acknowledge.
const narrowed = computed(
  () => filter.value.q !== "" || filter.value.tokens.some((t) => !(t.key === "unread" && t.value === "true")),
);
const ackAllTitle = computed(() =>
  narrowed.value
    ? "clear filters to acknowledge all: a search or a kind would hide unread changes this acknowledges"
    : "every unread change up to the newest one listed, older pages included",
);
const ackAll = () => ack(async () => (newestSeen.value === null ? null : { through_id: newestSeen.value }));
</script>

<template>
  <div class="flex flex-col gap-3">
    <ValidationErrors :errors="errors" />
    <ListFilters :filter="filter" placeholder="filter by file or brief…" label="loading changes">
      <template #empty>
        <EmptyState title="no changes" hint="Nothing matches: a run's or a person's write of a memory file is logged here." />
      </template>
      <div v-if="canWrite" class="mb-2 flex gap-2">
        <button type="button" :class="primaryButtonClass" :disabled="busy || selected.size === 0" @click="ackSelected">
          acknowledge selected ({{ selected.size }})
        </button>
        <button
          type="button"
          :class="ghostButtonClass"
          :disabled="busy || narrowed || filter.loading || newestSeen === null"
          :title="ackAllTitle"
          @click="ackAll"
        >acknowledge all unread</button>
      </div>
      <DataTable :columns="columns" :rows="rows" :row-key="(r) => String(r.id)" :row-class="(r) => (r.id === opened ? 'bg-surface-raised' : '')">
        <template #cell-select="{ row }">
          <input
            v-if="!row.acknowledged"
            type="checkbox"
            :class="checkboxClass"
            :checked="selected.has(row.id)"
            :aria-label="`select change ${row.id}`"
            @change="toggle(row.id)"
          />
        </template>
        <template #cell-at="{ row }">
          <button type="button" class="text-xs text-read hover:underline" :aria-expanded="row.id === opened" @click="opened = row.id === opened ? null : row.id">
            {{ formatDateTime(row.at) }}
          </button>
        </template>
        <template #cell-file="{ row }">
          <span class="font-mono text-xs text-ink">{{ row.file }}.md</span>
        </template>
        <template #cell-kind="{ row }">
          <StatusPill :label="row.kind" :tone="CHANGE_KIND_TONES[row.kind as MemoryChangeView['kind']]" />
        </template>
        <template #cell-brief="{ row }">
          <span class="text-xs text-ink-dim">
            <template v-if="row.h1_before && row.h1_after && row.h1_before !== row.h1_after">{{ row.h1_before }} → </template>{{ row.h1_after ?? row.h1_before ?? "—" }}
          </span>
        </template>
        <template #cell-by="{ row }">
          <RouterLink v-if="row.by.kind === 'run'" :to="`/runs/${row.by.run_id}`" class="font-mono text-xs text-read hover:underline">{{ byLabel(row.by, session.me?.id) }}</RouterLink>
          <span v-else class="font-mono text-xs text-ink-dim">{{ byLabel(row.by, session.me?.id) }}</span>
        </template>
        <template #cell-acknowledged="{ row }">
          <span v-if="row.acknowledged" class="text-xs text-ink-faint">{{ userLabel(row.acknowledged.by, session.me?.id) }} · {{ formatDateTime(row.acknowledged.at) }}</span>
          <StatusPill v-else label="unread" tone="read" />
        </template>
      </DataTable>
      <div v-if="opened !== null" class="mt-3 border border-border p-3">
        <MemoryChangeDiff :key="opened" :slug="slug" :id="opened" />
      </div>
    </ListFilters>
  </div>
</template>
