<?php

declare(strict_types=1);

namespace App\Console\Commands;

use App\Models\TimeEntry;
use Illuminate\Console\Command;
use Illuminate\Support\Carbon;
use Illuminate\Support\Facades\Log;

/**
 * Time Pilot safety net: a timer whose desktop app stopped reporting (laptop closed or
 * shut down, app quit without network, crash) is ended at the app's last report, so it
 * does not keep counting on the website. Runs every five minutes (app/Console/Kernel.php).
 * Timers started on the website have no reports and are left alone.
 */
class TimePilotStopStaleTimers extends Command
{
    protected $signature = 'timepilot:stop-stale-timers
        {--minutes= : Silence after which a timer is ended (default: config timepilot.stale_timer_minutes)}';

    protected $description = 'End running timers whose Time Pilot desktop app has stopped reporting';

    public function handle(): int
    {
        $minutes = max(1, (int) ($this->option('minutes') ?? config('timepilot.stale_timer_minutes', 20)));
        $cutoff = Carbon::now()->subMinutes($minutes);
        $stopped = 0;

        // Running timers are few (at most one per person), so load them at once.
        TimeEntry::query()
            ->whereNull('end')
            ->whereNotNull('timepilot_seen_at')
            ->where('timepilot_seen_at', '<', $cutoff)
            ->get()
            ->each(function (TimeEntry $entry) use (&$stopped): void {
                $seen = Carbon::parse($entry->getAttribute('timepilot_seen_at'));
                $end = $seen->greaterThan($entry->start) ? $seen : $entry->start->copy()->addSecond();
                $entry->forceFill(['end' => $end, 'timepilot_stale_stopped_at' => Carbon::now()])->save();
                $stopped++;
                Log::info('Time Pilot: ended a timer whose desktop app stopped reporting', [
                    'time_entry' => $entry->getKey(),
                    'member' => $entry->member_id,
                    'end' => $end->toIso8601ZuluString(),
                ]);
            });

        $this->info("Ended {$stopped} timer(s) silent for more than {$minutes} minutes.");

        return self::SUCCESS;
    }
}
