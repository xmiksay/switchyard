<script setup lang="ts">
// The setup a command or agent run was given (#51), step by step, with how each ended on the
// runner: a checkout's commit, exit code and duration — or "not run" when the runner reported
// nothing for it (an earlier step failed, the run ended first, or a runner older than v4).
import type { RunSetupInput, RunSetupResult } from "@/api";
import { formatMillis } from "@/lib/format";
import CodeBlock from "@/components/code/CodeBlock.vue";
import NameValueTable from "./NameValueTable.vue";

defineProps<{ steps: RunSetupInput[] }>();

function ok(r: RunSetupResult): boolean {
  return r.exit_code === 0 && !r.timed_out;
}
</script>

<template>
  <p v-if="steps.length === 0" class="text-xs text-ink-faint italic">no setup</p>
  <ol v-else class="flex flex-col gap-3">
    <li v-for="(s, i) in steps" :key="i" class="flex flex-col gap-1 border border-border p-2" data-step>
      <div class="flex flex-wrap items-baseline gap-2 text-xs">
        <span class="text-[10px] tracking-[0.15em] text-ink-faint uppercase">{{ i + 1 }}. {{ s.kind }}</span>
        <template v-if="s.kind === 'checkout'">
          <span class="font-mono break-all text-ink">{{ s.url }} @ {{ s.git_ref }} → {{ s.path }}</span>
          <span v-if="s.depth !== null" class="text-ink-dim">depth {{ s.depth }}</span>
          <span v-if="s.username" class="text-ink-dim">as {{ s.username }}</span>
          <span v-if="s.authenticated" class="text-ink-dim">with a credential (not shown)</span>
        </template>
        <template v-else>
          <span class="font-mono text-ink">in {{ s.cwd }}</span>
          <span class="text-ink-dim">max {{ formatMillis(s.max_duration_ms) }}</span>
        </template>
      </div>
      <div v-if="s.result" class="flex flex-wrap items-baseline gap-3 text-xs" data-result>
        <span :class="ok(s.result) ? 'text-read' : 'text-error'">
          {{ s.result.timed_out ? "timed out" : `exit ${s.result.exit_code ?? "—"}` }}
        </span>
        <span class="text-ink-dim">{{ formatMillis(s.result.duration_ms) }}</span>
        <span v-if="s.result.commit" class="font-mono break-all text-ink" data-commit>commit {{ s.result.commit }}</span>
      </div>
      <div v-else class="text-xs text-ink-faint italic" data-result>not run — the runner reported no result for this step</div>
      <template v-if="s.kind === 'run'">
        <CodeBlock v-if="s.script" :code="s.script" lang="shell" />
        <NameValueTable v-if="Object.keys(s.env).length" :entries="s.env" empty="" />
      </template>
    </li>
  </ol>
</template>
