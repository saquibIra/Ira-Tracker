<?php

declare(strict_types=1);

use Illuminate\Database\Migrations\Migration;
use Illuminate\Database\Schema\Blueprint;
use Illuminate\Support\Facades\Schema;

/**
 * Time Pilot: the desktop app reports every few minutes that a running timer is still
 * running on that computer (`timepilot_seen_at`). When the reports stop (laptop closed,
 * shut down, offline) the scheduler ends the timer at the last report and notes when it
 * did (`timepilot_stale_stopped_at`), so the app can continue it if it was only offline.
 * Timers started on the website are never reported and never touched.
 */
return new class extends Migration
{
    public function up(): void
    {
        Schema::table('time_entries', function (Blueprint $table): void {
            $table->timestamp('timepilot_seen_at')->nullable();
            $table->timestamp('timepilot_stale_stopped_at')->nullable();
            $table->index(['end', 'timepilot_seen_at'], 'time_entries_timepilot_seen_index');
        });
    }

    public function down(): void
    {
        Schema::table('time_entries', function (Blueprint $table): void {
            $table->dropIndex('time_entries_timepilot_seen_index');
            $table->dropColumn(['timepilot_seen_at', 'timepilot_stale_stopped_at']);
        });
    }
};
