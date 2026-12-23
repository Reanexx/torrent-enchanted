// The settings page: every option, the speed profiles, live numbers and likely causes of low speed.
import { t, LANGUAGES } from "./i18n.js";
import { size, speed, mbps } from "./format.js";

/** What each profile sets. Anything else is left as the user had it. */
export const PROFILES = {
  balanced: { peer_limit: 300, request_window: 256, max_downloads: 5, connect_timeout: 5, concurrent_checks: 2, worker_threads: 0 },
  speed: { peer_limit: 600, request_window: 512, max_downloads: 3, connect_timeout: 4, concurrent_checks: 4, worker_threads: 0 },
  light: { peer_limit: 80, request_window: 64, max_downloads: 1, connect_timeout: 6, concurrent_checks: 1, worker_threads: 2 },
};
export const PROFILE_TEXT = {
  balanced: ["Balanced", "300 peers, 5 downloads at once"],
  speed: ["Higher speed", "600 peers, bigger request queue, 3 downloads at once"],
  light: ["Lower resource use", "80 peers, 2 threads, 1 download at once"],
  custom: ["Custom", "You changed a setting a profile controls"],
};

const MB = 1e6;
// Field makers. `restart` marks what only applies after the app starts again.
const toggle = (key, label, help, restart) => ({ kind: "toggle", key, label, help, restart });
const num = (key, label, help, o = {}) => ({ kind: "num", key, label, help, ...o });
const rate = (key, label, help) => ({ kind: "rate", key, label, help });
const seg = (key, label, help, options, restart) => ({ kind: "seg", key, label, help, options, restart });
const text = (key, label, help, o = {}) => ({ kind: "text", key, label, help, ...o });
const time = (key, label, help) => ({ kind: "time", key, label, help });
const pick = (key, label, help, options) => ({ kind: "pick", key, label, help, options });
const info = (label, help, value) => ({ kind: "info", label, help, value });

const both = (b) => `${speed(b)} · ${mbps(b)}`;
const pct = (v) => `${Math.round(v * 100)}%`;

export const SECTIONS = [
  ["general", "General", "Where files go, language and how the app behaves.", [
    ["Files", [
      text("save_dir", "Save new torrents to", "Torrents you add go here unless you pick another folder.", { dir: true }),
      info("Free space", "On the drive of the save folder.", (d) => (d.free == null ? "—" : size(d.free))),
      toggle("label_folders", "A folder for each label", "New torrents with a label go into a folder with its name. A folder you pick yourself while adding is kept as it is."),
      text("watch_dir", "Watched folder", "Torrent files that appear here are added on their own, then renamed to .torrent.added. Empty turns this off.", { dir: true }),
      toggle("add_paused", "Add torrents paused", "New torrents wait for you to press Resume."),
    ]],
    ["Interface", [
      pick("language", "Language", "", LANGUAGES),
      seg("units", "Speed units", "1 MB/s is 8 Mbps. Internet plans are sold in Mbps.", [["both", "Both"], ["bytes", "MB/s"], ["bits", "Mbps"]]),
      toggle("confirm_remove", "Ask before removing", "Removing never deletes files unless you tick the box."),
      toggle("notify", "Notifications", "When a download finishes, or a feed or the watched folder adds one."),
      toggle("scan_finished", "Scan finished downloads", "Looks for viruses with the antivirus on this PC. A torrent with a threat is paused."),
      toggle("close_to_tray", "Keep running when closed", "The close button hides the window next to the clock. Exit from the File menu or the icon there."),
      toggle("check_updates", "Check for new versions", "Asks GitHub when the app opens. Nothing is downloaded on its own."),
      toggle("start_with_windows", "Start with the PC", "Adds the app to your own startup list. No admin rights needed."),
    ]],
  ]],
  ["profiles", "Speed & profiles", "Pick a starting point. You can still change any setting after.", []],
  ["connection", "Connection", "How the app reaches peers and lets them reach you.", [
    ["Listening", [
      num("port", "Incoming port", "Other peers connect to you on this port (TCP and UDP). 0 picks a new random port at every start.", { min: 0, max: 65535, restart: true, random: true }),
      info("Port reachable from the internet", "Peers can only connect to you when your router and firewall let them in. Without incoming connections you only reach peers that accept connections, often far fewer. Open the port for TCP and UDP in your router, or turn on UPnP. Your firewall has to allow the app too: Windows asks the first time, and if you said no, you can allow it in Windows Security.", (d) =>
        d.peers.incoming > 0 ? t("Yes: {n} incoming", d.peers.incoming) : t("No incoming connections yet")),
      toggle("upnp", "Automatic port mapping", "Asks your router to open the port, with UPnP and NAT-PMP.", true),
      toggle("ipv6", "Use IPv6 as well as IPv4", "More peers on networks that have IPv6. Turn off if your IPv6 is broken.", true),
      info("Opened with NAT-PMP", "Only some routers know it. UPnP works on its own.", (d) => (d.nat_pmp ? String(d.nat_pmp) : t("No"))),
      info("Port in use now", "", (d) => String(d.port || "—")),
    ]],
    ["Transport and limits", [
      seg("transport", "Transport", "Automatic uses both TCP and uTP. uTP backs off when your line is busy; TCP is simpler. Neither is a guaranteed speed boost.", [["auto", "Automatic"], ["tcp", "TCP only"], ["utp", "uTP only"]], true),
      num("peer_limit", "Max peers per torrent", "10–2000. Too many burdens your CPU, memory, router and other peers.", { min: 10, max: 2000, restart: true, profile: true }),
      num("connect_timeout", "Connect timeout", "Give up on a peer that doesn't answer within this many seconds.", { min: 1, max: 60, unit: "s", restart: true, profile: true }),
      num("peer_timeout", "Peer silence timeout", "Drop a connected peer that sends nothing for this long. Dropped peers are retried later.", { min: 10, max: 600, unit: "s", restart: true }),
    ]],
  ]],
  ["discovery", "Peer discovery", "Where peers come from. More sources usually means more peers.", [
    ["Sources", [
      toggle("dht", "DHT", "Finds peers without a tracker. Needed for most magnet links.", true),
      toggle("pex", "Peer exchange (PEX)", "Connected peers tell you about others. Never used for private torrents."),
      toggle("lsd", "Local peer discovery", "Finds peers on your own network.", true),
      toggle("trackers", "Use trackers", "Ask the torrent's trackers for peers, as often as each tracker allows.", true),
      info("DHT nodes known", "", (d) => String(d.dht_nodes)),
    ]],
    ["Extra trackers", [
      text("extra_trackers", "Add these trackers to every torrent", "One address per line. Never used for private torrents. How each tracker answers is in a torrent's Trackers tab.", { area: true, restart: true }),
    ]],
  ]],
  ["bandwidth", "Bandwidth", "Limits in MB/s. 0 means no limit.", [
    ["Limits", [
      rate("down_limit", "Download limit", "0 means no limit: the app never slows downloads on its own."),
      rate("up_limit", "Upload limit", "Leave about 20% of your upload line free, or downloads slow down too: they need it for replies."),
      rate("upload_capacity", "Your upload line", "Optional. From your internet plan or a speed test. Used to suggest an upload limit."),
      info("Suggested upload limit", "80% of your upload line.", (d, s) => (s.upload_capacity ? both(s.upload_capacity * 0.8) : t("Enter your upload line first"))),
      toggle("upload", "Allow uploading", "Off means you only download. Most swarms then send you less, and it's unfair to others.", true),
    ]],
    ["By time of day", [
      toggle("schedule", "Use other limits at set times", "For example slower while you work. They replace the limits above between these times."),
      time("schedule_from", "From", ""),
      time("schedule_to", "Until", "Can be the next morning."),
      rate("schedule_down", "Download limit then", ""),
      rate("schedule_up", "Upload limit then", ""),
    ]],
  ]],
  ["queue", "Queue & priority", "How many torrents download at once and which go first.", [
    ["Queue", [
      num("max_downloads", "Downloads at once", "Others wait as Queued and start in order of priority, then age. 0 means no limit. Fewer at once usually finishes each one sooner.", { min: 0, max: 100, profile: true }),
      info("Running / queued now", "", (d) => `${d.active} / ${d.queued}`),
    ]],
    ["Piece order", [
      info("Rarest first", "Pieces few peers have come first, which keeps the swarm healthy and fast. While you watch a file, the part you're watching comes first.", () => t("Always on")),
      info("Files that come first", "Set High or Low next to a file in a torrent's Files tab.", () => ""),
      info("Per-torrent priority and limits", "Right-click a torrent and choose Torrent options.", () => ""),
    ]],
  ]],
  ["disk", "Disk", "How files are written and checked.", [
    ["Disk", [
      toggle("sparse_files", "Sparse files", "On: files only take space as they fill, and start at once. Off: space is taken up front, which can mean less fragmentation on hard disks."),
      num("min_free_mb", "Pause when free space is below", "Downloads pause before the disk fills up. 0 turns this off.", { min: 0, max: 1e6, unit: "MB" }),
    ]],
    ["Processor", [
      num("concurrent_checks", "Torrents checked at once", "When the app opens or a torrent is added with existing files.", { min: 1, max: 16, restart: true, profile: true }),
      num("worker_threads", "Engine threads", "0 uses one per processor core.", { min: 0, max: 256, restart: true, profile: true }),
    ]],
  ]],
  ["seeding", "Sharing", "Sharing finished torrents with others.", [
    ["Stop seeding automatically", [
      num("seed_ratio", "At share ratio", "Stop after uploading this many times the torrent's size. 0 means never.", { min: 0, max: 1000, step: 0.1 }),
      num("seed_minutes", "After seeding for", "0 means never.", { min: 0, max: 1e6, unit: "min" }),
    ]],
    ["Stop Seeding", [
      info("Remembered after restart", "Pausing a finished torrent stops seeding until you resume it, even after the app or the PC restarts. Its files stay where they are.", () => t("Always on")),
    ]],
  ]],
  ["feeds", "RSS feeds", "Adds new torrents from a site's feed on its own, checked every 15 minutes.", [
    ["Feeds", [{ kind: "feeds", key: "feeds", label: "Your feeds", help: "Only items published after you add a feed are downloaded. Every word must be in the name; put a minus in front of a word to leave it out. No words means everything new." }]],
  ]],
  ["privacy", "Privacy & proxy", "How connections leave your PC.", [
    ["Proxy", [
      text("proxy", "Proxy", "socks5://host:port, or socks5://user:password@host:port. Empty means none. Incoming connections don't go through it.", { restart: true }),
    ]],
    ["Encryption", [
      seg("encryption", "Protocol encryption", "Hides torrent traffic from simple traffic filters; it isn't strong secrecy. Automatic uses it when a peer refuses a plain connection. Required reaches fewer peers.", [["auto", "Automatic"], ["prefer", "Preferred"], ["require", "Required"]]),
      info("Encrypted connections since start", "", (d) => String(d.encrypted)),
    ]],
  ]],
  ["diagnostics", "Diagnostics", "What's happening right now, to find out why a download is slow.", [
    ["Speed", [
      info("Download now", "", (d) => both(d.down)),
      info("Download, 10-second average", "", (d) => both(d.down_avg)),
      info("Upload, 10-second average", "", (d) => both(d.up_avg)),
      info("Downloaded / uploaded since start", "", (d) => `${size(d.downloaded)} / ${size(d.uploaded)}`),
    ]],
    ["Disk and processor", [
      info("Disk writes", "What reached the disk, apart from what the network brings in.", (d) => speed(d.disk_write)),
      info("Time spent writing", "Above 80% the disk is likely the limit.", (d) => pct(d.disk_busy)),
      info("Piece checking", "Checking speed and share of one core it takes.", (d) => `${speed(d.hash_rate)} · ${pct(d.hash_busy)}`),
      info("Pieces that failed their check", "They're downloaded again. Many failures mean a bad peer or disk.", (d) => String(d.hash_fails)),
      info("Disk write errors", "", (d) => String(d.disk_errors)),
    ]],
    ["Peers", [
      info("Connected / connecting / waiting", "", (d) => `${d.peers.live} / ${d.peers.connecting} / ${d.peers.queued}`),
      info("Seeds connected", "", (d) => String(d.peers.seeds)),
      info("Known peers / given up on", "", (d) => `${d.peers.seen} / ${d.peers.dead}`),
      info("TCP / uTP connections", "", (d) => `${d.peers.tcp} / ${d.peers.utp}`),
      info("Incoming connections", "", (d) => String(d.peers.incoming)),
      info("Blocks taken over from slow peers", "Requests moved to a faster peer when one stalls.", (d) => String(d.peers.steals)),
      info("TCP tries / failed", "", (d) => `${d.tcp.attempts} / ${d.tcp.errors}`),
      info("uTP tries / failed", "", (d) => `${d.utp.attempts} / ${d.utp.errors}`),
    ]],
  ]],
  ["advanced", "Advanced", "Only change these if you know why.", [
    ["Requests", [
      num("request_window", "Requests in flight per peer", "More keeps fast, far-away peers busy; fewer reacts faster. 256 is 4 MB.", { min: 4, max: 1024, restart: true, profile: true }),
    ]],
  ]],
];

const LABEL = Object.fromEntries(SECTIONS.flatMap(([, , , cards]) => cards).flatMap(([, fields]) => fields).map((f) => [f.key, f.label]));

/** Likely reasons for low speed, most important first. `s` is the saved settings. */
export function causes(d, s) {
  const out = [];
  const downloading = d.active > 0;
  if (d.disk_full) out.push("The disk is almost full, so downloads are paused. Free some space, then resume them.");
  const limit = d.down_limit ?? s.down_limit; // the schedule can change it
  if (limit && d.down_avg >= limit * 0.9) out.push("Your download limit is reached. Raise it in Bandwidth.");
  if (!downloading) return out.length ? out : ["Nothing is downloading right now."];
  if (d.peers.seeds < 3) out.push(t("Only {n} seeds are connected. Speed depends on how many people share the torrent.", d.peers.seeds));
  if (d.peers.incoming === 0) out.push("No peer has connected to you yet: your port may be closed. Open it in your router or turn on UPnP.");
  if (d.disk_busy > 0.8) out.push("The disk spends most of its time writing: it's likely the limit.");
  if (d.hash_busy > 0.9) out.push("Checking pieces keeps a processor core busy: the processor may be the limit.");
  if (s.dht && d.dht_nodes === 0) out.push("DHT has no nodes yet, so finding peers relies on trackers.");
  const tried = d.tcp.attempts + d.utp.attempts, failed = d.tcp.errors + d.utp.errors;
  if (tried >= 20 && failed / tried > 0.6) out.push(t("Most connections fail ({n}). Many peers are offline or blocked.", `${failed} / ${tried}`));
  if (!s.up_limit && s.upload_capacity && d.up_avg > s.upload_capacity * 0.9) out.push("Uploads fill your line, which slows downloads too. Set an upload limit.");
  return out.length ? out : ["Nothing obvious is holding speed back. The swarm or your line may be the limit."];
}

/** Settings page. `env` brings what it needs from app.js. */
export function settingsPage({ call, h, $, ask, toast, problem, setLanguage, refresh, still, onSaved }) {
  let saved = null, form = null, defaults = null, section = "general", timer = null, last = null;
  const page = $("settings");
  const rows = new Map(); // key or label → { field, el }

  const dirty = () => JSON.stringify(form) !== JSON.stringify(saved);
  const setValue = (key, value) => {
    form[key] = value;
    if (Object.values(PROFILES).some((p) => key in p)) form.profile = profileOf(form);
    draw();
  };
  const profileOf = (s) => Object.keys(PROFILES).find((p) => Object.entries(PROFILES[p]).every(([k, v]) => s[k] === v)) ?? "custom";

  function feedList() {
    const box = h("div", { className: "feeds" });
    const change = (i, part) => setValue("feeds", form.feeds.map((x, j) => (j === i ? { ...x, ...part } : x)));
    const render = () => {
      const field = (i, key, name, wide) => {
        const el = h("input", { spellcheck: false, value: form.feeds[i][key], placeholder: t(name), className: wide ? "wide" : "" });
        el.setAttribute("aria-label", t(name));
        el.oninput = () => change(i, { [key]: el.value });
        return el;
      };
      const add = h("button", { type: "button", className: "tool text" }, t("Add feed"));
      add.onclick = () => {
        setValue("feeds", [...form.feeds, { url: "", words: "", label: "" }]);
        render();
        box.children[form.feeds.length - 1].querySelector("input").focus();
      };
      box.replaceChildren(...form.feeds.map((_, i) => {
        const del = h("button", { type: "button", className: "tool text" }, t("Remove"));
        del.onclick = () => { setValue("feeds", form.feeds.filter((_, j) => j !== i)); render(); draw(); };
        return h("div", { className: "feed" }, field(i, "url", "Feed address", true), field(i, "words", "Words in the name"), field(i, "label", "Label"), del, h("small"));
      }), add);
      draw();
    };
    queueMicrotask(render); // after its row is on the page
    return box;
  }
  function feedStatus(f) {
    const s = last?.feeds?.[f.url];
    if (!s) return saved.feeds.some((x) => x.url === f.url) ? t("Checking…") : t("Save to start");
    return s.error ? problem(s.error) : `${t("{n} items", s.items)} · ${new Date(s.checked * 1000).toLocaleTimeString([], { timeStyle: "short" })}`;
  }

  function control(f) {
    const v = form[f.key];
    if (f.kind === "feeds") return feedList();
    if (f.kind === "time") {
      const two = (n) => String(n).padStart(2, "0");
      const el = h("input", { type: "time", value: `${two(Math.floor(v / 60))}:${two(v % 60)}` });
      el.setAttribute("aria-label", t(f.label));
      el.oninput = () => { const [hour, minute] = el.value.split(":").map(Number); if (el.value) setValue(f.key, hour * 60 + minute); };
      return el;
    }
    if (f.kind === "toggle") {
      const b = h("button", { type: "button", className: "switch", role: "switch" });
      b.onclick = () => setValue(f.key, !form[f.key]);
      return b;
    }
    if (f.kind === "seg") {
      return h("div", { className: "seg", role: "radiogroup" }, ...f.options.map(([value, label]) => {
        const b = h("button", { type: "button", role: "radio", value }, t(label));
        b.onclick = () => setValue(f.key, value);
        return b;
      }));
    }
    if (f.kind === "pick") {
      const s = h("select", {}, ...f.options.map(([value, name]) => h("option", { value }, name)));
      s.value = v;
      s.setAttribute("aria-label", t(f.label));
      s.onchange = () => setValue(f.key, s.value);
      return s;
    }
    if (f.kind === "text" && f.area) {
      const a = h("textarea", { rows: 3, spellcheck: false, value: v });
      a.oninput = () => setValue(f.key, a.value);
      return a;
    }
    const input = h("input", { spellcheck: false });
    if (f.kind === "text") {
      input.value = v;
      input.oninput = () => setValue(f.key, input.value);
      if (!f.dir) return input;
      const pick = h("button", { type: "button", className: "tool text" }, t("Browse…"));
      pick.onclick = async () => {
        const dir = await window.__TAURI__.dialog.open({ directory: true, defaultPath: form[f.key] });
        if (dir) { input.value = dir; setValue(f.key, dir); }
      };
      return h("span", { className: "pair" }, input, pick);
    }
    // Numbers: rates are typed in MB/s and kept in bytes per second.
    Object.assign(input, { type: "number", min: f.min ?? 0, max: f.max ?? 4000, step: f.step ?? (f.kind === "rate" ? "any" : 1) });
    input.value = f.kind === "rate" ? v / MB : v;
    input.oninput = () => {
      const n = Number(input.value);
      if (input.value === "" || !Number.isFinite(n)) return;
      const clamped = Math.min(Math.max(n, f.min ?? 0), f.max ?? Infinity);
      setValue(f.key, f.kind === "rate" ? Math.round(clamped * MB) : clamped);
    };
    const parts = [input, h("small", { className: "unit" }, f.kind === "rate" ? "MB/s" : f.unit ?? "")];
    if (f.random) {
      const b = h("button", { type: "button", className: "tool text" }, t("Random"));
      b.onclick = () => { input.value = 20000 + Math.floor(Math.random() * 40000); input.oninput(); };
      parts.push(b);
    }
    return h("span", { className: "ctl" }, ...parts);
  }

  function fieldRow(f) {
    const tag = f.restart ? h("em", { className: "tag" }, t("Restart")) : "";
    const left = h("div", { className: "what" }, h("b", {}, t(f.label), tag), f.help ? h("small", {}, t(f.help)) : "");
    const right = f.kind === "info" ? h("span", { className: "value" }) : control(f);
    const el = h("div", { className: `srow${(f.kind === "text" && f.area) || f.kind === "feeds" ? " tall" : ""}` }, left, right);
    rows.set(f.key ?? f.label, { f, el });
    return el;
  }

  function profileCards() {
    return h("div", { className: "profiles" }, ...Object.entries(PROFILE_TEXT).map(([id, [name, about]]) => {
      const b = h("button", { type: "button", className: "prof", value: id, disabled: id === "custom" }, h("b", {}, t(name)), h("small", {}, t(about)));
      b.onclick = () => { Object.assign(form, PROFILES[id], { profile: id }); show(section); };
      return b;
    }));
  }

  function show(id) {
    section = id;
    const [, title, sub, cards] = SECTIONS.find((s) => s[0] === id);
    rows.clear();
    const body = $("s-body");
    body.replaceChildren(
      h("div", {}, h("h2", {}, t(title)), h("p", { className: "sub" }, t(sub))),
      profileCards(),
      ...cards.map(([name, fields]) => h("section", { className: "card" }, h("h3", {}, t(name)), ...fields.map(fieldRow))),
    );
    if (id === "profiles") body.append(h("p", { className: "note" }, t("A profile only sets peers, request queue, downloads at once and threads. Higher speed uses more memory and connections; it can't make a swarm faster than its seeds.")));
    body.scrollTop = 0;
    if (!still.matches) body.animate([{ opacity: 0, transform: "translateY(6px)" }, {}], { duration: 220, easing: "cubic-bezier(.2,.8,.2,1)" });
    for (const b of $("s-nav").querySelectorAll("[data-sec]")) b.setAttribute("aria-current", b.dataset.sec === id);
    draw();
  }

  function draw() {
    for (const { f, el } of rows.values()) {
      const right = el.lastChild;
      if (f.kind === "info") { if (last) right.textContent = f.value(last, saved) || ""; continue; }
      const v = form[f.key];
      if (f.kind === "feeds") {
        for (const [i, el] of [...right.querySelectorAll(".feed")].entries()) {
          const status = el.querySelector("small");
          const text = v[i] ? feedStatus(v[i]) : "";
          if (status.textContent !== text) status.textContent = status.title = text;
        }
      }
      if (f.kind === "toggle") right.setAttribute("aria-checked", !!v);
      if (f.kind === "seg") for (const b of right.children) b.setAttribute("aria-checked", b.value === v);
      if (f.kind === "rate") right.querySelector(".unit").textContent = v ? `MB/s = ${mbps(v)}` : `MB/s · ${t("no limit")}`;
    }
    for (const b of $("s-body").querySelectorAll(".prof")) b.setAttribute("aria-current", b.value === form.profile);
    $("s-save").disabled = !dirty();
  }

  function drawLive(d) {
    last = d;
    const live = [
      ["Download", both(d.down_avg)],
      ["Upload", both(d.up_avg)],
      ["Connected peers", String(d.peers.live)],
      ["Seeds connected", String(d.peers.seeds)],
      ["Incoming connections", String(d.peers.incoming), d.peers.incoming === 0],
      ["TCP / uTP", `${d.peers.tcp} / ${d.peers.utp}`],
      ["Disk writes", speed(d.disk_write)],
    ];
    $("s-live").replaceChildren(...live.map(([k, v, warn]) => h("div", { className: "stat" }, h("span", {}, t(k)), h("b", { className: warn ? "warn" : "" }, v))));
    const notes = causes(d, saved).slice(0, 3).map((c) => h("p", { className: "note" }, h("b", {}, t("Likely limit:")), " ", t(c)));
    const c = d.change;
    if (c) {
      const what = c.what.map((k) => t(LABEL[k] ?? k)).join(", ");
      const after = c.after == null ? t("measuring…") : both(c.after);
      notes.push(h("p", { className: "note" }, h("b", {}, t("Last change:")), " ", `${what}. ${t("Before")} ${both(c.before)}, ${t("after")} ${after} (${t("30-second average")}).`));
    }
    if (d.restart_needed) {
      const b = h("button", { type: "button", className: "tool text" }, t("Restart now"));
      b.onclick = () => call("restart");
      notes.unshift(h("p", { className: "note restart" }, t("Some changes apply after a restart."), " ", b));
    }
    $("s-notes").replaceChildren(...notes);
    draw();
  }

  async function poll() {
    try { drawLive(await call("diagnostics", { selected: null })); } catch { /* engine starting */ }
  }

  async function open() {
    try {
      [saved, defaults] = await Promise.all([call("settings"), call("default_settings")]);
    } catch (e) { return toast(problem(e)); }
    form = structuredClone(saved);
    page.hidden = false;
    show(section);
    poll();
    timer = setInterval(poll, 1000);
  }

  async function close() {
    if (dirty() && (await ask(t("Save your changes?"), t("You changed settings on this page."), t("Save")))) await save();
    clearInterval(timer);
    page.hidden = true;
  }

  async function save() {
    try {
      await call("set_settings", { settings: form });
      saved = await call("settings");
      form = structuredClone(saved);
      await setLanguage(saved.language);
      onSaved(saved);
      show(section);
      toast(t("Saved"));
      poll();
      refresh();
    } catch (e) { toast(problem(e)); }
  }

  $("s-nav").replaceChildren(...SECTIONS.map(([id, title]) => {
    const b = h("button", { type: "button", className: "nav" }, h("span", { "data-t": title }, t(title)));
    b.dataset.sec = id;
    b.onclick = () => show(id);
    return b;
  }));
  $("s-back").onclick = close;
  $("s-save").onclick = save;
  $("s-reset").onclick = () => {
    const keys = SECTIONS.find((s) => s[0] === section)[3].flatMap(([, fields]) => fields.map((f) => f.key)).filter(Boolean);
    for (const k of section === "profiles" ? Object.keys(PROFILES.balanced) : keys) form[k] = defaults[k];
    form.profile = profileOf(form);
    show(section);
  };
  page.onkeydown = (e) => { if (e.key === "Escape" && !document.querySelector("dialog[open]")) close(); };
  return { open, close, isOpen: () => !page.hidden };
}
