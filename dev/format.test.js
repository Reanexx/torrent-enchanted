import test from "node:test";
import { strictEqual as eq } from "node:assert";
import * as f from "../ui/format.js";
import { LANGUAGES } from "../ui/i18n.js";
import { read, texts } from "./texts.js";

test("sizes and speeds", () => {
  eq(f.size(6.2e9), "6.20 GB"); eq(f.size(354e6), "354 MB"); eq(f.size(0), "0 B"); eq(f.size(999.9e6), "1.00 GB");
  eq(f.speed(18.4e6), "18.4 MB/s"); eq(f.speed(620e3), "620 KB/s"); eq(f.speed(1.25e9), "1.3 GB/s");
  eq(f.sizeOf(4.22e9, 6.2e9), "4.22 / 6.20 GB");
  eq(f.mbps(11e6), "88.0 Mbps"); eq(f.mbps(125e6), "1.00 Gbps"); eq(f.mbps(0), "0 Mbps");
  eq(f.rate(11e6), "11.0 MB/s · 88.0 Mbps"); eq(f.rate(11e6, "bits"), "88.0 Mbps");
});
test("percent never rounds up to 100", () => { eq(f.percent(9999, 10000), 99); eq(f.percent(5, 5), 100); eq(f.percent(0, 0), 0); });
test("durations", () => { eq(f.duration(110), "1m 50s"); eq(f.duration(null), "—"); eq(f.duration(7500), "2h 5m"); eq(f.duration(9e9), "∞"); });
test("names", () => {
  eq(f.prettyName("ubuntu-24.04.4-desktop-amd64.iso"), "Ubuntu 24.04.4 desktop amd64");
  eq(f.prettyName("Show.S01E02.1080p.DDP5.1.mkv"), "Show S01E02 1080p DDP5.1");
  eq(f.prettyName("Fedora Workstation 43"), "Fedora Workstation 43");
  eq(f.prettyName("..."), "...");
});

test("likely causes of low speed", async () => {
  const { causes } = await import("../ui/settings.js");
  const d = { active: 1, disk_full: false, down_avg: 0, up_avg: 0, disk_busy: 0, hash_busy: 0, dht_nodes: 50, peers: { seeds: 20, incoming: 3 }, tcp: { attempts: 0, errors: 0 }, utp: { attempts: 0, errors: 0 } };
  const s = { down_limit: 0, up_limit: 0, upload_capacity: 0, dht: true };
  eq(causes(d, s).length, 1); // nothing obvious
  const slow = causes({ ...d, peers: { seeds: 1, incoming: 0 }, disk_busy: 0.95 }, { ...s, down_limit: 1e6 });
  eq(slow.length, 3);
  eq(causes({ ...d, down_avg: 1e6 }, { ...s, down_limit: 1e6 })[0], "Your download limit is reached. Raise it in Bandwidth.");
  eq(causes({ ...d, active: 0 }, s)[0], "Nothing is downloading right now.");
});
test("every text is in every language", () => {
  const all = texts();
  for (const [code] of LANGUAGES.slice(1)) {
    const words = JSON.parse(read(`ui/lang/${code}.json`));
    eq([...all].filter((s) => !words[s]).join("\n"), "", code);
    eq(Object.keys(words).filter((s) => !all.has(s)).join("\n"), "", `${code}: not used any more`);
    for (const [en, said] of Object.entries(words)) eq(said.includes("{n}"), en.includes("{n}"), `${code}: ${en}`);
  }
});
