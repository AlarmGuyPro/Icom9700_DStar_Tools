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

// ---------- tabs ----------
document.querySelectorAll(".tab").forEach((b) => {
  b.addEventListener("click", () => {
    document.querySelectorAll(".tab").forEach((x) => x.classList.toggle("active", x === b));
    document.querySelectorAll(".page").forEach((p) => p.classList.toggle("active", p.id === "tab-" + b.dataset.tab));
    if (b.dataset.tab === "debug") refreshLog();
  });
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
function renderNow() {
  const fromRefl = heard.filter((h) => h.source === "reflector" || h.source === "radio");
  const cur = fromRefl.find((h) => h.active) || fromRefl[0];
  const card = $("now");
  if (!cur) return;
  card.classList.toggle("talking", !!cur.active);
  $("now-label").textContent = cur.active
    ? (cur.source === "radio" ? "You are transmitting" : "Talking now")
    : "Last heard " + fmtAgo(cur.ended_unix_ms || cur.started_unix_ms);
  const c = $("now-call");
  c.textContent = cur.callsign || "unknown";
  c.dataset.qrz = cur.callsign || "";
  $("now-suffix").textContent = cur.suffix ? "/" + cur.suffix : "";
  $("now-text").textContent = cur.text || "";
  const via = cur.rpt1 && cur.rpt1 !== cur.callsign ? "via " + cur.rpt1 : "";
  $("now-meta").textContent = [via, cur.active ? "" : fmtLen(cur.duration_ms)].filter(Boolean).join(" · ");
}
function renderHeard() {
  const rows = heard
    .filter((h) => h.source === "reflector" || h.source === "radio")
    .slice(0, 40)
    .map((h) => `<tr class="${h.active ? "active" : ""}">
      <td>${esc(fmtTime(h.started_unix_ms))}</td>
      <td>${callLink(h.callsign)}${h.source === "radio" ? ' <span class="muted small">(you)</span>' : ""}</td>
      <td>${esc(h.text || "")}</td>
      <td>${h.active ? "talking" : esc(fmtLen(h.duration_ms))}</td>
      <td>${h.active ? "" : h.loss_percent.toFixed(1) + "%"}</td></tr>`);
  $("heard-body").innerHTML = rows.join("") || '<tr><td colspan="5" class="muted">Nothing yet.</td></tr>';
  $("health-body").innerHTML = heard
    .filter((h) => !h.active)
    .slice(0, 60)
    .map((h) => `<tr><td>${esc(fmtTime(h.started_unix_ms))}</td><td>${esc(h.source)}</td><td>${esc(h.callsign)}</td>
      <td>${h.frames}</td><td>${h.loss_percent.toFixed(1)}%</td><td>${h.jitter_ms.toFixed(1)} ms</td></tr>`)
    .join("");
  renderNow();
}
setInterval(renderNow, 5000);

// ---------- status ----------
function pill(el, text, kind) {
  el.textContent = text;
  el.className = "pill" + (kind ? " " + kind : "");
}
function row(k, v) {
  return `<tr><td>${esc(k)}</td><td>${esc(v ?? "—")}</td></tr>`;
}
function renderStatus() {
  if (!status) return;
  const r = status.radio, g = status.gateway, f = status.reflector;
  const rk = r.state === "connected" ? "ok" : r.state === "failed" ? "bad" : r.state === "connecting" ? "warn" : "";
  pill($("pill-radio"), "Radio: " + (r.state === "connected" ? (r.mode || "connected") : r.state), rk);
  const fk = f.state === "linked" ? "ok" : f.state === "failed" ? "bad" : f.state === "linking" ? "warn" : "";
  pill($("pill-refl"), f.name ? `${f.name} ${f.module} ${f.state}` : "Not linked", fk);

  const linked = f.state === "linked" || f.state === "linking";
  $("btn-link").textContent = linked ? "Unlink" : "Link";
  $("btn-link").classList.toggle("primary", !linked);
  if (linked && f.name) {
    $("sel-name").textContent = `${f.name} ${f.module}`;
    $("sel-detail").textContent = f.state === "linked"
      ? `Linked over ${f.protocol === "dplus" ? "DPlus" : "DExtra"} via ${f.host || f.address}`
      : (f.detail || "Linking…");
  } else if (f.state === "failed") {
    $("sel-detail").textContent = f.detail || "The link failed.";
  } else if (selected) {
    $("sel-detail").textContent = "Press Link to listen.";
  }
  $("btn-connect").textContent = r.state === "connected" || r.state === "connecting" ? "Disconnect radio" : "Connect to radio";

  $("status-radio").innerHTML = [
    row("App version", appVersion),
    row("Radio", r.model || "IC-9700"),
    row("Firmware (entered in Setup)", settings?.firmware || "not entered"),
    row("Connection", r.state + (r.detail ? ` (${r.detail})` : "")),
    row("Radio IP", r.ip),
    row("Mode", r.mode),
    row("Frequency", r.frequency_hz ? (r.frequency_hz / 1e6).toFixed(4) + " MHz" : "not reported (normal in Terminal Mode)"),
    row("Transmitting", r.transmitting == null ? null : r.transmitting ? "yes" : "no"),
  ].join("");
  $("status-link").innerHTML = [
    row("Gateway", g.listening ? `listening on UDP 12345, 12346, 40000` : g.error || "not started (connect to the radio)"),
    row("This PC's address for the radio", g.advertise_ip || pcIp),
    row("Radio has checked in", g.radio_registered ? `yes (${g.radio_call || ""})` : "not yet (it does when you key up; listening works without it)"),
    row("Reflector", f.name ? `${f.name} ${f.module}` : "none"),
    row("State", f.state + (f.detail ? ` (${f.detail})` : "")),
    row("Protocol", f.protocol === "dplus" ? "DPlus (REF)" : f.protocol === "dextra" ? "DExtra (XRF/XLX)" : null),
    row("Address", f.address ? `${f.host} (${f.address})` : null),
    row("Linked since", f.linked_since_unix ? new Date(f.linked_since_unix * 1000).toLocaleString() : null),
    row("Voice frames sent to the radio", status.frames_to_radio),
  ].join("");
  const p = status.playout;
  $("playout").innerHTML = [
    row("Frames played", p.played),
    row("Lost frames filled with silence", p.filled),
    row("Arrived too late to play", p.late),
    row("Skipped to catch up", p.skipped),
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
  selected = { name, module: module || $("sel-module").value || "C" };
  $("sel-name").textContent = name;
  fillModules(selected.module);
  $("sel-detail").textContent = "Press Link to listen.";
  setMsg("link-msg", "");
}
function favKey(name, module) { return `${name} ${module}`; }
function pickItem(name, module, desc) {
  const key = favKey(name, module || "");
  const fav = module && (settings?.favourites || []).includes(key);
  return `<li data-name="${esc(name)}" data-module="${esc(module || "")}">
    <span class="name">${esc(name)}${module ? " " + esc(module) : ""}</span>
    <span class="desc">${esc(desc || "")}</span>
    ${module ? `<button class="star ${fav ? "on" : ""}" data-fav="${esc(key)}" title="Favourite">${fav ? "★" : "☆"}</button>` : ""}
  </li>`;
}
function renderPicker() {
  $("first-stops").innerHTML = FIRST_STOPS.map((r) => pickItem(r.name, r.module, r.desc)).join("");
  const favs = settings?.favourites || [];
  $("favourites").innerHTML = favs.length
    ? favs.map((f) => { const [n, m] = f.split(" "); return pickItem(n, m, ""); }).join("")
    : '<li class="muted small">Star a reflector to keep it here.</li>';
  const q = $("search").value.trim().toUpperCase();
  const all = directory.reflectors.filter((r) => !q || r.name.includes(q));
  $("all-count").textContent = `(${directory.reflectors.length})`;
  $("all").innerHTML = all.slice(0, 300).map((r) =>
    pickItem(r.name, "", r.protocol === "dplus" ? "REF, DPlus" : "XRF/XLX, DExtra")).join("")
    + (all.length > 300 ? `<li class="muted small">${all.length - 300} more; type to narrow the list.</li>` : "");
}
$("search").addEventListener("input", renderPicker);
document.querySelectorAll(".picks").forEach((ul) => ul.addEventListener("click", async (e) => {
  const star = e.target.closest("[data-fav]");
  if (star) {
    e.stopPropagation();
    const on = !star.classList.contains("on");
    settings.favourites = await call("set_favourite", { entry: star.dataset.fav, on });
    renderPicker();
    return;
  }
  const li = e.target.closest("li[data-name]");
  if (li) choose(li.dataset.name, li.dataset.module || undefined);
}));
$("sel-module").addEventListener("change", () => { if (selected) selected.module = $("sel-module").value; });
$("btn-link").addEventListener("click", async () => {
  setMsg("link-msg", "");
  const f = status?.reflector;
  if (f && (f.state === "linked" || f.state === "linking")) {
    await call("unlink", {}, "link-msg");
    return;
  }
  if (!selected) { setMsg("link-msg", "Choose a reflector first.", "bad"); return; }
  if (status?.radio?.state !== "connected") {
    setMsg("link-msg", "Not connected to the radio yet: you'll see who is talking here, but no audio reaches the radio until it is connected (Setup page).");
  }
  await call("link", { name: selected.name, module: $("sel-module").value }, "link-msg");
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
  form.record_packets.checked = s.record_packets;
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
    record_packets: form.record_packets.checked,
  };
}
async function saveForm() {
  const s = readForm();
  await call("save_settings", { settings: s, password: form.password.value || null }, "settings-msg");
  form.password.value = "";
  await loadSettings();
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
  await call("connect_radio", {}, "settings-msg");
  setMsg("settings-msg", "Connecting…");
});
async function loadSettings() {
  const v = await invoke("get_settings");
  settings = v.settings;
  pcIp = v.pc_ip;
  form.password.placeholder = v.password_saved ? "saved (leave blank to keep it)" : "the radio's network password";
  fillForm();
  renderPicker();
  renderSteps();
}

function step(title, state, body) {
  const label = { ok: "Done", bad: "Needs attention", warn: "Can't check yet", "": "Waiting" }[state] ?? state;
  return `<li><div class="head"><span>${title}</span><span class="state ${state}">${label}</span></div>${body}</li>`;
}
function renderSteps() {
  if (!settings) return;
  const r = status?.radio || {}, g = status?.gateway || {}, f = status?.reflector || {};
  const ip = settings.radio_ip || "the radio's address";
  const pc = g.advertise_ip || pcIp || "this computer's IP address";
  const call = settings.callsign || "your callsign";
  const reached = r.state === "connected" || /answered/.test(r.detail || "");
  const loginBad = r.state === "failed" && /login|in use/.test(r.detail || "");
  const steps = [
    step("1. Give the radio a fixed network address",
      reached ? "ok" : r.state === "failed" && !loginBad ? "bad" : "",
      `<ul>
        <li>On the radio: <span class="path">MENU › SET › Network › DHCP</span> = <b>OFF</b>.</li>
        <li>Set <span class="path">IP Address</span>, <span class="path">Subnet Mask</span> and <span class="path">Default Gateway</span> to suit your network, then enter that IP address on the left (now: <b>${esc(ip)}</b>).</li>
        <li>Connect the radio's LAN port to your network.</li>
        ${r.state === "failed" && !loginBad ? `<li class="msg bad">${esc(r.detail || "")}</li>` : ""}
      </ul>`),
    step("2. Turn on network control",
      r.state === "connected" ? "ok" : loginBad ? "bad" : "",
      `<ul>
        <li><span class="path">MENU › SET › Network › Network Control</span> = <b>ON</b>.</li>
        <li><span class="path">Network User1</span>: set an ID and password, and enter the same on the left.</li>
        <li>Close RS-BA1, wfview or anything else using the radio over the network; the radio allows one at a time.</li>
        ${loginBad ? `<li class="msg bad">${esc(r.detail || "")}</li>` : ""}
      </ul>`),
    step("3. DV mode (the app does this)",
      r.mode === "DV" ? "ok" : r.state === "connected" ? "warn" : "",
      `<ul><li>The app switches the radio to DV when it connects, and back to the previous mode when it closes. Nothing to do.</li></ul>`),
    step("4. Terminal Mode with the Internal Gateway",
      g.radio_registered ? "ok" : g.listening ? "warn" : "",
      `<ul>
        <li><span class="path">MENU › DV GW</span> (on page 2 of the menu).</li>
        <li><span class="path">Gateway Select</span> = <b>Internal Gateway (LAN)</b>.</li>
        <li><span class="path">Internal Gateway Settings › Gateway Repeater (Server IP/Domain)</span> = <b>${esc(pc)}</b> (this computer).</li>
        <li><span class="path">Gateway Type</span> = <b>Global</b>.</li>
        <li><span class="path">Terminal/AP Call sign</span> = <b>${esc(call)}</b>.</li>
        <li>Back on the DV GW screen, touch <b>&lt;&lt;Terminal Mode&gt;&gt;</b>. This is a button that switches the radio into Terminal Mode, not a status line. The radio's display then shows <b>Terminal Mode (Int)</b> under FROM.</li>
        <li>Listening works straight away. The app can only confirm this step after you key up once, because that's when the radio first contacts it.</li>
      </ul>`),
    step("5. Let the radio reach this computer",
      g.listening ? "ok" : g.error ? "bad" : "",
      `<ul>
        <li>Allow the app through this computer's firewall on <b>private</b> networks (Windows and macOS ask the first time). The radio uses UDP ports 12345, 12346 and 40000.</li>
        <li>Close any other D-STAR gateway program on this computer; only one program can use those ports.</li>
        ${g.error ? `<li class="msg bad">${esc(g.error)}</li>` : ""}
      </ul>`),
    step("6. Callsign registered for REF reflectors",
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
async function loadDirectory() {
  directory = await invoke("get_directory");
  renderSources();
  renderPicker();
}
$("btn-refresh").addEventListener("click", async (e) => {
  e.target.disabled = true;
  e.target.textContent = "Downloading…";
  try {
    directory = await invoke("refresh_directory");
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
setInterval(() => { if ($("tab-debug").classList.contains("active")) refreshLog(); }, 3000);

// ---------- closing ----------
const win = T.window.getCurrentWindow();
win.onCloseRequested((e) => {
  e.preventDefault();
  $("close-modal").hidden = false;
});
$("close-cancel").addEventListener("click", () => { $("close-modal").hidden = true; });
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
  await loadDirectory();
  const snap = await invoke("get_snapshot");
  appVersion = snap.app_version;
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
  if (!settings.radio_ip) document.querySelector('.tab[data-tab="setup"]').click();
  await listen("status", (e) => { status = e.payload; renderStatus(); });
  await listen("heard", (e) => {
    const h = e.payload;
    heard = [h, ...heard.filter((x) => !(x.source === h.source && x.stream_id === h.stream_id))].slice(0, 100);
    renderHeard();
  });
  await listen("directory", loadDirectory);
})();
