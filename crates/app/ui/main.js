// Settings window logic. Talks to the Rust side through the Tauri global API.
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (id) => document.getElementById(id);
const form = $("settings");
const NUMBER_FIELDS = ["retention_hours", "max_snapshots", "poll_secs", "settle_secs"];
const BOOL_FIELDS = ["auto_restore", "start_at_login", "notifications"];

const STATE_LABELS = {
  active: "In progress",
  ended_unsaved: "Unsaved (not restored)",
  restored: "Restored for Live",
  crashed: "Live crashed",
};

function describeStatus(s) {
  switch (s.kind) {
    case "idle": return "Waiting for Ableton Live";
    case "protecting":
      return s.snapshots ? `Protecting unsaved set (${s.snapshots} snapshot${s.snapshots === 1 ? "" : "s"})` : "Protecting unsaved set";
    case "saved_set": return "Set saved: Live's own backups apply";
    case "problem": return `Problem: ${s.message}`;
    default: return "Unknown";
  }
}

function showStatus(s) {
  const el = $("status");
  el.textContent = describeStatus(s);
  el.className = "status" + (s.kind === "protecting" ? " protecting" : s.kind === "problem" ? " problem" : "");
}

function showMessage(text) {
  const el = $("message");
  el.textContent = text;
  el.hidden = !text;
}

function fillSettings(settings) {
  for (const f of NUMBER_FIELDS) form.elements[f].value = settings[f];
  for (const f of BOOL_FIELDS) form.elements[f].checked = !!settings[f];
}

function readSettings() {
  const s = {};
  for (const f of NUMBER_FIELDS) s[f] = Number(form.elements[f].value);
  for (const f of BOOL_FIELDS) s[f] = form.elements[f].checked;
  return s;
}

function formatTime(unix) {
  return new Date(unix * 1000).toLocaleString();
}

async function refreshSessions() {
  const sessions = await invoke("list_sessions");
  const body = $("sessions");
  body.replaceChildren();
  if (!sessions.length) {
    const row = body.insertRow();
    const cell = row.insertCell();
    cell.colSpan = 4;
    cell.className = "muted";
    cell.textContent = "No sessions";
    return;
  }
  for (const s of sessions) {
    const row = body.insertRow();
    row.insertCell().textContent = formatTime(s.created_unix);
    row.insertCell().textContent = STATE_LABELS[s.state] || s.state;
    row.insertCell().textContent = s.snapshot_count;
    row.insertCell().textContent = s.live_version;
  }
}

form.addEventListener("submit", async (event) => {
  event.preventDefault();
  try {
    const saved = await invoke("save_settings", { settings: readSettings() });
    fillSettings(saved);
    $("saved").textContent = "Saved";
    setTimeout(() => ($("saved").textContent = ""), 2000);
  } catch (e) {
    $("saved").textContent = String(e);
  }
});

$("restore").addEventListener("click", async () => {
  showMessage(await invoke("restore_latest"));
  refreshSessions();
});

$("open").addEventListener("click", async () => {
  try {
    await invoke("open_sessions_folder");
  } catch (e) {
    showMessage(String(e));
  }
});

async function init() {
  showStatus(await invoke("get_status"));
  fillSettings(await invoke("get_settings"));
  await refreshSessions();
  const info = await invoke("app_info");
  $("info").textContent =
    `Version ${info.version} · Live preferences: ${info.live_prefs || "not found"} · ` +
    `Sessions: ${info.sessions_root} · Log: ${info.log_file}`;
  await listen("status", (e) => showStatus(e.payload));
  await listen("sessions-changed", () => refreshSessions());
}

init().catch((e) => showMessage(String(e)));
