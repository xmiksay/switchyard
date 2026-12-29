<script setup lang="ts">
// An agent's (or command's) params as a table (#51): name, type, default, required, pattern,
// description — what a caller may pass in `vars`.
import type { PackCommandParam } from "@/api";

defineProps<{ params: PackCommandParam[] }>();

function shown(v: unknown): string {
  return v === undefined ? "—" : typeof v === "string" ? v : JSON.stringify(v);
}
const th = "px-3 py-2 text-[11px] font-medium tracking-[0.1em] text-ink-faint uppercase";
</script>

<template>
  <p v-if="params.length === 0" class="text-xs text-ink-faint italic">no params</p>
  <div v-else class="overflow-x-auto border border-border">
    <table class="w-full border-collapse text-left text-sm">
      <thead>
        <tr class="border-b border-border bg-surface-raised">
          <th :class="th">name</th>
          <th :class="th">type</th>
          <th :class="th">default</th>
          <th :class="th">required</th>
          <th :class="th">pattern</th>
          <th :class="th">description</th>
        </tr>
      </thead>
      <tbody>
        <tr v-for="p in params" :key="p.name" class="border-b border-border last:border-b-0">
          <td class="px-3 py-2 font-mono text-ink">{{ p.name }}</td>
          <td class="px-3 py-2 text-ink-dim">
            {{ p.type }}
            <span v-if="p.enum_values?.length" class="block text-xs text-ink-faint">
              one of {{ p.enum_values.map(shown).join(", ") }}
            </span>
          </td>
          <td class="px-3 py-2 font-mono text-xs whitespace-pre-wrap text-ink-dim">{{ shown(p.default) }}</td>
          <td class="px-3 py-2 text-ink-dim">{{ p.required ? "yes" : "no" }}</td>
          <td class="px-3 py-2 font-mono text-xs text-ink-dim">{{ p.pattern ?? "—" }}</td>
          <td class="px-3 py-2 text-ink-dim">{{ p.description ?? "—" }}</td>
        </tr>
      </tbody>
    </table>
  </div>
</template>
