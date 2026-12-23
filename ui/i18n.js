/** English is written in the code; the others are in lang/<code>.json, keyed by the English text. */
export const LANGUAGES = [["en", "English"], ["zh", "中文"], ["hi", "हिन्दी"], ["es", "Español"], ["ar", "العربية"], ["fr", "Français"], ["tr", "Türkçe"]];
let words = {};
export const t = (key, n) => (words[key] ?? key).replace("{n}", () => n);

export async function setLanguage(lang) {
  words = lang === "en" ? {} : await (await fetch(`lang/${lang}.json`)).json();
  Object.assign(document.documentElement, { lang, dir: lang === "ar" ? "rtl" : "ltr" });
  for (const el of document.querySelectorAll("[data-t]")) el.textContent = t((el.dataset.t ||= el.textContent));
  for (const el of document.querySelectorAll("[data-title]")) { el.title = t(el.dataset.title); el.setAttribute("aria-label", el.title); }
  for (const el of document.querySelectorAll("[data-ph]")) { el.placeholder = t(el.dataset.ph); el.setAttribute("aria-label", el.placeholder); }
}
