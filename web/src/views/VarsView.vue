<script setup lang="ts">
// Variables (Fáze 12): a scope's secrets, like CI/CD variables. A command or agent names the ones
// its process receives in `vars`. The value is write-only: once saved it is never shown again —
// replace or delete it. The space's are admin's; your personal ones are yours. Not versioned.
// Tags (#53) go by `varTagKey` (`space:NAME` / `personal:NAME`), with the same rights.
import { computed, ref } from "vue";
import { errorMessages, varsApi } from "@/api";
import type { ScopeKind, VarView } from "@/api";
import { useSessionStore } from "@/stores/session";
import ListFilters from "@/components/filters/ListFilters.vue";
import TagEditor from "@/components/tags/TagEditor.vue";
import { useListFilter, useTagFacet } from "@/composables/useListFilter";
import { listFacet } from "@/lib/facets";
import PageHeader from "@/components/PageHeader.vue";
import DetailSection from "@/components/DetailSection.vue";
import EmptyState from "@/components/EmptyState.vue";
import FormField from "@/components/form/FormField.vue";
import ConfirmButton from "@/components/form/ConfirmButton.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import { fieldClass, ghostButtonClass, writeButtonClass } from "@/lib/formStyle";
import { mayWriteVar, updatedByLabel, varTagKey } from "@/lib/vars";
import { invalidateLists } from "@/lib/freshness";

const session = useSessionStore();
const isAdmin = computed(() => session.me?.roles.includes("admin") ?? false);
const errors = ref<string[]>([]);
const showForm = ref(false);
const name = ref("");
const value = ref("");
const scope = ref<ScopeKind>("personal");
const busy = ref<string | null>(null);
/** The last save's warnings (#72): a value too short to be masked, or a number. */
const saved = ref<{ name: string; scope: ScopeKind; warnings: string[] } | null>(null);

const { filter, rows } = useListFilter((p, o) => varsApi.page(p, o), {
  facets: [useTagFacet<VarView>(), listFacet("vars", "scope")],
});

function mayWrite(v: VarView): boolean {
  return mayWriteVar(session.me, v);
}

function openForm(v?: VarView): void {
  saved.value = null;
  name.value = v?.name ?? "";
  scope.value = v?.scope ?? "personal";
  value.value = "";
  showForm.value = true;
}

async function save(): Promise<void> {
  errors.value = [];
  saved.value = null;
  try {
    const v = await varsApi.set(name.value, scope.value, value.value);
    saved.value = v.warnings?.length ? { name: v.name, scope: v.scope, warnings: v.warnings } : null;
    showForm.value = false;
    value.value = "";
    invalidateLists();
  } catch (e) {
    errors.value = errorMessages(e);
  } finally {
    value.value = "";
  }
}

async function remove(v: VarView): Promise<void> {
  busy.value = `${v.scope}/${v.name}`;
  errors.value = [];
  try {
    await varsApi.remove(v.name, v.scope);
    if (saved.value?.name === v.name && saved.value.scope === v.scope) saved.value = null;
    invalidateLists();
  } catch (e) {
    errors.value = errorMessages(e);
  } finally {
    busy.value = null;
  }
}
</script>

<template>
  <PageHeader title="Variables" subtitle="Secrets a command or agent names in vars — write-only, masked in every output (eight bytes or more, not a number).">
    <template #actions>
      <button v-if="!showForm" type="button" :class="writeButtonClass" @click="openForm()">set variable</button>
    </template>
  </PageHeader>

  <ValidationErrors :errors="errors" />
  <div v-if="saved" class="mb-3 border border-partial/40 bg-partial/10 px-3 py-2 text-xs" role="note">
    <p class="mb-1 text-ink-dim">
      <span class="font-mono">{{ saved.name }}</span> is saved, but run output will not mask it: masking finds only values of
      eight bytes or more that are not a number.
    </p>
    <ul class="flex flex-col gap-0.5 text-partial">
      <li v-for="w in saved.warnings" :key="w">{{ w }}</li>
    </ul>
  </div>

  <DetailSection v-if="showForm" title="set a variable">
    <form class="flex flex-col gap-3" autocomplete="off" @submit.prevent="save">
      <FormField label="name" required>
        <input v-model="name" class="max-w-64 font-mono" :class="fieldClass" placeholder="GITHUB_TOKEN" />
      </FormField>
      <FormField label="scope">
        <select v-model="scope" class="max-w-64" :class="fieldClass">
          <option value="personal">personal (your personal commands and agents)</option>
          <option v-if="isAdmin" value="space">space (approved space commands and agents)</option>
        </select>
      </FormField>
      <FormField label="value (never shown again)" required>
        <textarea v-model="value" rows="3" class="max-w-xl font-mono" :class="fieldClass" spellcheck="false" />
      </FormField>
      <div class="flex gap-3">
        <button type="submit" :class="writeButtonClass">save</button>
        <button type="button" :class="ghostButtonClass" @click="showForm = false">cancel</button>
      </div>
    </form>
  </DetailSection>

  <ListFilters :filter="filter" placeholder="filter by name…" label="loading variables">
    <template #empty>
      <EmptyState title="no variables" hint="A definition naming a missing variable is refused before it runs." />
    </template>
  <table class="w-full text-left text-xs">
    <thead class="text-ink-faint">
      <tr>
        <th class="py-1">name</th>
        <th>scope</th>
        <th>value</th>
        <th>updated</th>
        <th>updated by</th>
        <th>tags</th>
        <th />
      </tr>
    </thead>
    <tbody>
      <tr v-for="v in rows" :key="`${v.scope}/${v.name}`" class="border-t border-border">
        <td class="py-1 font-mono">{{ v.name }}</td>
        <td>{{ v.scope }}</td>
        <td class="font-mono text-ink-dim">***</td>
        <td class="text-ink-dim">{{ v.updated_at.slice(0, 16).replace("T", " ") }}</td>
        <td class="font-mono text-ink-dim" :title="v.updated_by">{{ updatedByLabel(session.me, v) }}</td>
        <td><TagEditor kind="var" :object-key="varTagKey(v)" :tags="v.tags" :item="v" /></td>
        <td class="flex gap-2 py-1">
          <template v-if="mayWrite(v)">
            <button type="button" :class="ghostButtonClass" @click="openForm(v)">replace</button>
            <ConfirmButton label="delete" :pending="busy === `${v.scope}/${v.name}`" @confirm="remove(v)" />
          </template>
        </td>
      </tr>
    </tbody>
  </table>
  </ListFilters>
</template>
