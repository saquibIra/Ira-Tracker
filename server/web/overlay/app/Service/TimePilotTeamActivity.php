<?php

declare(strict_types=1);

namespace App\Service;

use App\Enums\Role;
use App\Models\Member;
use App\Models\Organization;
use App\Models\TimeEntry;
use App\Models\User;
use Illuminate\Database\Eloquent\Builder;
use Illuminate\Support\Carbon;
use Illuminate\Support\Facades\DB;

/**
 * Time Pilot: the dashboard's Team Activity card (GET …/charts/latest-team-activity, patched in
 * ChartController). solidtime lists only the 4 most recently active people and no hours; HR
 * needs to see everyone. So: every member (placeholders aside), the people working now first,
 * then by their latest start, each with the time tracked today in the viewer's time zone.
 *
 * Same fields as solidtime's latestTeamActivity, plus `today_seconds`. A member who never
 * tracked time has no latest entry, so `time_entry_id` and `task_id` are null.
 */
class TimePilotTeamActivity
{
    public function __construct(private readonly TimezoneService $timezoneService) {}

    /**
     * @return array<int, array{member_id: string, name: string, description: string|null, time_entry_id: string|null, task_id: string|null, status: bool, today_seconds: int}>
     */
    public function forOrganization(Organization $organization, User $viewer): array
    {
        // Each member's latest entry, as solidtime does it.
        $latest = TimeEntry::query()
            ->select(DB::raw('distinct on (member_id) member_id, description, id, task_id, start, "end"'))
            ->whereBelongsTo($organization, 'organization')
            ->orderBy('member_id')
            ->orderBy('start', 'desc')
            ->get()
            ->keyBy('member_id');

        // Seconds tracked today: the part of each entry after the viewer's midnight, a running
        // timer up to now. Entries are stored in UTC.
        $now = Carbon::now()->utc();
        $midnight = Carbon::now($this->timezoneService->getTimezoneFromUser($viewer))->startOfDay()->utc();
        $today = TimeEntry::query()
            ->whereBelongsTo($organization, 'organization')
            ->where('start', '<', $now)
            ->where(fn (Builder $query) => $query->whereNull('end')->orWhere('end', '>', $midnight))
            ->groupBy('member_id')
            ->toBase()
            ->selectRaw(
                'member_id, sum(extract(epoch from (least(coalesce("end", ?), ?) - greatest(start, ?)))) as seconds',
                [$now, $now, $midnight]
            )
            ->pluck('seconds', 'member_id');

        $rows = [];
        $members = Member::query()
            ->whereBelongsTo($organization, 'organization')
            ->where('role', '!=', Role::Placeholder->value)
            ->with('user')
            ->get();
        foreach ($members as $member) {
            /** @var TimeEntry|null $entry */
            $entry = $latest->get($member->getKey());
            $rows[] = [
                'member_id' => $member->getKey(),
                'name' => $member->user->name,
                'description' => $entry?->description,
                'time_entry_id' => $entry?->getKey(),
                'task_id' => $entry?->task_id,
                'status' => $entry !== null && $entry->end === null,
                'today_seconds' => max(0, (int) round((float) ($today->get($member->getKey()) ?? 0))),
                'sort_start' => $entry?->start?->getTimestamp() ?? 0,
            ];
        }

        // Working first, then the most recent start, then by name.
        usort($rows, fn (array $a, array $b): int => [$b['status'], $b['sort_start'], $a['name']]
            <=> [$a['status'], $a['sort_start'], $b['name']]);

        return array_map(function (array $row): array {
            unset($row['sort_start']);

            return $row;
        }, $rows);
    }
}
