// Makes the page of the Mac app small for a release: without comments, line breaks and local names.
// The names at the top level stay, because the app calls some of them. Usage: small-page.mjs <from> <to>
import { createRequire } from "node:module";
import { readFileSync, writeFileSync } from "node:fs";
const { transformSync } = createRequire(new URL("../relay/package.json", import.meta.url))("esbuild");
const small = (code, loader) => transformSync(code, { loader, minify: true, charset: "utf8", legalComments: "none", target: "safari16" }).code.trim();
const [from, to] = process.argv.slice(2);
const parts = readFileSync(from, "utf8").split(/(<style>|<\/style>|<script>|<\/script>)/);
if (parts.length !== 9) throw new Error("expected one style and one script");
writeFileSync(to, parts.map((p, i) => i === 2 ? small(p, "css") : i === 6 ? small(p, "js").replaceAll("</script", "<\\/script")
  : p.replace(/<!--[\s\S]*?-->/g, "").replace(/\n\s*/g, "\n")).join(""));
