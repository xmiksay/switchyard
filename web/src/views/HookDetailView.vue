<script setup lang="ts">
// A hook: where senders deliver, why it may not fire, its deliveries (redelivery is a new
// production attempt with the hook's identity) and the replay panel.
import TagEditor from "@/components/tags/TagEditor.vue";
import { computed, onMounted, ref } from "vue";
import { useRouter } from "vue-router";
import { errorMessages, errorMessage, hooksApi } from "@/api";
import type { DeliveryView, HookView } from "@/api";
import { useSessionStore } from "@/stores/session";
import PageHeader from "@/components/PageHeader.vue";
import DetailSection from "@/components/DetailSection.vue";
import FieldRow from "@/components/FieldRow.vue";
import DataTable from "@/components/DataTable.vue";
import StatusPill from "@/components/StatusPill.vue";
import RunStateCell from "@/components/triggers/RunStateCell.vue";
import LoadingState from "@/components/LoadingState.vue";
import ErrorState from "@/components/ErrorState.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import ReplayPanel from "@/components/triggers/ReplayPanel.vue";
import { useClipboard } from "@/composables/useClipboard";
import type { Column } from "@/lib/table";
import { formatDateTime } from "@/lib/format";
import { canManageTrigger, deliveryTone, signedPreview } from "@/lib/triggers";
import { dangerButtonClass, ghostButtonClass, primaryButtonClass } from "@/lib/formStyle";

const props = defineProps<{ slug: string }>();
const router = useRouter();
const session = useSessionStore();
const hook = ref<HookView | null>(null);
const deliveries = ref<DeliveryView[] | null>(null);
const error = ref<string | null>(null);
const actionErrors = ref<string[]>([]);
const { copied, copy } = useClipboard();

const manage = computed(() => (hook.value ? canManageTrigger(session.me) : false));

async function load(): Promise<void> {
  error.value = null;
  try {
    hook.value = await hooksApi.get(props.slug);
  } catch (e) {
    error.value = errorMessage(e);
    return;
  }
  // Deliveries are the hook's reviewers' (admin, hook.<slug>.review, the owner): absent otherwise.
  deliveries.value = await hooksApi.deliveries(props.slug).catch(() => null);
}
onMounted(load);

async function redeliver(id: string): Promise<void> {
  actionErrors.value = [];
  try {
    await hooksApi.redeliver(props.slug, id);
    await load();
  } catch (e) {
    actionErrors.value = errorMessages(e);
  }
}

async function remove(): Promise<void> {
  try {
    await hooksApi.remove(props.slug);
    router.push("/hooks");
  } catch (e) {
    actionErrors.value = errorMessages(e);
  }
}

const columns: Column[] = [
  { key: "received_at", label: "received" },
  { key: "delivery_id", label: "delivery" },
  { key: "event_type", label: "type" },
  { key: "status", label: "status" },
  { key: "attempts", label: "attempts", class: "text-right" },
  { key: "run", label: "run" },
  { key: "actions", label: "" },
];
</script>

<template>
  <ErrorState v-if="error" :message="error" @retry="load" />
  <LoadingState v-else-if="!hook" label="loading hook" />
  <div v-else class="flex flex-col gap-6">
    <PageHeader :title="hook.slug" :subtitle="hook.description ?? 'hook'" :back="{ to: '/hooks', label: 'hooks' }">
      <template v-if="manage" #actions>
        <RouterLink :to="`/hooks/${hook.slug}/edit`" :class="primaryButtonClass">edit</RouterLink>
        <button type="button" :class="dangerButtonClass" @click="remove">delete</button>
      </template>
    </PageHeader>
    <ValidationErrors :errors="actionErrors" />
    <DetailSection title="hook">
      <dl>
        <FieldRow label="tags"><TagEditor kind="hook" :object-key="hook.slug" :tags="hook.tags" :item="{}" @saved="load" /></FieldRow>
        <FieldRow label="state">
          <StatusPill v-if="hook.broken" label="broken" tone="error" />
          <StatusPill v-else :label="hook.enabled ? 'enabled' : 'disabled'" :tone="hook.enabled ? 'ok' : 'neutral'" />
        </FieldRow>
        <FieldRow v-if="hook.problems.length" label="problems">
          <ul class="text-xs text-error"><li v-for="p in hook.problems" :key="p">{{ p }}</li></ul>
        </FieldRow>
        <FieldRow label="url" mono>
          {{ hook.url }}
          <button type="button" :class="ghostButtonClass + ' ml-2'" @click="copy(hook.url)">{{ copied ? "copied" : "copy" }}</button>
        </FieldRow>
        <FieldRow label="script">
          <RouterLink v-if="hook.script" :to="`/scripts/${hook.script}`" class="text-read hover:underline">{{ hook.script }}</RouterLink>
          <span v-else class="text-ink-faint">none</span>
        </FieldRow>
        <FieldRow label="verify" mono>{{ signedPreview(hook.verify) }}</FieldRow>
        <FieldRow label="secret">{{ hook.has_secret ? "set (never shown)" : "not set" }}</FieldRow>
        <FieldRow label="limits">
          {{ hook.limits.max_payload_bytes }} B · {{ hook.limits.max_concurrent }} at once ·
          {{ hook.limits.max_pending }} pending · {{ hook.limits.max_attempts }} attempts
        </FieldRow>
      </dl>
    </DetailSection>
    <DetailSection v-if="deliveries" title="deliveries">
      <p v-if="deliveries.length === 0" class="text-xs text-ink-faint">no deliveries yet</p>
      <DataTable
        v-else
        :columns="columns"
        :rows="deliveries"
        :row-key="(r) => r.id"
        :row-to="(r) => (r.run_id && r.run_status ? `/runs/${r.run_id}` : null)"
        :row-label="(r) => `open run ${r.run_id}`"
      >
        <template #cell-received_at="{ row }"><span class="font-mono text-xs">{{ formatDateTime(row.received_at) }}</span></template>
        <template #cell-delivery_id="{ row }"><span class="font-mono text-xs">{{ row.delivery_id }}</span></template>
        <template #cell-status="{ row }">
          <StatusPill :label="row.status" :tone="deliveryTone(row.status)" />
          <span v-if="row.error" class="ml-1.5 text-[11px] text-ink-faint">{{ row.error }}</span>
        </template>
        <template #cell-run="{ row }"><RunStateCell :row="row" /></template>
        <template #cell-actions="{ row }">
          <button v-if="manage && !['pending', 'running'].includes(row.status)" type="button" :class="ghostButtonClass" @click.stop="redeliver(row.id)">redeliver</button>
        </template>
      </DataTable>
    </DetailSection>
    <DetailSection title="replay">
      <ReplayPanel :hook="hook.slug" :deliveries="deliveries ?? []" />
    </DetailSection>
  </div>
</template>
