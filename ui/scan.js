import { size } from "./format.js";
import { t } from "./i18n.js";

const RISK = { high: ["High risk", "bad"], check: ["Check it", "warn"], fine: ["Looks fine", "good"] };

/** The virus scan page, the look at a torrent before it's added, and what to do with a found file. */
export function scanPage({ call, h, $, put, attr, sync, ask, open, toast, problem, refresh, isTorrent, onToggle, pickFolder }) {
  const page = $("scan"), skipped = new Set();
  let timer, state = null, busy = false;

  const time = (s) => new Date(s * 1000).toLocaleString(document.documentElement.lang, { dateStyle: "medium", timeStyle: "short" });
  const undecided = (r) => r.findings.filter((f) => !f.kept);
  const tag = (el, [text, look]) => { put(el, text); attr(el, "class", `tag ${look}`); };
  function verdict(r) {
    const open = undecided(r), viruses = open.filter((f) => f.virus).length;
    if (viruses) return [t("Threats: {n}", viruses), "bad"];
    if (open.length) return [t("Suspicious"), "warn"];
    if (r.problem) return [t("Not scanned"), "warn"];
    return r.findings.length ? [t("Kept"), "plain"] : [t("Clean"), "good"];
  }

  function draw() {
    const { antivirus, running, waiting, reports } = state;
    put($("v-sub"), antivirus ? t("Uses {n} on this PC. This app doesn't send your files anywhere.", antivirus) : t("No antivirus was found on this PC, so only file names and types can be checked."));
    $("v-run").hidden = !running;
    if (running) {
      put($("v-name"), t("Scanning {n}", running.name));
      put($("v-file"), running.file);
      put($("v-count"), `${running.done} / ${running.total}${waiting ? ` · ${t("Waiting: {n}", waiting)}` : ""}`);
      $("v-bar").style.transform = `scaleX(${running.total ? running.done / running.total : 0})`;
    }
    const sum = (of) => String(reports.reduce((all, r) => all + of(r), 0));
    put($("v-files"), sum((r) => r.files));
    put($("v-clean"), sum((r) => r.clean));
    put($("v-odd"), sum((r) => undecided(r).filter((f) => !f.virus).length));
    put($("v-bad"), sum((r) => undecided(r).filter((f) => f.virus).length));
    $("v-clear").hidden = !reports.length;
    $("v-none").hidden = !!reports.length;
    sync($("v-list"), reports, (r) => r.key, () => h("div", { className: "v-row" },
      h("div", { className: "names" }, h("b"), h("small")), h("span"), h("button", { className: "tool text", type: "button" }, t("Details"))), (el, r) => {
      const [names, mark, more] = el.children;
      const first = undecided(r).find((f) => f.virus) ?? undecided(r)[0];
      put(names.children[0], r.name);
      names.children[0].title = r.name;
      put(names.children[1], first ? `${t(first.threat)} · ${first.name}` : r.problem ? problem(r.problem) : `${t("Files: {n}", r.files)} · ${time(r.time)}`);
      names.children[1].title = names.children[1].textContent;
      tag(mark, verdict(r));
      put(more, t("Details"));
      more.style.visibility = first ? "" : "hidden";
      more.onclick = () => details(r);
    });
  }
  async function poll() {
    try { state = await call("scans"); } catch (e) { return console.error(e); }
    draw();
  }
  /** Do something, say what went wrong, and show the new state. */
  async function act(work) {
    try { await work(); } catch (e) { toast(problem(e)); }
    if (!page.hidden) await poll();
    refresh();
  }

  async function details(r) {
    for (const f of undecided(r)) if (!(await decideFile(r.key, r.name, f))) return;
  }
  /** Shows a found file. False when nothing was decided. */
  async function decideFile(key, name, f) {
    const dlg = $("dlg-threat");
    put($("h-title"), t(f.virus ? "Threat found" : "Suspicious file found"));
    $("h-title").className = f.virus ? "bad" : "warn";
    put($("h-text"), f.virus && isTorrent(key) ? t("{n} is paused, so it isn't shared with others.", name) : name);
    put($("h-file"), f.name);
    put($("h-threat"), t(f.threat));
    put($("h-by"), f.by);
    put($("h-sha"), f.sha256 || "—");
    $("h-show").onclick = () => call("show_finding", { key, file: f.file }).catch((e) => toast(problem(e)));
    await open(dlg);
    const answer = dlg.returnValue;
    if (answer === "keep") await act(() => call("keep_finding", { key, file: f.file }));
    if (answer === "delete") {
      await act(async () => {
        await call("delete_finding", { key, file: f.file });
        toast(isTorrent(key) ? t("The file is deleted. Resume the torrent if you want the rest.") : t("The file is deleted."));
      });
    }
    return !!answer;
  }
  /** What the engine waits for: a found virus, or the rest of a torrent whose risky files are here. */
  async function decide(a) {
    if (!a || busy || document.querySelector("dialog[open]")) return;
    const what = a.finding?.file ?? a.id;
    if (skipped.has(what)) return;
    busy = true;
    try {
      if (a.kind === "threat") {
        if (!(await decideFile(a.key, a.name, a.finding))) skipped.add(what);
        return;
      }
      const text = a.clean ? t("They are clean. Download the other files too?") : t("Something needs a look: see Virus scan. Download the other files anyway?");
      const yes = await ask(t("The risky files are scanned"), `${a.name}\n${text}`, t("Download the rest"));
      await act(() => call("download_rest", { id: a.id, yes }));
    } finally { busy = false; }
  }

  /** The files of a torrent that isn't added yet. Resolves to { files, rest }, or null. */
  async function choose(p) {
    const risky = p.files.filter((f) => f.risk !== "fine"), fine = p.files.filter((f) => f.risk === "fine");
    const bytes = (list) => size(list.reduce((all, f) => all + f.size, 0));
    const ids = (list) => list.map((f) => f.index);
    put($("c-text"), `${p.name} · ${t("Files: {n}", p.files.length)} · ${size(p.size)}. ${t("Nothing is downloaded yet.")}`);
    $("c-card").className = `c-card ${risky.length ? "warn" : ""}`;
    put($("c-found"), risky.length ? t("Files that look risky: {n}", risky.length) : t("Nothing looks risky"));
    const line = (name, why, [text, look]) => h("div", { className: "v-row" }, h("div", { className: "names" }, h("b", { title: name }, name), h("small", {}, why)), h("span", { className: `tag ${look}` }, t(text)));
    // shortcut: 200 rows, enough to decide. Draw while scrolling if someone needs all of them here.
    const list = [...risky].sort((a, b) => (b.risk === "high") - (a.risk === "high")).slice(0, 200).map((f) => line(f.name, `${t(f.why)} · ${size(f.size)}`, RISK[f.risk]));
    if (risky.length > 200) list.push(line(t("Files: {n}", risky.length - 200), "", RISK.check));
    if (fine.length) list.push(line(risky.length ? t("Other files: {n}", fine.length) : t("Files: {n}", fine.length), `${t("Nothing unusual")} · ${bytes(fine)}`, RISK.fine));
    $("c-list").replaceChildren(...list);
    const split = risky.length && fine.length;
    $("c-skip").hidden = $("c-scan").hidden = $("c-hint").hidden = !split;
    $("c-all").hidden = !!split;
    put($("c-hint"), t("Scanning first gets only the risky files ({n}), scans them, then asks about the rest.", bytes(risky)));
    await open($("dlg-check"));
    const answer = $("dlg-check").returnValue;
    if (answer === "all") return { files: ids(p.files), rest: null };
    if (answer === "skip") return { files: ids(fine), rest: null };
    return answer === "scan" ? { files: ids(risky), rest: ids(fine) } : null;
  }

  async function show() {
    if (!page.hidden) return;
    page.hidden = false;
    onToggle();
    timer = setInterval(poll, 700);
    await poll();
  }
  function close() {
    if (page.hidden) return;
    clearInterval(timer);
    page.hidden = true;
    onToggle();
  }
  $("v-all").onclick = () => act(() => call("scan_torrents", { ids: [] }));
  $("v-folder").onclick = async () => {
    const folder = await pickFolder();
    if (folder) act(() => call("scan_folder", { folder }));
  };
  $("v-stop").onclick = () => act(() => call("stop_scan"));
  $("v-clear").onclick = () => act(() => call("clear_scans"));

  return { show, close, decide, choose, isOpen: () => !page.hidden, scan: (ids) => { show(); act(() => call("scan_torrents", { ids })); } };
}
