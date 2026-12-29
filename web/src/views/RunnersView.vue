<script setup lang="ts">
// Runners (Fáze 6): the space's (every member reads them, admin registers and revokes) and your
// own personal ones. Registering shows the token exactly once, with the command that starts the
// daemon; revoking or deleting a runner ends its connection and interrupts what it runs. The k8s
// pool (Fáze 9) is listed too: the environment configures it; revoking it stops it until deleted.
import { computed, onMounted, ref } from "vue";
import { errorMessages, runnersApi } from "@/api";
import type { RunnerRegistered, RunnerView, ScopeKind } from "@/api";
import { useSessionStore } from "@/stores/session";
import ListFilters from "@/components/filters/ListFilters.vue";
import TagEditor from "@/components/tags/TagEditor.vue";
import { useListFilter, useTagFacet } from "@/composables/useListFilter";
import { fieldFacet, scopeFacet } from "@/lib/facets";
import PageHeader from "@/components/PageHeader.vue";
import DetailSection from "@/components/DetailSection.vue";
import LoadingState from "@/components/LoadingState.vue";
import EmptyState from "@/components/EmptyState.vue";
import StatusPill from "@/components/StatusPill.vue";
import FormField from "@/components/form/FormField.vue";
import ConfirmButton from "@/components/form/ConfirmButton.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import { fieldClass, ghostButtonClass, writeButtonClass } from "@/lib/formStyle";
import { useLatestLoad } from "@/composables/useLatestLoad";
import { useRefreshOnReturn } from "@/composables/useRefreshOnReturn";

const session = useSessionStore();
const isAdmin = computed(() => session.me?.roles.includes("admin") ?? false);
const runners = ref<RunnerView[]>([]);
const errors = ref<string[]>([]);
const showForm = ref(false);
const name = ref("");
const scope = ref<ScopeKind>("personal");
const labels = ref("");
const registered = ref<RunnerRegistered | null>(null);
const busy = ref<string | null>(null);

const { loading, load } = useLatestLoad(() => runnersApi.list(), (v) => (runners.value = v), {
  loading: true,
  onError: (e) => (errors.value = errorMessages(e)),
});
onMounted(() => load());
useRefreshOnReturn(() => load(true));

function runnerState(r: RunnerView): string {
  return r.revoked ? "revoked" : r.online ? "online" : "offline";
}

const { filter, rows } = useListFilter(computed(() => runners.value), {
  text: (r: RunnerView) => [r.name, r.hostname ?? "", ...r.labels],
  facets: [
    useTagFacet<RunnerView>(),
    scopeFacet<RunnerView>(),
    fieldFacet<RunnerView>("kind", "kind", (r) => r.kind),
    fieldFacet<RunnerView>("state", "state", runnerState),
  ],
});

function mayManage(r: RunnerView): boolean {
  return r.scope === "space" ? isAdmin.value : r.owner_id === session.me?.id;
}

async function register(): Promise<void> {
  errors.value = [];
  try {
    const parsed = labels.value
      .split(",")
      .map((l) => l.trim())
      .filter(Boolean);
    registered.value = await runnersApi.create({ name: name.value, scope: scope.value, labels: parsed });
    showForm.value = false;
    name.value = "";
    labels.value = "";
    await load();
  } catch (e) {
    errors.value = errorMessages(e);
  }
}

async function act(r: RunnerView, what: "revoke" | "remove"): Promise<void> {
  busy.value = r.id;
  errors.value = [];
  try {
    await (what === "revoke" ? runnersApi.revoke(r.id) : runnersApi.remove(r.id));
    await load();
  } catch (e) {
    errors.value = errorMessages(e);
  } finally {
    busy.value = null;
  }
}
</script>

<template>
  <PageHeader title="Runners" subtitle="Daemons that run commands — the server itself runs no process.">
    <template #actions>
      <button v-if="!showForm" type="button" :class="writeButtonClass" @click="showForm = true">register runner</button>
    </template>
  </PageHeader>

  <ValidationErrors :errors="errors" />

  <DetailSection v-if="registered" title="runner token — shown once">
    <p class="mb-2 text-xs text-ink-dim">
      Store it in a file only the daemon's user can read (mode 600), then start the daemon. It is never shown again.
    </p>
    <pre class="overflow-x-auto bg-surface-raised p-2 font-mono text-xs">{{ registered.token }}</pre>
    <pre class="mt-2 overflow-x-auto bg-surface-raised p-2 font-mono text-xs whitespace-pre-wrap">{{ registered.command }}</pre>
    <button type="button" class="mt-2" :class="ghostButtonClass" @click="registered = null">I stored it</button>
  </DetailSection>

  <DetailSection v-if="showForm" title="register a runner">
    <form class="flex flex-col gap-3" @submit.prevent="register">
      <FormField label="name" required>
        <input v-model="name" class="max-w-64 font-mono" :class="fieldClass" placeholder="build-1" />
      </FormField>
      <FormField label="scope">
        <select v-model="scope" class="max-w-64" :class="fieldClass">
          <option value="personal">personal (runs only your personal commands)</option>
          <option v-if="isAdmin" value="space">space (runs approved space commands)</option>
        </select>
      </FormField>
      <FormField label="labels (comma-separated)">
        <input v-model="labels" class="max-w-96 font-mono" :class="fieldClass" placeholder="linux, dig" />
      </FormField>
      <div class="flex gap-3">
        <button type="submit" :class="writeButtonClass">register</button>
        <button type="button" :class="ghostButtonClass" @click="showForm = false">cancel</button>
      </div>
    </form>
  </DetailSection>

  <LoadingState v-if="loading" label="loading runners" />
  <EmptyState v-else-if="!runners.length" title="no runners" hint="Commands wait for a runner until their queue ttl." />
  <ListFilters v-else :filter="filter" placeholder="filter by name, label or host…">
  <table class="w-full text-left text-xs">
    <thead class="text-ink-faint">
      <tr>
        <th class="py-1">name</th>
        <th>scope</th>
        <th>labels</th>
        <th>state</th>
        <th>leases</th>
        <th>version · host</th>
        <th>token</th>
        <th>tags</th>
        <th />
      </tr>
    </thead>
    <tbody>
      <tr v-for="r in rows" :key="r.id" class="border-t border-border">
        <td class="py-1 font-mono">{{ r.name }}<span v-if="r.kind === 'k8s'" class="text-ink-dim"> (k8s pool)</span></td>
        <td>{{ r.scope }}</td>
        <td class="font-mono">{{ r.labels.join(", ") || "—" }}</td>
        <td>
          <StatusPill
            :label="runnerState(r)"
            :tone="r.revoked ? 'error' : r.online ? 'ok' : 'neutral'"
          />
        </td>
        <td>{{ r.active_leases }}</td>
        <td v-if="r.kind === 'k8s'" class="text-ink-dim">one Job per run (image from the definition)</td>
        <td v-else class="text-ink-dim">{{ r.runner_version ?? "—" }} · {{ r.hostname ?? "—" }}</td>
        <td class="font-mono text-ink-dim">
          {{ r.token_prefix ? `${r.token_prefix}…` : "" }}
          <span v-if="r.token_expires_at"> until {{ r.token_expires_at.slice(0, 10) }}</span>
        </td>
        <td><TagEditor kind="runner" :object-key="r.id" :tags="r.tags" :item="r" @saved="load(true)" /></td>
        <td class="flex gap-2 py-1">
          <template v-if="mayManage(r)">
            <ConfirmButton v-if="!r.revoked" label="revoke" :pending="busy === r.id" @confirm="act(r, 'revoke')" />
            <ConfirmButton label="delete" :pending="busy === r.id" @confirm="act(r, 'remove')" />
          </template>
        </td>
      </tr>
    </tbody>
  </table>
  </ListFilters>
</template>
