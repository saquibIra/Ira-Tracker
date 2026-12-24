/**
 * The whole Time Pilot onboarding, as people do it (email is off, so links are copied):
 * Super Admin -> organization + admin link -> admin sets a password -> project and
 * employee invitation link -> employee sets a password -> desktop app signs in through the
 * browser (OAuth 2.0 + PKCE) and reaches the Autotrack service -> a forgotten password is
 * reset with a link from the Super Admin.
 */
import { test, expect, type Page, type BrowserContext } from '@playwright/test';
import { createHash, randomBytes } from 'node:crypto';
import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';

const run = Date.now().toString(36);
const ORG = `Acme ${run}`;
const ADMIN_EMAIL = `tp-admin-${run}@example.com`;
const EMPLOYEE_EMAIL = `tp-employee-${run}@example.com`;
const PENDING_EMAIL = `tp-pending-${run}@example.com`;
const PASSWORD = `Pilot-${run}-Runway!9`;
const NEW_PASSWORD = `Pilot-${run}-Glide!7`;
const PROJECT = `Website Redesign ${run}`;
const AUTOTRACK = process.env.TP_AUTOTRACK_URL ?? 'http://localhost:8010';
const SCOPES = 'create read update delete';
const CLIPBOARD = ['clipboard-read', 'clipboard-write'];

type State = Awaited<ReturnType<BrowserContext['storageState']>>;
let welcomeLink = '';
let inviteLink = '';
let pendingLinkApi = ''; // the link endpoint of an invitation nobody accepts
let superAdminState: State;
let adminState: State;
let employeeState: State;
let employeeOrgId = '';
let employeeMemberId = '';

test.describe.configure({ mode: 'serial' });

const b64url = (b: Buffer) => b.toString('base64url');

/** What the desktop app does: listen on 127.0.0.1 (random port) for the browser to return. */
async function loopback() {
    let resolve!: (u: URL) => void;
    const returned = new Promise<URL>((r) => (resolve = r));
    const server = createServer((req, res) => {
        const url = new URL(req.url ?? '/', 'http://127.0.0.1');
        res.writeHead(200, { 'Content-Type': 'text/plain' }).end('signed in');
        if (url.pathname === '/callback') resolve(url);
    });
    await new Promise<void>((r) => server.listen(0, '127.0.0.1', r));
    const port = (server.address() as AddressInfo).port;
    return { redirect: `http://127.0.0.1:${port}/callback`, returned, close: () => server.close() };
}

/** Browser sign-in of the desktop client for a signed-in browser context; returns code and verifier. */
async function desktopAuthorize(ctx: BrowserContext, clientId: string) {
    const verifier = b64url(randomBytes(48));
    const state = b64url(randomBytes(16));
    const lb = await loopback();
    const page = await ctx.newPage();
    const query = new URLSearchParams({
        response_type: 'code',
        client_id: clientId,
        redirect_uri: lb.redirect,
        scope: SCOPES,
        state,
        code_challenge: b64url(createHash('sha256').update(verifier).digest()),
        code_challenge_method: 'S256',
    });
    await page.goto(`/oauth/authorize?${query}`);
    // Time Pilot's own app skips the consent screen: the browser comes straight back.
    const url = await lb.returned;
    lb.close();
    expect(url.searchParams.get('state')).toBe(state);
    const code = url.searchParams.get('code');
    expect(code).toBeTruthy();
    return { code: code!, verifier, redirect: lb.redirect };
}

/** The link shown in the Super Admin's "Password link" dialog. */
async function passwordLinkFromDialog(page: Page): Promise<string> {
    const input = page.getByTestId('password-link');
    await expect(input).toHaveValue(/\/welcome\//);
    return input.inputValue();
}

async function logIn(page: Page, email: string, password: string) {
    await page.goto('/login');
    await page.getByLabel('Email').fill(email);
    await page.getByLabel('Password').fill(password);
    await page.getByRole('button', { name: 'Log in' }).click();
    await page.waitForURL((url) => !url.pathname.startsWith('/login'));
}

test('sign-in page is Time Pilot and public sign-up is closed', async ({ page, request }) => {
    await page.goto('/login');
    await expect(page).toHaveTitle(/Time Pilot/);
    await expect(page.getByText('Time tracking that keeps up with your team.')).toBeVisible();
    await expect(page.getByText("Ask your organization's admin for an invitation")).toBeVisible();
    // No email: a forgotten password is reset with a link from the admin.
    await expect(page.getByText('Forgot your password? Ask your admin.')).toBeVisible();
    expect(await page.locator('body').innerText()).not.toMatch(/solidtime/i);
    const register = await request.get('/register', { maxRedirects: 0 });
    expect(register.status()).not.toBe(200);
    const source = await request.get('/source', { maxRedirects: 0 });
    expect(source.status()).toBe(302);
    expect(source.headers()['location']).toContain('github.com');
});

test('Super Admin creates an organization and gets the admin link', async ({ browser }) => {
    const email = process.env.TP_SUPERADMIN_EMAIL;
    const password = process.env.TP_SUPERADMIN_PASSWORD;
    test.skip(!email || !password, 'set TP_SUPERADMIN_EMAIL and TP_SUPERADMIN_PASSWORD');
    const ctx = await browser.newContext({ permissions: CLIPBOARD });
    const page = await ctx.newPage();
    await logIn(page, email!, password!);
    await page.goto('/admin/organizations');
    // Email is off: nothing offers to send one.
    await expect(page.getByRole('button', { name: 'Resend admin email' })).toHaveCount(0);
    await page.getByRole('button', { name: 'New organization' }).click();
    await page.getByLabel('Organization name').fill(ORG);
    await page.getByLabel('Admin name').fill('Alice Admin');
    await page.getByLabel('Admin email').fill(ADMIN_EMAIL);
    await page.getByRole('button', { name: 'Create organization' }).click();
    await expect(page.getByText('Organization created')).toBeVisible();
    // The link to send to the admin opens right away, with a copy button.
    await expect(page.getByRole('heading', { name: 'Password link for Alice Admin' })).toBeVisible();
    await expect(page.getByText(`Send this link to ${ADMIN_EMAIL} yourself`)).toBeVisible();
    welcomeLink = await passwordLinkFromDialog(page);
    await page.getByRole('button', { name: 'Copy', exact: true }).click();
    expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(welcomeLink);
    await page.getByRole('button', { name: 'Done' }).click();
    superAdminState = await ctx.storageState();
    await ctx.close();
});

test('the admin sets a password from the link, once', async ({ browser }) => {
    test.skip(!welcomeLink, 'needs the previous step');
    const ctx = await browser.newContext();
    const page = await ctx.newPage();
    await page.goto(welcomeLink);
    await expect(page.getByRole('heading', { name: 'Welcome to Time Pilot' })).toBeVisible();
    await expect(page.getByText(`You are the admin of ${ORG}`)).toBeVisible();
    await page.getByLabel('Password', { exact: true }).fill(PASSWORD);
    await page.getByLabel('Confirm password').fill(PASSWORD);
    await page.getByRole('button', { name: 'Set password and continue' }).click();
    await expect(page).toHaveURL(/\/dashboard/);
    await expect(page.getByText('Your organization is ready')).toBeVisible();
    adminState = await ctx.storageState();
    await ctx.close();

    // The link stops working once the password is set.
    const guest = await browser.newContext();
    const again = await guest.newPage();
    await again.goto(welcomeLink);
    await expect(again).toHaveURL(/\/login/);
    await expect(again.getByText('This link has already been used')).toBeVisible();
    // A tampered link is refused.
    const tampered = await again.request.get(welcomeLink.replace(/signature=[0-9a-f]{4}/, 'signature=0000'));
    expect(tampered.status()).toBe(403);
    await guest.close();
});

test('the admin creates a project and invites an employee', async ({ browser }) => {
    test.skip(!adminState, 'needs the previous step');
    const ctx = await browser.newContext({ storageState: adminState, permissions: CLIPBOARD });
    const page = await ctx.newPage();
    await page.goto('/projects');
    await page.getByRole('button', { name: 'Create Project' }).first().click();
    await page.getByLabel('Project name').fill(PROJECT);
    await page.getByRole('button', { name: 'Create Project' }).last().click();
    await expect(page.getByText(PROJECT).first()).toBeVisible();

    await page.goto('/members');
    await page.getByRole('button', { name: 'Invite member' }).click();
    await page.getByPlaceholder('Member Email').fill(EMPLOYEE_EMAIL);
    await page.getByRole('button', { name: /^Employee/ }).click();
    await page.getByRole('button', { name: 'Invite Member' }).last().click();
    // The link to share opens right after inviting.
    await expect(page.getByText(`Send this link to ${EMPLOYEE_EMAIL}`)).toBeVisible();
    const shown = page.getByTestId('invite_link');
    await expect(shown).toHaveValue(/\/organization-invitations\//);
    inviteLink = await shown.inputValue();
    await page.getByTestId('invite_link_copy').click();
    await expect(page.getByTestId('invite_link_copy')).toHaveText('Copied');
    expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(inviteLink);
    await page.getByRole('button', { name: 'Done' }).click();

    // A second invitation stays pending.
    await page.getByRole('button', { name: 'Invite member' }).click();
    await page.getByPlaceholder('Member Email').fill(PENDING_EMAIL);
    await page.getByRole('button', { name: /^Employee/ }).click();
    await page.getByRole('button', { name: 'Invite Member' }).last().click();
    await expect(page.getByText(`Send this link to ${PENDING_EMAIL}`)).toBeVisible();
    await expect(page.getByTestId('invite_link')).toHaveValue(/\/organization-invitations\//);
    await page.getByRole('button', { name: 'Done' }).click();
    await expect(page.getByTestId('invite_link')).toBeHidden();
    // The list on screen shows the new invitation without reloading the page.
    await expect(page.getByText(PENDING_EMAIL, { exact: true })).toBeVisible();

    // Later: Invitations tab -> the invitation's menu -> Copy invite link (newest first).
    await page.getByRole('tab', { name: 'Invitations' }).click();
    await page.getByRole('button', { name: 'Actions for the invitation' }).first().click();
    await expect(page.getByRole('menuitem', { name: 'Resend Invitation' })).toHaveCount(0);
    const linkResponse = page.waitForResponse((r) => /\/invitations\/[^/]+\/link$/.test(new URL(r.url()).pathname));
    await page.getByRole('menuitem', { name: 'Copy invite link' }).click();
    pendingLinkApi = new URL((await linkResponse).url()).pathname;
    await expect(page.getByText(`Send this link to ${PENDING_EMAIL}`)).toBeVisible();
    await expect(page.getByTestId('invite_link')).toHaveValue(/\/organization-invitations\//);
    await page.getByRole('button', { name: 'Done' }).click();
    await ctx.close();
});

test('the employee joins by setting a password', async ({ browser }) => {
    test.skip(!inviteLink, 'needs the previous step');
    const ctx = await browser.newContext();
    const page = await ctx.newPage();
    await page.goto(inviteLink);
    await expect(page.getByRole('heading', { name: `Join ${ORG}` })).toBeVisible();
    await expect(page.locator('#email')).toHaveValue(EMPLOYEE_EMAIL);
    await page.getByLabel('Your name').fill('Bob Builder');
    await page.getByLabel('Password', { exact: true }).fill(PASSWORD);
    await page.getByLabel('Confirm password').fill(PASSWORD);
    await page.getByRole('button', { name: `Join ${ORG}` }).click();
    await expect(page).toHaveURL(/\/dashboard/);
    await expect(page.getByText(`Welcome to ${ORG}`)).toBeVisible();
    employeeState = await ctx.storageState();
    await ctx.close();
});

test('the desktop app signs in through the browser; a stolen code is useless', async ({ browser, request }) => {
    test.skip(!employeeState, 'needs the previous step');
    const info = await (await request.get(`${AUTOTRACK}/v1/client`)).json();
    expect(info.desktop_client_id).toBeTruthy();
    const ctx = await browser.newContext({ storageState: employeeState });
    const { code, redirect } = await desktopAuthorize(ctx, info.desktop_client_id);
    await ctx.close();
    // Without the app's PKCE verifier the code cannot be exchanged.
    const stolen = await request.post('/oauth/token', {
        form: {
            grant_type: 'authorization_code',
            client_id: info.desktop_client_id,
            redirect_uri: redirect,
            code_verifier: b64url(randomBytes(48)),
            code,
        },
    });
    expect(stolen.status()).toBe(400);
});

test('desktop tokens: exchange, short lifetime, refresh, API and Autotrack access', async ({ browser, request }) => {
    test.skip(!employeeState, 'needs the previous step');
    const info = await (await request.get(`${AUTOTRACK}/v1/client`)).json();
    const ctx = await browser.newContext({ storageState: employeeState });
    const { code, verifier, redirect } = await desktopAuthorize(ctx, info.desktop_client_id);
    await ctx.close();

    const tok = await request.post('/oauth/token', {
        form: { grant_type: 'authorization_code', client_id: info.desktop_client_id, redirect_uri: redirect, code_verifier: verifier, code },
    });
    expect(tok.ok()).toBeTruthy();
    const t = await tok.json();
    expect(t.expires_in).toBeLessThanOrEqual(12 * 3600);
    expect(t.refresh_token).toBeTruthy();

    const auth = { Authorization: `Bearer ${t.access_token}`, Accept: 'application/json' };
    const memberships = (await (await request.get('/api/v1/users/me/memberships', { headers: auth })).json()).data;
    // Invited people belong only to the organization that invited them.
    expect(memberships).toHaveLength(1);
    expect(memberships[0].organization.name).toBe(ORG);
    expect(memberships[0].role).toBe('employee');
    const orgId = memberships[0].organization.id;

    const projects = (await (await request.get(`/api/v1/organizations/${orgId}/projects`, { headers: auth })).json()).data;
    expect(projects.map((p: { name: string }) => p.name)).toContain(PROJECT);

    // Invitation links are for admins: an employee is refused, a stranger must sign in.
    expect(pendingLinkApi).toContain(`/api/v1/organizations/${orgId}/invitations/`);
    expect((await request.get(pendingLinkApi, { headers: auth })).status()).toBe(403);
    expect((await request.get(pendingLinkApi, { headers: { Accept: 'application/json' } })).status()).toBe(401);

    const cfg = await request.get(`${AUTOTRACK}/v1/config`, { headers: { ...auth, 'X-TimePilot-Org': orgId } });
    expect(cfg.status()).toBe(200);
    expect((await cfg.json()).ai_provider).toBeTruthy();

    const project = projects.find((p: { name: string }) => p.name === PROJECT);
    const memberId = memberships[0].id;
    employeeOrgId = orgId;
    employeeMemberId = memberId;
    const utc = (ms: number) => new Date(ms).toISOString().replace(/\.\d+Z$/, 'Z');

    // The desktop app reports its running timer; the server answers whether it still runs.
    const started = utc(Date.now() - 10 * 60_000);
    const entry = { member_id: memberId, project_id: project.id, start: started, end: null, billable: false, description: 'e2e' };
    const created = await request.post(`/api/v1/organizations/${orgId}/time-entries`, { headers: auth, data: entry });
    expect(created.status(), await created.text()).toBe(201);
    const entryId = (await created.json()).data.id;
    const seenApi = `/api/v1/organizations/${orgId}/time-entries/${entryId}/timepilot-seen`;
    const seen = await request.post(seenApi, { headers: auth });
    expect(seen.status(), await seen.text()).toBe(200);
    expect((await seen.json()).data).toEqual({ running: true, end: null, continued: false });
    expect((await request.post(seenApi, { headers: { Accept: 'application/json' } })).status()).toBe(401);
    // Stopped on the website: the app is told, and nothing restarts it.
    const ended = utc(Date.now());
    const stopped = await request.put(`/api/v1/organizations/${orgId}/time-entries/${entryId}`, {
        headers: auth,
        data: { ...entry, end: ended },
    });
    expect(stopped.ok(), await stopped.text()).toBeTruthy();
    const after = (await (await request.post(seenApi, { headers: auth })).json()).data;
    expect(after).toMatchObject({ running: false, continued: false });

    // The activity level of that block, as the app sends it (numbers only).
    const activity = await request.put(`${AUTOTRACK}/v1/activity`, {
        headers: { ...auth, 'X-TimePilot-Org': orgId },
        data: { blocks: [{ id: entryId, day: started.slice(0, 10), start: started, end: ended, observed_secs: 600, active_secs: 480 }] },
    });
    expect(activity.status(), await activity.text()).toBe(200);
    expect((await activity.json()).saved).toBe(1);

    // The AI (production: Gemini) recognizes the project from a window title, as for the app.
    const classified = await request.post(`${AUTOTRACK}/v1/classify`, {
        headers: { ...auth, 'X-TimePilot-Org': orgId },
        multipart: { app: 'Figma', title: `${PROJECT} – homepage hero – Figma` },
        timeout: 60_000,
    });
    const detail = await classified.text();
    if (classified.status() === 503 && detail.includes('AI unavailable')) {
        // The AI provider refuses (billing, quota): reported, not a Time Pilot failure.
        test.info().annotations.push({ type: 'AI unavailable', description: detail });
    } else {
        expect(classified.status(), detail).toBe(200);
        const answer = JSON.parse(detail);
        expect(answer.model).toBeTruthy();
        expect(answer.project_id).toBe(project.id);
    }

    const refreshed = await request.post('/oauth/token', {
        form: { grant_type: 'refresh_token', client_id: info.desktop_client_id, refresh_token: t.refresh_token, scope: SCOPES },
    });
    expect(refreshed.ok()).toBeTruthy();
    const r = await refreshed.json();
    expect(r.access_token).not.toBe(t.access_token);
    const again = await request.get('/api/v1/users/me/memberships', {
        headers: { Authorization: `Bearer ${r.access_token}`, Accept: 'application/json' },
    });
    expect(again.status()).toBe(200);
});

test('the admin signs in to the auto-tracking settings through the browser', async ({ browser }) => {
    test.skip(!adminState, 'needs the admin');
    const ctx = await browser.newContext({ storageState: adminState });
    const page = await ctx.newPage();
    await page.goto(`${AUTOTRACK}/admin/`);
    await page.getByRole('button', { name: 'Sign in with Time Pilot' }).click();
    // Back from the sign-in page: the code is gone from the address bar, the projects show.
    await expect(page.getByRole('heading', { name: 'Project hints' })).toBeVisible();
    expect(page.url()).not.toContain('code=');
    await expect(page.getByText(PROJECT)).toBeVisible();
    await ctx.close();
});

test('the admin sees each person\'s hours, active and idle time under Reporting → Team', async ({ browser }) => {
    test.skip(!adminState, 'needs the admin');
    const ctx = await browser.newContext({ storageState: adminState, acceptDownloads: true });
    const page = await ctx.newPage();
    await page.goto('/reporting/team');
    // Hours from the timesheet, active/idle from the activity the desktop step sent.
    const person = page.getByTestId('team_people').getByRole('row').filter({ hasText: 'Bob Builder' });
    await expect(person).toContainText('0h 10min'); // tracked
    await expect(person).toContainText('0h 08min'); // active (480 of 600 s)
    await expect(person).toContainText('0h 02min'); // idle
    await expect(person).toContainText('80%');
    await expect(page.getByTestId('team_days').getByRole('row').filter({ hasText: 'Bob Builder' })).toContainText('80%');
    // All of the 10 minutes were measured, and the page says how days and activity are judged.
    await expect(person).toContainText('100%'); // coverage
    // One block, so no time away between the first and last tracked minute.
    await expect(page.getByTestId('team_days').getByRole('row').filter({ hasText: 'Bob Builder' }).getByTestId('team_away')).toBeVisible();
    await expect(page.getByTestId('team_rules')).toContainText('A day counts as worked from 5 minutes');
    const [download] = await Promise.all([page.waitForEvent('download'), page.getByTestId('team_export_people').click()]);
    expect(download.suggestedFilename()).toMatch(/^time-pilot-people-\d{4}-\d{2}-\d{2}-to-\d{4}-\d{2}-\d{2}\.csv$/);
    let text = '';
    for await (const chunk of (await download.createReadStream())!) text += chunk.toString();
    expect(text).toContain('Person,Email,Days worked,Tracked (h)');
    expect(text).toMatch(/Bob Builder,tp-employee-[^,]+,1,0\.17,0\.17,0\.17,0\.13,0\.03,80,0/);
    await ctx.close();
});

test('the admin sees everyone in Team Activity with the time tracked today, also on a laptop-sized window', async ({ browser }) => {
    test.skip(!adminState, 'needs the admin');
    // 1100 px is between solidtime's lg and xl breakpoints, where it used to hide the card.
    const ctx = await browser.newContext({ storageState: adminState, viewport: { width: 1100, height: 900 } });
    const page = await ctx.newPage();
    await page.goto('/dashboard');
    const card = page.getByTestId('team_activity');
    await expect(card).toBeVisible();
    await expect(card).toContainText('Bob Builder');
    await expect(card).toContainText('Today: 0h 10min');
    await ctx.close();
});

test('an employee does not see the team report', async ({ browser }) => {
    test.skip(!employeeState, 'needs the employee');
    const ctx = await browser.newContext({ storageState: employeeState });
    const page = await ctx.newPage();
    await page.goto('/reporting/team');
    await expect(page.getByText('Only organization owners and admins can see the team report.')).toBeVisible();
    await expect(page.getByTestId('team_people')).toHaveCount(0);
    await ctx.close();
});

test('an employee cannot open the auto-tracking settings', async ({ browser }) => {
    test.skip(!employeeState, 'needs the employee');
    const ctx = await browser.newContext({ storageState: employeeState });
    const page = await ctx.newPage();
    await page.goto(`${AUTOTRACK}/admin/`);
    await page.getByRole('button', { name: 'Sign in with Time Pilot' }).click();
    await expect(page.getByText('You are not an owner or admin of any organization.')).toBeVisible();
    await ctx.close();
});

test('tracking is automatic: the website shows no timer controls and cannot start a timer', async ({ browser }) => {
    test.skip(!employeeState || !employeeOrgId, 'needs the employee and the desktop step');
    const ctx = await browser.newContext({ storageState: employeeState });
    const page = await ctx.newPage();
    await page.goto('/dashboard');
    await expect(page.getByTestId('timepilot_auto_timer')).toContainText('tracked automatically by the Time Pilot desktop app');
    await expect(page.getByTestId('timer_button')).toHaveCount(0);
    await page.goto('/time');
    await expect(page.getByTestId('timepilot_auto_timer')).toBeVisible();
    await expect(page.getByTestId('timer_button')).toHaveCount(0);

    // The API refuses a running timer from the website's session (the desktop app's own
    // token may: see the desktop step); a finished entry (corrections) is still accepted.
    const api = `/api/v1/organizations/${employeeOrgId}/time-entries`;
    const utc = (ms: number) => new Date(ms).toISOString().replace(/\.\d+Z$/, 'Z');
    const call = (method: string, url: string, body?: object) =>
        page.evaluate(
            async ({ method, url, body }) => {
                const xsrf = decodeURIComponent(document.cookie.match(/XSRF-TOKEN=([^;]+)/)?.[1] ?? '');
                const r = await fetch(url, {
                    method,
                    headers: { 'Content-Type': 'application/json', Accept: 'application/json', 'X-XSRF-TOKEN': xsrf },
                    body: body ? JSON.stringify(body) : undefined,
                });
                return { status: r.status, text: await r.text() };
            },
            { method, url, body },
        );
    const start = utc(Date.now() - 40 * 24 * 3600_000); // far outside the report's range
    const running = await call('POST', api, { member_id: employeeMemberId, start, end: null, billable: false });
    expect(running.status, running.text).toBe(403);
    expect(running.text).toContain('Time Pilot desktop app');
    const finished = await call('POST', api, {
        member_id: employeeMemberId,
        start,
        end: utc(Date.parse(start) + 30 * 60_000),
        billable: false,
    });
    expect(finished.status, finished.text).toBe(201);
    const removed = await call('DELETE', `${api}/${JSON.parse(finished.text).data.id}`);
    expect(removed.status, removed.text).toBe(204);
    await ctx.close();
});

test('a forgotten password: the Super Admin sends a new link', async ({ browser }) => {
    test.skip(!superAdminState || !employeeState, 'needs the Super Admin and the employee');
    const admin = await browser.newContext({ storageState: superAdminState });
    const panel = await admin.newPage();
    await panel.goto(`/admin/users?tableSearch=${encodeURIComponent(EMPLOYEE_EMAIL)}`);
    await panel.getByRole('row', { name: EMPLOYEE_EMAIL }).getByRole('button', { name: 'Password link' }).click();
    await expect(panel.getByText('Bob Builder already has a password.')).toBeVisible();
    const resetLink = await passwordLinkFromDialog(panel);
    await panel.getByRole('button', { name: 'Done' }).click();

    // An organization admin's link can be found again under Organizations > Admin link.
    await panel.goto('/admin/organizations');
    await panel.getByRole('button', { name: 'Admin link' }).click();
    const pick = panel.getByRole('dialog', { name: 'Admin link' });
    await pick.getByRole('combobox', { name: /Organization/ }).click();
    await panel.keyboard.type(ORG);
    await pick.getByRole('option', { name: ORG, exact: true }).click();
    await pick.getByRole('button', { name: 'Show link' }).click();
    await expect(panel.getByRole('heading', { name: 'Password link for Alice Admin' })).toBeVisible();
    await expect(panel.getByText('Alice Admin already has a password.')).toBeVisible();
    expect(await passwordLinkFromDialog(panel)).toMatch(/\/welcome\//);
    await admin.close();

    const ctx = await browser.newContext();
    const page = await ctx.newPage();
    await page.goto(resetLink);
    await expect(page.getByRole('heading', { name: 'Choose a new password' })).toBeVisible();
    await page.getByLabel('Password', { exact: true }).fill(NEW_PASSWORD);
    await page.getByLabel('Confirm password').fill(NEW_PASSWORD);
    await page.getByRole('button', { name: 'Save password and sign in' }).click();
    await expect(page).toHaveURL(/\/dashboard/);
    await expect(page.getByText('Your password has been changed.')).toBeVisible();
    await ctx.close();

    // The new password works, the link does not work twice.
    const fresh = await browser.newContext();
    const login = await fresh.newPage();
    await logIn(login, EMPLOYEE_EMAIL, NEW_PASSWORD);
    await expect(login).toHaveURL(/\/dashboard/);
    await fresh.close();
    const guest = await browser.newContext();
    const again = await guest.newPage();
    await again.goto(resetLink);
    await expect(again.getByText('This link has already been used')).toBeVisible();
    await guest.close();
});
