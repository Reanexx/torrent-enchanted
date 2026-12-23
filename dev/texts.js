// Every text the app shows, read from the source, so a missing translation fails the tests.
import { readFileSync } from "node:fs";
import { SECTIONS, PROFILE_TEXT } from "../ui/settings.js";

export const read = (path) => readFileSync(new URL(`../${path}`, import.meta.url), "utf8");
const all = (text, pattern) => [...text.matchAll(pattern)].map((m) => m[1]);
/** Key names, units and names that stay the same in every language. */
const SAME = /^(Escape|Enter|Delete|Tab|Home|End|F\d+|Arrow\w+|Ctrl .|Del|Linux|MB\/s|Mbps|min|[A-Z]|[KMGTP]B|TCP \/ uTP|DHT|Error: |[\d.]+(px)?|English|Microsoft Defender|)$/;

export function texts() {
  const html = read("ui/index.html");
  const rust = (f) => read(`src-tauri/src/${f}.rs`).replaceAll("\r", "").split("#[cfg(test)]\nmod")[0];
  const settings = SECTIONS.flatMap(([, title, sub, cards]) => [title, sub, ...cards.flatMap(([name, fields]) => [name, ...fields.flatMap((f) => [f.label, f.help, ...(f.key === "language" ? [] : f.options ?? []).map((o) => o[1])])])]);
  return new Set([
    ...all(html, /data-t>([^<]+)</g),
    ...all(html, /data-(?:title|ph)="([^"]+)"/g),
    ...settings, ...Object.values(PROFILE_TEXT).flat(),
    ...["ui/app.js", "ui/settings.js", "ui/scan.js"].flatMap((f) => all(read(f), /"([A-Z{][^"\\]*)"/g)),
    ...["ui/app.js", "ui/settings.js", "ui/scan.js", "ui/format.js"].flatMap((f) => all(read(f), /\bt\("([^"]+)"/g)),
    ...["engine", "engine/scans", "feed"].flatMap((f) => all(rust(f), /(?:bail!|context|\.log)\(\s*"([^"{]+)"/g)),
    ...all(rust("engine/scans"), /"(Scan: [^"]+)"/g),
    ...all(rust("scan"), /(?:Risk::\w+, |[sS]ome\(|Err\(|all\()"([A-Zmnt][^"\n]{12,})"/g),
    ...all(rust("engine"), /=> "([A-Z][a-z]+)"/g),
    ...all(rust("main"), /=> \("([^"]+)"/g), ...all(rust("main"), /item\("\w+", "([^"]+)"/g),
  ].filter((s) => !SAME.test(s)));
}
