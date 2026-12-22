
export let lang = "en";
export const t = (key, n) => key.replace("{n}", n);

export function setLanguage(next) {
  lang = "en";
  document.documentElement.lang = lang;
  for (const el of document.querySelectorAll("[data-t]")) el.textContent = t((el.dataset.t ||= el.textContent));
  for (const el of document.querySelectorAll("[data-title]")) { el.title = t(el.dataset.title); el.setAttribute("aria-label", el.title); }
  for (const el of document.querySelectorAll("[data-ph]")) { el.placeholder = t(el.dataset.ph); el.setAttribute("aria-label", el.placeholder); }
}
