<script setup lang="ts">
// The param table an api_call or script detail view shows to make curation visible: which
// params a caller can set, and which are `fixed` — set by the definer, invisible to the model
// (`Param::is_model_visible` on the Rust side; `input_schema` skips a fixed param entirely).
import { computed } from "vue";
import type { PackParam, ParamLocation } from "@/api";
import { toYaml } from "@/lib/yaml";

const props = defineProps<{ params: PackParam[] }>();

const sorted = computed(() =>
  [...props.params].sort((a, b) => a.position - b.position).map((p) => ({ ...p, shown: display(valueOf(p)) })),
);

function locationLabel(loc: ParamLocation): string {
  if (typeof loc === "string") return loc;
  return `body:${loc.body}`;
}

/** The value a param is shown with: its fixed value, else its default. */
function valueOf(p: PackParam): unknown {
  return p.fixed !== undefined ? p.fixed : p.default;
}

/** A multi-line string reads as its text and a list or map as YAML, not one line of JSON with
 * `\n` escapes (#50); anything else is its JSON on one line, or a dash. */
function display(v: unknown): { block: boolean; text: string } {
  if (v === undefined) return { block: false, text: "—" };
  if (typeof v === "string" && v.includes("\n")) return { block: true, text: v };
  if (typeof v === "object" && v !== null && Object.keys(v).length > 0) return { block: true, text: toYaml(v).trimEnd() };
  return { block: false, text: JSON.stringify(v) };
}
</script>

<template>
  <p v-if="params.length === 0" class="text-xs text-ink-faint italic">no parameters</p>
  <div v-else class="overflow-x-auto border border-border">
    <table class="w-full border-collapse text-left text-sm">
      <thead>
        <tr class="border-b border-border bg-surface-raised">
          <th class="px-3 py-2 text-[11px] font-medium tracking-[0.1em] text-ink-faint uppercase">name</th>
          <th class="px-3 py-2 text-[11px] font-medium tracking-[0.1em] text-ink-faint uppercase">source</th>
          <th class="px-3 py-2 text-[11px] font-medium tracking-[0.1em] text-ink-faint uppercase">location</th>
          <th class="px-3 py-2 text-[11px] font-medium tracking-[0.1em] text-ink-faint uppercase">type</th>
          <th class="px-3 py-2 text-[11px] font-medium tracking-[0.1em] text-ink-faint uppercase">required</th>
          <th class="px-3 py-2 text-[11px] font-medium tracking-[0.1em] text-ink-faint uppercase">value</th>
          <th class="px-3 py-2 text-[11px] font-medium tracking-[0.1em] text-ink-faint uppercase">description</th>
        </tr>
      </thead>
      <tbody>
        <tr
          v-for="p in sorted"
          :key="p.name"
          class="border-b border-border last:border-b-0"
          :class="p.fixed !== undefined ? 'bg-write/5' : ''"
        >
          <td class="px-3 py-2 font-medium text-ink">{{ p.name }}</td>
          <td class="px-3 py-2">
            <span
              class="border px-1.5 py-0.5 text-[10px] tracking-wide uppercase"
              :class="p.fixed !== undefined ? 'border-write/40 text-write' : 'border-read/40 text-read'"
            >
              {{ p.fixed !== undefined ? "fixed" : "caller" }}
            </span>
          </td>
          <td class="px-3 py-2 text-ink-dim">{{ locationLabel(p.location) }}</td>
          <td class="px-3 py-2 text-ink-dim">{{ p.type }}</td>
          <td class="px-3 py-2 text-ink-dim">{{ p.required ? "yes" : "no" }}</td>
          <td class="px-3 py-2 font-mono text-xs text-ink-dim">
            <pre v-if="p.shown.block" class="whitespace-pre-wrap">{{ p.shown.text }}</pre>
            <template v-else>{{ p.shown.text }}</template>
            <span v-if="p.enum_values?.length" class="block text-ink-faint">
              one of {{ p.enum_values.map((v) => JSON.stringify(v)).join(", ") }}
            </span>
          </td>
          <td class="px-3 py-2 text-ink-dim">{{ p.description ?? "—" }}</td>
        </tr>
      </tbody>
    </table>
  </div>
</template>
