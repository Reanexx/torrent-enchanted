const PATHS = {
  sidebar: "M6 3.5h12a3 3 0 0 1 3 3v11a3 3 0 0 1-3 3H6a3 3 0 0 1-3-3v-11a3 3 0 0 1 3-3zM9 3.5v17",
  min: "M4 12h16",
  max: "M6 4.5h12A1.500 1.500 0 0 1 19.500 6v12a1.500 1.500 0 0 1-1.500 1.500H6A1.500 1.500 0 0 1 4.500 18V6A1.500 1.500 0 0 1 6 4.500z",
  x: "M5 5l14 14M19 5L5 19",
  grid: "M6.500 3.500h11a3 3 0 0 1 3 3v11a3 3 0 0 1-3 3h-11a3 3 0 0 1-3-3v-11a3 3 0 0 1 3-3zM3.500 9h17M10 9v11.500",
  download: "M12 3.500V16M7 11l5 5 5-5M5 20.500h14",
  upload: "M12 16V3.500M7 8.500l5-5 5 5M5 20.500h14",
  check: "M20.500 12a8.500 8.500 0 1 1-17 0 8.500 8.500 0 0 1 17 0zM8.500 12.300l2.400 2.400 4.600-5",
  pause: "M8.500 5v14M15.500 5v14",
  play: "M7 5l11.500 7L7 19z",
  trash: "M4 6.500h16M9 6.500v-3h6v3M6 6.500l1 14h10l1-14M10 10.500v6M14 10.500v6",
  sort: "M4 6.500h16M4 12h11M4 17.500h6",
  shield: "M12 3l7.500 2.800v5.700c0 4.600-3.100 7.900-7.500 9.500-4.400-1.600-7.500-4.900-7.500-9.500V5.800zM8.700 12l2.300 2.300 4.300-4.600",
  plus: "M12 5v14M5 12h14",
  search: "M17 10.500a6.500 6.500 0 1 1-13 0 6.500 6.500 0 0 1 13 0zM15.500 15.500L21 21",
  link: "M10 14a4 4 0 0 0 5.700 0l3.600-3.600a4 4 0 0 0-5.700-5.700L12.400 6M14 10a4 4 0 0 0-5.700 0l-3.600 3.600a4 4 0 0 0 5.700 5.700l1.200-1.300",
  file: "M13.500 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8.500zM13.500 3v5.500H19M9 13h6M9 16.500h4",
  chevron: "M7 10l5 5 5-5",
  down: "M12 4v16M6 14l6 6 6-6",
  up: "M12 20V4M6 10l6-6 6 6",
  more: "M5.500 12h.01M12 12h.01M18.500 12h.01",
  gear: "M18.500 12a6.500 6.500 0 1 1-13 0 6.500 6.500 0 0 1 13 0zM14.500 12a2.500 2.500 0 1 1-5 0 2.500 2.500 0 0 1 5 0zM12 2.500v3M12 18.500v3M2.500 12h3M18.500 12h3M5.300 5.300l2.100 2.100M16.600 16.600l2.100 2.100M5.300 18.700l2.100-2.100M16.600 7.400l2.100-2.100",
};
const SMALL = new Set(["chevron", "down", "up", "min", "max", "x"]);
const NS = "http://www.w3.org/2000/svg";

export function icon(name) {
  const svg = document.createElementNS(NS, "svg");
  const px = SMALL.has(name) ? 13 : 16;
  const all = { width: px, height: px, viewBox: "0 0 24 24", fill: "none", stroke: "currentColor", "stroke-width": name === "more" ? 2.6 : 1.6, "stroke-linecap": "round", "stroke-linejoin": "round", "aria-hidden": "true" };
  for (const [k, v] of Object.entries(all)) svg.setAttribute(k, v);
  const path = document.createElementNS(NS, "path");
  path.setAttribute("d", PATHS[name]);
  svg.append(path);
  return svg;
}
