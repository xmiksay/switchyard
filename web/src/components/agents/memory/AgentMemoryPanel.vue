<script setup lang="ts">
// An agent's memory (#65), the agent page's `#memory` section: usage against the limits, the
// files (brief, version, who changed it last, a conflict flag), one file opened below the table,
// the index a run starting now gets, and the change log. Edit, delete, create and acknowledge are
// offered as `can_write` says (presentation only: the server decides). A caller who may not read
// the memory gets a `404` and sees why it is not shown. Every write refreshes the cached lists
// (`invalidateLists`: the nav's unread badge, the Errors counts, the change log) and this view.
import { computed, ref } from "vue";
import { useRoute, useRouter } from "vue-router";
import { agentMemoryApi, ApiError } from "@/api";
import type { MemoryFileView, MemoryOverview } from "@/api";
import { useSessionStore } from "@/stores/session";
import { useViewLoad } from "@/composables/useViewLoad";
import DataTable from "@/components/DataTable.vue";
import LoadingState from "@/components/LoadingState.vue";
import ErrorState from "@/components/ErrorState.vue";
import StatusPill from "@/components/StatusPill.vue";
import CodeBlock from "@/components/code/CodeBlock.vue";
import AgentMemoryFile from "./AgentMemoryFile.vue";
import AgentMemoryChanges from "./AgentMemoryChanges.vue";
import { byLabel } from "@/lib/memory";
import { formatBytes, formatDateTime } from "@/lib/format";
import { invalidateLists } from "@/lib/freshness";
import { writeButtonClass } from "@/lib/formStyle";
import type { Column } from "@/lib/table";

const props = defineProps<{ slug: string }>();
const session = useSessionStore();
const route = useRoute();
const router = useRouter();

const overview = ref<MemoryOverview | null>(null);
/** The caller may not read this memory (`404`). */
const hidden = ref(false);
/** The opened file's name, or `""` for a new one. */
const opened = ref<string | null>(null);
const changesReady = ref(false);

const { loading, error, load, reload } = useViewLoad(
  (o) => agentMemoryApi.overview(props.slug, o),
  (o) => {
    overview.value = o;
    hidden.value = false;
    void prepareChanges(o);
  },
  { loading: true, onError: (e) => (hidden.value = e instanceof ApiError && e.status === 404) },
);

/** A writer with unread changes sees those first, unless the URL already filters the log. */
async function prepareChanges(o: MemoryOverview): Promise<void> {
  if (changesReady.value) return;
  const filtered = Object.keys(route.query).some((k) => k.startsWith("mem_"));
  if (o.can_write && o.unread > 0 && !filtered) {
    await router.replace({ query: { ...route.query, mem_unread: "true" }, hash: route.hash });
  }
  changesReady.value = true;
}

const enabled = computed(() => (overview.value?.limits.max_files ?? 0) > 0);
const openedFile = computed<MemoryFileView | null>(() => overview.value?.files.find((f) => f.file === opened.value) ?? null);

const columns: Column[] = [
  { key: "file", label: "file" },
  { key: "h1", label: "brief" },
  { key: "version", label: "version", class: "text-right" },
  { key: "bytes", label: "size", class: "text-right" },
  { key: "updated_at", label: "changed" },
];

function afterWrite(): void {
  invalidateLists();
  reload();
}

function saved(f: MemoryFileView): void {
  opened.value = f.file;
  afterWrite();
}

function deleted(): void {
  opened.value = null;
  afterWrite();
}
</script>

<template>
  <LoadingState v-if="loading && !overview" label="loading memory" />
  <p v-else-if="hidden" class="text-xs text-ink-dim">
    Not shown: a space agent's memory is read with <code>agent.{{ slug }}.read</code>, <code>agent.{{ slug }}.write</code> or
    <code>admin</code>; a personal agent's by its owner only.
  </p>
  <ErrorState v-else-if="error && !overview" :message="error" @retry="load()" />
  <div v-else-if="overview" class="flex flex-col gap-4">
    <p v-if="!enabled" class="text-xs text-ink-dim">
      Memory is off for this agent (<code>memory.max_files: 0</code>): its runs get no memory and their writes are refused.
    </p>
    <div class="flex flex-wrap items-center gap-4 text-xs text-ink-dim" data-test="usage">
      <span>{{ overview.usage.files }} of {{ overview.limits.max_files }} files</span>
      <span>{{ formatBytes(overview.usage.bytes) }} of {{ formatBytes(overview.limits.max_bytes) }}</span>
      <span v-if="overview.unread > 0">{{ overview.unread }} unread changes</span>
      <button
        v-if="overview.can_write && enabled && opened !== ''"
        type="button"
        class="ml-auto"
        :class="writeButtonClass"
        @click="opened = ''"
      >new memory</button>
    </div>

    <DataTable v-if="overview.files.length" :columns="columns" :rows="overview.files" :row-key="(f) => f.file" :row-class="(f) => (f.file === opened ? 'bg-surface-raised' : '')">
      <template #cell-file="{ row }">
        <button type="button" class="font-mono text-xs text-read hover:underline" @click="opened = row.file">{{ row.file }}.md</button>
        <StatusPill v-if="row.conflict" class="ml-2" label="conflict" tone="error" />
      </template>
      <template #cell-h1="{ row }">
        <span class="text-xs text-ink">{{ row.h1 ?? "—" }}</span>
      </template>
      <template #cell-bytes="{ row }">
        <span class="text-xs text-ink-dim">{{ formatBytes(row.bytes) }}</span>
      </template>
      <template #cell-updated_at="{ row }">
        <span class="text-xs text-ink-dim">{{ formatDateTime(row.updated_at) }} · </span>
        <RouterLink v-if="row.updated_by.kind === 'run'" :to="`/runs/${row.updated_by.run_id}`" class="font-mono text-xs text-read hover:underline">{{ byLabel(row.updated_by, session.me?.id) }}</RouterLink>
        <span v-else class="font-mono text-xs text-ink-dim">{{ byLabel(row.updated_by, session.me?.id) }}</span>
      </template>
    </DataTable>
    <p v-else-if="enabled" class="border border-dashed border-border px-3 py-6 text-center text-sm text-ink-dim">
      no memory yet — a run writes <code>.claude/memory/&lt;name&gt;.md</code><template v-if="overview.can_write">, or add one</template>
    </p>

    <AgentMemoryFile
      v-if="opened !== null && (opened === '' || openedFile)"
      :key="opened || '+new'"
      :slug="slug"
      :file="opened === '' ? null : openedFile"
      :can-write="overview.can_write"
      @saved="saved"
      @deleted="deleted"
      @close="opened = null"
    />

    <details v-if="enabled">
      <summary class="cursor-pointer text-xs text-ink-dim">the index a run starting now gets (MEMORY.md)</summary>
      <CodeBlock class="mt-2" :code="overview.index" lang="markdown" label="MEMORY.md" />
    </details>

    <div>
      <h3 class="mb-2 text-[11px] tracking-[0.15em] text-ink-faint uppercase">changes</h3>
      <AgentMemoryChanges v-if="changesReady" :slug="slug" :can-write="overview.can_write" @acknowledged="afterWrite" />
    </div>
  </div>
</template>
