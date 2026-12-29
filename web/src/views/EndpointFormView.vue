<script setup lang="ts">
// New/edit form for a `PackEndpoint` — the explicit list of instances (every method a tool),
// scripts and nested endpoints (their tools within the ceiling) an MCP client sees at `/mcp/{slug}`.
import TagsField from "@/components/tags/TagsField.vue";
import { useFormTags } from "@/composables/useFormTags";
import { computed, onMounted, ref, watch } from "vue";
import { useSessionStore } from "@/stores/session";
import { errorMessages, endpointsApi } from "@/api";
import type { PackEndpoint } from "@/api";
import { useEndpointsStore } from "@/stores/endpoints";
import { useApiCallsStore } from "@/stores/apiCalls";
import { useScriptsStore } from "@/stores/scripts";
import { useInstancesStore } from "@/stores/instances";
import { useCommandsStore } from "@/stores/commands";
import PageHeader from "@/components/PageHeader.vue";
import DetailSection from "@/components/DetailSection.vue";
import LoadingState from "@/components/LoadingState.vue";
import ErrorState from "@/components/ErrorState.vue";
import FormField from "@/components/form/FormField.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import BudgetsEditor from "@/components/form/BudgetsEditor.vue";
import AliasEditor from "@/components/form/AliasEditor.vue";
import { checkboxClass, fieldClass, ghostButtonClass, primaryButtonClass, textareaClass } from "@/lib/formStyle";
import { slugError } from "@/lib/slug";
import {
  hasItem as itemListed,
  itemsAboveCeiling,
  reachableEndpoints,
  toggleItem as toggleItemIn,
  type ItemKind,
} from "@/lib/endpointItems";
import ScopeSelect from "@/components/ScopeSelect.vue";
import StatusPill from "@/components/StatusPill.vue";
import { accessTone, declaredAccess } from "@/lib/tone";
import type { ScopeKind } from "@/api";

const props = defineProps<{ mode: "create" | "edit"; slug?: string }>();
const session = useSessionStore();
const { tags: formTags, load: loadTags, finish: finishTags } = useFormTags("endpoint");
const store = useEndpointsStore();
const apiCalls = useApiCallsStore();
const scripts = useScriptsStore();
const instances = useInstancesStore();
const commands = useCommandsStore();

function blank(): PackEndpoint {
  return { items: [], write_ceiling: "read", budgets: {}, instructions: undefined, enabled: true, aliases: {} };
}

const slugInput = ref(props.slug ?? "");
const scope = ref<ScopeKind>("personal");
const form = ref<PackEndpoint>(blank());
const submitting = ref(false);
const errors = ref<string[]>([]);
const loading = ref(props.mode === "edit");

onMounted(async () => {
  await Promise.all([
    apiCalls.fetchList(),
    scripts.fetchList(),
    instances.fetchList(),
    store.fetchList(),
    commands.fetchList(),
  ]);
  if (props.mode === "edit" && props.slug) {
    const existing = await store.fetchOne(props.slug);
    if (existing) {
      errors.value = loadTags(existing);
      form.value = { ...existing };
      scope.value = existing.scope;
    }
    loading.value = false;
  } else {
    form.value = blank();
  }
});

const slugProblem = computed(() => (props.mode === "create" ? slugError(slugInput.value) : null));

// Items stay in the endpoint's own scope; personal -> space goes through nested endpoints (2d).
const scopedInstances = computed(() => instances.items.filter((i) => i.scope === scope.value));
const scopedScripts = computed(() => scripts.items.filter((s) => s.scope === scope.value));
// A personal endpoint may also nest a space one (its tools then exist only while you may call it).
const nestable = computed(() => reachableEndpoints(store.items, scope.value, props.slug));
// Commands are space objects; a read endpoint lists only read ones (#52), like scripts.
const listableCommands = computed(() => (scope.value === "space" ? commands.items : []));

// The nested endpoints' tools, for aliases: read from their plans as they are added. A tool
// declared above this endpoint's ceiling is not a tool here (#52), so it cannot be aliased.
const nestedPlanTools = ref<{ endpoint: string; tool: string; access: string }[]>([]);
const nestedTools = computed(() =>
  nestedPlanTools.value
    .filter((t) => form.value.write_ceiling === "write" || t.access === "read")
    .map(({ endpoint, tool }) => ({ endpoint, tool })),
);
watch(
  () => form.value.items.filter((it): it is { endpoint: string } => "endpoint" in it).map((it) => it.endpoint),
  async (slugs) => {
    const out: { endpoint: string; tool: string; access: string }[] = [];
    for (const slug of slugs) {
      try {
        const plan = await endpointsApi.plan(slug);
        out.push(...plan.tools.map((t) => ({ endpoint: slug, tool: t.name, access: t.access })));
      } catch {
        // An endpoint that does not plan (or is not readable) offers nothing to alias.
      }
    }
    nestedPlanTools.value = out;
  },
  { immediate: true },
);

const aboveCeiling = computed(() =>
  itemsAboveCeiling(form.value.items, form.value.write_ceiling, { scripts: scopedScripts.value, commands: listableCommands.value }),
);

function hasItem(kind: ItemKind, slug: string): boolean {
  return itemListed(form.value.items, kind, slug);
}

function toggleItem(kind: ItemKind, slug: string, on: boolean): void {
  form.value.items = toggleItemIn(form.value.items, kind, slug, on);
}

/** "Save and approve" (Fáze H): an approver while four eyes are off, for a space object. */
const canApply = computed(() => Boolean(session.me?.can_apply) && scope.value === "space");

async function submit(apply = false): Promise<void> {
  if (slugProblem.value) return;
  submitting.value = true;
  errors.value = [];
  try {
    if (props.mode === "create") {
      await store.create(slugInput.value, { ...form.value, scope: scope.value }, { apply });
      await finishTags(slugInput.value, {
        created: true,
        done: `/endpoints/${slugInput.value}`,
        edit: `/endpoints/${slugInput.value}/edit`,
      });
    } else if (props.slug) {
      await store.update(props.slug, form.value, { apply });
      await finishTags(props.slug, {
        created: false,
        done: `/endpoints/${props.slug}`,
        edit: `/endpoints/${props.slug}/edit`,
      });
    }
  } catch (e) {
    errors.value = errorMessages(e);
  } finally {
    submitting.value = false;
  }
}
</script>

<template>
  <LoadingState v-if="loading" label="loading endpoint" />
  <!-- A failed load must never leave a blank form under an existing slug to save over it. -->
  <ErrorState
    v-else-if="props.mode === 'edit' && store.detailError"
    :message="store.detailError"
    @retry="() => $router.go(0)"
  />
  <div v-else>
    <PageHeader
      :title="mode === 'create' ? 'New Endpoint' : `Edit ${props.slug}`"
      subtitle="endpoint"
      :back="{ to: mode === 'create' ? '/endpoints' : `/endpoints/${props.slug}`, label: mode === 'create' ? 'endpoints' : props.slug! }"
    />

    <ValidationErrors :errors="errors" />

    <form class="flex flex-col gap-6" @submit.prevent="submit(false)">
      <DetailSection title="selection">
        <div class="flex flex-col gap-4">
          <FormField v-if="mode === 'create'" label="slug" required :errors="slugProblem ? [slugProblem] : []">
            <input v-model="slugInput" class="max-w-64 font-mono" :class="fieldClass" placeholder="my-endpoint" />
          </FormField>
          <FormField v-if="mode === 'create'" label="scope">
            <ScopeSelect v-model="scope" />
          </FormField>
          <p v-else class="font-mono text-sm text-ink">{{ props.slug }}</p>

          <div class="grid grid-cols-2 gap-4">
            <FormField label="write ceiling" required>
              <select v-model="form.write_ceiling" :class="fieldClass">
                <option value="read">read</option>
                <option value="write">write</option>
              </select>
            </FormField>
            <FormField label="enabled">
              <label class="flex items-center gap-2 text-sm text-ink">
                <input v-model="form.enabled" type="checkbox" :class="checkboxClass" />
                serves /mcp/{{ slugInput || props.slug }}
              </label>
            </FormField>
          </div>

          <FormField label="instructions">
            <textarea v-model="form.instructions" rows="3" :class="textareaClass" />
          </FormField>
          <TagsField v-model="formTags" />
        </div>
      </DetailSection>

      <DetailSection title="items">
        <p class="mb-3 text-xs text-ink-dim">
          An instance exposes every method of its service (those above the write ceiling are filtered out); a script exposes
          itself; a nested endpoint every tool it has at or below this endpoint's ceiling, under its aliases. A script or
          command declared write is refused under a read ceiling.
        </p>
        <p v-if="aboveCeiling.length" class="mb-3 text-xs text-error">
          declared write, above the read ceiling: {{ aboveCeiling.join(", ") }} — set the write ceiling to write or
          remove them
        </p>
        <div class="grid grid-cols-4 gap-4">
          <div class="flex flex-col gap-1.5">
            <p class="text-xs font-medium text-ink">instances</p>
            <label v-for="i in scopedInstances" :key="i.slug" class="flex items-center gap-2 text-sm text-ink-dim">
              <input
                type="checkbox"
                :class="checkboxClass"
                :checked="hasItem('instance', i.slug)"
                @change="toggleItem('instance', i.slug, ($event.target as HTMLInputElement).checked)"
              />
              <span class="font-mono">{{ i.slug }}</span>
              <span class="text-xs text-ink-faint">{{ i.service }} · {{ i.authorization ?? "none" }}</span>
            </label>
            <p v-if="scopedInstances.length === 0" class="text-xs text-ink-faint italic">none in this scope</p>
          </div>
          <div class="flex flex-col gap-1.5">
            <p class="text-xs font-medium text-ink">scripts</p>
            <label v-for="sc in scopedScripts" :key="sc.slug" class="flex items-center gap-2 text-sm text-ink-dim">
              <input
                type="checkbox"
                :class="checkboxClass"
                :checked="hasItem('script', sc.slug)"
                @change="toggleItem('script', sc.slug, ($event.target as HTMLInputElement).checked)"
              />
              <span class="font-mono">{{ sc.slug }}</span>
              <StatusPill :label="declaredAccess(sc)" :tone="accessTone(declaredAccess(sc))" />
            </label>
            <p v-if="scopedScripts.length === 0" class="text-xs text-ink-faint italic">none in this scope</p>
          </div>
          <div class="flex flex-col gap-1.5">
            <p class="text-xs font-medium text-ink">endpoints</p>
            <label v-for="ep in nestable" :key="ep.slug" class="flex items-center gap-2 text-sm text-ink-dim">
              <input
                type="checkbox"
                :class="checkboxClass"
                :checked="hasItem('endpoint', ep.slug)"
                @change="toggleItem('endpoint', ep.slug, ($event.target as HTMLInputElement).checked)"
              />
              <span class="font-mono">{{ ep.slug }}</span>
              <span class="text-xs text-ink-faint">{{ ep.scope }}</span>
            </label>
            <p v-if="nestable.length === 0" class="text-xs text-ink-faint italic">none to nest</p>
          </div>
          <div class="flex flex-col gap-1.5">
            <p class="text-xs font-medium text-ink">commands</p>
            <label v-for="c in listableCommands" :key="c.slug" class="flex items-center gap-2 text-sm text-ink-dim">
              <input
                type="checkbox"
                :class="checkboxClass"
                :checked="hasItem('command', c.slug)"
                @change="toggleItem('command', c.slug, ($event.target as HTMLInputElement).checked)"
              />
              <span class="font-mono">{{ c.slug }}</span>
              <StatusPill :label="declaredAccess(c)" :tone="accessTone(declaredAccess(c))" />
            </label>
            <p v-if="listableCommands.length === 0" class="text-xs text-ink-faint italic">space only</p>
          </div>
        </div>
      </DetailSection>

      <DetailSection title="aliases">
        <p class="mb-3 text-xs text-ink-dim">Renames a tool's exposed name away from its own slug.</p>
        <AliasEditor
          v-model="form.aliases"
          :instances="scopedInstances"
          :api-calls="apiCalls.items"
          :scripts="scopedScripts"
          :nested-tools="nestedTools"
          :commands="form.items.filter((it): it is { command: string } => 'command' in it).map((it) => it.command)"
        />
      </DetailSection>

      <DetailSection title="budgets">
        <BudgetsEditor v-model="form.budgets" />
      </DetailSection>

      <div class="flex items-center gap-3">
        <button type="submit" :disabled="submitting" :class="primaryButtonClass">
          {{ submitting ? "saving…" : "save" }}
        </button>
        <button v-if="canApply" type="button" :disabled="submitting" :class="primaryButtonClass" @click="submit(true)">save and approve</button>
        <RouterLink :to="mode === 'create' ? '/endpoints' : `/endpoints/${props.slug}`" :class="ghostButtonClass">cancel</RouterLink>
      </div>
    </form>
  </div>
</template>
