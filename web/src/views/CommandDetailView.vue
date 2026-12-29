<script setup lang="ts">
import TagEditor from "@/components/tags/TagEditor.vue";
import { onMounted, ref } from "vue";
import { useRouter } from "vue-router";
import { errorMessages } from "@/api";
import { canWrite } from "@/lib/scope";
import { useSessionStore } from "@/stores/session";
import { useCommandsStore } from "@/stores/commands";
import { asPackParams } from "@/lib/commandScript";
import PageHeader from "@/components/PageHeader.vue";
import DetailSection from "@/components/DetailSection.vue";
import FieldRow from "@/components/FieldRow.vue";
import ParamTable from "@/components/ParamTable.vue";
import ScopeBadge from "@/components/ScopeBadge.vue";
import LoadingState from "@/components/LoadingState.vue";
import ErrorState from "@/components/ErrorState.vue";
import ConfirmButton from "@/components/form/ConfirmButton.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import CommandTestPanel from "@/components/CommandTestPanel.vue";
import CodeBlock from "@/components/code/CodeBlock.vue";
import DataViewer from "@/components/code/DataViewer.vue";
import StatusPill from "@/components/StatusPill.vue";
import { accessTone, declaredAccess } from "@/lib/tone";
import { ghostButtonClass, primaryButtonClass } from "@/lib/formStyle";

const props = defineProps<{ slug: string }>();
const session = useSessionStore();
const store = useCommandsStore();
const router = useRouter();
const command = store.bySlug(props.slug);
const testing = ref(false);
const deleting = ref(false);
const deleteErrors = ref<string[]>([]);

function load(): void {
  store.fetchOne(props.slug);
}
onMounted(load);

async function remove(apply = false): Promise<void> {
  deleting.value = true;
  deleteErrors.value = [];
  try {
    await store.remove(props.slug, { apply });
    router.push("/commands");
  } catch (e) {
    deleteErrors.value = errorMessages(e);
  } finally {
    deleting.value = false;
  }
}
</script>

<template>
  <LoadingState v-if="store.detailLoading && !command" label="loading command" />
  <ErrorState v-else-if="store.detailError" :message="store.detailError" @retry="load" />
  <div v-else-if="command">
    <PageHeader :title="command.slug" subtitle="command — a shell script run on a runner" :back="{ to: '/commands', label: 'commands' }">
      <template #actions>
        <button type="button" :class="primaryButtonClass" @click="testing = !testing">
          {{ testing ? "hide test" : "preview / test" }}
        </button>
        <template v-if="canWrite(session.me, command)">
          <RouterLink :to="`/commands/${command.slug}/edit`" :class="ghostButtonClass">edit</RouterLink>
          <ConfirmButton label="delete" :pending="deleting" :alt="session.me?.can_apply && command?.scope === 'space' ? 'delete now' : undefined" @confirm="remove()" @confirm-alt="remove(true)" />
        </template>
        <StatusPill :label="declaredAccess(command)" :tone="accessTone(declaredAccess(command))" />
        <ScopeBadge :item="command" />
      </template>
    </PageHeader>

    <ValidationErrors :errors="deleteErrors" />

    <DetailSection v-if="testing" title="preview and test run">
      <CommandTestPanel :command="command" />
    </DetailSection>

    <DetailSection title="declared">
      <dl>
        <FieldRow label="tags"><TagEditor kind="command" :object-key="command.slug" :tags="command.tags" :item="command" @saved="load" /></FieldRow>
        <FieldRow v-if="command.description" label="description">{{ command.description }}</FieldRow>
        <FieldRow label="script">
          <CodeBlock :code="command.script.join('\n')" lang="shell" />
        </FieldRow>
        <FieldRow label="runner">
          <span class="font-mono text-xs">{{ command.runner.labels.length ? command.runner.labels.join(", ") : "any runner of its scope" }}</span>
        </FieldRow>
        <FieldRow label="env">
          <DataViewer v-if="Object.keys(command.env ?? {}).length" :value="command.env" />
          <span v-else class="font-mono text-xs">—</span>
        </FieldRow>
        <FieldRow label="vars">
          <span class="font-mono text-xs">{{ (command.vars ?? []).join(", ") || "—" }}</span>
        </FieldRow>
        <FieldRow label="output schema">
          <DataViewer :value="command.output_schema ?? {}" />
        </FieldRow>
        <FieldRow v-if="command.setup?.length" label="setup">
          <DataViewer :value="command.setup" />
        </FieldRow>
        <FieldRow v-if="command.state?.read?.length || command.state?.write?.length" label="state">
          <span class="font-mono text-xs">read {{ (command.state?.read ?? []).join(", ") || "—" }} · write {{ (command.state?.write ?? []).join(", ") || "—" }}</span>
        </FieldRow>
        <FieldRow label="limits">
          <span class="text-xs text-ink-dim">
            max {{ command.max_duration_ms / 1000 }} s · queue {{ command.queue_ttl_ms / 1000 }} s · output
            {{ command.max_output_bytes }} B per stream
          </span>
        </FieldRow>
      </dl>
      <p class="mt-2 text-xs text-ink-faint">
        A read endpoint lists only a command declared read. Any command run counts as a write for retries: a hook
        delivery that started it is not retried.
      </p>
    </DetailSection>

    <DetailSection title="parameters">
      <ParamTable :params="asPackParams(command.params)" />
    </DetailSection>
  </div>
</template>
