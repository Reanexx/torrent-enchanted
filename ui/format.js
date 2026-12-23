import { t } from "./i18n.js";

const UNITS = ["B", "KB", "MB", "GB", "TB", "PB"];

function split(bytes) {
  let i = 0;
  while (bytes >= 999.5 && i < UNITS.length - 1) { bytes /= 1000; i++; }
  return [bytes, i];
}

const digits = (v, i) => v.toFixed(i === 0 || v >= 99.95 ? 0 : i < 3 ? (v >= 9.995 ? 1 : 2) : v >= 9.995 ? 1 : 2);

export function size(bytes) {
  const [v, i] = split(bytes);
  return `${digits(v, i)} ${UNITS[i]}`;
}

export function speed(bytes) {
  const [v, i] = split(bytes);
  return `${v.toFixed(i < 2 || v >= 99.95 ? 0 : 1)} ${UNITS[i]}/s`;
}

/** Megabits per second, how internet plans are sold: 1 MB/s is 8 Mbps. */
export function mbps(bytes) {
  const v = (bytes * 8) / 1e6;
  return v >= 1000 ? `${(v / 1000).toFixed(v >= 99950 ? 0 : 2)} Gbps` : `${v.toFixed(v >= 99.95 || v === 0 ? 0 : 1)} Mbps`;
}

/** A speed in the units the user picked: "both", "bytes" or "bits". */
export const rate = (bytes, units = "both") => (units === "bits" ? mbps(bytes) : units === "bytes" ? speed(bytes) : `${speed(bytes)} · ${mbps(bytes)}`);

/** "4.22 / 6.20 GB": both in the unit of the total. */
export function sizeOf(done, total) {
  const [v, i] = split(total);
  return `${digits(done / 1000 ** i, i)} / ${digits(v, i)} ${UNITS[i]}`;
}

/** Rounded down, so 100% only ever means finished. */
export const percent = (done, total) => (total ? Math.floor((done / total) * 100) : 0);

export function duration(s) {
  if (s == null) return "—";
  const [day, hour, min, sec] = t("d h m s").split(" ");
  if (s < 60) return `${s}${sec}`;
  if (s < 3600) return `${Math.floor(s / 60)}${min} ${s % 60}${sec}`;
  if (s < 86400) return `${Math.floor(s / 3600)}${hour} ${Math.floor((s % 3600) / 60)}${min}`;
  if (s < 86400 * 100) return `${Math.floor(s / 86400)}${day} ${Math.floor((s % 86400) / 3600)}${hour}`;
  return "∞";
}

const EXT = /\.(iso|img|mkv|mp4|avi|mov|webm|m4v|mp3|flac|wav|ogg|m4a|zip|rar|7z|tar|gz|xz|bz2|zst|exe|msi|pdf|epub|torrent)$/i;

/** "ubuntu-24.04.4-desktop-amd64.iso" → "Ubuntu 24.04.4 desktop amd64" */
export function prettyName(raw) {
  let s = raw;
  while (EXT.test(s)) s = s.replace(EXT, "");
  if (!s.includes(" ")) {
    s = s
      .replace(/(?<=(?<!\d)\d{1,3})\.(?=\d{1,3}(?![\da-z]))/gi, "\0")
      .replace(/[._-]+/g, " ")
      .replace(/\0/g, ".")
      .trim();
  }
  return s ? s[0].toUpperCase() + s.slice(1) : raw;
}
