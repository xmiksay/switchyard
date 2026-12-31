<script setup lang="ts">
// One plugin (roadmap Fáze 5): its setup steps, the configuration and install/update with a
// preview (admin), the objects it brought with their state, its hooks, and uninstall. Everything
// it changes in the space is a draft approved in Changes; hooks change at once.
import TagEditor from "@/components/tags/TagEditor.vue";
import { computed, onMounted, ref, watch } from "vue";
import { useRouter } from "vue-router";
import { errorMessages, errorMessage, pluginsApi, type PluginApplyReport, type PluginDetail } from "@/api";
import { useSessionStore } from "@/stores/session";
import PageHeader from "@/components/PageHeader.vue";
import DetailSection from "@/components/DetailSection.vue";
import LoadingState from "@/components/LoadingState.vue";
import ErrorState from "@/components/ErrorState.vue";
import StatusPill from "@/components/StatusPill.vue";
import CodeBlock from "@/components/code/CodeBlock.vue";
import ConfirmButton from "@/components/form/ConfirmButton.vue";
import ValidationErrors from "@/components/form/ValidationErrors.vue";
import PluginApplyPanel from "@/components/plugins/PluginApplyPanel.vue";
import PluginHooks from "@/components/plugins/PluginHooks.vue";
import { objectRoute } from "@/lib/changes";
import { pluginBadges } from "@/lib/plugins";
import { invalidateLists } from "@/lib/freshness";

const props = defineProps<{ slug: string }>();
const session = useSessionStore();
const router = useRouter();
const plugin = ref<PluginDetail | null>(null);
const loading = ref(false);
const error = ref<string | null>(null);
const notice = ref<string | null>(null);
const errors = ref<string[]>([]);
const removing = ref(false);

const admin = computed(() => !!session.me?.roles.includes("admin"));

async function load(): Promise<void> {
  loading.value = true;
  error.value = null;
  try {
    plugin.value = await pluginsApi.get(props.slug);
  } catch (e) {
    error.value = errorMessage(e);
  } finally {
    loading.value = false;
  }
}
onMounted(load);
watch(() => props.slug, load);

async function applied(report: PluginApplyReport): Promise<void> {
  const drafted = report.objects.filter((o) => o.change !== "unchanged").length;
  // Always, even with nothing drafted: a plugin drafts its authorizations, which the expiry
  // report lists, and a secret given for a live object sets its credential and expiry at once
  // while the object reports "unchanged".
  invalidateLists("write", { expiry: true });
  notice.value = drafted > 0 ? `${drafted} draft(s) proposed — approve them in Changes.` : "nothing to change.";
  await load();
}

async function uninstall(): Promise<void> {
  removing.value = true;
  errors.value = [];
  try {
    const report = await pluginsApi.uninstall(props.slug);
    invalidateLists("write", { expiry: true });
    if (report.removed) {
      router.push("/plugins");
      return;
    }
    notice.value = `${report.objects.length} tombstone(s) proposed — the plugin goes once they are approved.`;
    await load();
  } catch (e) {
    errors.value = errorMessages(e);
  } finally {
    removing.value = false;
  }
}
</script>

<template>
  <LoadingState v-if="loading && !plugin" label="loading plugin" />
  <ErrorState v-else-if="error" :message="error" @retry="load" />
  <div v-else-if="plugin">
    <PageHeader :title="plugin.slug" :subtitle="plugin.description" :back="{ to: '/plugins', label: 'plugins' }">
      <template #actions>
        <ConfirmButton
          v-if="admin && plugin.installed && plugin.installed.status === 'installed'"
          label="uninstall"
          :pending="removing"
          @confirm="uninstall"
        />
      </template>
    </PageHeader>
    <div class="mb-4 flex flex-wrap gap-2">
      <StatusPill v-for="b in pluginBadges(plugin)" :key="b.label" :label="b.label" :tone="b.tone" />
      <TagEditor v-if="plugin.installed" kind="plugin" :object-key="plugin.slug" :tags="plugin.tags" :item="{}" @saved="load" />
    </div>
    <p v-if="notice" class="mb-3 text-sm text-ok">
      {{ notice }} <RouterLink to="/changes" class="text-read hover:underline">changes</RouterLink>
    </p>
    <ValidationErrors :errors="errors" />

    <DetailSection title="setup">
      <CodeBlock :code="plugin.setup" lang="markdown" />
    </DetailSection>

    <PluginApplyPanel v-if="admin && plugin.available_version" :plugin="plugin" @applied="applied" />

    <DetailSection v-if="plugin.objects.length > 0" title="objects">
      <p v-if="admin && plugin.installed" class="mb-2 text-xs text-ink-faint">
        Uninstalling proposes a tombstone for each (a never-approved draft just goes) and deletes the hooks at once:
        {{ plugin.objects.map((o) => o.slug).join(", ") }}.
      </p>
      <ul class="flex flex-col gap-1 text-sm">
        <li v-for="o in plugin.objects" :key="`${o.kind}/${o.slug}`" class="flex items-baseline gap-3">
          <span class="w-28 text-xs text-ink-faint">{{ o.kind }}</span>
          <RouterLink :to="objectRoute(o.kind, o.slug)" class="text-read hover:underline">{{ o.slug }}</RouterLink>
          <StatusPill
            :label="o.state"
            :tone="o.state === 'live' ? 'ok' : o.state === 'pending' ? 'write' : 'error'"
          />
        </li>
      </ul>
    </DetailSection>

    <DetailSection v-if="plugin.hooks.length > 0" title="hooks">
      <PluginHooks :hooks="plugin.hooks" :manage="admin" @changed="load" />
    </DetailSection>

    <DetailSection title="manifest">
      <CodeBlock :code="plugin.manifest" lang="yaml" :collapse-after-lines="40" />
    </DetailSection>
  </div>
</template>
