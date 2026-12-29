<script setup lang="ts">
import TagEditor from "@/components/tags/TagEditor.vue";
import { canWrite } from "@/lib/scope";
import { useSessionStore } from "@/stores/session";
import ScopeBadge from "@/components/ScopeBadge.vue";
import { onMounted, ref } from "vue";
import { useRouter } from "vue-router";
import { useEndpointsStore } from "@/stores/endpoints";
import PageHeader from "@/components/PageHeader.vue";
import DetailSection from "@/components/DetailSection.vue";
import FieldRow from "@/components/FieldRow.vue";
import BudgetsSummary from "@/components/BudgetsSummary.vue";
import LoadingState from "@/components/LoadingState.vue";
import ErrorState from "@/components/ErrorState.vue";
import ConfirmButton from "@/components/form/ConfirmButton.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import StatusPill from "@/components/StatusPill.vue";
import { accessTone } from "@/lib/tone";
import { ghostButtonClass } from "@/lib/formStyle";
import { errorMessages } from "@/api";
import type { PackAliasTarget } from "@/api";

const session = useSessionStore();

const props = defineProps<{ slug: string }>();
const store = useEndpointsStore();
const router = useRouter();

function load(): void {
  store.fetchOne(props.slug);
}
onMounted(load);

const endpoint = store.bySlug(props.slug);

const deleting = ref(false);
const deleteErrors = ref<string[]>([]);

async function remove(apply = false): Promise<void> {
  deleting.value = true;
  deleteErrors.value = [];
  try {
    await store.remove(props.slug, { apply });
    router.push("/endpoints");
  } catch (e) {
    deleteErrors.value = errorMessages(e);
  } finally {
    deleting.value = false;
  }
}

function targetLink(t: PackAliasTarget): { to: string; label: string } {
  if ("method" in t) {
    return { to: `/api-calls/${t.method.method}`, label: `${t.method.instance} · ${t.method.method}` };
  }
  if ("endpoint_tool" in t) {
    return {
      to: `/endpoints/${t.endpoint_tool.endpoint}`,
      label: `endpoint ${t.endpoint_tool.endpoint} · ${t.endpoint_tool.tool}`,
    };
  }
  if ("command" in t) return { to: `/commands/${t.command}`, label: `command · ${t.command}` };
  return { to: `/scripts/${t.script}`, label: t.script };
}
</script>

<template>
  <LoadingState v-if="store.detailLoading && !endpoint" label="loading endpoint" />
  <ErrorState v-else-if="store.detailError" :message="store.detailError" @retry="load" />
  <div v-else-if="endpoint">
    <PageHeader :title="endpoint.slug" subtitle="endpoint" :back="{ to: '/endpoints', label: 'endpoints' }">
      <template #actions>
        <RouterLink
          :to="`/endpoints/${endpoint.slug}/plan`"
          class="border border-read/50 px-3 py-1.5 text-xs tracking-wide text-read uppercase hover:bg-read/10"
        >
          view plan
        </RouterLink>
        <template v-if="canWrite(session.me, endpoint)">
          <RouterLink :to="`/endpoints/${endpoint.slug}/edit`" :class="ghostButtonClass">edit</RouterLink>
          <ConfirmButton label="delete" :pending="deleting" :alt="session.me?.can_apply && endpoint?.scope === 'space' ? 'delete now' : undefined" @confirm="remove()" @confirm-alt="remove(true)" />
        </template>
        <ScopeBadge :item="endpoint" />
      </template>
    </PageHeader>

    <ValidationErrors :errors="deleteErrors" />

    <DetailSection title="selection">
      <dl>
        <FieldRow label="tags"><TagEditor kind="endpoint" :object-key="endpoint.slug" :tags="endpoint.tags" :item="endpoint" @saved="load" /></FieldRow>
        <FieldRow label="items">
          <span v-if="endpoint.items.length === 0" class="text-xs text-ink-faint italic">nothing listed</span>
          <span v-else class="flex flex-wrap gap-2">
            <template v-for="(it, i) in endpoint.items" :key="i">
              <RouterLink
                v-if="'instance' in it"
                :to="`/instances/${it.instance}/edit`"
                class="font-mono text-xs text-read hover:underline"
              >{{ it.instance }}</RouterLink>
              <RouterLink
                v-else-if="'endpoint' in it"
                :to="`/endpoints/${it.endpoint}`"
                class="font-mono text-xs text-read hover:underline"
              >{{ it.endpoint }} (endpoint)</RouterLink>
              <RouterLink
                v-else-if="'command' in it"
                :to="`/commands/${it.command}`"
                class="font-mono text-xs text-read hover:underline"
              >{{ it.command }} (command)</RouterLink>
              <RouterLink v-else :to="`/scripts/${it.script}`" class="font-mono text-xs text-read hover:underline">
                {{ it.script }} (script)
              </RouterLink>
            </template>
          </span>
        </FieldRow>
        <FieldRow label="write ceiling">
          <StatusPill :label="endpoint.write_ceiling" :tone="accessTone(endpoint.write_ceiling)" />
        </FieldRow>
        <FieldRow label="enabled">
          <StatusPill :label="endpoint.enabled ? 'enabled' : 'disabled'" :tone="endpoint.enabled ? 'ok' : 'neutral'" />
        </FieldRow>
        <FieldRow label="budgets"><BudgetsSummary :budgets="endpoint.budgets" /></FieldRow>
        <FieldRow v-if="endpoint.instructions" label="instructions">{{ endpoint.instructions }}</FieldRow>
      </dl>
    </DetailSection>

    <DetailSection title="http api">
      <p class="mb-2 text-xs text-ink-dim">
        Bearer only (an access token, or a space token for the space): every tool you see here is
        <span class="font-mono">POST /api/v1/{{ endpoint.slug }}/&lt;tool&gt;?wait=30</span>, answering
        200 when the run ends in time and 202 with its id otherwise.
      </p>
      <dl>
        <FieldRow label="openapi" mono>/api/v1/{{ endpoint.slug }}/openapi.json</FieldRow>
        <FieldRow label="runs" mono>/api/v1/runs/&lt;id&gt; · /events · /cancel</FieldRow>
      </dl>
    </DetailSection>

    <DetailSection title="aliases">
      <p v-if="Object.keys(endpoint.aliases).length === 0" class="text-xs text-ink-faint italic">
        none — every tool is exposed under its own slug
      </p>
      <ul v-else class="flex flex-col gap-1">
        <li v-for="(target, alias) in endpoint.aliases" :key="alias" class="font-mono text-xs">
          {{ alias }} &rarr;
          <RouterLink :to="targetLink(target).to" class="text-read hover:underline">
            {{ targetLink(target).label }}
          </RouterLink>
        </li>
      </ul>
    </DetailSection>
  </div>
</template>
