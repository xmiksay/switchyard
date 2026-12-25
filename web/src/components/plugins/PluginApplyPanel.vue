<script setup lang="ts">
// Install / update / configure a plugin (admin): the parameters, the token (write-only — a blank
// field keeps the stored value, which this screen never had), a preview (dry run) listing every
// change or collision, and only then the apply of exactly that input.
import { computed, ref, watch } from "vue";
import { ApiError, pluginsApi, type PluginApplyReport, type PluginConflict, type PluginDetail } from "@/api";
import DetailSection from "@/components/DetailSection.vue";
import FormField from "@/components/form/FormField.vue";
import StatusPill from "@/components/StatusPill.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import { fieldClass, ghostButtonClass, primaryButtonClass } from "@/lib/formStyle";
import { applyBody, canConfirm, conflictsOf, emptyForm, previewKey, sortedChanges } from "@/lib/plugins";

const props = defineProps<{ plugin: PluginDetail }>();
const emit = defineEmits<{ applied: [report: PluginApplyReport] }>();

const form = ref(emptyForm(props.plugin.config));
watch(
  () => props.plugin,
  (p) => (form.value = emptyForm(p.config)),
);
const preview = ref<{ key: string; report: PluginApplyReport | null; conflicts: PluginConflict[] } | null>(null);
const errors = ref<string[]>([]);
const busy = ref(false);

const key = computed(() => previewKey(props.plugin.slug, applyBody(form.value)));
const installed = computed(() => !!props.plugin.installed);
const verb = computed(() => (installed.value ? "update" : "install"));

async function run(dryRun: boolean): Promise<void> {
  busy.value = true;
  errors.value = [];
  const body = applyBody(form.value);
  const at = key.value;
  try {
    const report = await pluginsApi.apply(props.plugin.slug, body, dryRun);
    if (dryRun) {
      preview.value = { key: at, report, conflicts: [] };
    } else {
      preview.value = null;
      for (const s of Object.values(form.value.secrets)) s.value = "";
      emit("applied", report);
    }
  } catch (e) {
    const conflicts = conflictsOf(e);
    if (dryRun) preview.value = { key: at, report: null, conflicts };
    errors.value = conflicts.length > 0 ? [] : e instanceof ApiError ? e.messages : ["request failed"];
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <DetailSection :title="`${verb} · configuration`">
    <form class="flex flex-col gap-4" @submit.prevent="run(true)">
      <template v-for="c in plugin.config" :key="c.key">
        <FormField v-if="c.kind === 'base_url'" :label="c.key" :help="`${c.description ?? ''} (default ${c.default})`">
          <input v-model="form.params[c.key]" :class="fieldClass + ' max-w-96 font-mono'" :placeholder="c.default" />
        </FormField>
        <div v-else class="flex flex-wrap items-end gap-4">
          <FormField
            :label="c.key"
            :help="c.has_value ? `${c.description ?? ''} — a value is stored; blank keeps it, it is never shown.` : `${c.description ?? ''} — not set.`"
          >
            <input
              v-model="form.secrets[c.key].value"
              type="password"
              autocomplete="new-password"
              :class="fieldClass + ' max-w-96 font-mono'"
              :placeholder="c.has_value ? 'unchanged' : ''"
            />
          </FormField>
          <FormField label="expires at" help="ISO 8601, optional">
            <input v-model="form.secrets[c.key].expires_at" :class="fieldClass + ' max-w-56 font-mono'" placeholder="2027-01-01T00:00:00Z" />
          </FormField>
          <StatusPill :label="c.has_value ? 'set' : 'missing'" :tone="c.has_value ? 'ok' : 'partial'" />
        </div>
      </template>
      <ValidationErrors :errors="errors" />
      <div class="flex gap-3">
        <button type="submit" :class="ghostButtonClass" :disabled="busy">preview</button>
        <button type="button" :class="primaryButtonClass" :disabled="busy || !canConfirm(preview, key)" @click="run(false)">
          {{ verb }}
        </button>
      </div>
    </form>
    <div v-if="preview && preview.key === key" class="mt-4">
      <div v-if="preview.conflicts.length > 0">
        <p class="text-sm text-error">The plugin collides with existing objects; nothing would be written:</p>
        <ul class="mt-2 font-mono text-xs">
          <li v-for="c in preview.conflicts" :key="`${c.kind}/${c.slug}`">{{ c.kind }} {{ c.slug }} — {{ c.owner }}</li>
        </ul>
      </div>
      <table v-else-if="preview.report" class="w-full text-sm">
        <tbody>
          <tr v-for="o in sortedChanges(preview.report)" :key="`${o.kind}/${o.slug}`" class="border-b border-border">
            <td class="w-24 py-1 text-xs text-ink-faint uppercase">{{ o.change }}</td>
            <td class="w-32 text-xs text-ink-faint">{{ o.kind }}</td>
            <td class="font-mono text-xs text-ink">{{ o.slug }}</td>
          </tr>
        </tbody>
      </table>
      <p v-if="preview.report && preview.report.missing.length > 0" class="mt-2 text-xs text-partial">
        still missing: {{ preview.report.missing.join(", ") }}
      </p>
    </div>
  </DetailSection>
</template>
