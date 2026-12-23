// Serves ui/ with the mock engine, for working on the design in a browser.
const { createServer } = require("node:http");
const { readFile } = require("node:fs/promises");
const path = require("node:path");

const ui = path.join(__dirname, "../ui");
const types = { ".html": "text/html", ".css": "text/css", ".js": "text/javascript", ".json": "application/json", ".svg": "image/svg+xml" };
createServer(async (req, res) => {
  const name = path.normalize(new URL(req.url, "http://x").pathname);
  const file = name === path.normalize("/mock.js") ? path.join(__dirname, "mock.js") : path.join(ui, name.endsWith(path.sep) ? "index.html" : name);
  try {
    let body = await readFile(file);
    if (file.endsWith(".html")) body = String(body).replace("<script ", '<script src="mock.js"></script>\n<script ');
    res.writeHead(200, { "content-type": types[path.extname(file)] ?? "application/octet-stream", "cache-control": "no-store" }).end(body);
  } catch {
    res.writeHead(404).end();
  }
}).listen(5178, "127.0.0.1");
