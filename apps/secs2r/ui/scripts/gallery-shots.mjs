// Screenshots every gallery specimen (docs/DESIGN.md, the gallery) in each
// theme, language, accent and skin, one PNG per data-gallery-id, and fails when
// the gallery throws, logs an error, draws no specimen, draws text under the
// 13 px caption floor (CLAUDE.md, screen rules), or crowds or drops the compute
// control (docs/perf/gpu-ui-review.md). ci.yml's gallery job runs it on the
// output of `npm run build:gallery` and keeps the PNGs as a run artifact.
//
//   node scripts/gallery-shots.mjs [--dist dist] [--out gallery-shots]
//
// CHROMIUM_PATH points Playwright at an installed Chromium instead of the
// one `npx playwright install chromium` downloads.
import { existsSync, mkdirSync } from "node:fs";
import { join, resolve } from "node:path";
import { argv, env, exit } from "node:process";
import { chromium } from "playwright";
import { serveStatic } from "./static-server.mjs";

const arg = (name, fallback) => {
  const i = argv.indexOf(name);
  return i >= 0 && argv[i + 1] ? argv[i + 1] : fallback;
};
const dist = resolve(arg("--dist", "dist"));
const out = resolve(arg("--out", "gallery-shots"));
if (!existsSync(join(dist, "gallery.html"))) {
  console.error(`${dist}/gallery.html is missing; run 'npm run build:gallery' first`);
  exit(2);
}
mkdirSync(out, { recursive: true });

// The skins (docs/skins) are shot in Korean only: their difference from the
// default is in the chrome, not in the words.
const VARIANTS = [
  { theme: "light", lang: "ko", accent: "default", skin: "default" },
  { theme: "dark", lang: "ko", accent: "default", skin: "default" },
  { theme: "light", lang: "en", accent: "default", skin: "default" },
  { theme: "dark", lang: "en", accent: "default", skin: "default" },
  { theme: "light", lang: "ko", accent: "tutorial", skin: "default" },
  { theme: "light", lang: "ko", accent: "default", skin: "rack" },
  { theme: "dark", lang: "ko", accent: "default", skin: "rack" },
  { theme: "light", lang: "ko", accent: "default", skin: "matrix" },
  { theme: "dark", lang: "ko", accent: "default", skin: "matrix" },
];
const BROWSER_LOCALE = { ko: "ko-KR", en: "en-US" };
const FLOOR_PX = 13;

// The build is static and uses root-absolute asset paths, so a file server
// rooted at dist is all the gallery needs.
const server = await serveStatic(dist, "gallery.html");
const origin = server.origin;

const browser = await chromium.launch(env.CHROMIUM_PATH ? { executablePath: env.CHROMIUM_PATH } : {});
const problems = [];
let shots = 0;
try {
  for (const { theme, lang, accent, skin } of VARIANTS) {
    const label = `${theme}.${lang}${accent === "default" ? "" : `.${accent}`}${skin === "default" ? "" : `.${skin}`}`;
    const context = await browser.newContext({
      viewport: { width: 1440, height: 900 },
      deviceScaleFactor: 1,
      locale: BROWSER_LOCALE[lang],
      colorScheme: theme,
      reducedMotion: "reduce",
    });
    const page = await context.newPage();
    page.on("pageerror", (error) => problems.push(`${label}: page error: ${error.message}`));
    page.on("console", (message) => {
      if (message.type() === "error") problems.push(`${label}: console error: ${message.text()} (${message.location().url})`);
    });
    await page.goto(`${origin}/gallery.html?theme=${theme}&lang=${lang}&accent=${accent}&skin=${skin}`, { waitUntil: "networkidle" });
    // The bundled faces (src/fonts) must be in: a specimen set in a fallback
    // font is not the product's screen.
    const fonts = await page.evaluate(() => document.fonts.ready.then(() => document.fonts.check('14px "Pretendard"')));
    if (fonts !== true) problems.push(`${label}: the bundled Pretendard did not load`);

    const ids = await page.$$eval("[data-gallery-id]", (nodes) => nodes.map((n) => n.getAttribute("data-gallery-id")));
    if (ids.length === 0) problems.push(`${label}: the gallery drew no specimen`);
    const duplicates = ids.filter((id, i) => ids.indexOf(id) !== i);
    if (duplicates.length) problems.push(`${label}: duplicate data-gallery-id ${[...new Set(duplicates)].join(", ")}`);

    // Text drawn by the app (not the gallery's own headings) must not go
    // under the caption floor. Canvas text (uPlot ticks) is styled from the
    // same tokens and is not visible to this check.
    const small = await page.$$eval(
      ".gal-specimen__stage *",
      (nodes, floor) =>
        nodes
          .filter((node) => {
            const own = [...node.childNodes].some((c) => c.nodeType === Node.TEXT_NODE && c.textContent.trim());
            if (!own) return false;
            const style = getComputedStyle(node);
            const box = node.getBoundingClientRect();
            // Visually hidden text (.visually-hidden) is a 1 px box.
            const hidden = style.visibility === "hidden" || style.display === "none" || box.width <= 1 || box.height <= 1;
            return !hidden && parseFloat(style.fontSize) < floor;
          })
          .map((node) => {
            const owner = node.closest("[data-gallery-id]")?.getAttribute("data-gallery-id");
            return `${owner}: "${node.textContent.trim().slice(0, 40)}" at ${getComputedStyle(node).fontSize}`;
          }),
      FLOOR_PX,
    );
    for (const line of small) problems.push(`${label}: text under ${FLOOR_PX} px in ${line}`);

    // The compute control's hit areas are 40 px, taller than the kit's, and
    // its texts wrap instead of widening the card. The setup help is measured
    // unfolded: all at once, because every fold lays the whole gallery out
    // again, and folded again before the screenshots.
    const crowded = await page.$$eval(".calibrate-compute", (nodes) => {
      if (nodes.length === 0) return ["no compute control to check"];
      const folded = nodes.flatMap((node) => [...node.querySelectorAll("details:not([open])")]);
      for (const details of folded) details.open = true;
      const found = nodes.flatMap((node) => {
        const owner = node.closest("[data-gallery-id]")?.getAttribute("data-gallery-id");
        const low = [...node.querySelectorAll("select, button, summary")]
          .map((control) => control.getBoundingClientRect().height)
          .filter((height) => height > 0 && height < 40)
          .map((height) => `a control ${height} px high in ${owner}`);
        return node.scrollWidth > node.clientWidth ? [...low, `the compute control overflows in ${owner}`] : low;
      });
      for (const details of folded) details.open = false;
      return found;
    });
    for (const line of crowded) problems.push(`${label}: ${line}`);

    for (const id of ids) {
      const specimen = page.locator(`[data-gallery-id="${id}"]`);
      await specimen.scrollIntoViewIfNeeded();
      // A specimen of the keyboard-focus look marks its control with
      // data-gallery-focus; it holds the focus for its own shot only.
      const focus = specimen.locator("[data-gallery-focus] input, [data-gallery-focus] button");
      const focused = (await focus.count()) > 0;
      if (focused) await focus.first().focus();
      await specimen.screenshot({ path: join(out, `${id}.${label}.png`), animations: "disabled" });
      if (focused) await focus.first().blur();
      shots += 1;
    }
    await context.close();
  }
} finally {
  await browser.close();
  server.close();
}

console.log(`${shots} screenshots in ${out}`);
if (problems.length) {
  for (const problem of problems) console.error(`::error::${problem}`);
  exit(1);
}
