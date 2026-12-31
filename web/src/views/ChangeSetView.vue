<script setup lang="ts">
// One change set (roadmap 2c, approvals.md): a diff of every version against its approved one,
// the tools each endpoint gains or loses, and the decision. Approve/reject send the set hash this
// screen showed — a set that moved meanwhile is refused (409) and reloaded.
import { computed, onMounted, ref, watch } from "vue";
import { useRouter } from "vue-router";
import { errorMessages, errorMessage, changesApi, ApiError, type ChangeEntry, type ChangeSetDetail, type Decision } from "@/api";
import { useSessionStore } from "@/stores/session";
import PageHeader from "@/components/PageHeader.vue";
import DetailSection from "@/components/DetailSection.vue";
import LoadingState from "@/components/LoadingState.vue";
import ErrorState from "@/components/ErrorState.vue";
import StatusPill from "@/components/StatusPill.vue";
import ConfirmButton from "@/components/form/ConfirmButton.vue";
import AccessChangeNote from "@/components/AccessChangeNote.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import { lineDiff, prettyData, visibleWhitespace } from "@/lib/lineDiff";
import { useDataFormat } from "@/composables/useDataFormat";
import FormatToggle from "@/components/code/FormatToggle.vue";
import { objectRoute, runnerLabel, splitEntries, toolsDelta } from "@/lib/changes";
import { pluginLabel } from "@/lib/plugins";
import { canApprove, canDiscard } from "@/lib/scope";
import { primaryButtonClass, ghostButtonClass } from "@/lib/formStyle";
import { invalidateLists } from "@/lib/freshness";

const props = defineProps<{ versionId: string }>();
const session = useSessionStore();
const router = useRouter();

const detail = ref<ChangeSetDetail | null>(null);
const loading = ref(false);
const error = ref<string | null>(null);
const decisionErrors = ref<string[]>([]);
const deciding = ref(false);
const showRepinned = ref(false);

async function load(): Promise<void> {
  loading.value = true;
  error.value = null;
  try {
    detail.value = await changesApi.get(props.versionId);
  } catch (e) {
    error.value = errorMessage(e);
  } finally {
    loading.value = false;
  }
}
onMounted(load);
watch(() => props.versionId, load);

const groups = computed(() => splitEntries(detail.value?.entries ?? []));
const iAmAuthor = computed(
  () => !!detail.value && detail.value.entries.some((e) => e.author !== null && e.author === session.me?.id),
);

const { format } = useDataFormat();
function diff(e: ChangeEntry) {
  return lineDiff(prettyData(e.approved, format.value), prettyData(e.pending, format.value));
}

async function decide(decision: Decision): Promise<void> {
  if (!detail.value) return;
  deciding.value = true;
  decisionErrors.value = [];
  try {
    await changesApi.decide(props.versionId, decision, detail.value.set_hash);
    // A set may hold an authorization draft the expiry report lists.
    invalidateLists("write", { expiry: true });
    router.push("/changes");
  } catch (e) {
    decisionErrors.value = errorMessages(e);
    if (e instanceof ApiError && e.status === 409) await load();
  } finally {
    deciding.value = false;
  }
}
</script>

<template>
  <LoadingState v-if="loading && !detail" label="loading change set" />
  <ErrorState v-else-if="error" :message="error" @retry="load" />
  <div v-else-if="detail">
    <PageHeader
      title="change set"
      :subtitle="`hash ${detail.set_hash.slice(0, 16)}… · ${detail.entries.length} version(s)`"
      :back="{ to: '/changes', label: 'changes' }"
    >
      <template #actions>
        <template v-if="canApprove(session.me)">
          <button
            type="button"
            :class="primaryButtonClass"
            :disabled="deciding || !!detail.error || (detail.four_eyes && iAmAuthor)"
            @click="decide('approve')"
          >
            approve
          </button>
          <button type="button" :class="ghostButtonClass" :disabled="deciding" @click="decide('reject')">
            reject
          </button>
        </template>
        <ConfirmButton v-if="canDiscard(session.me)" label="discard" :pending="deciding" @confirm="decide('discard')" />
      </template>
    </PageHeader>

    <p v-if="detail.four_eyes && iAmAuthor" class="mb-3 text-xs text-partial">
      Four-eyes approval is on: you authored part of this set, so someone else approves it.
    </p>
    <ValidationErrors :errors="decisionErrors" />
    <ValidationErrors v-if="detail.error" :errors="[detail.error]" />

    <DetailSection v-if="detail.tools.length > 0" title="endpoint tools">
      <ul class="flex flex-col gap-2 text-sm">
        <li v-for="t in detail.tools" :key="t.endpoint">
          <span class="font-medium text-ink">{{ t.endpoint }}</span>
          <StatusPill v-if="t.error" class="ml-2" label="does not plan" tone="error" />
          <span v-if="t.error" class="ml-2 text-xs text-error">{{ t.error }}</span>
          <div class="mt-1 flex flex-wrap gap-2 font-mono text-xs">
            <span v-for="name in toolsDelta(t.before, t.after).added" :key="`+${name}`" class="text-ok">+ {{ name }}</span>
            <span v-for="name in toolsDelta(t.before, t.after).removed" :key="`-${name}`" class="text-error">− {{ name }}</span>
            <span
              v-if="toolsDelta(t.before, t.after).added.length + toolsDelta(t.before, t.after).removed.length === 0"
              class="text-ink-faint"
              >no tool changes</span
            >
          </div>
        </li>
      </ul>
    </DetailSection>

    <DetailSection
      v-for="e in groups.changed"
      :key="e.version_id"
      :title="`${e.change} · ${e.kind} ${e.slug}`"
    >
      <StatusPill v-if="pluginLabel(e)" class="mb-2" :label="pluginLabel(e) ?? ''" tone="read" />
      <p v-if="runnerLabel(e)" class="mb-2 text-xs font-medium text-write">
        {{ runnerLabel(e) }} — approving it lets this {{ e.kind }} run there with the runner's network and user
      </p>
      <AccessChangeNote :entry="e" />
      <div class="flex items-center justify-between gap-3">
        <RouterLink v-if="e.change !== 'deleted'" :to="objectRoute(e.kind, e.slug)" class="text-xs text-read hover:underline">
          open {{ e.kind }}
        </RouterLink>
        <FormatToggle class="ml-auto" />
      </div>
      <pre class="mt-2 overflow-x-auto font-mono text-xs leading-5"><template
          v-for="(line, i) in diff(e)"
          :key="i"
        ><span
          :class="line.op === 'added' ? 'bg-ok/10 text-ok' : line.op === 'removed' ? 'bg-error/10 text-error' : 'text-ink-dim'"
        >{{ line.op === "added" ? "+ " : line.op === "removed" ? "- " : "  "
        }}<template v-for="(piece, j) in visibleWhitespace(line.text)" :key="j"
          ><span v-if="piece.ws" class="text-ink-faint">{{ piece.text }}</span
          ><template v-else>{{ piece.text }}</template></template
        >
</span></template></pre>
    </DetailSection>

    <DetailSection v-if="groups.repinned.length > 0" title="re-pinned dependents">
      <p class="text-xs text-ink-faint">
        Unchanged themselves; a dependency changed, so they get a new version pinning it.
      </p>
      <button type="button" class="mt-2 text-xs text-read hover:underline" @click="showRepinned = !showRepinned">
        {{ showRepinned ? "hide" : `show ${groups.repinned.length}` }}
      </button>
      <ul v-if="showRepinned" class="mt-2 flex flex-col gap-1 text-sm">
        <li v-for="e in groups.repinned" :key="e.version_id">
          <span class="w-28 text-xs text-ink-faint">{{ e.kind }}</span>
          <RouterLink :to="objectRoute(e.kind, e.slug)" class="ml-2 text-read hover:underline">{{ e.slug }}</RouterLink>
        </li>
      </ul>
    </DetailSection>
  </div>
</template>
