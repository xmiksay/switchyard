<script setup lang="ts">
import TagEditor from "@/components/tags/TagEditor.vue";
import { canWrite } from "@/lib/scope";
import { useSessionStore } from "@/stores/session";
import ScopeBadge from "@/components/ScopeBadge.vue";
import { computed, onMounted, ref } from "vue";
import { useRouter } from "vue-router";
import { useServicesStore } from "@/stores/services";
import { useApiCallsStore } from "@/stores/apiCalls";
import { useInstancesStore } from "@/stores/instances";
import PageHeader from "@/components/PageHeader.vue";
import DetailSection from "@/components/DetailSection.vue";
import FieldRow from "@/components/FieldRow.vue";
import LoadingState from "@/components/LoadingState.vue";
import ErrorState from "@/components/ErrorState.vue";
import ConfirmButton from "@/components/form/ConfirmButton.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import { ghostButtonClass } from "@/lib/formStyle";
import { formatBytes } from "@/lib/format";
import { errorMessages } from "@/api";

const session = useSessionStore();

const props = defineProps<{ slug: string }>();

const store = useServicesStore();
const apiCalls = useApiCallsStore();
const instances = useInstancesStore();
const router = useRouter();

function load(): void {
  store.fetchOne(props.slug);
  apiCalls.fetchList();
  instances.fetchList();
}
onMounted(load);

const service = store.bySlug(props.slug);
const relatedApiCalls = computed(() => apiCalls.items.filter((c) => c.service === props.slug));
const relatedInstances = computed(() => instances.items.filter((i) => i.service === props.slug));

const deleting = ref(false);
const deleteErrors = ref<string[]>([]);

async function remove(apply = false): Promise<void> {
  deleting.value = true;
  deleteErrors.value = [];
  try {
    await store.remove(props.slug, { apply });
    router.push("/services");
  } catch (e) {
    // The server rejects a delete a script/api_call still references with a clean validation
    // error (`validate_write`'s "removing an entity ... catches a now-dangling reference" side
    // effect) — surface that message, not a generic failure.
    deleteErrors.value = errorMessages(e);
  } finally {
    deleting.value = false;
  }
}
</script>

<template>
  <LoadingState v-if="store.detailLoading && !service" label="loading service" />
  <ErrorState v-else-if="store.detailError" :message="store.detailError" @retry="load" />
  <div v-else-if="service">
    <PageHeader :title="service.slug" subtitle="service" :back="{ to: '/services', label: 'services' }">
      <template #actions>
        <template v-if="canWrite(session.me, service)">
          <RouterLink :to="`/services/${service.slug}/edit`" :class="ghostButtonClass">edit</RouterLink>
          <ConfirmButton label="delete" :pending="deleting" :alt="session.me?.can_apply && service?.scope === 'space' ? 'delete now' : undefined" @confirm="remove()" @confirm-alt="remove(true)" />
        </template>
        <ScopeBadge :item="service" />
      </template>
    </PageHeader>

    <ValidationErrors :errors="deleteErrors" />

    <DetailSection title="transport">
      <dl>
        <FieldRow label="tags"><TagEditor kind="service" :object-key="service.slug" :tags="service.tags" :item="service" @saved="load" /></FieldRow>
        <FieldRow label="base url" mono>{{ service.base_url }}</FieldRow>
        <FieldRow label="origin allowlist">
          <ul class="flex flex-col gap-0.5 font-mono text-xs">
            <li v-for="origin in service.origin_allowlist" :key="origin">{{ origin }}</li>
          </ul>
        </FieldRow>
        <FieldRow label="timeout">{{ service.timeout_ms }} ms</FieldRow>
        <FieldRow label="max concurrency">{{ service.max_concurrency }}</FieldRow>
        <FieldRow label="rate limit">
          {{ service.rate_limit_per_min ? `${service.rate_limit_per_min}/min` : "unlimited" }}
        </FieldRow>
        <FieldRow label="max response bytes">{{ formatBytes(service.max_response_bytes) }}</FieldRow>
      </dl>
    </DetailSection>

    <DetailSection v-if="Object.keys(service.default_headers).length > 0" title="default headers">
      <dl>
        <FieldRow v-for="(value, name) in service.default_headers" :key="name" :label="String(name)" mono>
          {{ value }}
        </FieldRow>
      </dl>
    </DetailSection>

    <DetailSection title="instances of this service">
      <p v-if="relatedInstances.length === 0" class="text-xs text-ink-faint italic">none</p>
      <ul v-else class="flex flex-col gap-1">
        <li v-for="i in relatedInstances" :key="i.slug">
          <RouterLink :to="`/instances/${i.slug}/edit`" class="text-sm text-read hover:underline">
            {{ i.slug }}
          </RouterLink>
          <span class="ml-2 text-xs text-ink-faint">{{ i.authorization ?? "none" }}</span>
        </li>
      </ul>
    </DetailSection>

    <DetailSection title="api calls on this service">
      <p v-if="relatedApiCalls.length === 0" class="text-xs text-ink-faint italic">none</p>
      <ul v-else class="flex flex-col gap-1">
        <li v-for="c in relatedApiCalls" :key="c.slug">
          <RouterLink :to="`/api-calls/${c.slug}`" class="text-sm text-read hover:underline">
            {{ c.slug }}
          </RouterLink>
          <span class="ml-2 text-xs text-ink-faint">{{ c.method }} {{ c.path_template }}</span>
        </li>
      </ul>
    </DetailSection>
  </div>
</template>
