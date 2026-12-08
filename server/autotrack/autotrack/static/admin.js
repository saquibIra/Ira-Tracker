"use strict";
// Admin page. All server data is inserted with textContent / form values, never as HTML.

const $ = (id) => document.getElementById(id);
// The page may be served at /admin/ or behind a prefix such as /autotrack/admin/.
const BASE = location.pathname.replace(/\/admin\/?.*$/, "");
const store = {
  get: (k) => {
    try { return sessionStorage.getItem(k); } catch { return null; }
  },
  set: (k, v) => {
    try { sessionStorage.setItem(k, v); } catch { /* private mode: keep in memory only */ }
  },
  remove: (k) => {
    try { sessionStorage.removeItem(k); } catch { /* ignore */ }
  },
  clear: () => {
    try { sessionStorage.clear(); } catch { /* ignore */ }
  },
};
// A link such as /autotrack/admin/#team opens that tab, also after the sign-in round trip.
const TABS = ["projects", "usage", "team"];
if (TABS.includes(location.hash.slice(1))) store.set("tab", location.hash.slice(1));
let token = store.get("token");
let org = store.get("org");

async function api(path, opts = {}) {
  const headers = { Authorization: `Bearer ${token}`, ...(opts.headers || {}) };
  if (org) headers["X-TimePilot-Org"] = org;
  if (opts.body) headers["Content-Type"] = "application/json";
  const r = await fetch(BASE + path, { ...opts, headers });
  if (!r.ok) {
    let msg = `HTTP ${r.status}`;
    try { msg = (await r.json()).detail || msg; } catch { /* not JSON */ }
    if (r.status === 401) signOut();
    throw new Error(typeof msg === "string" ? msg : JSON.stringify(msg));
  }
  return r.json();
}

function el(tag, props = {}, children = []) {
  const e = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) {
    if (k === "text") e.textContent = v;
    else if (k === "class") e.className = v;
    else e[k] = v;
  }
  for (const c of children) e.append(c);
  return e;
}

function signOut() {
  token = null;
  org = null;
  store.clear();
  $("app").hidden = true;
  $("signout").hidden = true;
  $("signin").hidden = false;
  $("who").textContent = "";
}

$("signout").addEventListener("click", signOut);

// ---------- browser sign-in (OAuth 2.0 with PKCE; the service finishes the exchange) ----------

const b64url = (bytes) =>
  btoa(String.fromCharCode(...bytes)).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
const randomString = (n) => b64url(crypto.getRandomValues(new Uint8Array(n)));
async function challengeFor(verifier) {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(verifier));
  return b64url(new Uint8Array(digest));
}
const redirectUri = () => `${location.origin}${BASE}/admin/`;

$("signin-go").addEventListener("click", async () => {
  $("signin-err").textContent = "";
  try {
    const r = await fetch(`${BASE}/v1/client`);
    const info = await r.json();
    if (!r.ok || !info.admin_client_id) throw new Error("Sign-in is not set up on this server yet.");
    const verifier = randomString(48);
    const state = randomString(16);
    store.set("pkce_verifier", verifier);
    store.set("pkce_state", state);
    const url = new URL(`${info.server.replace(/\/$/, "")}/oauth/authorize`);
    url.search = new URLSearchParams({
      response_type: "code",
      client_id: info.admin_client_id,
      redirect_uri: redirectUri(),
      scope: "create read update delete",
      state,
      code_challenge: await challengeFor(verifier),
      code_challenge_method: "S256",
    }).toString();
    location.assign(url.toString());
  } catch (ex) {
    $("signin-err").textContent = ex.message;
  }
});

async function finishSignIn(params) {
  history.replaceState(null, "", location.pathname); // the code must not stay in the address bar
  const verifier = store.get("pkce_verifier");
  const expected = store.get("pkce_state");
  store.remove("pkce_verifier");
  store.remove("pkce_state");
  if (params.get("error")) {
    throw new Error(params.get("error") === "access_denied" ? "Sign-in was cancelled." : params.get("error"));
  }
  if (!expected || params.get("state") !== expected || !verifier) {
    throw new Error("The sign-in response did not match. Try again.");
  }
  const r = await fetch(`${BASE}/v1/admin/oauth/token`, {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ code: params.get("code"), code_verifier: verifier, redirect_uri: redirectUri() }),
  });
  const body = await r.json().catch(() => ({}));
  if (!r.ok) throw new Error(body.detail || `HTTP ${r.status}`);
  token = body.access_token;
  await chooseOrganization();
}

async function chooseOrganization() {
  org = null;
  const { organizations } = await api("/v1/organizations");
  const admin = organizations.filter((o) => o.role === "owner" || o.role === "admin");
  if (!admin.length) throw new Error("You are not an owner or admin of any organization.");
  if (admin.length > 1) {
    $("org").replaceChildren(
      ...admin.map((o) => el("option", { value: o.org_id, text: `${o.org_name} (${o.role})` })),
    );
    $("signin-go").hidden = true;
    $("org-form").hidden = false;
    return;
  }
  org = admin[0].org_id;
  await signedIn();
}

$("org-form").addEventListener("submit", async (e) => {
  e.preventDefault();
  org = $("org").value;
  await signedIn();
});

async function signedIn() {
  store.set("token", token);
  store.set("org", org);
  $("org-form").hidden = true;
  $("signin-go").hidden = false;
  await start();
}

document.querySelectorAll(".tab").forEach((b) =>
  b.addEventListener("click", () => {
    document.querySelectorAll(".tab").forEach((x) => x.classList.toggle("active", x === b));
    for (const t of TABS) $(`tab-${t}`).hidden = t !== b.dataset.tab;
    if (b.dataset.tab === "usage") loadUsage();
    if (b.dataset.tab === "team") loadTeam();
  }),
);

let projects = [];

function renderProjects() {
  const q = $("filter").value.trim().toLowerCase();
  const rows = projects
    .filter((p) => !q || `${p.client || ""} ${p.name}`.toLowerCase().includes(q))
    .map((p) => {
      const desc = el("textarea", { rows: 2, maxLength: 1000, value: p.description || "" });
      const kw = el("input", { value: (p.keywords || []).join(", "), placeholder: "repo-name, ABC-, customer.com" });
      const status = el("span", { class: "muted" });
      const save = el("button", { text: "Save" });
      save.addEventListener("click", async () => {
        save.disabled = true;
        status.textContent = "";
        try {
          const keywords = kw.value.split(",").map((k) => k.trim()).filter(Boolean);
          await api(`/v1/admin/hints/${encodeURIComponent(p.id)}`, {
            method: "PUT",
            body: JSON.stringify({ description: desc.value, keywords }),
          });
          p.description = desc.value;
          p.keywords = keywords;
          status.textContent = "Saved";
        } catch (ex) {
          status.textContent = ex.message;
        } finally {
          save.disabled = false;
        }
      });
      return el("tr", {}, [
        el("td", {}, [el("b", { text: p.name }), el("div", { class: "muted", text: p.client || "Internal" })]),
        el("td", {}, [desc]),
        el("td", {}, [kw]),
        el("td", {}, [save, status]),
      ]);
    });
  if (!rows.length) {
    const text = projects.length
      ? "No projects match the filter."
      : "No projects yet. Create them on the Projects page of Time Pilot; they appear here to add keywords.";
    rows.push(el("tr", {}, [el("td", { class: "empty", colSpan: 4, text })]));
  }
  $("projects").replaceChildren(...rows);
}

$("filter").addEventListener("input", renderProjects);

async function loadUsage() {
  try {
    const u = await api(`/v1/admin/usage?days=${$("usage-days").value}`);
    $("usage").replaceChildren(
      ...u.models.map((m) =>
        el("tr", {}, [
          el("td", { text: m.model }),
          el("td", { text: String(m.calls) }),
          el("td", { text: String(m.with_screenshot) }),
          el("td", { text: String(m.members) }),
          el("td", { text: m.input_tokens.toLocaleString() }),
          el("td", { text: m.output_tokens.toLocaleString() }),
          el("td", { text: `${m.avg_latency_ms} ms` }),
          el("td", { text: m.estimated_cost_usd == null ? "n/a" : `$${m.estimated_cost_usd.toFixed(2)}` }),
        ]),
      ),
    );
    $("usage-total").textContent = `Estimated total: $${u.estimated_cost_usd.toFixed(2)}`;
    $("usage-error").textContent = u.ai_error ? `AI is paused: ${u.ai_error}` : "";
  } catch (ex) {
    $("err").textContent = ex.message;
  }
}
$("usage-days").addEventListener("change", loadUsage);

const hm = (secs) => `${Math.floor(secs / 3600)}h ${String(Math.floor((secs % 3600) / 60)).padStart(2, "0")}m`;

// ---------- team: who worked, how long, active and idle ----------

const ymd = (d) =>
  `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
const pct = (p) => (p === null || p === undefined ? "—" : `${p}%`);

/** Fills the date range: today, yesterday, this/last week (Monday first) or this month. */
function setRange(kind) {
  const now = new Date();
  let from = new Date(now);
  let to = new Date(now);
  const sinceMonday = (now.getDay() + 6) % 7;
  if (kind === "yesterday") {
    from.setDate(now.getDate() - 1);
    to = new Date(from);
  } else if (kind === "week") {
    from.setDate(now.getDate() - sinceMonday);
  } else if (kind === "last-week") {
    to.setDate(now.getDate() - sinceMonday - 1);
    from = new Date(to);
    from.setDate(to.getDate() - 6);
  } else if (kind === "month") {
    from = new Date(now.getFullYear(), now.getMonth(), 1);
  }
  $("team-from").value = ymd(from);
  $("team-to").value = ymd(to);
}

const teamQuery = () =>
  `start=${encodeURIComponent($("team-from").value)}&end=${encodeURIComponent($("team-to").value)}`;

async function loadTeam() {
  $("team-err").textContent = "";
  if (!$("team-from").value || !$("team-to").value) setRange("week");
  try {
    const r = await api(`/v1/admin/team?${teamQuery()}`);
    $("team-tz").textContent = r.timezone;
    $("team-people").replaceChildren(
      ...r.people.map((p) =>
        el("tr", { class: p.days_worked ? "" : "missing" }, [
          el("td", { text: p.name || p.member_id, title: p.email || "" }),
          el("td", { text: String(p.days_worked) }),
          el("td", { text: hm(p.tracked_secs) }),
          el("td", { text: p.days_worked ? hm(p.average_secs) : "—" }),
          el("td", { text: p.measured_secs ? hm(p.active_secs) : "—" }),
          el("td", { text: p.measured_secs ? hm(p.idle_secs) : "—" }),
          el("td", { text: pct(p.activity_pct) }),
          el("td", { text: String(p.days_submitted) }),
        ]),
      ),
    );
    $("team-days").replaceChildren(
      ...(r.days.length
        ? r.days.map((d) =>
            el("tr", {}, [
              el("td", { text: d.day }),
              el("td", { text: d.name || d.member_id, title: d.email || "" }),
              el("td", { text: hm(d.tracked_secs) }),
              el("td", { text: d.measured_secs ? hm(d.active_secs) : "—" }),
              el("td", { text: d.measured_secs ? hm(d.idle_secs) : "—" }),
              el("td", { text: pct(d.activity_pct) }),
              el("td", { text: d.submitted_at ? new Date(d.submitted_at).toLocaleString() : "Not yet" }),
            ]),
          )
        : [el("tr", {}, [el("td", { text: "Nobody tracked time in this period.", colSpan: 7 })])]),
    );
  } catch (ex) {
    $("team-err").textContent = ex.message;
  }
}

/** The sign-in token travels in a header, so the file is fetched here and handed over. */
async function downloadTeam(view) {
  $("team-err").textContent = "";
  try {
    const headers = { Authorization: `Bearer ${token}` };
    if (org) headers["X-TimePilot-Org"] = org;
    const r = await fetch(`${BASE}/v1/admin/team?${teamQuery()}&format=csv-${view}`, { headers });
    if (!r.ok) throw new Error(`Download failed (HTTP ${r.status})`);
    const url = URL.createObjectURL(await r.blob());
    const a = el("a", { href: url, download: `time-pilot-${view}-${$("team-from").value}-to-${$("team-to").value}.csv` });
    document.body.append(a);
    a.click();
    a.remove();
    setTimeout(() => URL.revokeObjectURL(url), 10_000);
  } catch (ex) {
    $("team-err").textContent = ex.message;
  }
}

document.querySelectorAll(".chip").forEach((b) =>
  b.addEventListener("click", () => {
    setRange(b.dataset.range);
    loadTeam();
  }),
);
$("team-from").addEventListener("change", loadTeam);
$("team-to").addEventListener("change", loadTeam);
$("csv-people").addEventListener("click", () => downloadTeam("people"));
$("csv-days").addEventListener("click", () => downloadTeam("days"));

async function start() {
  $("signin").hidden = true;
  $("app").hidden = false;
  $("signout").hidden = false;
  $("err").textContent = "";
  try {
    projects = (await api("/v1/admin/projects")).projects;
    $("who").textContent = `${projects.length} projects`;
    renderProjects();
    const wanted = store.get("tab");
    store.remove("tab");
    if (TABS.includes(wanted)) document.querySelector(`.tab[data-tab="${wanted}"]`).click();
  } catch (ex) {
    $("err").textContent = ex.message;
  }
}

const returned = new URLSearchParams(location.search);
if (returned.has("code") || returned.has("error")) {
  finishSignIn(returned).catch((ex) => {
    $("signin-err").textContent = ex.message;
  });
} else if (token && org) {
  start();
}
