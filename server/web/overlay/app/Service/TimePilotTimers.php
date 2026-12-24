<?php

declare(strict_types=1);

namespace App\Service;

use Illuminate\Http\Request;
use Laravel\Passport\TransientToken;
use Symfony\Component\HttpKernel\Exception\HttpException;

/**
 * Time Pilot: timers run only in the desktop app, which starts and stops them by itself
 * (project owner, 24 Dec 2026). The website shows no start/stop controls (overlay
 * TimeTracker.vue, patches), and this refuses a running timer created from the website
 * anyway, so no timer can be left running in a browser tab.
 *
 * The website calls the API with its signed-in session (Passport's `laravel_token` cookie,
 * seen as a TransientToken); the desktop app with its own OAuth access token. Finished
 * entries (start and end) can still be added and edited on the website: admins correct
 * timesheets there. Off with TIMEPILOT_DESKTOP_ONLY_TIMERS=false.
 */
class TimePilotTimers
{
    public const MESSAGE = 'Timers are started and stopped automatically by the Time Pilot desktop app. '
        .'To log past work, add an entry with a start and an end.';

    public static function fromWebsite(Request $request): bool
    {
        return $request->user()?->token() instanceof TransientToken;
    }

    /**
     * @throws HttpException when a website session tries to start a running timer
     */
    public static function assertMayStart(Request $request): void
    {
        if ($request->input('end') === null
            && config('timepilot.desktop_only_timers', true)
            && self::fromWebsite($request)) {
            throw new HttpException(403, self::MESSAGE);
        }
    }
}
