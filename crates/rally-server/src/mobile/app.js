"use strict";
// Rally phone client: same-origin PWA served by the PC's rally server.
// Auth is the HttpOnly pairing cookie set by /auth/connect/<code> — no
// provider credentials ever reach the phone. All server text is rendered
// with textContent (never innerHTML), so agent output cannot inject markup.
const $ = (id) => document.getElementById(id);
let current = null; // open session id
let currentTitle = "";
let sessions = [];
let active = {};
let permissions = [];
let installPrompt = null;
let tab = "sessions";

/* ---------- design skins + appearance (owner picks in More) ---------- */
const store = {
  get(k, d) { try { return localStorage.getItem(k) || d; } catch { return d; } },
  set(k, v) { try { localStorage.setItem(k, v); } catch {} },
};
function applyDesign() {
  const skin = store.get("rally-skin", "d");
  const mode = store.get("rally-mode", "system");
  const dark = mode === "dark" ||
    (mode === "system" && matchMedia("(prefers-color-scheme: dark)").matches);
  const root = document.documentElement;
  root.dataset.skin = skin;
  root.dataset.mode = mode;
  root.dataset.effective = skin === "b" || dark ? "dark" : "light";
  document.querySelector('meta[name="theme-color"]').content =
    getComputedStyle(root).getPropertyValue("--bg").trim() || "#f7f5f0";
  $("theme-btn").textContent = root.dataset.effective === "dark" ? "☀" : "☾";
  for (const b of document.querySelectorAll("[data-skin-choice]"))
    b.setAttribute("aria-checked", String(b.dataset.skinChoice === skin));
  for (const b of document.querySelectorAll("[data-mode-choice]"))
    b.setAttribute("aria-checked", String(b.dataset.modeChoice === mode));
}
for (const b of document.querySelectorAll("[data-skin-choice]"))
  b.onclick = () => { store.set("rally-skin", b.dataset.skinChoice); applyDesign(); toast("Design " + b.dataset.skinChoice.toUpperCase() + " applied"); };
for (const b of document.querySelectorAll("[data-mode-choice]"))
  b.onclick = () => { store.set("rally-mode", b.dataset.modeChoice); applyDesign(); };
$("theme-btn").onclick = () => {
  const next = document.documentElement.dataset.effective === "dark" ? "light" : "dark";
  store.set("rally-mode", next); applyDesign();
};
matchMedia("(prefers-color-scheme: dark)").addEventListener?.("change", applyDesign);
applyDesign();

/* ---------- helpers ---------- */
async function api(path, options) {
  const res = await fetch("/api" + path, {
    credentials: "same-origin",
    headers: { "content-type": "application/json", "x-rally-client": "phone-pwa" },
    ...options,
    body: options && options.body ? JSON.stringify(options.body) : undefined,
  });
  if (res.status === 401) throw new Error("Not paired. On your PC run `rally pair` and open the link / scan the QR again.");
  if (!res.ok) throw new Error("Rally answered " + res.status);
  const json = await res.json().catch(() => null);
  return json && typeof json === "object" && "data" in json ? json.data : json;
}
const asArray = (v) => (Array.isArray(v) ? v : []);
function el(tag, cls, text) {
  const n = document.createElement(tag);
  if (cls) n.className = cls;
  if (text != null) n.textContent = text;
  return n;
}
let toastTimer = null;
function toast(text) {
  const t = $("toast");
  t.textContent = text; t.hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => { t.hidden = true; }, 2600);
}
function relTime(ts) {
  if (!ts) return "";
  const s = Math.max(0, (Date.now() - ts) / 1000);
  if (s < 90) return "just now";
  if (s < 3600) return Math.round(s / 60) + "m ago";
  if (s < 86400) return Math.round(s / 3600) + "h ago";
  if (s < 604800) return Math.round(s / 86400) + "d ago";
  return new Date(ts).toLocaleDateString();
}
function greeting() {
  const h = new Date().getHours();
  return h < 5 ? "Up late?" : h < 12 ? "Good morning" : h < 18 ? "Good afternoon" : "Good evening";
}
$("greeting").textContent = greeting();

/* ---------- navigation ---------- */
function show(view) {
  for (const v of ["sessions", "approvals", "more", "thread"])
    $("view-" + v).hidden = v !== view;
  for (const b of document.querySelectorAll(".tab"))
    b.setAttribute("aria-selected", String(b.dataset.tab === view));
  $("appbar").hidden = view === "thread";
  if (view !== "thread") tab = view;
  window.scrollTo(0, 0);
}
for (const b of document.querySelectorAll(".tab"))
  b.onclick = () => { current = null; show(b.dataset.tab); refresh(); };

/* ---------- approvals ---------- */
function approvalCard(p) {
  const card = el("div", "card");
  card.append(el("div", "kicker", "Approval needed"));
  const what = [p.action, ...(p.resources || [])].filter(Boolean).join(" — ");
  card.append(el("div", "what", what || "Rally is waiting for your answer."));
  const row = el("div", "actions");
  for (const [label, decision] of [["Allow once", "once"], ["Always", "always"], ["Reject", "reject"]]) {
    if (decision === "always" && !(p.save && p.save.length)) continue;
    const b = el("button", "btn" + (decision === "once" ? " primary" : decision === "reject" ? " danger" : ""), label);
    b.onclick = async () => {
      b.disabled = true;
      try {
        await api(`/session/${encodeURIComponent(p.sessionID)}/permission/${encodeURIComponent(p.id)}/reply`,
          { method: "POST", body: { decision } });
        permissions = permissions.filter((x) => x.id !== p.id);
        renderApprovals();
        toast(decision === "reject" ? "Rejected" : "Approved — PC continues");
      } catch (e) { b.disabled = false; toast(e.message); }
    };
    row.append(b);
  }
  card.append(row);
  return card;
}
function renderApprovals() {
  for (const host of [$("approvals"), $("approvals-page"), $("thread-approvals")]) {
    host.replaceChildren();
    const list = host.id === "thread-approvals"
      ? permissions.filter((p) => p.sessionID === current) : permissions;
    for (const p of list) host.append(approvalCard(p));
  }
  $("approvals-empty").hidden = permissions.length > 0;
  $("needs-row").hidden = permissions.length === 0;
  $("needs-count").textContent = permissions.length ? String(permissions.length) : "";
  const badge = $("approval-badge");
  badge.hidden = permissions.length === 0;
  badge.textContent = String(permissions.length);
}

/* ---------- sessions ---------- */
function projectName(s) {
  const d = (s.location && s.location.directory) || "";
  const base = d.replace(/\/+$/, "").split("/").pop();
  return base && base !== "~" ? base : "No project";
}
function renderSessions() {
  const q = $("search").value.trim().toLowerCase();
  const ul = $("sessions");
  ul.replaceChildren();
  const list = sessions.filter((s) => !s.parentID &&
    (!q || (s.title || "").toLowerCase().includes(q) || projectName(s).toLowerCase().includes(q)));
  $("session-count").textContent = list.length ? String(list.length) : "";
  const groups = new Map();
  for (const s of list) {
    const k = projectName(s);
    if (!groups.has(k)) groups.set(k, []);
    groups.get(k).push(s);
  }
  for (const [name, rows] of groups) {
    const head = el("li", "project-head");
    head.append(el("span", "project-dot"), el("span", "project-name", name),
      el("span", "project-count", String(rows.length)));
    ul.append(head);
    for (const s of rows) {
      const li = el("li");
      const b = el("button", "session-row");
      const needs = permissions.some((p) => p.sessionID === s.id);
      b.append(el("span", "status-dot" + (needs ? " needs" : active[s.id] ? " running-dot" : "")));
      const main = el("span", "s-main");
      main.append(el("span", "s-title", s.title || "Untitled session"));
      const meta = el("span", "s-meta");
      meta.textContent = needs ? "waiting for approval" : active[s.id] ? "working" : "idle";
      main.append(meta);
      b.append(main, el("span", "s-time", relTime(s.time && s.time.updated)), el("span", "chev", "›"));
      b.onclick = () => openThread(s);
      li.append(b);
      ul.append(li);
    }
  }
  if (!list.length)
    ul.append(el("li", "hint", q ? "No sessions match." : "No sessions yet — tap + to start one."));
}
$("search").addEventListener("input", renderSessions);

/* ---------- thread ---------- */
function messageText(m) {
  if (typeof m.text === "string" && m.text) return m.text;
  return asArray(m.content)
    .map((p) => p.text || (p.type === "tool" ? "⚙ " + (p.name || "tool") : ""))
    .filter(Boolean).join("\n");
}
function renderMessages(messages) {
  const host = $("messages");
  host.replaceChildren();
  for (const m of messages) {
    const text = messageText(m);
    if (!text) continue;
    if (m.type !== "user" && text.startsWith("⚙")) {
      host.append(el("div", "msg tool", text.replace("⚙", "⚙").trim()));
      continue;
    }
    if (m.type === "user") {
      host.append(el("div", "msg user", text));
    } else {
      const div = el("div", "msg assistant");
      const img = el("img", "avatar");
      img.src = "/mobile/icon.svg"; img.alt = "";
      const body = el("div");
      body.append(el("span", "who", m.agent || "Rally"));
      body.append(document.createTextNode(text));
      div.append(img, body);
      host.append(div);
    }
  }
  window.scrollTo(0, document.body.scrollHeight);
}
function openThread(s) {
  current = s.id;
  currentTitle = s.title || "Session";
  $("thread-title").textContent = currentTitle;
  $("chip-model").textContent = (s.model && (s.model.id || s.model.modelID)) || "PC model";
  show("thread");
  refresh();
}
$("back").onclick = () => { current = null; show(tab); refresh(); };
$("new").onclick = async () => {
  try { openThread(await api("/session", { method: "POST", body: {} })); }
  catch (e) { toast(e.message); }
};
$("stop").onclick = async () => {
  if (current) await api(`/session/${encodeURIComponent(current)}/interrupt`, { method: "POST", body: {} }).catch(() => {});
  refresh();
};
$("attach").onclick = () => toast("Attachments from phone — coming next");

const draft = $("draft");
function syncComposer() {
  draft.style.height = "auto";
  draft.style.height = Math.min(draft.scrollHeight, 144) + "px";
  $("send").disabled = !draft.value.trim();
}
draft.addEventListener("input", syncComposer);
$("composer").onsubmit = async (e) => {
  e.preventDefault();
  const text = draft.value.trim();
  if (!text || !current) return;
  draft.value = ""; syncComposer();
  try {
    await api(`/session/${encodeURIComponent(current)}/prompt`, { method: "POST", body: { text } });
  } catch (err) {
    draft.value = text; syncComposer();
    const box = $("thread-error"); box.textContent = err.message; box.hidden = false;
  }
  refresh();
};

/* ---------- live data ---------- */
async function refresh() {
  try {
    const [list, act, perms] = await Promise.all([
      api("/session?limit=100&order=desc"),
      api("/session/active").catch(() => ({})),
      api("/permission/request").catch(() => []),
    ]);
    sessions = asArray(list);
    active = act && typeof act === "object" ? act : {};
    const before = permissions.length;
    permissions = asArray(perms).filter((p) => p && p.id && p.sessionID);
    if (permissions.length > before) notify("Rally needs your approval", "Open Rally on your phone to answer.");
    $("conn").replaceChildren(el("i", "dot"), document.createTextNode("connected to your PC"));
    $("conn-more").textContent = "connected to your PC";
    $("list-error").hidden = true;
    renderSessions();
    renderApprovals();
    const running = !!(current && active[current]);
    $("stop").hidden = !running;
    $("thread-status").textContent = running ? "running on your PC" : "idle";
    if (current) {
      const msgs = asArray(await api(`/session/${encodeURIComponent(current)}/message?order=desc&limit=100`));
      renderMessages(msgs.reverse());
    }
  } catch (e) {
    $("conn").replaceChildren(el("i", "dot off"), document.createTextNode("reconnecting…"));
    $("conn-more").textContent = "reconnecting…";
    const err = $("list-error");
    err.textContent = e.message; err.hidden = false;
  }
}
function connectEvents() {
  const src = new EventSource("/api/event");
  src.onmessage = () => refresh();
  src.onerror = () => {};
}
connectEvents();
setInterval(refresh, 15000);
document.addEventListener("visibilitychange", () => { if (!document.hidden) refresh(); });
show("sessions");
refresh();
syncComposer();

/* Install + notifications (secure context only, honest in docs). */
window.addEventListener("beforeinstallprompt", (e) => {
  e.preventDefault(); installPrompt = e; $("install").hidden = false;
});
$("install").onclick = async () => { if (installPrompt) { installPrompt.prompt(); installPrompt = null; $("install").hidden = true; } };
if ("Notification" in window && window.isSecureContext && Notification.permission === "default") $("notify").hidden = false;
$("notify").onclick = async () => { await Notification.requestPermission(); $("notify").hidden = true; };
function notify(title, body) {
  if ("Notification" in window && Notification.permission === "granted" && document.hidden)
    new Notification(title, { body, icon: "/mobile/icon.svg" });
}
if ("serviceWorker" in navigator) navigator.serviceWorker.register("/mobile/sw.js", { scope: "/mobile/" }).catch(() => {});
