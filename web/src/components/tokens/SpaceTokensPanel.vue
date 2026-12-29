<script setup lang="ts">
// Space system tokens (identity §2, roadmap 2d) — an admin's: no person behind one, an explicit
// list of space endpoints, always an expiry, never the control plane. A CI job or a hook outside
// switchyard calls `/api/v1` or `/mcp/{slug}` with one. Revoking one stops it at once.
import { computed, onMounted, ref } from "vue";
import { errorMessages, tokensApi } from "@/api";
import type { TokenCreateResponse, TokenView } from "@/api";
import { useEndpointsStore } from "@/stores/endpoints";
import StatusPill from "@/components/StatusPill.vue";
import ListFilters from "@/components/filters/ListFilters.vue";
import TagEditor from "@/components/tags/TagEditor.vue";
import { useListFilter, useTagFacet } from "@/composables/useListFilter";
import { tokenFilterOptions } from "@/lib/tokenFilter";
import ConfirmButton from "@/components/form/ConfirmButton.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import { checkboxClass, fieldClass, primaryButtonClass } from "@/lib/formStyle";
import { tokenState, tokenStateTone } from "@/lib/tone";
import { formatDateTime } from "@/lib/format";
import { useLatestLoad } from "@/composables/useLatestLoad";
import { useRefreshOnReturn } from "@/composables/useRefreshOnReturn";

const endpoints = useEndpointsStore();
const tokens = ref<TokenView[]>([]);
const errors = ref<string[]>([]);
const label = ref("");
const days = ref(90);
const chosen = ref<string[]>([]);
const minted = ref<TokenCreateResponse | null>(null);
const busy = ref(false);

const spaceEndpoints = computed(() => endpoints.items.filter((e) => e.scope === "space"));

const { load } = useLatestLoad(() => tokensApi.list("space"), (v) => (tokens.value = v), {
  onError: (e) => (errors.value = errorMessages(e)),
});
useRefreshOnReturn(() => load(true));
onMounted(() => {
  endpoints.fetchList();
  load();
});

// Its own query keys (`space_q`, `space_tag`, …): the page's personal list has the plain ones.
const { filter, rows } = useListFilter(tokens, { ...tokenFilterOptions(useTagFacet<TokenView>()), prefix: "space_" });

function toggle(slug: string, on: boolean): void {
  const rest = chosen.value.filter((s) => s !== slug);
  chosen.value = on ? [...rest, slug].sort() : rest;
}

async function mint(): Promise<void> {
  busy.value = true;
  errors.value = [];
  try {
    minted.value = await tokensApi.create({
      label: label.value,
      scope: "space",
      endpoints: chosen.value,
      expires_in_days: days.value,
      control_plane: false,
    });
    label.value = "";
    chosen.value = [];
    await load();
  } catch (e) {
    errors.value = errorMessages(e);
  } finally {
    busy.value = false;
  }
}

async function revoke(id: string): Promise<void> {
  try {
    await tokensApi.revoke(id);
    await load();
  } catch (e) {
    errors.value = errorMessages(e);
  }
}
</script>

<template>
  <div class="flex flex-col gap-4">
    <ValidationErrors v-if="errors.length > 0" :errors="errors" />
    <div v-if="minted" class="border border-ok/40 bg-ok/10 p-3 text-xs text-ink">
      <p class="mb-1">Shown once — copy it now:</p>
      <code class="font-mono break-all">{{ minted.token }}</code>
      <button type="button" class="ml-3 text-ink-dim underline" @click="minted = null">done</button>
    </div>
    <form class="flex flex-col gap-3" @submit.prevent="mint">
      <div class="flex gap-3">
        <input v-model="label" required placeholder="label (e.g. ci-nightly)" :class="fieldClass + ' max-w-64'" />
        <label class="flex items-center gap-2 text-xs text-ink-dim">
          expires in
          <input v-model.number="days" type="number" min="1" required :class="fieldClass + ' w-20'" />
          days
        </label>
      </div>
      <div class="flex flex-wrap gap-3">
        <label v-for="ep in spaceEndpoints" :key="ep.slug" class="flex items-center gap-2 text-sm text-ink-dim">
          <input
            type="checkbox"
            :class="checkboxClass"
            :checked="chosen.includes(ep.slug)"
            @change="toggle(ep.slug, ($event.target as HTMLInputElement).checked)"
          />
          <span class="font-mono">{{ ep.slug }}</span>
        </label>
      </div>
      <button type="submit" :disabled="busy || chosen.length === 0" :class="primaryButtonClass + ' self-start'">
        {{ busy ? "minting…" : "mint space token" }}
      </button>
    </form>
    <ListFilters v-if="tokens.length > 0" :filter="filter" placeholder="filter space tokens…">
    <table class="w-full text-left text-xs">
      <thead class="text-ink-faint uppercase">
        <tr>
          <th class="py-1">prefix</th>
          <th>label</th>
          <th>endpoints</th>
          <th>expires</th>
          <th>state</th>
          <th>tags</th>
          <th />
        </tr>
      </thead>
      <tbody>
        <tr v-for="t in rows" :key="t.id" class="border-t border-border">
          <td class="py-1.5 font-mono">{{ t.token_prefix }}</td>
          <td>{{ t.label }}</td>
          <td class="font-mono">{{ t.endpoints.join(", ") }}</td>
          <td>{{ t.expires_at ? formatDateTime(t.expires_at) : "—" }}</td>
          <td>
            <StatusPill
              :label="tokenState(t.revoked_at, t.expires_at)"
              :tone="tokenStateTone(tokenState(t.revoked_at, t.expires_at))"
            />
          </td>
          <td><TagEditor kind="token" :object-key="t.id" :tags="t.tags" :item="{ scope: 'space' }" @saved="load()" /></td>
          <td class="text-right">
            <ConfirmButton v-if="!t.revoked_at" label="revoke" @confirm="revoke(t.id)" />
          </td>
        </tr>
      </tbody>
    </table>
    </ListFilters>
  </div>
</template>
