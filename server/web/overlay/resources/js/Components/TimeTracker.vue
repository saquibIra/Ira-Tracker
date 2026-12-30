<script setup lang="ts">
// Time Pilot: time is tracked only by the desktop app, automatically (project owner,
// 24 Dec 2026). This replaces solidtime's timer bar (start/stop, manual entry, breaks) on
// the Dashboard and Time pages with a read-only card; the server refuses timers started on
// the website (TimePilotTimers). It keeps the bar's other duties: load the running entry,
// tick the live clock (the sidebar's "Current Timer" uses it) and tell the page when the
// running state changes, so the dashboard refreshes. The clock is the current block only
// (one project since the last switch or break), not the day's total (HR asked why it
// differed from Team Activity's "Today", 30 Dec 2026), so the card says so.
import { ClockIcon } from '@heroicons/vue/20/solid';
import CardTitle from '@/packages/ui/src/CardTitle.vue';
import { usePage } from '@inertiajs/vue3';
import { type User } from '@/types/models';
import { computed, onMounted, onUnmounted, watch } from 'vue';
import { storeToRefs } from 'pinia';
import { getDayJsInstance, formatDuration, formatTime } from '@/packages/ui/src/utils/time';
import { useCurrentTimeEntryStore } from '@/utils/useCurrentTimeEntry';
import { useProjectsQuery } from '@/utils/useProjectsQuery';

const page = usePage<{
    auth: {
        user: User;
    };
}>();
const dayjs = getDayJsInstance();

const store = useCurrentTimeEntryStore();
const { currentTimeEntry, isActive, now } = storeToRefs(store);
const { projects } = useProjectsQuery();

const emit = defineEmits<{
    change: [];
}>();

watch(isActive, () => {
    if (isActive.value) {
        store.startLiveTimer();
    } else {
        store.stopLiveTimer();
    }
    emit('change');
});

onMounted(async () => {
    if (page.props.auth.user.current_team_id) {
        await store.fetchCurrentTimeEntry();
        now.value = dayjs().utc();
        if (isActive.value) {
            store.startLiveTimer();
        }
    }
});

onUnmounted(() => store.stopLiveTimer());

const projectName = computed(() => {
    const id = currentTimeEntry.value.project_id;
    if (!id) {
        return 'Needs review (no project yet)';
    }
    return projects.value.find((p) => p.id === id)?.name ?? 'A project';
});

const since = computed(() =>
    isActive.value && currentTimeEntry.value.start ? formatTime(currentTimeEntry.value.start) : ''
);

const elapsed = computed(() => {
    if (!isActive.value || !currentTimeEntry.value.start || !now.value) {
        return '';
    }
    return formatDuration(Math.max(0, now.value.diff(dayjs(currentTimeEntry.value.start), 's')));
});
</script>

<template>
    <CardTitle title="Time Tracker" :icon="ClockIcon"></CardTitle>
    <div class="pt-1.5 flex flex-col gap-1" data-testid="timepilot_auto_timer">
        <div v-if="isActive" class="flex items-center gap-2 text-text-primary">
            <span class="inline-block w-2.5 h-2.5 rounded-full bg-accent-400"></span>
            <span class="font-medium">Tracking now: {{ projectName }}</span>
            <span class="text-text-secondary tabular-nums">{{ elapsed }}</span>
            <span class="text-sm text-text-tertiary">this block, since {{ since }}</span>
        </div>
        <div v-else class="text-text-primary font-medium">Not tracking right now</div>
        <p class="text-sm text-text-secondary">
            Time is tracked automatically by the Time Pilot desktop app: it starts when you work
            and stops when you are away. The clock shows the current block (one project since
            the last switch or break); today's total is under Last 7 Days and in Reporting. Fix
            projects and times in the app's day review.
            <a href="/download/" class="text-accent-300 hover:underline">Get the desktop app</a>
        </p>
    </div>
</template>
