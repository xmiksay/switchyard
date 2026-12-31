<script setup lang="ts">
// The one nav every view must be reachable from — the brief's own gate against orphan routes.
// It holds the expiry report (#66) and the errors count (#67) for the app's life, so its badges
// refresh like every cached list: on each write and when the tab comes back. A section's errors
// badge is a link of its own to the filtered Errors page, laid over its row rather than inside
// the row's link (an `<a>` cannot hold another), so the label still opens the section. The agents
// row also carries its memories to review (#65): unread changes plus merged files (conflicts, which
// stay after their change is acknowledged) — a badge of its own, linking to the Memory page.
import { computed } from "vue";
import type { ErrorBadgeKind } from "@/api";
import { useErrorsStore } from "@/stores/errors";
import { useExpiringStore } from "@/stores/expiring";
import { useMemoryUnreadStore } from "@/stores/memoryUnread";
import { badgeLabel, badgeLink, badgeTitle } from "@/lib/errors";
import { toneClasses } from "@/lib/tone";

const expiring = useExpiringStore();
void expiring.fetch();
const errors = useErrorsStore();
void errors.fetch();
const memory = useMemoryUnreadStore();
void memory.fetch();

const badgeClass = "border px-1 text-[10px] leading-4 tabular-nums";
// A section badge is a link of its own: it shows where keyboard focus is.
const badgeLinkClass = "hover:underline focus-visible:underline focus-visible:outline-2 focus-visible:outline-offset-2 focus-visible:outline-current";

interface NavItem {
  to: string;
  label: string;
  /** The errors badge's kind, for a section whose objects can break or fail (#67). */
  errors?: ErrorBadgeKind;
  /** Carries the unread memory changes badge (#65). */
  memory?: boolean;
}

const memoryBadge = computed(() => memory.total + memory.conflicts);
const memoryTitle = computed(
  () => `${memory.total} unread memory changes, ${memory.conflicts} conflict${memory.conflicts === 1 ? "" : "s"}`,
);
const kindBadge = (item: NavItem): number => (item.errors ? errors.kindBadges[item.errors] : 0);

const groups: { heading: string; items: NavItem[] }[] = [
  {
    heading: "definitions",
    items: [
      { to: "/services", label: "services", errors: "service" },
      { to: "/instances", label: "instances", errors: "instance" },
      { to: "/authorizations", label: "authorizations" },
      { to: "/external-apps", label: "external apps" },
      { to: "/api-calls", label: "api calls", errors: "api_call" },
      { to: "/scripts", label: "scripts", errors: "script" },
      { to: "/commands", label: "commands", errors: "command" },
      { to: "/agents", label: "agents", errors: "agent", memory: true },
      { to: "/skills", label: "skills", errors: "skill" },
      { to: "/endpoints", label: "endpoints", errors: "endpoint" },
      { to: "/plugins", label: "plugins" },
      { to: "/tags", label: "tags" },
    ],
  },
  {
    heading: "triggers",
    items: [
      { to: "/hooks", label: "hooks", errors: "hook" },
      { to: "/schedules", label: "schedules", errors: "schedule" },
    ],
  },
  {
    heading: "activity",
    items: [
      { to: "/changes", label: "changes" },
      { to: "/runs", label: "runs" },
      { to: "/errors", label: "errors" },
      { to: "/memory", label: "memory" },
      { to: "/state", label: "state" },
    ],
  },
  {
    heading: "account",
    items: [
      { to: "/tokens", label: "tokens" },
      { to: "/expiring", label: "expiring" },
      { to: "/runners", label: "runners", errors: "runner" },
      { to: "/vars", label: "variables" },
      { to: "/mcp-clients", label: "delegation" },
    ],
  },
  {
    heading: "system",
    items: [{ to: "/health", label: "health" }],
  },
];
</script>

<template>
  <nav class="flex h-full w-48 shrink-0 flex-col gap-6 border-r border-border bg-surface px-3 py-5">
    <RouterLink to="/" class="px-1 text-sm font-semibold tracking-[0.15em] text-ink uppercase">
      switchyard
    </RouterLink>
    <div v-for="group in groups" :key="group.heading" class="flex flex-col gap-1">
      <div class="px-1 text-[10px] tracking-[0.2em] text-ink-faint uppercase">{{ group.heading }}</div>
      <div v-for="item in group.items" :key="item.to" class="relative">
        <RouterLink
          :to="item.to"
          class="block px-2 py-1.5 text-sm text-ink-dim hover:bg-surface-raised hover:text-ink"
          active-class="!bg-surface-raised !text-read"
        >
          <span class="flex items-center gap-1">
            <span class="mr-auto">{{ item.label }}</span>
            <span
              v-if="item.to === '/errors' && errors.badge > 0"
              :class="[badgeClass, toneClasses('error')]"
              :title="badgeTitle(errors.counts)"
            >{{ errors.badge }}<span class="sr-only"> errors</span></span>
            <template v-if="item.to === '/expiring'">
              <span
                v-if="expiring.badges.week > 0"
                :class="[badgeClass, toneClasses('error')]"
                :title="`${expiring.badges.week} expired or expiring within 7 days`"
              >{{ expiring.badges.week }}<span class="sr-only"> within 7 days</span></span>
              <span
                v-if="expiring.badges.month > 0"
                :class="[badgeClass, toneClasses('partial')]"
                :title="`${expiring.badges.month} expired or expiring within 30 days`"
              >{{ expiring.badges.month }}<span class="sr-only"> within 30 days</span></span>
            </template>
          </span>
        </RouterLink>
        <span v-if="item.memory || item.errors" class="absolute top-1/2 right-2 flex -translate-y-1/2 gap-1">
          <RouterLink
            v-if="item.memory && memoryBadge > 0"
            to="/memory"
            :class="[badgeClass, toneClasses('read'), badgeLinkClass]"
            :title="memoryTitle"
            :aria-label="memoryTitle"
          >{{ memoryBadge }}</RouterLink>
          <RouterLink
            v-if="item.errors && kindBadge(item) > 0"
            :to="badgeLink(item.errors, errors.counts.kinds[item.errors])"
            :class="[badgeClass, toneClasses('error'), badgeLinkClass]"
            :title="badgeTitle(errors.counts.kinds[item.errors])"
            :aria-label="badgeLabel(kindBadge(item), item.label)"
          >{{ kindBadge(item) }}</RouterLink>
        </span>
      </div>
    </div>
  </nav>
</template>
