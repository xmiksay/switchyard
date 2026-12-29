<script setup lang="ts">
// A firing's or delivery's run in its row (#50): the run's outcome, or its state while it is
// still going; the row itself opens the run. A purged run (its id kept, the run itself gone with
// retention) says so instead of looking like a run to open.
import type { RunOutcome, RunStatus } from "@/api";
import { runTone } from "@/lib/tone";
import StatusPill from "@/components/StatusPill.vue";

defineProps<{ row: { run_id: string | null; run_status: RunStatus | null; run_outcome: RunOutcome | null } }>();
</script>

<template>
  <StatusPill v-if="row.run_id && row.run_status" :label="row.run_outcome ?? row.run_status" :tone="runTone(row.run_status, row.run_outcome)" />
  <span v-else-if="row.run_id" class="text-xs text-ink-faint">run purged</span>
  <span v-else class="text-xs text-ink-faint">—</span>
</template>
