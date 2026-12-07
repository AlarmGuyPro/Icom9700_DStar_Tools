"use strict";

const T = window.__TAURI__;
const invoke = T.core.invoke;
const listen = T.event.listen;

const $ = (id) => document.getElementById(id);
const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));

// Reflectors that are busy and newcomer-friendly. Kept short and checked
// by hand; more will come with live activity data.
const FIRST_STOPS = [
  { name: "REF030", module: "C", desc: "Busy US reflector with stations from around the world" },
  { name: "REF001", module: "C", desc: "One of the oldest and busiest REF modules" },
];

let status = null;
let heard = [];
let settings = null;
let pcIp = null;
let directory = { reflectors: [], sources: [] };
let selected = null; // { name, module }

// Per-viewer conveniences only; the app works without them.
const store = {
  get(k) { try { return localStorage.getItem(k); } catch { return null; } },
  set(k, v) { try { localStorage.setItem(k, v); } catch { /* ignore */ } },
};

// ---------- tabs ----------
function showTab(name, focus) {
  document.querySelectorAll(".tab").forEach((x) => {
    const on = x.dataset.tab === name;
    x.classList.toggle("active", on);
    x.setAttribute("aria-selected", String(on));
    x.tabIndex = on ? 0 : -1;
    if (on && focus) x.focus();
  });
  document.querySelectorAll(".page").forEach((p) => p.classList.toggle("active", p.id === "tab-" + name));
  if (name === "debug") refreshLog();
  window.scrollTo(0, 0);
}
document.querySelectorAll(".tab").forEach((b) => b.addEventListener("click", () => showTab(b.dataset.tab)));
// Arrow keys move between tabs, as screen reader users expect.
$("tabbtn-listen").parentElement.addEventListener("keydown", (e) => {
  const tabs = [...document.querySelectorAll(".tab")];
  const i = tabs.indexOf(document.activeElement);
  if (i < 0) return;
  let j = null;
  if (e.key === "ArrowRight") j = (i + 1) % tabs.length;
  else if (e.key === "ArrowLeft") j = (i - 1 + tabs.length) % tabs.length;
  else if (e.key === "Home") j = 0;
  else if (e.key === "End") j = tabs.length - 1;
  if (j == null) return;
  e.preventDefault();
  showTab(tabs[j].dataset.tab, true);
});

// ---------- screen reader announcements ----------
let lastSaid = "";
function announce(text, urgent) {
  if (!text || text === lastSaid) return;
  lastSaid = text;
  const el = $(urgent ? "announce-urgent" : "announce");
  el.textContent = "";
  // A fresh text node after a tick makes screen readers read it again.
  setTimeout(() => { el.textContent = text; }, 50);
}

// ---------- theme ----------
const darkQuery = matchMedia("(prefers-color-scheme: dark)");
function applyTheme(t) {
  const d = document.documentElement;
  if (t === "light" || t === "dark") d.dataset.theme = t;
  else delete d.dataset.theme;
  d.dataset.mode = t === "light" || t === "dark" ? t : darkQuery.matches ? "dark" : "light";
  document.querySelectorAll("[data-theme-set]").forEach((b) => b.setAttribute("aria-checked", String(b.dataset.themeSet === (t || "system"))));
}
darkQuery.addEventListener("change", () => applyTheme(store.get("theme")));
// Color themes: each has a light and a dark version, picked by the theme buttons.
const PALETTES = ["blue", "slate", "green", "amber", "night", "contrast"];
function applyPalette(p) {
  if (!PALETTES.includes(p)) p = "blue";
  if (p === "blue") delete document.documentElement.dataset.palette;
  else document.documentElement.dataset.palette = p;
  $("palette").value = p;
}
$("palette").addEventListener("change", () => {
  store.set("palette", $("palette").value);
  applyPalette($("palette").value);
});
document.querySelectorAll("[data-theme-set]").forEach((b) => b.addEventListener("click", () => {
  const t = b.dataset.themeSet;
  store.set("theme", t);
  applyTheme(t);
}));

// ---------- collapsible panels ----------
// Every panel with a title bar gets a button to fold it away. Which panels
// are folded is remembered on this computer.
let folded = {};
try { folded = JSON.parse(store.get("collapsed") || "{}") || {}; } catch { folded = {}; }
document.querySelectorAll(".card").forEach((card) => {
  const head = card.firstElementChild;
  if (!head || !(head.tagName === "H3" || head.classList.contains("all-head"))) return;
  const h3 = head.tagName === "H3" ? head : head.querySelector("h3");
  const key = h3?.id || h3?.textContent.trim();
  if (!key) return;
  const title = h3.textContent.trim().replace(/\s+\(\d+\)$/, "");
  const btn = document.createElement("button");
  btn.type = "button";
  btn.className = "collapse-btn";
  btn.innerHTML = '<svg class="chev" viewBox="0 0 16 16" width="14" height="14" aria-hidden="true"><path d="M3.5 6l4.5 4.5L12.5 6" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"/></svg>';
  const set = (on) => {
    card.classList.toggle("collapsed", on);
    btn.setAttribute("aria-expanded", String(!on));
    btn.setAttribute("aria-label", (on ? "Show " : "Hide ") + title);
    btn.title = on ? "Show this section" : "Hide this section";
  };
  btn.addEventListener("click", (e) => {
    e.preventDefault();
    const on = !card.classList.contains("collapsed");
    set(on);
    if (on) folded[key] = 1; else delete folded[key];
    store.set("collapsed", JSON.stringify(folded));
  });
  head.appendChild(btn);
  set(!!folded[key]);
});

// ---------- size: fits the window, plus Ctrl +/-/0 ----------
// The layout is designed at DESIGN_WIDTH; narrower windows scale it down
// (to a point) instead of adding scroll bars. The user's own zoom
// multiplies that and is remembered.
const DESIGN_WIDTH = 1100;
let userZoom = parseFloat(store.get("zoom") || "1") || 1;
let toastTimer = null;
function applyZoom(show) {
  const fit = Math.max(0.72, Math.min(1, window.innerWidth / DESIGN_WIDTH));
  document.body.style.zoom = String(fit * userZoom);
  $("zoom-pct").textContent = Math.round(userZoom * 100) + "%";
  if (show) {
    const t = $("zoom-toast");
    t.textContent = "Text size " + Math.round(userZoom * 100) + "%";
    t.hidden = false;
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => { t.hidden = true; }, 900);
    announce("Text size " + Math.round(userZoom * 100) + " percent");
  }
}
function setZoom(z) {
  userZoom = Math.round(Math.max(0.6, Math.min(2, z)) * 10) / 10;
  store.set("zoom", String(userZoom));
  applyZoom(true);
}
$("zoom-in").addEventListener("click", () => setZoom(userZoom + 0.1));
$("zoom-out").addEventListener("click", () => setZoom(userZoom - 0.1));
$("zoom-reset").addEventListener("click", () => setZoom(1));
document.addEventListener("keydown", (e) => {
  if (!(e.ctrlKey || e.metaKey) || e.altKey) return;
  if (e.key === "+" || e.key === "=") { e.preventDefault(); setZoom(userZoom + 0.1); }
  else if (e.key === "-" || e.key === "_") { e.preventDefault(); setZoom(userZoom - 0.1); }
  else if (e.key === "0") { e.preventDefault(); setZoom(1); }
});
document.addEventListener("wheel", (e) => {
  if (!e.ctrlKey) return;
  e.preventDefault();
  setZoom(userZoom + (e.deltaY < 0 ? 0.1 : -0.1));
}, { passive: false });
window.addEventListener("resize", () => applyZoom(false));
applyTheme(store.get("theme"));
applyPalette(store.get("palette"));
applyZoom(false);
document.addEventListener("click", (e) => {
  const a = e.target.closest("[data-goto]");
  if (a) { e.preventDefault(); showTab(a.dataset.goto); }
});


// ---------- helpers ----------
function fmtTime(ms) {
  if (!ms) return "";
  return new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" });
}
function fmtAgo(ms) {
  const s = Math.max(0, Math.round((Date.now() - ms) / 1000));
  if (s < 60) return s + " s ago";
  if (s < 3600) return Math.round(s / 60) + " min ago";
  return Math.round(s / 3600) + " h ago";
}
function fmtLen(ms) {
  if (!ms) return "";
  const s = Math.round(ms / 1000);
  return s < 60 ? s + " s" : Math.floor(s / 60) + " m " + (s % 60) + " s";
}
function setMsg(id, text, kind) {
  const el = $(id);
  el.textContent = text || "";
  el.className = "msg" + (kind ? " " + kind : "");
}
async function call(cmd, args, msgId) {
  try {
    return await invoke(cmd, args || {});
  } catch (e) {
    if (msgId) setMsg(msgId, String(e), "bad");
    throw e;
  }
}
function callLink(callsign) {
  const c = String(callsign || "").trim();
  if (!c) return "—";
  return `<a href="#" data-qrz="${esc(c)}">${esc(c)}</a>`;
}
document.addEventListener("click", (e) => {
  const a = e.target.closest("[data-qrz]");
  if (a) {
    e.preventDefault();
    invoke("open_qrz", { callsign: a.dataset.qrz });
  }
});

// ---------- now talking and heard ----------
// The "now talking" tile starts empty each time you link a different
// reflector; the Recently heard table keeps the history.
let nowSince = 0;
let nowLinkKey = null;
function renderNow() {
  const fromRefl = heard.filter((h) => (h.source === "reflector" || h.source === "radio") && h.started_unix_ms >= nowSince);
  const cur = fromRefl.find((h) => h.active) || fromRefl[0];
  const card = $("now");
  if (!cur) {
    const f = status?.reflector;
    card.classList.remove("talking");
    $("now-label").textContent = f?.name && f.state !== "unlinked" ? `Nobody has talked yet on ${f.name} ${f.module}` : "Nobody has talked yet";
    const c = $("now-call");
    c.textContent = "—";
    c.dataset.qrz = "";
    c.removeAttribute("aria-label");
    $("now-suffix").textContent = "";
    $("now-text").textContent = "";
    $("now-meta").textContent = "";
    $("now-where").textContent = "";
    if (status?.radio?.transmitting) $("now-label").textContent = "Your radio is transmitting";
    return;
  }
  card.classList.toggle("talking", !!cur.active);
  $("now-label").textContent = cur.active
    ? (cur.source === "radio" ? "You are transmitting" : "Talking now")
    : "Last heard " + fmtAgo(cur.ended_unix_ms || cur.started_unix_ms);
  if (status?.radio?.transmitting && !(cur.active && cur.source === "radio")) $("now-label").textContent = "Your radio is transmitting";
  const c = $("now-call");
  c.textContent = cur.callsign || "unknown";
  c.dataset.qrz = cur.callsign || "";
  c.setAttribute("aria-label", `${cur.callsign || "unknown"}: look up on QRZ`);
  $("now-suffix").textContent = cur.suffix ? "/" + cur.suffix : "";
  $("now-text").textContent = cur.text ? `“${cur.text}”` : "";
  showWhere(cur.callsign, cur);
  const via = cur.rpt1 && cur.rpt1 !== cur.callsign ? "via " + cur.rpt1 : "";
  const len = cur.active ? fmtLen(Date.now() - cur.started_unix_ms) : fmtLen(cur.duration_ms);
  $("now-meta").textContent = [via, len, "click the callsign to look it up on QRZ"].filter(Boolean).join(" · ");
}
// Where a station is: "City, State, Country". Looked up once per callsign.
const where = {};
function whereText(i) {
  return [i.city, i.state, i.country].filter(Boolean).join(", ");
}
function fetchWhere(c) {
  if (!c || where[c]) return;
  where[c] = "pending";
  invoke("lookup_call", { callsign: c }).then((info) => {
    where[c] = info;
    renderHeard();
  }).catch(() => { delete where[c]; });
}
function showWhere(call, h) {
  const c = String(call || "").trim();
  const w = where[c] && where[c] !== "pending" ? where[c] : {};
  const d = h ? distText(h, false) : "";
  $("now-where").textContent = [w.name, whereFor(c), d].filter(Boolean).join(" · ");
  fetchWhere(c);
}
// ---------- distance ----------
let myPos = null;
function loadMyPosition() {
  return invoke("my_position").then((p) => {
    myPos = p || null;
    const note = $("my-pos-note");
    if (note) {
      note.textContent = !p ? "Distances are off until a location is known."
        : p.from_lookup ? `Using ${p.lat.toFixed(2)}, ${p.lon.toFixed(2)} from your callsign's record.`
        : "";
    }
    renderHeard();
  }).catch(() => {});
}
// The centre of a Maidenhead grid square.
function gridPos(g) {
  const m = /^([A-R]{2})(\d{2})([A-X]{2})?(\d{2})?$/i.exec(String(g || "").trim());
  if (!m) return null;
  const u = m[1].toUpperCase();
  let lon = (u.charCodeAt(0) - 65) * 20 - 180 + Number(m[2][0]) * 2;
  let lat = (u.charCodeAt(1) - 65) * 10 - 90 + Number(m[2][1]);
  let w = 2, h = 1;
  if (m[3]) {
    const v = m[3].toUpperCase();
    w /= 24; h /= 24;
    lon += (v.charCodeAt(0) - 65) * w; lat += (v.charCodeAt(1) - 65) * h;
  }
  if (m[3] && m[4]) {
    w /= 10; h /= 10;
    lon += Number(m[4][0]) * w; lat += Number(m[4][1]) * h;
  }
  return { lat: lat + h / 2, lon: lon + w / 2 };
}
// Where a heard station is: its own GPS first, then its callsign record.
function stationPos(h) {
  if (h && h.lat != null && h.lon != null) return { lat: h.lat, lon: h.lon, gps: true };
  const w = where[String(h?.callsign || "").trim()];
  if (!w || w === "pending") return null;
  if (w.lat != null && w.lon != null) return { lat: w.lat, lon: w.lon };
  const g = gridPos(w.grid);
  return g;
}
function distKm(a, b) {
  const r = Math.PI / 180;
  const h = Math.sin((b.lat - a.lat) * r / 2) ** 2 +
    Math.cos(a.lat * r) * Math.cos(b.lat * r) * Math.sin((b.lon - a.lon) * r / 2) ** 2;
  return 2 * 6371.0088 * Math.asin(Math.min(1, Math.sqrt(h)));
}
function bearing(a, b) {
  const r = Math.PI / 180;
  const y = Math.sin((b.lon - a.lon) * r) * Math.cos(b.lat * r);
  const x = Math.cos(a.lat * r) * Math.sin(b.lat * r) - Math.sin(a.lat * r) * Math.cos(b.lat * r) * Math.cos((b.lon - a.lon) * r);
  return (Math.atan2(y, x) / r + 360) % 360;
}
const COMPASS = ["N", "NE", "E", "SE", "S", "SW", "W", "NW"];
function distParts(h) {
  const p = stationPos(h);
  if (!p || !myPos || h?.source === "radio") return null;
  const km = distKm(myPos, p);
  const mi = settings?.distance_units !== "km";
  const n = mi ? km / 1.609344 : km;
  const deg = bearing(myPos, p);
  return { n: Math.round(n), unit: mi ? "mi" : "km", deg: Math.round(deg) % 360, dir: COMPASS[Math.round(deg / 45) % 8], gps: !!p.gps };
}
// "412 mi NE" for the table, "412 mi NE (45°, from GPS)" for the box.
function distText(h, short) {
  const d = distParts(h);
  if (!d) return "";
  const base = `${d.n.toLocaleString("en-US")} ${d.unit} ${d.dir}`;
  return short ? base : `${base} (${d.deg}°${d.gps ? ", from its GPS" : ""})`;
}
function distTitle(h) {
  const d = distParts(h);
  return d ? `Bearing ${d.deg}°${d.gps ? ", position from the station's GPS" : ""}` : "";
}
// For the table: the state or province if known, else the country.
function whereShort(call) {
  const w = where[String(call || "").trim()];
  return w && w !== "pending" ? (w.state || w.country || "") : "";
}
function whereFor(call) {
  const w = where[String(call || "").trim()];
  return w && w !== "pending" ? whereText(w) : "";
}
function lossBadge(p) {
  const k = p < 2 ? "ok" : p < 6 ? "warn" : "bad";
  return `<span class="loss ${k}">${p.toFixed(1)}%</span>`;
}
// ---------- Log button: send a contact to a logging program ----------
const logged = new Set();
const logKey = (h) => `${String(h.callsign || "").trim()}@${h.started_unix_ms}`;
function logButton(h) {
  if (!settings?.logger_enabled || h.active || h.source !== "reflector") return "";
  const k = logKey(h);
  const done = logged.has(k);
  return `<button type="button" class="small-btn log-btn${done ? " done" : ""}" data-log="${esc(k)}" aria-label="${done ? "Logged" : "Log"} ${esc(String(h.callsign || "").trim())}">${done ? "Logged" : "Log"}</button>`;
}
$("heard-body").addEventListener("click", async (e) => {
  const b = e.target.closest("[data-log]");
  if (!b) return;
  const h = heard.find((x) => logKey(x) === b.dataset.log);
  if (!h) return;
  const call = String(h.callsign || "").trim();
  const w = where[call] && where[call] !== "pending" ? where[call] : {};
  const f = status?.reflector || {};
  b.disabled = true;
  try {
    const to = await invoke("log_contact", { contact: {
      call,
      start_ms: h.started_unix_ms,
      end_ms: h.ended_unix_ms || h.started_unix_ms + (h.duration_ms || 0),
      reflector: f.name ? `${f.name} ${f.module}` : null,
      country: w.country || null, state: w.state || null, city: w.city || null,
      text: h.text || null,
      name: w.name || null, grid: w.grid || null,
      lat: stationPos(h)?.lat ?? null, lon: stationPos(h)?.lon ?? null,
    } });
    logged.add(b.dataset.log);
    announce(`${call} sent to the logger at ${to}.`);
    renderHeard();
  } catch (err) {
    b.disabled = false;
    setMsg("heard-msg", `Couldn't log ${call}: ${err}`, "bad");
  }
});

function renderHeard() {
  const rows = heard
    .filter((h) => h.source === "reflector" || h.source === "radio")
    .slice(0, 40)
    .map((h) => `<tr class="${h.active ? "active" : ""}">
      <td>${esc(fmtTime(h.started_unix_ms))}</td>
      <td>${callLink(h.callsign)}${h.source === "radio" ? ' <span class="muted small">(you)</span>' : ""}</td>
      <td class="clip" title="${esc(whereFor(h.callsign))}">${esc(whereShort(h.callsign))}</td>
      <td class="dist" title="${esc(distTitle(h))}">${esc(distText(h, true))}</td>
      <td class="clip" title="${esc(h.text || "")}">${esc(h.text || "")}</td>
      <td>${h.active ? "talking" : esc(fmtLen(h.duration_ms))}</td>
      <td>${h.active ? "" : lossBadge(h.loss_percent)}</td>
      <td class="log-col">${logButton(h)}</td></tr>`);
  $("heard-body").innerHTML = rows.join("") || '<tr><td colspan="8" class="muted">Nothing yet.</td></tr>';
  heard.slice(0, 40).forEach((h) => fetchWhere(String(h.callsign || "").trim()));
  $("health-body").innerHTML = heard
    .filter((h) => !h.active)
    .slice(0, 60)
    .map((h) => `<tr><td>${esc(fmtTime(h.started_unix_ms))}</td><td>${esc(h.source)}</td><td>${esc(h.callsign)}</td>
      <td>${h.frames}</td><td>${lossBadge(h.loss_percent)}</td><td>${h.jitter_ms.toFixed(1)} ms</td></tr>`)
    .join("");
  renderNow();
}
setInterval(() => { renderNow(); renderChips(); }, 1000);

// ---------- status ----------
// A table row. With help, the row is marked as needing attention and the
// help (what to do about it) shows under the value.
function row(k, v, help) {
  if (!help) return `<tr><td>${esc(k)}</td><td>${esc(v ?? "—")}</td></tr>`;
  return `<tr class="attention"><td>${esc(k)}</td><td><span class="attn-v"><span aria-hidden="true">⚠ </span>${esc(v ?? "—")}</span>` +
    `<div class="fix"><b>What to do:</b> ${esc(help)}</div></td></tr>`;
}
// What to do when a status item isn't normal. Each returns null when it is.
const statusHelp = {
  connection(r) {
    if (r.state === "failed") {
      const d = r.detail || "";
      if (/login|password|user/i.test(d)) return "The radio refused the login. On the Setup page, check the network user name and password match MENU › SET › Network › Network User1 on the radio, then connect again.";
      if (/in use/i.test(d)) return "Another program is using the radio over the network (RS-BA1, wfview or a second copy of this app). Close it, wait 30 seconds, then connect again.";
      return "The radio didn't answer. Check the radio is on, its LAN cable is plugged in, MENU › SET › Network › Network Control is ON, and the IP address on the Setup page matches the radio (Setup step 1). Then press Connect on the Operate page.";
    }
    if (r.state !== "connected" && r.state !== "connecting") return "Press Connect on the Operate page.";
    return null;
  },
  mode(r) {
    return r.state === "connected" && r.mode && r.mode !== "DV"
      ? "The app sets the radio to DV when it connects. If it stays on another mode, press the radio's MODE key until DV shows, or disconnect and connect again."
      : null;
  },
  terminal(r) {
    return r.state === "connected" && r.terminal_mode === false
      ? "On the radio, open MENU › DV GW and touch <<Terminal Mode>>. Setup step 4 lists the settings it needs first."
      : null;
  },
  gateway(g, r) {
    if (g.error) return "Another program on this computer is using UDP port 12345, 12346 or 40000 (often a second copy of this app, or another D-STAR program). Close it, then disconnect and connect again.";
    return null;
  },
  reflector(f) {
    if (f.state !== "failed") return null;
    return "The reflector didn't answer. Try another module or reflector. For REF reflectors your callsign must be registered (Setup step 6). Also check this computer can reach the internet.";
  },
  frames(f) {
    const playing = heard.some((h) => h.active && h.source === "reflector");
    return f.state === "linked" && playing && !status.frames_to_radio
      ? "Someone is talking but nothing reaches the radio. Check the radio is connected and in Terminal Mode, and that the radio's gateway address is this computer (Setup step 4)."
      : null;
  },
};
const chipSaid = {};
function chip(id, kind, value) {
  const el = $(id);
  el.className = "chip" + (kind ? " " + kind : "");
  el.querySelector(".v").textContent = value;
  const key = el.querySelector(".k").textContent;
  el.title = `${key}: ${value}`;
  // Speak changes of state, not the ticking timers inside the value.
  const said = `${key}: ${value.replace(/ · \d.*$/, "").replace(/ \(\d.*\)$/, "")}`;
  if (chipSaid[id] !== undefined && chipSaid[id] !== said && id !== "chip-audio") announce(said);
  chipSaid[id] = said;
}
function termText(t) {
  return t === true ? "on" : t === false ? "off (the radio still reports a frequency)" : "not known yet";
}
let termDismissed = false;
// On-air indicator. While the radio transmits, the Who Is Talking panel
// gets a red edge. Once your voice actually reaches the app (the network
// part works), a green "Network OK" line says where it's going. If the
// radio transmits but nothing arrives, an amber line says what to check
// (usually TO is a plain CQCQCQ instead of a Gateway CQ).
let txSince = 0;
function renderOnAir() {
  const r = status.radio, f = status.reflector;
  const card = $("now"), net = $("now-net");
  const toRefl = (ur) => { ur = (ur || "").trim(); return !ur || ur === "CQCQCQ" || ur.startsWith("/") || /^(REF|XRF|XLX|DCS)/.test(ur); };
  const voice = heard.some((h) => h.active && h.source === "radio" && toRefl(h.ur));
  const tx = r.state === "connected" && (r.transmitting === true || voice);
  card.classList.toggle("tx", tx);
  if (!tx) { txSince = 0; net.hidden = true; net.className = "net-check"; return; }
  if (!txSince) txSince = Date.now();
  if (!voice && Date.now() - txSince < 1500) { net.hidden = true; return; }
  net.hidden = false;
  if (voice) {
    net.className = "net-check ok";
    net.textContent = status.test?.echo ? "Network OK · recording for the echo test"
      : f.state === "linked" ? `Network OK · sending to ${f.name} ${f.module}` : "Network OK · but not linked to a reflector";
  } else {
    net.className = "net-check warn";
    net.textContent = `No audio reaching the app · set the radio's TO to a Gateway CQ such as ${talkTo()}`;
  }
}
function renderChips() {
  if (!status) return;
  const r = status.radio, f = status.reflector;
  const radioOn = r.state === "connected";
  chip("chip-radio",
    radioOn ? "ok" : r.state === "connecting" ? "warn" : r.state === "failed" ? "bad" : "",
    radioOn ? "Connected" + (r.mode ? " · " + r.mode : "") : r.state === "connecting" ? "Connecting…" : r.state === "failed" ? "Problem, see below" : "Not connected");
  const t = r.terminal_mode;
  chip("chip-term",
    !radioOn ? "" : t === true ? "ok" : t === false ? "bad" : "warn",
    !radioOn ? "—" : t === true ? "On" : t === false ? "Off, see below" : "Checking…");
  const since = f.linked_since_unix ? fmtLen(Date.now() - f.linked_since_unix * 1000) : "";
  chip("chip-refl",
    f.state === "linked" ? "ok" : f.state === "linking" ? "warn" : f.state === "failed" ? "bad" : "",
    f.name && f.state !== "unlinked" ? `${f.name} ${f.module}` + (f.state === "linked" ? (since ? " · " + since : "") : f.state === "linking" ? " · linking…" : " · failed") : "Not linked");
  const talking = heard.some((h) => h.active && h.source === "reflector");
  const last = heard.find((h) => !h.active && h.source === "reflector");
  let ak = "", av = "—";
  if (radioOn && f.state === "linked") {
    if (talking) { ak = "ok"; av = "Playing"; }
    else if (last && last.loss_percent >= 6) { ak = "warn"; av = `Choppy last time (${last.loss_percent.toFixed(0)}% lost)`; }
    else {
      // Make a quiet reflector obvious, so silence isn't taken for a fault.
      const linkedMs = (f.linked_since_unix || 0) * 1000;
      const sinceLink = heard.some((h) => h.source === "reflector" && h.started_unix_ms >= linkedMs);
      ak = "ok";
      av = sinceLink ? "Ready" : `Ready · quiet so far (${fmtLen(Date.now() - linkedMs)})`;
    }
  } else if (f.state === "linked") { ak = "warn"; av = "Not reaching the radio: press Connect"; }
  chip("chip-audio", ak, av);
  renderOnAir();
  renderTo();

  const busy = radioOn || r.state === "connecting";
  const btn = $("btn-connect-main");
  btn.textContent = busy ? "Disconnect" : "Connect to radio";
  btn.className = busy ? "danger big-btn" : "primary big-btn";
  if (r.state === "failed" && r.detail) setMsg("connect-msg", r.detail, "bad");
  else if ($("connect-msg").classList.contains("bad") && r.state !== "failed") setMsg("connect-msg", "");

  // Terminal Mode: the app can't switch it, so ask for it clearly.
  const box = $("term-callout");
  const showTerm = busy && t !== true && !(termDismissed && t !== false);
  if (showTerm && box.hidden && radioOn) {
    announce("Put the radio in Terminal Mode: press MENU, go to page 2, touch DV GW, then touch Terminal Mode.");
  }
  box.hidden = !showTerm;
  box.classList.toggle("bad", t === false);
  $("term-title").textContent = t === false ? "The Radio Is Not In Terminal Mode Yet" : "Now Put The Radio In Terminal Mode";
  $("term-detect").textContent = !radioOn
    ? "Do this once the radio has connected."
    : t === false
      ? "The radio is still reporting its frequency, which it only does outside Terminal Mode. This turns green by itself once it's on."
      : "The app is checking; this turns green by itself once the radio is in Terminal Mode.";
}
function renderStatus() {
  if (!status) return;
  const r = status.radio, g = status.gateway, f = status.reflector;
  // Linking a different reflector clears the now-talking tile.
  const linkKey = f.name && (f.state === "linking" || f.state === "linked") ? `${f.name} ${f.module}` : null;
  if (linkKey && nowLinkKey !== null && linkKey !== nowLinkKey) {
    nowSince = Date.now();
    renderNow();
  }
  if (linkKey) nowLinkKey = linkKey;
  renderChips();
  renderTest();
  renderTo();
  renderFavPick();

  const linked = f.state === "linked" || f.state === "linking";
  $("btn-link").textContent = linked ? "Unlink" : "Link";
  $("btn-link").classList.toggle("primary", !linked);
  if (linked && f.name) {
    $("sel-name").textContent = `${f.name} ${f.module}`;
    $("sel-detail").textContent = f.state === "linked"
      ? `Linked over ${f.protocol === "dplus" ? "DPlus" : "DExtra"} via ${f.host || f.address}. To talk, set the radio's TO to ${talkTo()} and key up.`
      : (f.detail || "Linking…");
  } else if (f.state === "failed") {
    $("sel-detail").textContent = f.detail || "The link failed.";
  } else if (selected) {
    $("sel-detail").textContent = "Press Link to listen.";
  }
  $("btn-connect").textContent = r.state === "connected" || r.state === "connecting" ? "Disconnect radio" : "Connect to radio";

  const radioRows = [
    row("App version", appVersion),
    row("Radio", r.model || "IC-9700"),
    row("Firmware (entered in Setup)", settings?.firmware || "not entered"),
    row("Connection", r.state + (r.detail ? ` (${r.detail})` : ""), statusHelp.connection(r)),
    row("Radio IP", r.ip),
    row("Mode", r.mode, statusHelp.mode(r)),
    row("Frequency", r.frequency_hz ? (r.frequency_hz / 1e6).toFixed(4) + " MHz" : "not reported (normal in Terminal Mode)"),
    row("Terminal Mode", r.state === "connected" ? termText(r.terminal_mode) : null, statusHelp.terminal(r)),
    row("Transmitting", r.transmitting == null ? null : r.transmitting ? "yes" : "no"),
  ].join("");
  const linkRows = [
    row("Gateway", g.listening ? `listening on UDP 12345, 12346, 40000` : g.error || "not started (connect to the radio)", statusHelp.gateway(g, r)),
    row("This PC's address for the radio", g.advertise_ip || pcIp),
    row("Radio has checked in", g.radio_registered ? `yes (${g.radio_call || ""})` : "not yet (it does when you key up; listening works without it)"),
    row("Reflector", f.name ? `${f.name} ${f.module}` : "none"),
    row("State", f.state + (f.detail ? ` (${f.detail})` : ""), statusHelp.reflector(f)),
    row("Protocol", f.protocol === "dplus" ? "DPlus (REF)" : f.protocol === "dextra" ? "DExtra (XRF/XLX)" : null),
    row("Address", f.address ? `${f.host} (${f.address})` : null),
    row("Linked since", f.linked_since_unix ? new Date(f.linked_since_unix * 1000).toLocaleString() : null),
    row("Voice frames sent to the radio", status.frames_to_radio, statusHelp.frames(f)),
  ].join("");
  // A one-line summary at the top of the Status page.
  const issues = (radioRows + linkRows).split('class="attention"').length - 1;
  const sum = $("status-summary");
  sum.className = "status-summary " + (issues ? "warn" : "ok");
  sum.textContent = issues
    ? `${issues} ${issues === 1 ? "item needs" : "items need"} attention. What to do is shown under ${issues === 1 ? "it" : "each one"}, marked ⚠.`
    : "Everything looks normal.";
  document.querySelectorAll(".status-radio").forEach((el) => { el.innerHTML = radioRows; });
  document.querySelectorAll(".status-link").forEach((el) => { el.innerHTML = linkRows; });
  const sets = Object.entries(r.settings || {});
  $("radio-settings").innerHTML = sets.length
    ? sets.map(([k, v]) => row(k, v)).join("")
    : row("Nothing read yet", r.state === "connected" ? "the radio did not answer these reads" : "connect to the radio");
  const p = status.playout;
  $("playout").innerHTML = [
    row("Frames played", p.played),
    row("Lost frames filled with silence", p.filled),
    row("Arrived too late to play", p.late),
    row("Skipped to catch up", p.skipped),
    row("Overlapping streams held back", p.waited ?? 0),
  ].join("");
  renderSteps();
}

// ---------- reflector picker ----------
function modulesFor() {
  return "ABCDEFGHIJKLMNOPQRSTUVWXYZ".split("");
}
function fillModules(sel) {
  const s = $("sel-module");
  s.innerHTML = modulesFor().map((m) => `<option ${m === sel ? "selected" : ""}>${m}</option>`).join("");
}
function choose(name, module) {
  selected = { name, module: module || "C" };
  $("sel-name").textContent = name;
  fillModules(selected.module);
  $("sel-detail").textContent = "Linking…";
  setMsg("link-msg", "");
  renderPicker();
  if (typeof renderFavPick === "function" && settings) renderFavPick();
}
function favKey(name, module) { return `${name} ${module}`; }
function pickItem(name, module, desc, country) {
  const key = favKey(name, module || "");
  const fav = module && (settings?.favourites || []).includes(key);
  const sel = selected && selected.name === name && (!module || selected.module === module);
  const tag = name.startsWith("REF") ? '<span class="tag ref" aria-hidden="true">REF</span>' : '<span class="tag xrf" aria-hidden="true">' + esc(name.slice(0, 3)) + "</span>";
  const where = country === undefined ? "" : (country || "Unknown");
  const label = `${name}${module ? " " + module : ""}${where ? ", " + where : ""}${desc ? ", " + desc : ""}${sel ? ", selected" : ""}. Link`;
  const favLabel = `${fav ? "Remove" : "Add"} ${name} ${module} ${fav ? "from" : "to"} favorites`;
  return `<li class="${sel ? "sel" : ""}" data-name="${esc(name)}" data-module="${esc(module || "")}">
    <button type="button" class="pick" aria-label="${esc(label)}" ${sel ? 'aria-current="true"' : ""}>${tag}<span class="name">${esc(name)}${module ? " " + esc(module) : ""}</span>
    ${where ? `<span class="country ${country ? "" : "muted"}">${esc(where)}</span>` : ""}<span class="desc">${esc(desc || "")}</span></button>
    ${module ? `<button type="button" class="star ${fav ? "on" : ""}" data-fav="${esc(key)}" title="Favorite" aria-label="${esc(favLabel)}" aria-pressed="${fav ? "true" : "false"}"><span aria-hidden="true">${fav ? "★" : "☆"}</span></button>` : ""}
  </li>`;
}
// The country has its own column in the full list; don't repeat it.
function withoutCountry(desc, country) {
  return country && desc.startsWith(country + " · ") ? desc.slice(country.length + 3) : (desc === country ? "" : desc);
}
function firstStops() {
  const g = (directory.guide?.notes || []).filter((n) => n.first_stop && n.module);
  return g.length ? g : FIRST_STOPS;
}
function renderPicker() {
  $("first-stops").innerHTML = firstStops().map((r) => pickItem(r.name, r.module, r.group ? `${r.group}: ${r.desc}` : r.desc)).join("");
  renderNets();
  renderRefInfo();
  const favs = settings?.favourites || [];
  $("favourites").innerHTML = favs.length
    ? favs.map((f) => { const [n, m] = f.split(" "); return pickItem(n, m, shortInfo(n, m)); }).join("")
    : '<li class="muted small">Star a reflector to keep it here.</li>';
  const q = $("search").value.trim().toUpperCase();
  const cf = $("country-filter").value;
  const all = directory.reflectors.filter((r) =>
    (!cf || (cf === "?" ? !r.country : r.country === cf)) &&
    (!q || r.name.includes(q) || searchIndex.get(r.name)?.includes(q)));
  $("all-count").textContent = all.length === directory.reflectors.length ? `(${all.length})` : `(${all.length} of ${directory.reflectors.length})`;
  $("all").innerHTML = all.slice(0, 300).map((r) =>
    pickItem(r.name, "", withoutCountry(shortInfo(r.name), r.country) || (r.protocol === "dplus" ? "DPlus" : "DExtra"), r.country || "")).join("")
    + (all.length > 300 ? `<li class="muted small">${all.length - 300} more; type to narrow the list.</li>` : "");
}
$("search").addEventListener("input", renderPicker);
$("country-filter").addEventListener("change", renderPicker);
document.querySelectorAll(".picks").forEach((ul) => ul.addEventListener("click", async (e) => {
  const star = e.target.closest("[data-fav]");
  if (star) {
    e.stopPropagation();
    const on = !star.classList.contains("on");
    settings.favourites = await call("set_favourite", { entry: star.dataset.fav, on });
    const listId = ul.id;
    renderPicker();
    renderFavPick();
    document.querySelector(`#${listId} [data-fav="${CSS.escape(star.dataset.fav)}"]`)?.focus();
    return;
  }
  const li = e.target.closest("li[data-name]");
  if (li) {
    const listId = ul.id, idx = [...ul.querySelectorAll("li[data-name]")].indexOf(li);
    choose(li.dataset.name, li.dataset.module || undefined);
    linkSelected();
    // The list was redrawn; put keyboard focus back where it was.
    document.querySelectorAll(`#${listId} li[data-name]`)[idx]?.querySelector(".pick")?.focus();
  }
}));
function isLinked() {
  const f = status?.reflector;
  return !!f && (f.state === "linked" || f.state === "linking");
}
// Picking a reflector links it straight away. The service drops the
// current link first, so this is one step: unlink the old, link the new.
let linkTimer = null;
function linkSelected(delay = 0) {
  clearTimeout(linkTimer);
  if (!selected) return;
  linkTimer = setTimeout(async () => {
    const f = status?.reflector;
    const module = $("sel-module").value || selected.module;
    if (isLinked() && f.name === selected.name && f.module === module) return;
    setMsg("link-msg", "");
    await call("link", { name: selected.name, module }, "link-msg");
  }, delay);
}
$("sel-module").addEventListener("change", () => {
  if (selected) selected.module = $("sel-module").value;
  renderFavPick(); renderRefInfo();
  // Changing the module while linked moves the link to the new module.
  if (isLinked()) linkSelected(600);
});
$("btn-link").addEventListener("click", async () => {
  setMsg("link-msg", "");
  clearTimeout(linkTimer);
  if (isLinked()) {
    await call("unlink", {}, "link-msg");
    return;
  }
  if (!selected) { setMsg("link-msg", "Choose a reflector first.", "bad"); return; }
  linkSelected();
});

// ---------- radio TO field ----------
// In Terminal Mode the radio only sends a call to the app when TO is a
// Gateway CQ: "/" then a reflector and module, such as /REF030C. A plain
// CQCQCQ is a local call and never leaves the radio.
function talkTo() {
  const f = status?.reflector || {};
  const linked = f.name && (f.state === "linked" || f.state === "linking");
  const name = linked ? f.name : selected?.name || "REF030";
  const module = linked ? f.module : $("sel-module").value || selected?.module || "C";
  return "/" + String(name).slice(0, 6).padEnd(6, " ") + String(module).slice(0, 1);
}
// The app sets TO itself when it links (and for the echo test), so this
// notice only shows if the radio hasn't taken it after a few seconds.
let toWrongSince = 0;
function renderTo() {
  const r = status?.radio || {};
  const f = status?.reflector || {};
  const to = (r.to_call || "").trim();
  const needed = f.state === "linked" || !!status?.test?.echo;
  const wrong = r.state === "connected" && needed && r.to_call != null && !to.startsWith("/");
  toWrongSince = wrong ? toWrongSince || Date.now() : 0;
  const show = wrong && Date.now() - toWrongSince > 6000;
  $("to-callout").hidden = !show;
  if (show) {
    $("to-value").textContent = `"${to || "blank"}"`;
    $("btn-set-to").textContent = `Set TO to ${talkTo()}`;
    $("to-example").textContent = talkTo();
  }
}
$("btn-set-to").addEventListener("click", async () => {
  const want = talkTo();
  setMsg("to-msg", "Asking the radio…");
  await call("set_radio_to", { to: want }, "to-msg");
  setTimeout(() => {
    const to = (status?.radio?.to_call || "").trim();
    if (to.startsWith("/")) setMsg("to-msg", "");
    else setMsg("to-msg", `The radio didn't take the change over the network. On the radio, choose TO › Direct Input (UR) and enter ${want}.`, "bad");
  }, 2500);
});

// ---------- favourites pick list ----------
function renderFavPick() {
  const favs = settings?.favourites || [];
  const sel = $("fav-pick");
  const cur = selected ? `${selected.name} ${$("sel-module").value || selected.module}` : "";
  sel.innerHTML = favs.length
    ? `<option value="">Choose a favorite…</option>` + favs.map((f) => `<option ${f === cur ? "selected" : ""}>${esc(f)}</option>`).join("")
    : `<option value="">None yet: press ☆ next to a reflector to add it</option>`;
  sel.disabled = !favs.length;
  const star = $("sel-star");
  const on = !!cur && favs.includes(cur);
  star.textContent = on ? "★" : "☆";
  star.classList.toggle("on", on);
  star.title = on ? "Remove from favorites" : "Add to favorites";
  star.setAttribute("aria-label", (on ? "Remove " : "Add ") + cur + (on ? " from favorites" : " to favorites"));
  star.setAttribute("aria-pressed", String(on));
  star.hidden = !selected;
}
$("fav-pick").addEventListener("change", (e) => {
  if (!e.target.value) return;
  const [n, m] = e.target.value.split(" ");
  choose(n, m);
  // Arrow keys on a closed list fire a change for every step: wait until
  // the choice settles before linking.
  linkSelected(600);
});
$("sel-star").addEventListener("click", async () => {
  if (!selected) return;
  const key = `${selected.name} ${$("sel-module").value || selected.module}`;
  const on = !(settings.favourites || []).includes(key);
  settings.favourites = await call("set_favourite", { entry: key, on });
  renderPicker();
  renderFavPick();
});

// ---------- audio test ----------
function renderTest() {
  const t = status?.test;
  if (!t) return;
  const btn = $("btn-replay");
  btn.disabled = !t.replay_from || t.playing;
  btn.textContent = t.playing ? "Playing…" : "▶ Play";
  btn.setAttribute("aria-label", t.playing ? "Playing" : "Play last again");
  btn.classList.toggle("playing", t.playing);
  $("replay-info").textContent = t.replay_from
    ? `Plays ${t.replay_from}'s last transmission (${t.replay_seconds.toFixed(0)} s) to the radio again, so you can check the audio any time.`
    : "Plays the last transmission heard to the radio again. Available once someone has talked on the reflector.";
  $("echo").checked = t.echo;
  $("echo-callout").hidden = !t.echo;
  $("echo-info").textContent = t.echo
    ? (t.last_radio_seconds != null
      ? `On. Heard your last transmission (${t.last_radio_seconds.toFixed(1)} s). Key up again to repeat. Turn off when done.`
      : "On. Key up, say a few words, let go: you'll hear yourself after a second and a half. While this is on, nothing goes to the reflector; turn it off to talk there.")
    : "Like a parrot: key up, talk, let go, and the app plays you back through the radio. Nothing is sent to the reflector.";
}
$("btn-replay").addEventListener("click", async () => {
  setMsg("test-msg", "");
  if (status?.radio?.state !== "connected") { setMsg("test-msg", "Connect to the radio first.", "bad"); return; }
  await call("replay_last", {}, "test-msg");
});
$("btn-echo-off").addEventListener("click", () => call("set_echo", { on: false }, "test-msg"));
$("echo").addEventListener("change", async (e) => {
  setMsg("test-msg", "");
  await call("set_echo", { on: e.target.checked }, "test-msg");
});

// ---------- setup ----------
const form = $("settings-form");
function fillForm() {
  const s = settings;
  form.radio_ip.value = s.radio_ip;
  form.radio_user.value = s.radio_user;
  form.callsign.value = s.callsign;
  form.firmware.value = s.firmware;
  form.local_module.value = s.local_module;
  form.remember_password.checked = s.remember_password;
  form.set_dv.checked = s.set_dv;
  form.auto_connect.checked = s.auto_connect;
  form.list_refresh_days.value = s.list_refresh_days;
  form.lookup_online.checked = s.lookup_online;
  form.logger_enabled.checked = !!s.logger_enabled;
  form.logger_host.value = s.logger_host ?? "127.0.0.1";
  form.logger_port.value = s.logger_port ?? 2237;
  form.logger_format.value = s.logger_format ?? "wsjtx";
  form.my_location.value = s.my_location ?? "";
  form.distance_units.value = s.distance_units === "km" ? "km" : "mi";
}
function readForm() {
  return {
    ...settings,
    radio_ip: form.radio_ip.value,
    radio_user: form.radio_user.value,
    callsign: form.callsign.value,
    firmware: form.firmware.value,
    local_module: (form.local_module.value || "B").slice(0, 1),
    remember_password: form.remember_password.checked,
    set_dv: form.set_dv.checked,
    auto_connect: form.auto_connect.checked,
    list_refresh_days: parseInt(form.list_refresh_days.value || "0", 10),
    lookup_online: form.lookup_online.checked,
    logger_enabled: form.logger_enabled.checked,
    logger_host: form.logger_host.value.trim() || "127.0.0.1",
    logger_port: parseInt(form.logger_port.value || "2237", 10),
    logger_format: form.logger_format.value,
    my_location: form.my_location.value.trim(),
    distance_units: form.distance_units.value,
  };
}
let qrzUser = "";
// Saves the QRZ login when it was changed on the form.
async function saveQrz() {
  const user = form.qrz_user.value.trim().toUpperCase();
  const pw = form.qrz_password.value;
  if (user === qrzUser && !pw) return false;
  await call("save_qrz_login", { user, password: pw }, "qrz-msg");
  form.qrz_password.value = "";
  for (const k in where) delete where[k];
  return true;
}
$("btn-test-logger").addEventListener("click", async () => {
  const b = $("btn-test-logger");
  setMsg("logger-msg", "Testing…");
  b.disabled = true;
  try {
    const r = await invoke("test_logger", {
      host: form.logger_host.value.trim() || "127.0.0.1",
      port: parseInt(form.logger_port.value || "0", 10) || 0,
      format: form.logger_format.value,
    });
    setMsg("logger-msg", r, "ok");
  } catch (e) {
    setMsg("logger-msg", String(e), "bad");
  } finally {
    b.disabled = false;
  }
});
$("btn-test-qrz").addEventListener("click", async () => {
  setMsg("qrz-msg", "");
  try {
    await saveQrz();
    await loadSettings();
    setMsg("qrz-msg", "Signing in to QRZ…");
    const r = await invoke("test_qrz");
    setMsg("qrz-msg", r, /no XML Data/.test(r) ? "warn" : "ok");
    loadMyPosition();
  } catch (e) {
    setMsg("qrz-msg", String(e), "bad");
  }
});
async function saveForm() {
  const s = readForm();
  const warning = await call("save_settings", { settings: s, password: form.password.value || null }, "settings-msg");
  setMsg("subnet-msg", warning || "", "warn");
  form.password.value = "";
  await saveQrz();
  await loadSettings();
  loadMyPosition();
}
form.addEventListener("submit", async (e) => {
  e.preventDefault();
  setMsg("settings-msg", "");
  await saveForm();
  setMsg("settings-msg", "Saved.", "ok");
});
$("btn-connect").addEventListener("click", async () => {
  setMsg("settings-msg", "");
  const st = status?.radio?.state;
  if (st === "connected" || st === "connecting") {
    await call("disconnect_radio", {}, "settings-msg");
    return;
  }
  await saveForm();
  termDismissed = false;
  await call("connect_radio", {}, "settings-msg");
  setMsg("settings-msg", "Connecting… The Operate page shows what to do next.");
  setTimeout(() => showTab("listen"), 900);
});
$("btn-connect-main").addEventListener("click", async () => {
  setMsg("connect-msg", "");
  const st = status?.radio?.state;
  if (st === "connected" || st === "connecting") {
    await call("disconnect_radio", {}, "connect-msg");
    return;
  }
  if (!setupComplete()) {
    showTab("setup");
    setMsg("settings-msg", "Fill these in first, then press Connect to radio.", "bad");
    return;
  }
  termDismissed = false;
  await call("connect_radio", {}, "connect-msg");
});
$("term-dismiss").addEventListener("click", () => { termDismissed = true; renderChips(); });
$("btn-details").addEventListener("click", () => setDetails($("details").hidden));
function setDetails(open) {
  $("details").hidden = !open;
  $("btn-details").setAttribute("aria-expanded", String(open));
  store.set("details-open", open ? "1" : "0");
}
let passwordSaved = false;
function setupComplete() {
  return !!(settings && settings.radio_ip && settings.callsign && settings.radio_user && passwordSaved);
}
async function loadSettings() {
  const v = await invoke("get_settings");
  settings = v.settings;
  settings.radio_user = v.radio_user;
  pcIp = v.pc_ip;
  passwordSaved = v.password_saved;
  qrzUser = v.qrz_user || "";
  form.qrz_user.value = qrzUser;
  form.qrz_password.placeholder = v.qrz_password_saved ? "saved (leave blank to keep it)" : "QRZ password";
  setMsg("subnet-msg", v.subnet_warning || "", "warn");
  form.password.placeholder = v.password_saved ? "saved (leave blank to keep it)" : "the radio's network password";
  fillForm();
  renderPicker();
  renderSteps();
}

function step(title, state, body) {
  const label = { ok: "Done", bad: "Needs attention", warn: "Can't check yet", "": "Waiting" }[state] ?? state;
  return `<li class="${state}"><div class="head"><span>${title}</span><span class="state ${state}">${label}</span></div>${body}</li>`;
}
function renderSteps() {
  if (!settings) return;
  const r = status?.radio || {}, g = status?.gateway || {}, f = status?.reflector || {};
  const ip = settings.radio_ip || "the radio's address";
  const pc = g.advertise_ip || pcIp || "this computer's IP address";
  const call = settings.callsign || "your callsign";
  const termCall = settings.callsign ? settings.callsign.toUpperCase().padEnd(7, " ").slice(0, 7) + "T" : "your callsign with T as the 8th character, e.g. N0CALL T";
  const reached = r.state === "connected" || /answered/.test(r.detail || "");
  const loginBad = r.state === "failed" && /login|in use/.test(r.detail || "");
  const steps = [
    step("1. Give The Radio A Fixed Network Address",
      reached ? "ok" : r.state === "failed" && !loginBad ? "bad" : "",
      `<ul>
        <li>Either set it on the radio: <span class="path">MENU › SET › Network › DHCP</span> = <b>OFF</b>, then set <span class="path">IP Address</span>, <span class="path">Subnet Mask</span> and <span class="path">Default Gateway</span> to suit your network.</li>
        <li>Or leave DHCP <b>ON</b> and add an address reservation (often called a static lease or DHCP reservation) for the radio in your router, so the router always gives it the same address. The router's list of connected devices shows the radio and its address.</li>
        <li>Enter the radio's address on the left (now: <b>${esc(ip)}</b>).</li>
        <li>Keep this computer's address fixed the same way (a reservation works here too), because step 4 points the radio at it.</li>
        <li>Connect the radio's LAN port to your network.</li>
        ${r.state === "failed" && !loginBad ? `<li class="msg bad">${esc(r.detail || "")}</li>` : ""}
      </ul>`),
    step("2. Turn On Network Control",
      r.state === "connected" ? "ok" : loginBad ? "bad" : "",
      `<ul>
        <li><span class="path">MENU › SET › Network › Network Control</span> = <b>ON</b>.</li>
        <li><span class="path">Network User1</span>: set an ID and password, and enter the same on the left.</li>
        <li>Close RS-BA1, wfview or anything else using the radio over the network; the radio allows one at a time.</li>
        ${loginBad ? `<li class="msg bad">${esc(r.detail || "")}</li>` : ""}
      </ul>`),
    step("3. DV Mode (The App Does This)",
      r.mode === "DV" ? "ok" : r.state === "connected" ? "warn" : "",
      `<ul><li>The app switches the radio to DV when it connects, and back to the previous mode when it closes. Nothing to do.</li></ul>`),
    step("4. Terminal Mode With The Internal Gateway",
      r.terminal_mode === true ? "ok" : r.terminal_mode === false ? "bad" : g.listening ? "warn" : "",
      `<ul>
        <li><span class="path">MENU › DV GW</span> (on page 2 of the menu).</li>
        <li><span class="path">Gateway Select</span> = <b>Internal Gateway (LAN)</b>.</li>
        <li><span class="path">Internal Gateway Settings › Gateway Repeater (Server IP/Domain)</span> = <b>${esc(pc)}</b> (this computer).</li>
        <li><span class="path">Gateway Type</span> = <b>Global</b>.</li>
        <li><span class="path">Terminal/AP Call sign</span> = <b>${esc(termCall)}</b>: your callsign with a different letter in the 8th place. It must <b>not</b> be exactly your own callsign, or the radio refuses it. Any letter you don't use elsewhere is fine; T for Terminal is easy to remember.</li>
        <li>Back on the DV GW screen, touch <b>&lt;&lt;Terminal Mode&gt;&gt;</b>. This is a button that switches the radio into Terminal Mode, not a status line. The radio's display then shows <b>Terminal Mode (Int)</b> under FROM.</li>
        <li>The app turns this step green once it sees the radio is in Terminal Mode (it notices within a few seconds of connecting).</li>
      </ul>`),
    step("5. Let The Radio Reach This Computer",
      g.listening ? "ok" : g.error ? "bad" : "",
      `<ul>
        <li>Allow the app through this computer's firewall on <b>private</b> networks (Windows and macOS ask the first time). The radio uses UDP ports 12345, 12346 and 40000.</li>
        <li>Close any other D-STAR gateway program on this computer; only one program can use those ports.</li>
        ${g.error ? `<li class="msg bad">${esc(g.error)}</li>` : ""}
      </ul>`),
    step("6. Callsign Registered For REF Reflectors",
      f.state === "linked" && f.protocol === "dplus" ? "ok" : f.state === "failed" && f.protocol === "dplus" ? "bad" : "",
      `<ul>
        <li>REF reflectors only accept registered callsigns. If yours isn't, register it once at <b>regist.dstargateway.org</b>. XRF and XLX reflectors don't need this.</li>
      </ul>`),
  ];
  $("steps").innerHTML = steps.join("");
}

// ---------- reflector lists ----------
function renderSources() {
  $("sources").innerHTML = directory.sources.map((s) =>
    `<tr><td>${esc(s.label)}</td><td>${s.entries ? `${s.entries} entries` : "not downloaded yet"}${s.updated_unix ? ", " + new Date(s.updated_unix * 1000).toLocaleDateString() : ""}${s.error ? `<br><span class="msg bad" title="${esc(s.error)}">Last download failed${s.entries ? "; using the saved copy" : ""}.</span>` : ""}</td></tr>`).join("");
  $("extra-file").textContent = directory.extra_file || "";
}
let searchIndex = new Map();
function buildSearchIndex() {
  searchIndex = new Map(directory.reflectors.map((r) => [r.name, searchText(r.name) + " " + (r.country || "UNKNOWN").toUpperCase()]));
  // Country filter: every country seen, busiest first after "All".
  const counts = new Map();
  let unknown = 0;
  for (const r of directory.reflectors) {
    if (r.country) counts.set(r.country, (counts.get(r.country) || 0) + 1);
    else unknown++;
  }
  const sel = $("country-filter");
  const keep = sel.value;
  sel.innerHTML = `<option value="">All countries</option>`
    + [...counts.entries()].sort((a, b) => a[0].localeCompare(b[0]))
      .map(([c, n]) => `<option value="${esc(c)}">${esc(c)} (${n})</option>`).join("")
    + (unknown ? `<option value="?">Unknown (${unknown})</option>` : "");
  sel.value = [...sel.options].some((o) => o.value === keep) ? keep : "";
}
async function loadDirectory() {
  directory = await invoke("get_directory");
  buildSearchIndex();
  renderSources();
  renderPicker();
}
$("btn-refresh").addEventListener("click", async (e) => {
  e.target.disabled = true;
  e.target.textContent = "Downloading…";
  try {
    directory = await invoke("refresh_directory");
    buildSearchIndex();
    renderSources();
    renderPicker();
  } finally {
    e.target.disabled = false;
    e.target.textContent = "Download lists now";
  }
});

// ---------- debug ----------
async function refreshLog() {
  const snap = await invoke("get_snapshot");
  $("log").textContent = snap.log_lines.slice(-300).join("\n");
  $("log").scrollTop = $("log").scrollHeight;
  $("log-dir").textContent = "Folder: " + snap.log_dir;
}
$("btn-logs").addEventListener("click", () => invoke("open_log_folder"));
$("btn-diag").addEventListener("click", async (e) => {
  const b = e.target;
  b.disabled = true;
  b.textContent = "Collecting…";
  setMsg("diag-msg", "");
  try {
    const path = await call("export_diagnostics", {}, "diag-msg");
    setMsg("diag-msg", "Saved " + path + ". Its folder has been opened for you.", "ok");
  } catch { /* message already shown */ } finally {
    b.disabled = false;
    b.textContent = "Download diagnostics";
  }
});
setInterval(() => { if ($("tab-debug").classList.contains("active")) refreshLog(); }, 3000);

// ---------- closing ----------
const win = T.window.getCurrentWindow();
let focusBeforeModal = null;
function openModal() {
  focusBeforeModal = document.activeElement;
  $("close-modal").hidden = false;
  $("close-cancel").focus();
}
function closeModal() {
  $("close-modal").hidden = true;
  if (focusBeforeModal) focusBeforeModal.focus();
}
win.onCloseRequested((e) => {
  e.preventDefault();
  openModal();
});
$("close-cancel").addEventListener("click", closeModal);
$("close-modal").addEventListener("keydown", (e) => {
  if (e.key === "Escape") { e.preventDefault(); closeModal(); return; }
  if (e.key !== "Tab") return;
  // Keep focus inside the dialog.
  const f = [$("close-cancel"), $("close-ok")];
  const i = f.indexOf(document.activeElement);
  e.preventDefault();
  f[(i + (e.shiftKey ? f.length - 1 : 1)) % f.length].focus();
});
$("close-ok").addEventListener("click", async (e) => {
  e.target.disabled = true;
  e.target.textContent = "Closing…";
  await invoke("quit_app");
});

// ---------- start ----------
let appVersion = "";
(async () => {
  fillModules("C");
  await loadSettings();
  loadMyPosition();
  await loadDirectory();
  const snap = await invoke("get_snapshot");
  appVersion = snap.app_version;
  $("about-version").textContent = appVersion ? "version " + appVersion : "";
  $("brand-version").textContent = appVersion ? "v" + appVersion : "";
  status = snap.status;
  heard = snap.heard;
  renderStatus();
  renderHeard();
  if (settings.last_reflector) {
    const [n, m] = settings.last_reflector.split(" ");
    choose(n, m);
  } else {
    choose(FIRST_STOPS[0].name, FIRST_STOPS[0].module);
  }
  renderStatus();
  setDetails(store.get("details-open") === "1");
  // Until setup is done, open on Setup; after that, on Listen.
  if (!setupComplete()) {
    $("welcome").hidden = false;
    showTab("setup");
  }
  await listen("status", (e) => { status = e.payload; renderStatus(); });
  await listen("heard", (e) => {
    const h = e.payload;
    const before = heard.find((x) => x.source === h.source && x.stream_id === h.stream_id);
    if (h.source === "reflector" && h.active && !before) {
      announce(`${h.callsign || "Someone"} is talking`);
    } else if (h.source === "reflector" && h.text && (!before || before.text !== h.text)) {
      announce(`${h.callsign}: ${h.text}`);
    }
    heard = [h, ...heard.filter((x) => !(x.source === h.source && x.stream_id === h.stream_id))].slice(0, 100);
    renderHeard();
  });
  await listen("directory", loadDirectory);
})();

// ---------- new version check (at most once a day) ----------
let update = null;
// Update check: GitHub's latest release, on start and every 6 hours.
// A new version shows as a bar (until "Not now") and as a pill in the
// header next to the version number (always, until updated).
async function checkUpdate(force = false) {
  const last = Number(store.get("update-checked") || 0);
  if (!force && Date.now() - last < 6 * 3600 * 1000 && !store.get("update-found")) {
    $("about-update").textContent = "You have the latest version (checked " + new Date(last).toLocaleString() + ").";
    return;
  }
  $("about-update").textContent = "Checking for a new version…";
  let failed = false;
  try { update = await invoke("check_update"); } catch { update = null; failed = true; }
  if (!failed) store.set("update-checked", String(Date.now()));
  store.set("update-found", update ? "1" : "");
  const pill = $("update-pill");
  pill.hidden = !update;
  if (failed) { $("about-update").textContent = "Couldn't reach GitHub to check for a new version."; return; }
  if (!update) { $("about-update").textContent = "You have the latest version."; return; }
  pill.textContent = `Update: v${update.version}`;
  $("about-update").textContent = `Version ${update.version} is available. Use the Update button at the top to get it.`;
  if (store.get("update-skip") === update.version) return;
  $("update-version").textContent = update.version;
  $("update-bar").hidden = false;
  announce(`Version ${update.version} of the app is available.`);
}
setInterval(() => checkUpdate(), 6 * 3600 * 1000);
$("btn-check-update").addEventListener("click", () => checkUpdate(true));
$("update-pill").addEventListener("click", () => { if (update) invoke("open_release", { url: update.url }).catch(() => {}); });
// About: links open in the browser through the app (project pages only).
const PROJECT = "https://github.com/AlarmGuyPro/Icom9700_DStar_Tools/";
for (const [id, path] of [["btn-project", ""], ["btn-licence", "blob/main/LICENSE"], ["btn-issues", "issues"]]) {
  $(id).addEventListener("click", () => invoke("open_release", { url: PROJECT + path }).catch(() => {}));
}
$("btn-update").addEventListener("click", () => { if (update) invoke("open_release", { url: update.url }).catch(() => {}); });
$("btn-update-later").addEventListener("click", () => {
  if (update) store.set("update-skip", update.version);
  $("update-bar").hidden = true;
});
setTimeout(checkUpdate, 5000);
