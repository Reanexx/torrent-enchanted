import { size, speed, rate, sizeOf, percent, duration, prettyName } from "./format.js";
import { settingsPage } from "./settings.js";
import { scanPage } from "./scan.js";
import { t, setLanguage } from "./i18n.js";
import { icon } from "./icons.js";

const { core, window: win, dialog, webview, app } = window.__TAURI__;
const call = core.invoke;
const $ = (id) => document.getElementById(id);
const still = matchMedia("(prefers-reduced-motion: reduce)");
const GLIDE = { duration: 320, easing: "cubic-bezier(.2,.8,.2,1)" };

for (const el of document.querySelectorAll("[data-icon]")) el.append(icon(el.dataset.icon));

/** Build an element. Text always goes in as text: torrent names come from strangers. */
function h(tag, props = {}, ...children) {
  const el = document.createElement(tag);
  for (const [k, v] of Object.entries(props)) k in el ? (el[k] = v) : el.setAttribute(k, v);
  el.append(...children);
  return el;
}
const put = (el, text) => { if (el.textContent !== text) el.textContent = text; };
const attr = (el, k, v) => { if (el.getAttribute(k) !== String(v)) el.setAttribute(k, v); };

/** Keep `box`'s children matched to `items` by key, gliding the ones that move, appear or leave. */
function sync(box, items, key, create, update, animate = false) {
  animate &&= !still.matches;
  const kept = (el) => el.key !== undefined && !el.leaving;
  const old = new Map([...box.children].filter(kept).map((el) => [el.key, el]));
  const before = new Map(animate ? [...old].map(([k, el]) => [k, el.getBoundingClientRect().top]) : []);
  let at = box.firstElementChild;
  for (const item of items) {
    const k = key(item);
    const el = old.get(k) ?? Object.assign(create(item), { key: k });
    old.delete(k);
    update(el, item);
    while (at && !kept(at)) at = at.nextElementSibling;
    if (el === at) at = at.nextElementSibling;
    else box.insertBefore(el, at);
  }
  for (const el of old.values()) {
    if (!animate) { el.remove(); continue; }
    el.leaving = true;
    el.style.pointerEvents = "none";
    el.animate([{ height: `${el.offsetHeight}px`, opacity: 1 }, { height: "0px", opacity: 0 }], GLIDE).onfinish = () => el.remove();
  }
  if (!animate) return;
  for (const el of [...box.children].filter(kept)) {
    if (!before.has(el.key)) { el.animate([{ opacity: 0, transform: "translateY(-8px)" }, {}], GLIDE); continue; }
    const moved = before.get(el.key) - el.getBoundingClientRect().top;
    if (Math.abs(moved) > 1) el.animate([{ transform: `translateY(${moved}px)` }, {}], GLIDE);
  }
}

// ---------- state ----------
const ui = {
  rows: [], shown: [], selected: new Set(), current: null, details: null, ready: false, saveDir: "", opened: [], prefs: {}, shutdown: "off", diskFull: false,
  filter: { by: "status", value: "all" }, sort: { key: "added", flip: false }, tab: "overview",
};
const STATUS = { downloading: "Downloading", seeding: "Seeding", completed: "Completed", stopped: "Seeding stopped", queued: "Queued", paused: "Paused", checking: "Checking", metadata: "Finding peers", error: "Error" };
const GROUPS = [["all", "All torrents", "grid"], ["downloading", "Downloading", "download"], ["seeding", "Seeding", "upload"], ["completed", "Completed", "check"], ["paused", "Paused", "pause"]];
const TABS = [["overview", "Overview"], ["files", "Files"], ["peers", "Peers"], ["trackers", "Trackers"], ["log", "Activity"]];
const LABELS = ["Linux", "Media", "Tools"];
const LABEL_COLORS = ["#af9ae9", "#83cbbe", "#d3a279", "#8fb4ea", "#e08fb0", "#c3c779"];
const EXISTS = "files already exist";
const SORTS = {
  added: ["Date added", (r) => -r.added],
  name: ["Name", (r) => prettyName(r.name).toLowerCase()],
  size: ["Size", (r) => -r.size],
  progress: ["Progress", (r) => -(r.size ? r.done / r.size : 0)],
  down: ["Download speed", (r) => -r.down],
  up: ["Upload", (r) => -r.up],
  eta: ["ETA", (r) => r.eta ?? Infinity],
  seeds: ["Seeds", (r) => -r.seeds],
};

const active = (r) => ["downloading", "checking", "metadata", "queued"].includes(r.status);
const canResume = (r) => ["paused", "completed", "stopped", "queued", "error"].includes(r.status);
const canPause = (r) => active(r) || r.status === "seeding";
const inGroup = (r, g) => g === "all" || (g === "downloading" ? active(r) : g === "completed" ? ["completed", "stopped"].includes(r.status) : r.status === g);
const labels = () => [...new Set([...LABELS, ...ui.rows.map((r) => r.label).filter(Boolean).sort()])];
const find = (id) => ui.rows.find((r) => r.id === id);
const chosen = () => ui.rows.filter((r) => ui.selected.has(r.id));
/** An engine error in the user's language: the part before ": " is ours, the rest is detail. */
function problem(error) {
  const text = String(error);
  if (text === EXISTS) return t("Files with these names already exist. Resume to check and reuse them.");
  const [head, ...rest] = text.split(": ");
  const said = [t(head), ...rest].join(": ");
  return said[0].toUpperCase() + said.slice(1);
}

function visible() {
  const words = $("search").value.toLowerCase().split(/\s+/).filter(Boolean);
  const value = SORTS[ui.sort.key][1];
  const sign = ui.sort.flip ? -1 : 1;
  const compare = (a, b) => (typeof a === "string" ? a.localeCompare(b) : a === b ? 0 : a < b ? -1 : 1);
  return ui.rows
    .filter((r) => (ui.filter.by === "label" ? r.label === ui.filter.value : inGroup(r, ui.filter.value)))
    .filter((r) => words.every((w) => `${r.name} ${prettyName(r.name)} ${r.label}`.toLowerCase().includes(w)))
    .sort((a, b) => sign * compare(value(a), value(b)) || a.id.localeCompare(b.id));
}

// ---------- drawing ----------
function drawNav() {
  const create = (by, value, mark) => {
    const el = h("button", { className: "nav" }, mark, h("span"), h("small"));
    el.onclick = () => { ui.filter = { by, value }; scan.close(); draw(true); };
    return el;
  };
  const fill = (el, by, value, name, count) => {
    put(el.children[1], name);
    el.children[1].title = name;
    put(el.children[2], String(count));
    attr(el, "aria-current", !scan.isOpen() && ui.filter.by === by && ui.filter.value === value);
  };
  sync($("library"), GROUPS, (g) => g[0], ([id, , i]) => create("status", id, icon(i)), (el, [id, name]) => fill(el, "status", id, t(name), ui.rows.filter((r) => inGroup(r, id)).length));
  const all = labels();
  sync($("labels"), all, (l) => l, (l) => create("label", l, h("i", { className: "dot" })), (el, l) => {
    el.firstChild.style.color = LABEL_COLORS[all.indexOf(l) % LABEL_COLORS.length];
    fill(el, "label", l, l, ui.rows.filter((r) => r.label === l).length);
  });
  for (const box of [$("library"), $("labels")]) {
    const glide = box.querySelector(".glide") ?? box.insertBefore(h("div", { className: "glide" }), box.firstChild);
    const on = box.querySelector('[aria-current="true"]');
    glide.style.opacity = on ? 1 : 0;
    if (on) glide.style.transform = `translateY(${on.offsetTop}px)`;
  }
}

function newRow(r) {
  const cell = () => h("span", { role: "gridcell" });
  const el = h("div", { className: "row", role: "row" },
    h("div", { className: "who", role: "gridcell" }, h("span", { className: "tile" }, icon("file")), h("div", { className: "names" }, h("b"), h("small"))),
    cell(),
    h("div", { className: "state", role: "gridcell" }, h("p", {}, h("i", { className: "dot" }), h("span"), h("small")), h("div", { className: "bar" }, h("i"))),
    cell(), cell(), cell(), cell());
  el.onclick = (e) => pick(r.id, e);
  el.ondblclick = () => showFiles(r.id);
  el.oncontextmenu = (e) => {
    e.preventDefault();
    if (!ui.selected.has(r.id)) pick(r.id, {});
    openMenu(torrentMenu(), { x: e.clientX, y: e.clientY });
  };
  return el;
}

function fillRow(el, r) {
  const [who, bytes, state, down, up, eta, seeds] = el.children;
  const [name, sub] = who.lastChild.children;
  const [text, bar] = state.children;
  attr(el, "class", `row ${r.status}${r.status === "metadata" ? " looking" : ""}`);
  attr(el, "aria-selected", ui.selected.has(r.id));
  put(name, prettyName(r.name));
  name.title = r.name;
  put(sub, r.error ? problem(r.error) : [t(r.kind), r.label].filter(Boolean).join(" · "));
  sub.title = sub.textContent;
  put(bytes, r.size ? size(r.size) : "—");
  put(text.children[1], t(STATUS[r.status]));
  put(text.children[2], r.size ? `${percent(r.done, r.size)}%` : "");
  bar.firstChild.style.transform = r.status === "metadata" ? "" : `scaleX(${r.size ? r.done / r.size : 0})`;
  put(down, r.down ? speed(r.down) : "—");
  down.className = r.down ? "fast" : "";
  put(up, r.up ? speed(r.up) : "—");
  put(eta, r.status === "downloading" ? duration(r.eta) : "—");
  put(seeds, ["downloading", "seeding"].includes(r.status) ? `${r.seeds} / ${r.peers}` : "—");
}

function draw(animate = false) {
  const { rows } = ui;
  ui.shown = visible();
  drawNav();
  put($("title"), ui.filter.by === "label" ? ui.filter.value : t(GROUPS.find((g) => g[0] === ui.filter.value)[1]));
  const count = (g) => rows.filter((r) => inGroup(r, g)).length;
  put($("subtitle"), [
    t(rows.length === 1 ? "{n} torrent" : "{n} torrents", rows.length),
    count("downloading") && t("{n} downloading", count("downloading")),
    count("seeding") && t("{n} seeding", count("seeding")),
  ].filter(Boolean).join(" · "));
  sync($("rows"), ui.shown, (r) => r.id, newRow, fillRow, animate);
  $("empty").hidden = ui.shown.length > 0;
  put($("empty").children[0], t(rows.length ? "Nothing matches" : "No torrents yet"));
  put($("empty").children[1], t(rows.length ? "Try another search or list." : "Add a torrent file, or paste a magnet link with Ctrl V."));
  const sorted = ui.sort.key === "added" ? "name" : ui.sort.key;
  for (const b of document.querySelectorAll("[data-sort]")) attr(b, "class", b.dataset.sort !== sorted ? "" : ui.sort.flip ? "by flip" : "by");
  const sel = chosen();
  $("resume").disabled = !sel.some(canResume);
  $("pause").disabled = !sel.some(canPause);
  $("remove").disabled = !sel.length;
  drawDetails();
}

function drawDetails() {
  const r = find(ui.current);
  const d = ui.details?.id === ui.current ? ui.details : null;
  $("details").hidden = !r || document.body.classList.contains("no-details");
  if ($("details").hidden) return;
  put($("d-name"), prettyName(r.name));
  put($("d-file"), d?.file_name || r.name);
  $("d-file").title = $("d-file").textContent;
  const chip = $("d-chip");
  attr(chip, "class", `chip ${r.status}`);
  if (!chip.firstChild) chip.append(h("i", { className: "dot" }), h("span"));
  put(chip.lastChild, t(STATUS[r.status]));

  const tabs = $("tabs");
  sync(tabs, TABS, (x) => x[0], ([id]) => {
    const b = h("button", { role: "tab" }, h("b", { style: "font-weight: inherit" }), h("span"));
    b.onclick = () => { ui.tab = id; $("d-list").replaceChildren(); drawDetails(); };
    return b;
  }, (b, [id, name]) => {
    put(b.firstChild, t(name));
    put(b.lastChild, id === "peers" && r.seeds + r.peers ? String(r.seeds + r.peers) : "");
    b.lastChild.hidden = !b.lastChild.textContent;
    attr(b, "aria-selected", ui.tab === id);
  });
  const line = tabs.querySelector(".line") ?? tabs.appendChild(h("div", { className: "line" }));
  const on = tabs.querySelector('[aria-selected="true"]');
  line.style.transform = `translateX(${on.offsetLeft}px) scaleX(${on.offsetWidth / 100})`;

  $("d-overview").hidden = ui.tab !== "overview";
  $("d-list").hidden = ui.tab === "overview";
  if (ui.tab === "overview") drawStats(r, d);
  else drawList(d);
}

function drawStats(r, d) {
  const stats = [
    ["Downloaded", r.size ? sizeOf(r.done, r.size) : "—"],
    ["Time remaining", r.status === "downloading" ? duration(r.eta) : "—"],
    ["Share ratio", d && r.done ? (d.uploaded / r.done).toFixed(2) : "0.00"],
    ["Download speed", r.down ? rate(r.down, ui.prefs.units) : "—"],
    ["Connected peers", t("{n} peers", r.seeds + r.peers)],
    ["Available seeds", t("{n} seeds", r.seeds)],
  ];
  sync($("stats"), stats, (s) => s[0], ([name]) => h("div", {}, h("dt"), h("dd", { className: name === "Download speed" ? "hot" : "" })), (el, [name, value]) => {
    put(el.firstChild, t(name));
    put(el.lastChild, value);
    // The panel holds six; the average and anything cut short show on hover.
    el.title = name === "Download speed" ? `${value}\n${t("Average (10 s)")}: ${rate(r.avg, ui.prefs.units)}` : value;
  });
}

/** Draw the last minute of speed once per second, then slide it left until the next draw. */
const chart = { id: null, max: 1 };
function drawChart(history) {
  const N = 60, step = 100 / (N - 2);
  const v = [...Array(Math.max(0, N - history.length)).fill(0), ...history];
  const max = Math.max(...v, 1);
  const y = (n) => 100 - (n / max) * 96;
  const path = v.map((n, i) => `${i ? "L" : "M"}${(i * step).toFixed(2)} ${y(n).toFixed(2)}`).join("");
  const [line, area, dot] = [".line", ".area", "i"].map((s) => $("chart").querySelector(s));
  line.setAttribute("d", path);
  area.setAttribute("d", `${path}L${((N - 1) * step).toFixed(2)} 100L0 100Z`);
  const smooth = chart.id === ui.current && !still.matches;
  dot.style.transition = smooth ? "" : "none";
  dot.style.top = `${y(v[N - 1])}%`;
  const from = smooth ? max / chart.max : 1;
  for (const p of [line, area]) {
    p.getAnimations().forEach((a) => a.cancel());
    p.animate([{ transform: `translateX(0px) scaleY(${from})` }, { transform: `translateX(${-step}px) scaleY(1)` }], { duration: smooth ? 1000 : 0, fill: "forwards" });
  }
  Object.assign(chart, { id: ui.current, max });
}

const PRIORITIES = [["High", 1], ["Normal", 0], ["Low", -1]];
function priorityMenu(b, f) {
  const id = ui.current;
  toggleMenu(b, PRIORITIES.map(([name, p]) => [name, () => act(() => call("set_file_priority", { id, file: f.index, priority: p })), { on: f.priority === p }]), "right");
}
/** One line for a tracker or a web seed. */
function sourceStatus(x) {
  if (x.error) return problem(x.error);
  if (x.bytes !== undefined) return t("Web seed: {n}", size(x.bytes));
  return x.peers == null ? t("Not asked yet") : t(x.peers === 1 ? "{n} peer" : "{n} peers", x.peers);
}

let peerBytes = new Map();
function drawList(d) {
  const box = $("d-list");
  const note = (text) => { if (box.firstChild?.className !== "note" || box.textContent !== text) box.replaceChildren(h("p", { className: "note" }, text)); };
  const cell = (className) => h("span", { className });
  const wide = (el, text) => { put(el, text); el.title = text; };
  if (!d) return note("");
  const items = { files: d.files, peers: d.peers, trackers: [...d.trackers, ...d.web_seeds], log: d.log }[ui.tab];
  if (!items.length) return note(t({ files: "Files appear once peers send the list.", peers: "No peers connected", trackers: "No trackers. Peers come from DHT.", log: "No activity yet" }[ui.tab]));
  if (box.firstChild?.className === "note") box.replaceChildren();

  if (ui.tab === "files") {
    sync(box, items, (f) => f.index, (f) => {
      const check = h("input", { type: "checkbox", value: f.index });
      check.onchange = () => act(() => call("select_files", { id: ui.current, files: [...box.querySelectorAll("input:checked")].map((c) => +c.value) }));
      const watch = h("button", { type: "button", className: "mini" }, t("Play"));
      watch.onclick = () => act(() => call("watch", { id: ui.current, file: f.index }));
      const priority = h("button", { type: "button", className: "mini", title: t("Priority") });
      priority.onclick = () => priorityMenu(priority, priority.file);
      return h("label", { className: "item" }, check, cell("wide"), watch, priority, cell("num"), cell("num"));
    }, (el, f) => {
      const [check, name, watch, priority, done, bytes] = el.children;
      watch.hidden = !f.media;
      watch.disabled = !f.included;
      priority.file = f;
      priority.disabled = f.done >= f.size;
      attr(priority, "class", `mini p${f.priority}`);
      put(priority, t(PRIORITIES.find((p) => p[1] === f.priority)[0]));
      check.checked = f.included;
      wide(name, f.name);
      put(done, f.size ? `${percent(f.done, f.size)}%` : "—");
      put(bytes, size(f.size));
    });
  } else if (ui.tab === "peers") {
    const rate = (now, old) => (old === undefined ? 0 : Math.max(0, now - old) / d.gap);
    const peers = items.map((p) => ({ ...p, dv: rate(p.down, peerBytes.get(p.addr)?.down), uv: rate(p.up, peerBytes.get(p.addr)?.up) }));
    peers.sort((a, b) => b.down - a.down || a.addr.localeCompare(b.addr));
    sync(box, peers, (p) => p.addr, () => h("div", { className: "item" }, cell("wide"), cell("mid"), cell(""), cell("num"), cell("num")), (el, p) => {
      const [addr, client, kind, dv, uv] = el.children;
      wide(addr, p.addr);
      wide(client, p.client ?? "—");
      put(kind, p.kind);
      put(dv, `↓ ${speed(p.dv)}`);
      put(uv, `↑ ${speed(p.uv)}`);
    });
  } else if (ui.tab === "trackers") {
    sync(box, items, (x) => `${x.bytes === undefined} ${x.url}`, () => h("div", { className: "item" }, cell("wide"), cell("mid"), cell("mid")), (el, x) => {
      const [url, status, when] = el.children;
      wide(url, x.url);
      wide(status, sourceStatus(x));
      attr(status, "class", x.error ? "mid problem" : "mid");
      wide(when, x.next ? t("Asked again in {n}", duration(x.next)) : x.stopped ? t("Not used") : "");
    });
  } else {
    sync(box, items.map((l, i) => ({ ...l, i })).reverse(), (l) => `${l.time} ${l.i} ${l.text}`, () => h("div", { className: "item" }, cell("wide"), cell("")), (el, l) => {
      wide(el.firstChild, l.text.startsWith("Error: ") ? `${t("Error")}: ${problem(l.text.slice(7))}` : t(l.text));
      put(el.lastChild, new Date(l.time * 1000).toLocaleString(document.documentElement.lang, { dateStyle: "medium", timeStyle: "short" }));
    });
  }
}

// ---------- engine ----------
let polling = false, lastPoll = 0;
async function refresh(fromTimer = false) {
  if (polling) return;
  polling = true;
  try {
    const want = ui.current;
    const s = await call("poll", { selected: want });
    const now = performance.now();
    const ids = (rows) => rows.map((r) => r.id).sort().join();
    const listChanged = ui.ready && ids(s.rows) !== ids(ui.rows);
    Object.assign(ui, { rows: s.rows, ready: true, saveDir: s.save_dir });
    ui.opened.push(...s.opened);
    for (const id of ui.selected) if (!find(id)) ui.selected.delete(id);
    if (!find(ui.current)) {
      ui.current = [...ui.selected].at(-1) ?? visible()[0]?.id ?? null;
      if (ui.current) ui.selected.add(ui.current);
    }
    if (s.details && ui.current === want) ui.details = { ...s.details, id: want, gap: Math.max(0.2, (now - lastPoll) / 1000) };
    const online = s.dht || s.peers > 0;
    attr($("conn-dot"), "class", online ? "dot ok" : "dot");
    put($("conn-text"), t(online ? "Connected" : "Connecting"));
    put($("conn-dht"), t(s.dht ? "DHT online" : "DHT offline"));
    put($("f-down"), rate(s.down, ui.prefs.units));
    put($("f-up"), rate(s.up, ui.prefs.units));
    $("f-down").title = `${t("Average (10 s)")}: ${rate(s.down_avg)}`;
    if (s.disk_full && !ui.diskFull) toast(t("The disk is almost full, so downloads are paused. Free some space, then resume them."));
    ui.diskFull = s.disk_full;
    put($("f-free"), s.free == null ? "" : t("Free space: {n}", size(s.free)));
    put($("save-to").lastElementChild, t("Save to: {n}", s.save_dir.split(/[\\/]/).slice(-2).join(" / ")));
    $("save-to").title = s.save_dir;
    $("f-schedule").hidden = !s.scheduled;
    $("f-off").hidden = s.shutdown === "off";
    put($("f-off"), t(s.shutdown === "counting" ? "Turning the PC off: click to cancel" : "PC turns off when done"));
    if (s.shutdown === "counting" && ui.shutdown !== "counting" && !$("dlg-off").open) {
      open($("dlg-off")).then((keep) => { if (keep) setShutdown(false); });
    } else if (s.shutdown === "off" && $("dlg-off").open) $("dlg-off").close();
    ui.shutdown = s.shutdown;
    put($("scan-found"), s.found ? String(s.found) : s.scanning ? "…" : "");
    attr($("scan-found"), "class", s.found ? "bad" : "");
    scan.decide(s.ask);
    draw(listChanged);
    if (ui.details?.id === ui.current && ui.current) {
      if (fromTimer || chart.id !== ui.current) drawChart(ui.details.history);
      peerBytes = new Map(ui.details.peers.map((p) => [p.addr, p]));
    }
    lastPoll = now;
    if (ui.opened.length && !document.querySelector("dialog[open]")) openAdd(ui.opened.splice(0).join("\n"));
  } catch (e) {
    put($("conn-text"), t("Starting…"));
    if (e !== "starting") toast(problem(e));
  } finally {
    polling = false;
  }
}

async function act(work) {
  try { await work(); } catch (e) { toast(problem(e)); }
  await refresh();
}
const setShutdown = (on) => act(() => call("set_shutdown", { on }));
async function checkUpdate(asked) {
  let version = null;
  try { version = await call("check_update"); } catch (e) {
    if (asked) toast(t("Can't check for updates right now."));
    return;
  }
  $("f-update").hidden = !version;
  put($("f-update"), t("Version {n} is available", version ?? ""));
  if (asked && !version) toast(t("You have the newest version."));
}
const each = (rows, command) => act(() => Promise.all(rows.map((r) => call(command, { id: r.id }))));
const showFiles = (id = null) => act(() => call("show_files", { id }));

let toastTimer;
function toast(text) {
  if (!$("toast").hidden && $("toast").textContent === text) return;
  $("toast").hidden = true;
  put($("toast"), text);
  void $("toast").offsetWidth; // restarts the entrance
  $("toast").hidden = false;
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => ($("toast").hidden = true), 5000);
}

// ---------- selecting ----------
function pick(id, e) {
  const ids = ui.shown.map((r) => r.id);
  if (e.shiftKey && ids.includes(ui.current)) {
    const [a, b] = [ids.indexOf(ui.current), ids.indexOf(id)].sort((x, y) => x - y);
    ui.selected = new Set(ids.slice(a, b + 1));
  } else if (e.ctrlKey) {
    if (!ui.selected.delete(id)) ui.selected.add(id);
  } else ui.selected = new Set([id]);
  if (!e.shiftKey && ui.selected.has(id) && ui.current !== id) {
    ui.current = id;
    $("d-list").replaceChildren();
    refresh();
  }
  draw();
}

// ---------- menus ----------
let menuEl = null, menuFrom = null;
/** `items`: [name, run, {hint, off, on}] or null for a line. `at`: a point, or "left"/"right" under `from`. */
function openMenu(items, at, from = null) {
  closeMenu();
  const el = h("div", { className: "menu", role: "menu" });
  el.popover = "manual";
  for (const item of items) {
    if (!item) { el.append(h("hr")); continue; }
    const [name, run, { hint = "", off = false, on } = {}] = item;
    const b = h("button", { role: on === undefined ? "menuitem" : "menuitemcheckbox", disabled: off }, h("span", {}, t(name)), h("small", {}, on ? "✓" : hint));
    if (on !== undefined) b.setAttribute("aria-checked", on);
    b.onclick = () => { closeMenu(); run(); };
    el.append(b);
  }
  document.body.append(el);
  el.showPopover();
  const r = from?.getBoundingClientRect();
  const [w, tall] = [el.offsetWidth, el.offsetHeight];
  const x = r ? (at === "right" ? r.right - w : r.left) : at.x;
  const y = r ? r.bottom + 4 : at.y;
  const above = y + tall > innerHeight - 6;
  el.style.left = `${Math.max(6, Math.min(x, innerWidth - w - 6))}px`;
  el.style.top = `${above ? Math.max(6, (r ? r.top - 4 : y) - tall) : y}px`;
  el.style.setProperty("--origin", `${at === "right" ? "100%" : "0"} ${above ? "100%" : "0"}`);
  from?.setAttribute("aria-expanded", "true");
  [menuEl, menuFrom] = [el, from];
  el.querySelector("button:enabled")?.focus({ focusVisible: false });
  el.onkeydown = (e) => {
    const all = [...el.querySelectorAll("button:enabled")];
    const i = all.indexOf(document.activeElement);
    if (e.key === "ArrowDown") all[(i + 1) % all.length].focus({ focusVisible: true });
    else if (e.key === "ArrowUp") all.at(i - 1).focus({ focusVisible: true });
    else if (e.key === "Escape") closeMenu(true);
    else return;
    e.preventDefault();
    e.stopPropagation();
  };
}
function closeMenu(refocus = false) {
  if (!menuEl) return;
  const el = menuEl;
  el.hidePopover();
  setTimeout(() => el.remove(), 250);
  menuFrom?.removeAttribute("aria-expanded");
  if (refocus) menuFrom?.focus();
  menuEl = menuFrom = null;
}
const toggleMenu = (b, items, at) => (menuFrom === b ? closeMenu() : openMenu(items, at, b));
addEventListener("pointerdown", (e) => { if (menuEl && !menuEl.contains(e.target) && !menuFrom?.contains(e.target)) closeMenu(); });
addEventListener("blur", () => closeMenu());

const sortBy = (key) => { ui.sort = { key, flip: ui.sort.key === key && !ui.sort.flip }; draw(true); };
const sortItems = () => Object.entries(SORTS).map(([key, [name]]) => [name, () => sortBy(key), { on: ui.sort.key === key }]);
const selectAll = () => { ui.selected = new Set(ui.shown.map((r) => r.id)); draw(); };
const toggleSide = () => document.body.classList.toggle("no-side");
const toggleDetails = () => { document.body.classList.toggle("no-details"); draw(); };
const copyMagnet = (id) => act(async () => { await navigator.clipboard.writeText(await call("magnet", { id })); toast(t("Copied")); });

function torrentMenu() {
  const rows = chosen(), one = rows.length === 1 ? rows[0] : null;
  const resumable = rows.filter(canResume), pausable = rows.filter(canPause);
  const seedsOnly = (list, status) => list.length && list.every((r) => r.status === status);
  return [
    [seedsOnly(resumable, "stopped") ? "Start seeding" : "Resume", () => each(resumable, "resume"), { off: !resumable.length }],
    [seedsOnly(pausable, "seeding") ? "Stop seeding" : "Pause", () => each(pausable, "pause"), { off: !pausable.length }],
    null,
    ["Torrent options…", () => askOptions(one), { off: !one }],
    ["Show in Explorer", () => showFiles(one.id), { off: !one }],
    ["Copy magnet link", () => copyMagnet(one.id), { off: !one }],
    ["Set label…", () => askLabel(rows), { off: !rows.length }],
    ["Scan for viruses", () => scan.scan(rows.map((r) => r.id)), { off: !rows.some((r) => r.done) }],
    null,
    ["Remove…", () => askRemove(rows), { off: !rows.length, hint: "Del" }],
  ];
}
const MENUS = {
  file: () => [
    ["Add torrent…", () => openAdd("", true), { hint: "Ctrl O" }],
    ["Add magnet link", () => openAdd(), { hint: "Ctrl V" }],
    null,
    ["Open download folder", () => showFiles()],
    ["Settings", () => settings.open()],
    null,
    ["Turn off the PC when done", () => setShutdown(ui.shutdown === "off"), { on: ui.shutdown !== "off" }],
    null,
    ["Exit", () => call("quit")],
  ],
  torrent: () => [
    ...torrentMenu(),
    null,
    ["Select all", selectAll, { hint: "Ctrl A", off: !ui.shown.length }],
    ["Resume all", () => each(ui.rows.filter((r) => r.status === "paused"), "resume")],
    ["Pause all", () => each(ui.rows.filter(canPause), "pause")],
  ],
  view: () => [
    ["Show sidebar", toggleSide, { on: !document.body.classList.contains("no-side") }],
    ["Show details", toggleDetails, { on: !document.body.classList.contains("no-details") }],
    null,
    ...sortItems(),
  ],
  help: () => [["Check for updates", () => checkUpdate(true)], ["About Torrent Enchanted", async () => ask(t("About Torrent Enchanted"), t("Version {n}. Built in Rust with Tauri and the librqbit engine (Apache 2.0).", await app.getVersion()), t("OK"))]],
};
for (const b of document.querySelectorAll("[data-menu]")) {
  const items = MENUS[b.dataset.menu];
  b.onclick = () => toggleMenu(b, items(), "left");
  b.onpointerenter = () => { if (menuFrom?.dataset.menu && menuFrom !== b) openMenu(items(), "left", b); };
}

// ---------- dialogs ----------
/** Open a dialog; resolves true when it's accepted. */
function open(dlg) {
  dlg.returnValue = "";
  dlg.showModal();
  return new Promise((done) => dlg.addEventListener("close", () => done(dlg.returnValue === "ok"), { once: true }));
}
for (const b of document.querySelectorAll("[data-close]")) b.onclick = () => b.closest("dialog").close();
for (const b of document.querySelectorAll("[data-pick]")) {
  b.onclick = async () => {
    const input = $(b.dataset.pick);
    const dir = await dialog.open({ directory: true, defaultPath: input.value });
    if (dir) input.value = dir;
  };
}
function offerLabels() {
  for (const box of document.querySelectorAll(".choices")) {
    box.replaceChildren(...labels().map((l) => h("button", { type: "button", title: l, onclick: () => ($(box.dataset.for).value = l) }, l)));
  }
}
function ask(title, text, ok, withFiles = false) {
  put($("q-title"), title);
  put($("q-text"), text);
  put($("q-ok"), ok);
  $("q-check").hidden = !withFiles;
  $("q-files").checked = false;
  return open($("dlg-ask"));
}
async function askRemove(rows) {
  if (!rows.length) return;
  if (ui.prefs.confirm_remove === false) return act(() => Promise.all(rows.map((r) => call("remove", { id: r.id, deleteFiles: false }))));
  const title = rows.length === 1 ? t("Remove torrent?") : t("Remove {n} torrents?", rows.length);
  const names = rows.slice(0, 3).map((r) => prettyName(r.name)).join(", ") + (rows.length > 3 ? "…" : "");
  if (!(await ask(title, names, t("Remove"), true))) return;
  const deleteFiles = $("q-files").checked;
  act(() => Promise.all(rows.map((r) => call("remove", { id: r.id, deleteFiles }))));
}
async function askLabel(rows) {
  offerLabels();
  $("l-label").value = rows[0].label;
  if (!(await open($("dlg-label")))) return;
  const label = $("l-label").value.trim();
  act(() => Promise.all(rows.map((r) => call("set_label", { id: r.id, label }))));
}

async function browse() {
  const files = await dialog.open({ multiple: true, filters: [{ name: t("Torrent files"), extensions: ["torrent"] }] });
  if (files) $("a-source").value = [$("a-source").value.trim(), ...files].filter(Boolean).join("\n");
}
function openAdd(source = "", pickFile = false) {
  if (document.querySelector("dialog[open]")) return;
  offerLabels();
  $("a-source").value = source;
  $("a-dir").value = ui.saveDir;
  $("a-label").value = ui.filter.by === "label" ? ui.filter.value : "";
  put($("a-problem"), "");
  open($("dlg-add"));
  if (pickFile) browse();
}
$("a-browse").onclick = browse;
const askReuse = () => ask(t("Files already exist"), t("That folder already has files with the same names. Check them and continue from what matches? Parts that don't match are downloaded again over them."), t("Check and continue"));
$("a-ok").onclick = async () => {
  const sources = $("a-source").value.split("\n").map((s) => s.trim()).filter(Boolean);
  if (!sources.length) return put($("a-problem"), t("Paste a magnet link or choose a file first."));
  const job = { saveDir: $("a-dir").value.trim(), label: $("a-label").value.trim() };
  const failed = [], problems = new Set(), clashes = [];
  let added;
  $("a-ok").disabled = true;
  for (const source of sources) {
    try {
      added = await call("add", { source, ...job, useExisting: false });
    } catch (e) {
      if (e === EXISTS) clashes.push(source);
      else { failed.push(source); problems.add(problem(e)); }
    }
  }
  $("a-ok").disabled = false;
  // Whatever failed stays in the box, so it can be fixed and tried again.
  $("a-source").value = failed.join("\n");
  put($("a-problem"), [...problems].join(" "));
  if (!failed.length) $("dlg-add").close();
  if (added) { ui.current = added; ui.selected = new Set([added]); }
  await refresh();
  if (!clashes.length) return;
  if (await askReuse()) act(async () => { for (const source of clashes) await call("add", { source, ...job, useExisting: true }); });
};

/** Shows what's in one torrent before anything is downloaded. */
$("a-check").onclick = async () => {
  const source = $("a-source").value.trim();
  if (!source) return put($("a-problem"), t("Paste a magnet link or choose a file first."));
  if (source.includes("\n")) return put($("a-problem"), t("Check one torrent at a time."));
  const stale = () => !$("dlg-add").open || $("a-source").value.trim() !== source;
  put($("a-problem"), "");
  put($("a-check"), t("Checking…"));
  $("a-check").disabled = true;
  try {
    const pick = await call("check_torrent", { source }).then((p) => (stale() ? null : scan.choose(p)));
    if (!pick) return;
    const job = { source, saveDir: $("a-dir").value.trim(), label: $("a-label").value.trim(), ...pick };
    let id;
    try { id = await call("add_checked", { ...job, useExisting: false }); } catch (e) {
      if (e !== EXISTS) throw e;
      if (!(await askReuse())) return;
      id = await call("add_checked", { ...job, useExisting: true });
    }
    $("dlg-add").close();
    ui.current = id;
    ui.selected = new Set([id]);
    await refresh();
  } catch (e) {
    if (!stale()) put($("a-problem"), problem(e));
  } finally {
    put($("a-check"), t("Check first"));
    $("a-check").disabled = false;
  }
};

async function askOptions(r) {
  let o;
  try { o = await call("options", { id: r.id }); } catch (e) { return toast(problem(e)); }
  put($("o-name"), prettyName(r.name));
  $("o-priority").value = String(o.priority);
  $("o-down").value = o.down_limit / 1e6;
  $("o-up").value = o.up_limit / 1e6;
  $("o-auto").checked = !o.manual_start;
  if (!(await open($("dlg-options")))) return;
  const bytes = (id) => Math.max(0, Math.round(Number($(id).value) * 1e6) || 0);
  const options = { priority: +$("o-priority").value, down_limit: bytes("o-down"), up_limit: bytes("o-up"), manual_start: !$("o-auto").checked };
  act(() => call("set_options", { id: r.id, options }));
}

const settings = settingsPage({ call, h, $, ask, toast, problem, setLanguage, refresh, still, onSaved: (s) => { ui.prefs = s; $("d-list").replaceChildren(); draw(); } });
const scan = scanPage({ call, h, $, put, attr, sync, ask, open, toast, problem, refresh, isTorrent: find, pickFolder: () => dialog.open({ directory: true, defaultPath: ui.saveDir }), onToggle: () => { attr($("open-scan"), "aria-current", scan.isOpen()); draw(); } });

// ---------- wiring ----------
const buttons = {
  "toggle-side": toggleSide, "open-settings": () => settings.open(), "open-scan": () => scan.show(), "save-to": () => showFiles(), add: () => openAdd(), "add-link": () => openAdd(),
  resume: () => each(chosen().filter(canResume), "resume"), pause: () => each(chosen().filter(canPause), "pause"), remove: () => askRemove(chosen()),
  "f-off": () => setShutdown(false), "f-update": () => act(() => call("open_download_page")),
  sort: () => toggleMenu($("sort"), sortItems(), "right"),
  "d-more": () => { ui.selected = new Set([ui.current]); draw(); toggleMenu($("d-more"), torrentMenu(), "right"); },
  "win-min": () => win.getCurrentWindow().minimize(), "win-max": () => win.getCurrentWindow().toggleMaximize(), "win-close": () => win.getCurrentWindow().close(),
};
for (const [id, run] of Object.entries(buttons)) $(id).onclick = run;
for (const b of document.querySelectorAll("[data-sort]")) b.onclick = () => sortBy(b.dataset.sort);
$("search").oninput = () => draw(true);
$("search").onkeydown = (e) => {
  if (e.key !== "Escape") return;
  e.target.value = "";
  e.target.blur();
  draw(true);
};

function step(by) {
  const i = ui.shown.findIndex((r) => r.id === ui.current);
  const next = ui.shown[Math.max(0, Math.min(ui.shown.length - 1, i + by))];
  if (!next) return;
  pick(next.id, {});
  [...$("rows").children].find((el) => el.key === next.id)?.scrollIntoView({ block: "nearest", behavior: still.matches ? "auto" : "smooth" });
}
function togglePause() {
  const running = chosen().filter(canPause);
  running.length ? each(running, "pause") : each(chosen().filter(canResume), "resume");
}
addEventListener("keydown", (e) => {
  const key = (e.ctrlKey ? "ctrl+" : "") + e.key.toLowerCase();
  if (["f5", "ctrl+r"].includes(key)) return e.preventDefault(); // an app has no page to reload
  if (document.querySelector("dialog[open]") || menuEl || settings.isOpen()) return;
  if (scan.isOpen()) return key === "escape" ? scan.close() : undefined;
  const anywhere = { "ctrl+f": () => $("search").select(), "ctrl+o": () => openAdd("", true), "ctrl+b": toggleSide };
  const inList = { "ctrl+a": selectAll, delete: () => askRemove(chosen()), " ": togglePause, arrowdown: () => step(1), arrowup: () => step(-1) };
  const run = anywhere[key] ?? (e.target.matches("input, button") ? null : inList[key]);
  if (!run) return;
  e.preventDefault();
  run();
});
addEventListener("paste", (e) => {
  if (document.querySelector("dialog[open]") || settings.isOpen() || e.target.matches("input, textarea")) return;
  const text = e.clipboardData.getData("text").trim();
  if (text) openAdd(text);
});
addEventListener("contextmenu", (e) => { if (!e.target.matches("input, textarea")) e.preventDefault(); });
webview.getCurrentWebview().onDragDropEvent(({ payload: p }) => {
  document.body.classList.toggle("drop", p.type === "enter" || p.type === "over");
  const files = p.type === "drop" ? p.paths.filter((f) => f.toLowerCase().endsWith(".torrent")) : [];
  if (files.length) openAdd(files.join("\n"));
});

setLanguage("en");
draw();
(async function start() {
  await refresh(true);
  if (!ui.ready) return setTimeout(start, 250);
  ui.prefs = await call("settings");
  await setLanguage(ui.prefs.language).catch((e) => console.error(e)); // English then
  draw();
  setInterval(() => refresh(true), 1000);
  if (ui.prefs.check_updates) checkUpdate(false);
})();
