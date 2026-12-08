<script setup lang="ts">
// Time Pilot: Reporting → Team. Who worked which day, for how long, and how much of it was
// active or idle; per person and per day, with CSV downloads that open in Excel. The numbers
// come from the Autotrack service's team report (/autotrack/v1/admin/team), called with this
// signed-in session: hours from the timesheets, active and idle time from the desktop app.
import axios from 'axios';
import { computed, ref } from 'vue';
import { useQuery } from '@tanstack/vue-query';
import { useSessionStorage } from '@vueuse/core';
import { ArrowDownTrayIcon, ChartBarIcon } from '@heroicons/vue/20/solid';
import AppLayout from '@/Layouts/AppLayout.vue';
import MainContainer from '@/packages/ui/src/MainContainer.vue';
import PageTitle from '@/Components/Common/PageTitle.vue';
import ReportingTabNavbar from '@/Components/Common/Reporting/ReportingTabNavbar.vue';
import DateRangePicker from '@/packages/ui/src/Input/DateRangePicker.vue';
import { SecondaryButton } from '@/packages/ui/src';
import {
    Table,
    TableBody,
    TableCell,
    TableHead,
    TableHeader,
    TableRow,
} from '@/Components/ui/table';
import {
    formatHumanReadableDuration,
    getDayJsInstance,
    getLocalizedDateFromTimestamp,
    getLocalizedDayJs,
} from '@/packages/ui/src/utils/time';
import { getCurrentOrganizationId } from '@/utils/useUser';
import { canUpdateOrganization } from '@/utils/permissions';

interface Totals {
    tracked_secs: number;
    measured_secs: number;
    active_secs: number;
    idle_secs: number;
    activity_pct: number | null;
}
interface PersonRow extends Totals {
    member_id: string;
    name: string;
    email: string;
    days_worked: number;
    average_secs: number;
    days_submitted: number;
}
interface DayRow extends Totals {
    day: string;
    member_id: string;
    name: string;
    email: string;
    submitted_at: string | null;
}
interface TeamReport {
    start: string;
    end: string;
    timezone: string;
    people: PersonRow[];
    days: DayRow[];
}

const REPORT_URL = '/autotrack/v1/admin/team';

// The same date range as the other Reporting tabs.
const startDate = useSessionStorage<string>(
    'reporting-start-date',
    getLocalizedDayJs(getDayJsInstance()().format()).subtract(13, 'd').format()
);
const endDate = useSessionStorage<string>(
    'reporting-end-date',
    getLocalizedDayJs(getDayJsInstance()().format()).format()
);
const range = computed(() => ({
    start: getLocalizedDateFromTimestamp(startDate.value),
    end: getLocalizedDateFromTimestamp(endDate.value),
}));
const headers = () => ({
    'X-TimePilot-Org': getCurrentOrganizationId() ?? '',
    Accept: 'application/json',
});

const allowed = canUpdateOrganization();
const { data, isLoading, error } = useQuery({
    queryKey: computed(() => [
        'timepilot-team',
        getCurrentOrganizationId(),
        range.value.start,
        range.value.end,
    ]),
    enabled: computed(() => allowed && !!getCurrentOrganizationId()),
    queryFn: async () =>
        (await axios.get<TeamReport>(REPORT_URL, { params: range.value, headers: headers() }))
            .data,
    staleTime: 1000 * 30,
    retry: false,
});

const errorText = computed(() => {
    if (!error.value) return '';
    const detail = (error.value as { response?: { data?: { detail?: unknown } } }).response?.data
        ?.detail;
    return typeof detail === 'string' ? detail : 'The team report could not be loaded.';
});

const duration = (secs: number) => formatHumanReadableDuration(secs);
const measured = (row: Totals, secs: number) => (row.measured_secs > 0 ? duration(secs) : '—');
const percent = (p: number | null) => (p === null ? '—' : `${p}%`);

const downloading = ref<'' | 'people' | 'days'>('');
const downloadError = ref('');
async function download(view: 'people' | 'days') {
    downloading.value = view;
    downloadError.value = '';
    try {
        const response = await axios.get(REPORT_URL, {
            params: { ...range.value, format: `csv-${view}` },
            headers: headers(),
            responseType: 'blob',
        });
        const url = window.URL.createObjectURL(response.data);
        const link = document.createElement('a');
        link.href = url;
        link.download = `time-pilot-${view}-${range.value.start}-to-${range.value.end}.csv`;
        document.body.append(link);
        link.click();
        link.remove();
        setTimeout(() => window.URL.revokeObjectURL(url), 10_000);
    } catch {
        downloadError.value = 'The download did not work. Try a shorter date range.';
    } finally {
        downloading.value = '';
    }
}
</script>

<template>
    <AppLayout title="Reporting" data-testid="reporting_team_view" class="overflow-hidden">
        <MainContainer
            class="h-14 sm:h-16 border-b border-default-background-separator flex flex-wrap gap-y-3 justify-between items-center">
            <div class="flex items-center space-x-3 sm:space-x-6">
                <PageTitle :icon="ChartBarIcon" title="Reporting"></PageTitle>
                <ReportingTabNavbar active="team" class="hidden sm:flex"></ReportingTabNavbar>
            </div>
            <div v-if="allowed" class="flex items-center gap-2">
                <SecondaryButton
                    :icon="ArrowDownTrayIcon"
                    :loading="downloading === 'people'"
                    :disabled="!data"
                    data-testid="team_export_people"
                    @click="download('people')">
                    Per person (CSV)
                </SecondaryButton>
                <SecondaryButton
                    :icon="ArrowDownTrayIcon"
                    :loading="downloading === 'days'"
                    :disabled="!data"
                    data-testid="team_export_days"
                    @click="download('days')">
                    Per day (CSV)
                </SecondaryButton>
            </div>
        </MainContainer>
        <MainContainer class="sm:hidden py-2 border-b border-default-background-separator">
            <ReportingTabNavbar active="team"></ReportingTabNavbar>
        </MainContainer>

        <MainContainer
            class="py-2.5 border-b border-default-background-separator flex flex-wrap items-center justify-between gap-3">
            <p class="text-xs text-text-tertiary max-w-3xl">
                Hours come from the timesheets. Active and idle time are measured by the Time
                Pilot desktop app (version 0.3.5 or later) as time with and without keyboard or
                mouse use, never what was typed.
                <span v-if="data">Days are in your time zone ({{ data.timezone }}).</span>
            </p>
            <DateRangePicker v-model:start="startDate" v-model:end="endDate" />
        </MainContainer>

        <MainContainer class="py-5 space-y-8">
            <p v-if="!allowed" class="text-sm text-text-secondary">
                Only organization owners and admins can see the team report.
            </p>
            <p v-else-if="isLoading" class="text-sm text-text-secondary">Loading…</p>
            <p v-else-if="errorText" class="text-sm text-red-500" data-testid="team_error">
                {{ errorText }}
            </p>
            <template v-else-if="data">
                <p v-if="downloadError" class="text-sm text-red-500">{{ downloadError }}</p>
                <section>
                    <h2 class="text-sm font-semibold text-text-primary pb-2">Per person</h2>
                    <Table data-testid="team_people">
                        <TableHeader>
                            <TableRow>
                                <TableHead>Person</TableHead>
                                <TableHead class="text-right">Days worked</TableHead>
                                <TableHead class="text-right">Tracked</TableHead>
                                <TableHead class="text-right">Avg per day</TableHead>
                                <TableHead class="text-right">Active</TableHead>
                                <TableHead class="text-right">Idle</TableHead>
                                <TableHead class="text-right">Activity</TableHead>
                                <TableHead class="text-right">Days submitted</TableHead>
                            </TableRow>
                        </TableHeader>
                        <TableBody>
                            <TableRow
                                v-for="p in data.people"
                                :key="p.member_id"
                                :class="p.days_worked ? '' : 'text-text-tertiary'">
                                <TableCell>
                                    <div class="font-medium">{{ p.name || p.member_id }}</div>
                                    <div class="text-xs text-text-tertiary">{{ p.email }}</div>
                                </TableCell>
                                <TableCell class="text-right">{{ p.days_worked }}</TableCell>
                                <TableCell class="text-right">{{ duration(p.tracked_secs) }}</TableCell>
                                <TableCell class="text-right">
                                    {{ p.days_worked ? duration(p.average_secs) : '—' }}
                                </TableCell>
                                <TableCell class="text-right">{{ measured(p, p.active_secs) }}</TableCell>
                                <TableCell class="text-right">{{ measured(p, p.idle_secs) }}</TableCell>
                                <TableCell class="text-right">{{ percent(p.activity_pct) }}</TableCell>
                                <TableCell class="text-right">{{ p.days_submitted }}</TableCell>
                            </TableRow>
                        </TableBody>
                    </Table>
                </section>

                <section>
                    <h2 class="text-sm font-semibold text-text-primary pb-2">Per day</h2>
                    <Table data-testid="team_days">
                        <TableHeader>
                            <TableRow>
                                <TableHead>Date</TableHead>
                                <TableHead>Person</TableHead>
                                <TableHead class="text-right">Tracked</TableHead>
                                <TableHead class="text-right">Active</TableHead>
                                <TableHead class="text-right">Idle</TableHead>
                                <TableHead class="text-right">Activity</TableHead>
                                <TableHead class="text-right">Submitted</TableHead>
                            </TableRow>
                        </TableHeader>
                        <TableBody>
                            <TableRow v-for="d in data.days" :key="`${d.day}-${d.member_id}`">
                                <TableCell>{{ d.day }}</TableCell>
                                <TableCell>{{ d.name || d.member_id }}</TableCell>
                                <TableCell class="text-right">{{ duration(d.tracked_secs) }}</TableCell>
                                <TableCell class="text-right">{{ measured(d, d.active_secs) }}</TableCell>
                                <TableCell class="text-right">{{ measured(d, d.idle_secs) }}</TableCell>
                                <TableCell class="text-right">{{ percent(d.activity_pct) }}</TableCell>
                                <TableCell class="text-right">
                                    {{ d.submitted_at ? new Date(d.submitted_at).toLocaleString() : 'Not yet' }}
                                </TableCell>
                            </TableRow>
                            <TableRow v-if="data.days.length === 0">
                                <TableCell colspan="7" class="text-text-tertiary">
                                    Nobody tracked time in this period.
                                </TableCell>
                            </TableRow>
                        </TableBody>
                    </Table>
                </section>
            </template>
        </MainContainer>
    </AppLayout>
</template>
