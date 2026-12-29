<script setup lang="ts">
import TagEditor from "@/components/tags/TagEditor.vue";
import { canWrite } from "@/lib/scope";
import { useSessionStore } from "@/stores/session";
import ScopeBadge from "@/components/ScopeBadge.vue";
import { onMounted, ref } from "vue";
import { useRouter } from "vue-router";
import { useScriptsStore } from "@/stores/scripts";
import { useToolExposure } from "@/composables/useToolExposure";
import PageHeader from "@/components/PageHeader.vue";
import DetailSection from "@/components/DetailSection.vue";
import FieldRow from "@/components/FieldRow.vue";
import ParamTable from "@/components/ParamTable.vue";
import CodeBlock from "@/components/code/CodeBlock.vue";
import DataViewer from "@/components/code/DataViewer.vue";
import BudgetsSummary from "@/components/BudgetsSummary.vue";
import LoadingState from "@/components/LoadingState.vue";
import ErrorState from "@/components/ErrorState.vue";
import ConfirmButton from "@/components/form/ConfirmButton.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import ScriptTestPanel from "@/components/ScriptTestPanel.vue";
import StatusPill from "@/components/StatusPill.vue";
import { accessTone, declaredAccess } from "@/lib/tone";
import { ghostButtonClass, primaryButtonClass } from "@/lib/formStyle";
import { errorMessages } from "@/api";

const session = useSessionStore();

const props = defineProps<{ slug: string }>();
const store = useScriptsStore();
const router = useRouter();
const { load: loadExposure, exposures, loading: exposureLoading } = useToolExposure(
  "script",
  () => props.slug,
);

function load(): void {
  store.fetchOne(props.slug);
  loadExposure();
}
onMounted(load);

const script = store.bySlug(props.slug);

const testing = ref(false);
const deleting = ref(false);
const deleteErrors = ref<string[]>([]);

async function remove(apply = false): Promise<void> {
  deleting.value = true;
  deleteErrors.value = [];
  try {
    await store.remove(props.slug, { apply });
    router.push("/scripts");
  } catch (e) {
    deleteErrors.value = errorMessages(e);
  } finally {
    deleting.value = false;
  }
}
</script>

<template>
  <LoadingState v-if="store.detailLoading && !script" label="loading script" />
  <ErrorState v-else-if="store.detailError" :message="store.detailError" @retry="load" />
  <div v-else-if="script">
    <PageHeader :title="script.slug" subtitle="script" :back="{ to: '/scripts', label: 'scripts' }">
      <template #actions>
        <button type="button" :class="primaryButtonClass" @click="testing = !testing">
          {{ testing ? "hide test" : "test" }}
        </button>
        <template v-if="canWrite(session.me, script)">
          <RouterLink :to="`/scripts/${script.slug}/edit`" :class="ghostButtonClass">edit</RouterLink>
          <ConfirmButton label="delete" :pending="deleting" :alt="session.me?.can_apply && script?.scope === 'space' ? 'delete now' : undefined" @confirm="remove()" @confirm-alt="remove(true)" />
        </template>
        <StatusPill :label="declaredAccess(script)" :tone="accessTone(declaredAccess(script))" />
        <ScopeBadge :item="script" />
      </template>
    </PageHeader>

    <ValidationErrors :errors="deleteErrors" />

    <DetailSection v-if="testing" title="test">
      <ScriptTestPanel
        :script="script"
        :exposures="exposures"
        :edit-to="canWrite(session.me, script) ? `/scripts/${script.slug}/edit` : undefined"
      />
    </DetailSection>

    <DetailSection title="declared">
      <dl>
        <FieldRow label="tags"><TagEditor kind="script" :object-key="script.slug" :tags="script.tags" :item="script" @saved="load" /></FieldRow>
        <FieldRow v-if="script.description" label="description">{{ script.description }}</FieldRow>
        <FieldRow label="own budget"><BudgetsSummary :budgets="script.budgets" /></FieldRow>
        <FieldRow label="instances (I1)">
          <ul class="flex flex-col gap-0.5">
            <li v-for="inst in script.instances" :key="inst" class="font-mono text-xs">
              <RouterLink :to="`/instances/${inst}/edit`" class="text-read hover:underline">{{ inst }}</RouterLink>
            </li>
          </ul>
          <p class="mt-1 text-xs text-ink-faint">
            The only instances this script can ever call — `api("instance", "method", args)` in the
            source below reaches their methods, never an arbitrary URL.
          </p>
        </FieldRow>
      </dl>
    </DetailSection>

    <DetailSection title="parameters">
      <ParamTable :params="script.params" />
    </DetailSection>

    <DetailSection title="source">
      <CodeBlock :code="script.source" />
    </DetailSection>

    <DetailSection title="output schema">
      <DataViewer :value="script.output_schema" />
    </DetailSection>

    <DetailSection title="exposed as a tool on">
      <LoadingState v-if="exposureLoading && exposures.length === 0" label="resolving endpoint plans" />
      <p v-else-if="exposures.length === 0" class="text-xs text-ink-faint italic">
        no enabled endpoint currently selects this script
      </p>
      <div v-else class="flex flex-col gap-4">
        <div v-for="exp in exposures" :key="exp.endpointSlug + exp.tool.name" class="border border-border p-3">
          <div class="mb-2 flex items-center gap-3">
            <RouterLink :to="`/endpoints/${exp.endpointSlug}/plan`" class="text-sm text-read hover:underline">
              {{ exp.endpointSlug }}
            </RouterLink>
            <span class="text-xs text-ink-faint">tool name</span>
            <span class="font-mono text-xs text-ink">{{ exp.tool.name }}</span>
          </div>
          <BudgetsSummary :budgets="exp.tool.budgets" />
          <div class="mt-2">
            <div class="mb-1 text-[10px] tracking-[0.15em] text-ink-faint uppercase">generated input schema</div>
            <DataViewer :value="exp.tool.input_schema" />
          </div>
        </div>
      </div>
    </DetailSection>
  </div>
</template>
