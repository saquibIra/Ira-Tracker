<?php

declare(strict_types=1);

namespace App\Http\Controllers\Api\V1;

use App\Models\Organization;
use App\Models\TimeEntry;
use Illuminate\Auth\Access\AuthorizationException;
use Illuminate\Http\JsonResponse;
use Illuminate\Support\Carbon;
use Illuminate\Support\Facades\DB;
use Illuminate\Support\Facades\Log;

/**
 * Time Pilot: the desktop app reports that the person's running timer is still running on
 * their computer (every few minutes while it runs). See TimePilotStopStaleTimers.
 *
 * - Still running: the report is noted.
 * - Ended by the scheduler because reports had stopped, and not changed since: the app was
 *   only offline, so the timer continues (no time is lost).
 * - Ended any other way (on the website, by an admin): the app is told, so it stops too.
 */
class TimePilotTimeEntrySeenController extends Controller
{
    /**
     * @throws AuthorizationException
     */
    public function store(Organization $organization, TimeEntry $timeEntry): JsonResponse
    {
        $this->checkPermission($organization, 'time-entries:update:own');
        if ($timeEntry->organization_id !== $organization->getKey()
            || $timeEntry->member_id !== $this->member($organization)->getKey()) {
            throw new AuthorizationException('Not your time entry');
        }

        $result = DB::transaction(function () use ($timeEntry): array {
            /** @var TimeEntry $entry */
            $entry = TimeEntry::query()->lockForUpdate()->findOrFail($timeEntry->getKey());
            $now = Carbon::now();

            if ($entry->end === null) {
                // Only the report itself; the entry's own fields and updated_at stay as they are.
                TimeEntry::query()->whereKey($entry->getKey())->toBase()->update(['timepilot_seen_at' => $now]);

                return ['running' => true, 'end' => null, 'continued' => false];
            }

            $staleAt = $entry->getAttribute('timepilot_stale_stopped_at');
            $untouched = $staleAt !== null
                && $entry->updated_at !== null
                && $entry->updated_at->lte(Carbon::parse($staleAt)->addSeconds(5));
            $otherRunning = TimeEntry::query()
                ->where('member_id', $entry->member_id)
                ->whereNull('end')
                ->exists();
            if ($untouched && ! $otherRunning) {
                $entry->forceFill([
                    'end' => null,
                    'timepilot_seen_at' => $now,
                    'timepilot_stale_stopped_at' => null,
                ])->save();
                Log::info('Time Pilot: timer continued after the app was offline', ['time_entry' => $entry->getKey()]);

                return ['running' => true, 'end' => null, 'continued' => true];
            }

            return ['running' => false, 'end' => $entry->end->toIso8601ZuluString(), 'continued' => false];
        });

        return response()->json(['data' => $result]);
    }
}
