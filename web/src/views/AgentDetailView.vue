<script setup lang="ts">
// An agent (Fáze 7): what it is, its definition as written (#51), a preview of its prompt and
// workspace and a test run (`AgentTestPanel`). A session agent (Fáze 8) lists its sessions and
// starts new ones; its test opens a session. Its memory (#65) is the `#memory` section — the
// Errors page and the Memory page link there.
import TagEditor from "@/components/tags/TagEditor.vue";
import { nextTick, onMounted, ref, watch } from "vue";
import { useRoute, useRouter } from "vue-router";
import { errorMessages } from "@/api";
import { canWrite } from "@/lib/scope";
import { formatCost } from "@/lib/format";
import { runtimeLabel } from "@/lib/agents";
import { useSessionStore } from "@/stores/session";
import { useAgentsStore } from "@/stores/agents";
import PageHeader from "@/components/PageHeader.vue";
import DetailSection from "@/components/DetailSection.vue";
import FieldRow from "@/components/FieldRow.vue";
import ScopeBadge from "@/components/ScopeBadge.vue";
import DataViewer from "@/components/code/DataViewer.vue";
import LoadingState from "@/components/LoadingState.vue";
import ErrorState from "@/components/ErrorState.vue";
import ConfirmButton from "@/components/form/ConfirmButton.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import AgentSessionsPanel from "@/components/chat/AgentSessionsPanel.vue";
import AgentDefinition from "@/components/agents/AgentDefinition.vue";
import AgentTestPanel from "@/components/agents/AgentTestPanel.vue";
import AgentMemoryPanel from "@/components/agents/memory/AgentMemoryPanel.vue";
import { ghostButtonClass } from "@/lib/formStyle";

const props = defineProps<{ slug: string }>();
const session = useSessionStore();
const store = useAgentsStore();
const router = useRouter();
const route = useRoute();
const agent = store.bySlug(props.slug);
const errors = ref<string[]>([]);

onMounted(() => store.fetchOne(props.slug));

// The router does not scroll: a link to `#memory` lands there once the page has rendered.
watch(
  () => Boolean(agent.value) && route.hash,
  async (hash) => {
    if (!hash) return;
    await nextTick();
    document.getElementById(hash.slice(1))?.scrollIntoView();
  },
  { immediate: true },
);

async function remove(apply = false): Promise<void> {
  try {
    await store.remove(props.slug, { apply });
    router.push("/agents");
  } catch (e) {
    errors.value = errorMessages(e);
  }
}
</script>

<template>
  <LoadingState v-if="store.detailLoading && !agent" label="loading agent" />
  <ErrorState v-else-if="store.detailError" :message="store.detailError" @retry="() => store.fetchOne(props.slug)" />
  <div v-else-if="agent">
    <PageHeader :title="agent.slug" subtitle="agent — Claude Code on a runner" :back="{ to: '/agents', label: 'agents' }">
      <template #actions>
        <template v-if="canWrite(session.me, agent)">
          <RouterLink :to="`/agents/${agent.slug}/edit`" :class="ghostButtonClass">edit</RouterLink>
          <ConfirmButton label="delete" :pending="false" :alt="session.me?.can_apply && agent?.scope === 'space' ? 'delete now' : undefined" @confirm="remove()" @confirm-alt="remove(true)" />
        </template>
        <ScopeBadge :item="agent" />
      </template>
    </PageHeader>
    <ValidationErrors :errors="errors" />
    <DetailSection title="declared">
      <dl>
        <FieldRow label="tags"><TagEditor kind="agent" :object-key="agent.slug" :tags="agent.tags" :item="agent" @saved="() => store.fetchOne(props.slug)" /></FieldRow>
        <FieldRow v-if="agent.description" label="description">{{ agent.description }}</FieldRow>
        <FieldRow label="runs">
          <span class="text-xs">{{ runtimeLabel(agent.runtime) }} on a runner with labels
            <span class="font-mono">{{ agent.runner.labels.join(", ") || "any" }}</span><template v-if="agent.runner.image">, image
              <span class="font-mono">{{ agent.runner.image }}</span></template>; endpoints
            <span class="font-mono">{{ (agent.endpoints ?? []).join(", ") || "none" }}</span></span>
        </FieldRow>
        <FieldRow label="budget">
          <span class="text-xs">{{ formatCost(agent.max_budget_usd) }} per run · daily {{ formatCost(agent.daily_budget_usd) }} · max concurrent {{ agent.max_concurrent ?? "—" }}</span>
        </FieldRow>
        <FieldRow label="skills"><span class="font-mono text-xs">{{ (agent.skills ?? []).join(", ") || "—" }}</span></FieldRow>
        <FieldRow label="scope variables"><span class="font-mono text-xs">{{ (agent.vars ?? []).join(", ") || "—" }}</span></FieldRow>
        <FieldRow label="runtime"><span class="text-xs">{{ runtimeLabel(agent.runtime) }}</span></FieldRow>
        <FieldRow label="mode">
          <span class="text-xs">{{ agent.mode ?? "oneshot" }}<template v-if="agent.mode === 'session'"> — idle {{ (agent.idle_timeout_ms ?? 0) / 1000 }} s, workspace kept {{ ((agent.workspace_ttl_ms ?? 86400000) / 3600000).toFixed(1) }} h</template></span>
        </FieldRow>
        <FieldRow v-if="agent.mode !== 'session'" label="output schema"><DataViewer :value="agent.output_schema ?? null" /></FieldRow>
        <FieldRow v-if="agent.setup?.length" label="setup"><DataViewer :value="agent.setup" /></FieldRow>
      </dl>
    </DetailSection>
    <DetailSection title="definition">
      <AgentDefinition :agent="agent" />
    </DetailSection>
    <DetailSection v-if="agent.mode === 'session'" title="sessions">
      <AgentSessionsPanel :slug="agent.slug" />
    </DetailSection>
    <DetailSection id="memory" title="memory">
      <AgentMemoryPanel :slug="agent.slug" />
    </DetailSection>
    <DetailSection title="preview and test run">
      <AgentTestPanel :agent="agent" />
    </DetailSection>
  </div>
</template>
