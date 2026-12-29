<script setup lang="ts">
// The setup a command or agent run was given (#51), step by step, with how each ended on the
// runner: a checkout's commit, exit code and duration. A step without a result is still to come
// while the run is live, and "not run" once it ended (an earlier step failed, the run ended first);
// the one running when the run was stopped reads "interrupted" (the server's mark).
import { computed } from "vue";
import type { RunSetupInput, RunStatus } from "@/api";
import { formatMillis } from "@/lib/format";
import { markedText, pointer, setupStepStates } from "@/lib/runInputs";
import type { InputMarks, StepTone } from "@/lib/runInputs";
import NameValueTable from "./NameValueTable.vue";
import MarkedCode from "./MarkedCode.vue";
import InputMarker from "./InputMarker.vue";

const props = defineProps<{ steps: RunSetupInput[]; status: RunStatus; marks?: InputMarks }>();
const states = computed(() => setupStepStates(props.steps, props.status));
/** A checkout URL may carry the server's marker (a secret in it hid the whole URL). */
const urls = computed(() =>
  props.steps.map((s, i) => markedText(s.kind === "checkout" ? s.url : "", props.marks, pointer("setup", i, "url"))),
);

const TONE: Record<StepTone, string> = {
  ok: "text-read",
  error: "text-error",
  live: "text-write",
  muted: "text-ink-faint italic",
};
</script>

<template>
  <p v-if="steps.length === 0" class="text-xs text-ink-faint italic">no setup</p>
  <ol v-else class="flex flex-col gap-3">
    <li v-for="(s, i) in steps" :key="i" class="flex flex-col gap-1 border border-border p-2" data-step>
      <div class="flex flex-wrap items-baseline gap-2 text-xs">
        <span class="text-[10px] tracking-[0.15em] text-ink-faint uppercase">{{ i + 1 }}. {{ s.kind }}</span>
        <template v-if="s.kind === 'checkout'">
          <span class="font-mono break-all text-ink">{{ urls[i]!.text }}<InputMarker
            v-if="urls[i]!.marker"
            :marker="urls[i]!.marker!"
            class="mx-1"
          /> @ {{ s.git_ref }} → {{ s.path }}</span>
          <span v-if="s.depth !== null" class="text-ink-dim">depth {{ s.depth }}</span>
          <span v-if="s.username" class="text-ink-dim">as {{ s.username }}</span>
          <span v-if="s.authenticated" class="text-ink-dim">with a credential (not shown)</span>
        </template>
        <template v-else>
          <span class="font-mono text-ink">in {{ s.cwd }}</span>
          <span class="text-ink-dim">max {{ formatMillis(s.max_duration_ms) }}</span>
        </template>
      </div>
      <div class="flex flex-wrap items-baseline gap-3 text-xs" data-result>
        <span :class="TONE[states[i]!.tone]">{{ states[i]!.label }}</span>
        <template v-if="s.result">
          <span class="text-ink-dim">{{ formatMillis(s.result.duration_ms) }}</span>
          <span v-if="s.result.commit" class="font-mono break-all text-ink" data-commit>commit {{ s.result.commit }}</span>
        </template>
      </div>
      <template v-if="s.kind === 'run'">
        <MarkedCode v-if="s.script" :code="s.script" lang="shell" :at="pointer('setup', i, 'script')" :marks="marks" />
        <NameValueTable v-if="Object.keys(s.env).length" :entries="s.env" empty="" :at="pointer('setup', i, 'env')" :marks="marks" />
      </template>
    </li>
  </ol>
</template>
