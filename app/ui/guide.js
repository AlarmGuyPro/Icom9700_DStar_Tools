// Reflector guide: descriptions, XLX directory info and nets, for the picker.
// The data comes with the directory (directory.guide); see guide.rs.
"use strict";

const GUIDE_DAYS = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
const NET_LENGTH_MS = 60 * 60 * 1000; // nets are assumed to run an hour
const XLX_QUIET_DAYS = 3;

function guide() {
  return (typeof directory !== "undefined" && directory.guide) || { notes: [], nets: [], xlx: {} };
}

// ---------- time zones ----------
// Milliseconds the zone is ahead of UTC at instant `ts`.
function zoneOffset(ts, tz) {
  const parts = {};
  for (const p of new Intl.DateTimeFormat("en-US", {
    timeZone: tz, hourCycle: "h23", year: "numeric", month: "numeric", day: "numeric",
    hour: "numeric", minute: "numeric", second: "numeric",
  }).formatToParts(new Date(ts))) parts[p.type] = +p.value;
  return Date.UTC(parts.year, parts.month - 1, parts.day, parts.hour % 24, parts.minute, parts.second) - ts;
}
// The instant when the wall clock in `tz` reads y-m-d hh:mm.
function zonedTime(y, m, d, hh, mm, tz) {
  const guess = Date.UTC(y, m, d, hh, mm);
  let t = guess - zoneOffset(guess, tz);
  t = guess - zoneOffset(t, tz);
  return t;
}
// The net's next start (ms), counting one that is on now.
function nextStart(net, now = Date.now()) {
  let today;
  try {
    const f = new Intl.DateTimeFormat("en-US", { timeZone: net.tz, year: "numeric", month: "numeric", day: "numeric" });
    const p = {};
    for (const x of f.formatToParts(new Date(now))) p[x.type] = +x.value;
    today = p;
  } catch { return null; }
  const [hh, mm] = net.time.split(":").map(Number);
  for (let k = -1; k <= 7; k++) {
    const day = new Date(Date.UTC(today.year, today.month - 1, today.day + k));
    if (net.day !== "Daily" && GUIDE_DAYS[day.getUTCDay()] !== net.day) continue;
    const t = zonedTime(day.getUTCFullYear(), day.getUTCMonth(), day.getUTCDate(), hh, mm, net.tz);
    if (t + NET_LENGTH_MS > now) return t;
  }
  return null;
}
function whenText(t, now = Date.now()) {
  if (t <= now) return "On now";
  const mins = Math.round((t - now) / 60000);
  const at = new Date(t).toLocaleString([], { weekday: "short", hour: "numeric", minute: "2-digit" });
  if (mins < 60) return `In ${mins} min (${at})`;
  if (mins < 12 * 60) return `In ${Math.floor(mins / 60)} h ${mins % 60} min (${at})`;
  return at;
}

// ---------- lookups ----------
function xlxFor(name) {
  const num = name.slice(3);
  if (!/^(XLX|XRF)/.test(name)) return null;
  return guide().xlx["XLX" + num] || null;
}
function notesFor(name, module) {
  return guide().notes.filter((n) => n.name === name && (!module || !n.module || n.module === module));
}
function sameReflector(a, b) {
  // XLXnnn and XRFnnn are the same reflector to this app.
  const k = (s) => (s.startsWith("XLX") ? "XRF" + s.slice(3) : s);
  return k(a) === k(b);
}
function netsFor(name, module) {
  return guide().nets.filter((n) => sameReflector(n.reflector, name) && (!module || n.module === module));
}
// One line describing a reflector, for list rows.
function shortInfo(name, module) {
  const note = notesFor(name, module)[0];
  if (note) return [note.group, note.desc].filter(Boolean).join(": ");
  const x = xlxFor(name);
  if (x) return [x.country, x.comment].filter(Boolean).join(" · ");
  const n = netsFor(name, module).length;
  return n ? `${n} weekly net${n > 1 ? "s" : ""}` : "";
}
// Text searched by the picker's search box.
function searchText(name) {
  const parts = [name, shortInfo(name)];
  for (const n of netsFor(name)) parts.push(n.name);
  for (const n of notesFor(name)) parts.push(n.region || "", n.group || "");
  return parts.join(" ").toUpperCase();
}
function xlxQuietDays(x) {
  if (!x || !x.last_contact_unix) return null;
  const days = (Date.now() / 1000 - x.last_contact_unix) / 86400;
  return days > XLX_QUIET_DAYS ? Math.floor(days) : null;
}

// ---------- rendering ----------
function upcomingNets(limit) {
  const now = Date.now();
  return guide().nets
    .map((n) => ({ n, t: nextStart(n, now) }))
    .filter((x) => x.t !== null)
    .sort((a, b) => a.t - b.t)
    .slice(0, limit);
}
let showAllNets = false;
let lastRefInfo = "";
function renderNets() {
  const el = document.getElementById("nets");
  if (!el) return;
  const total = guide().nets.length;
  const list = upcomingNets(showAllNets ? total : 8);
  el.innerHTML = list.length
    ? list.map(({ n, t }) => pickItem(n.reflector, n.module, `${whenText(t)} · ${n.name}`)).join("")
    : '<li class="muted small">No nets known yet.</li>';
  const more = document.getElementById("nets-more");
  if (more) {
    more.hidden = total <= 8;
    more.textContent = showAllNets ? "Show fewer nets" : `Show the whole week (${total} nets)`;
    more.setAttribute("aria-expanded", showAllNets ? "true" : "false");
    more.setAttribute("aria-controls", "nets");
  }
  const from = document.getElementById("nets-from");
  if (from) from.textContent = guide().nets_from ? `From the ${guide().nets_from}. Times are your local time.` : "";
}
function renderRefInfo() {
  const el = document.getElementById("ref-info");
  if (!el) return;
  if (!selected) { el.hidden = true; el.innerHTML = ""; lastRefInfo = ""; return; }
  const { name, module } = selected;
  const rows = [];
  for (const n of notesFor(name, module)) {
    rows.push(`<div>${n.group ? `<b>${esc(n.group)}</b> · ` : ""}${esc(n.desc)}${n.region ? ` <span class="muted">(${esc(n.region)})</span>` : ""}</div>`);
  }
  const x = xlxFor(name);
  if (x) {
    rows.push(`<div>${esc([x.country, x.comment].filter(Boolean).join(" · ") || "Listed in the XLX directory")}</div>`);
    const quiet = xlxQuietDays(x);
    if (quiet) rows.push(`<div class="msg bad">The XLX directory hasn't heard from it for ${quiet} days; it may be offline.</div>`);
    if (x.dashboard) rows.push(`<div class="muted small">Dashboard: ${esc(x.dashboard)}</div>`);
  }
  const nets = netsFor(name).map((n) => ({ n, t: nextStart(n) })).filter((v) => v.t !== null).sort((a, b) => a.t - b.t);
  if (nets.length) {
    rows.push(`<div class="small" style="margin-top:4px"><b>Nets here</b></div>` + nets.map(({ n, t }) =>
      `<div class="small">${esc(n.reflector)} ${esc(n.module)} · ${esc(whenText(t))} · ${esc(n.name)}${n.note ? ` <span class="muted">(${esc(n.note)})</span>` : ""}</div>`).join(""));
  }
  const html = rows.length
    ? `<div class="small"><b>${esc(name)}${module ? " " + esc(module) : ""}</b></div>` + rows.join("")
    : `<div class="muted small">No notes on ${esc(name)} yet.</div>`;
  // Only touch the box when it changes, so screen readers announce it once.
  if (lastRefInfo !== html) { el.innerHTML = html; lastRefInfo = html; }
  el.hidden = false;
}
document.addEventListener("click", (e) => {
  if (e.target && e.target.id === "nets-more") {
    showAllNets = !showAllNets;
    renderNets();
  }
});
// Keep "in 20 min" and "on now" current.
setInterval(() => { renderNets(); renderRefInfo(); }, 60 * 1000);
