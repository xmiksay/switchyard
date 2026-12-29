<script setup lang="ts">
// The server's marker on a recorded input (#51) as a muted badge: a value hidden because it held
// a secret, a text cut at 64 KiB, a script-state variable shown by name only, or a masked `***`.
import { MARKER_LABELS } from "@/lib/runInputs";
import type { InputMarker } from "@/lib/runInputs";

defineProps<{ marker: InputMarker }>();
</script>

<template>
  <span class="inline-block border border-border px-1 font-sans text-[10px] text-ink-faint italic" :data-marker="marker">{{
    MARKER_LABELS[marker]
  }}</span>
</template>
