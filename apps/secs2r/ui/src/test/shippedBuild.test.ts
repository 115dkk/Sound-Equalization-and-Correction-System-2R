// The pages the installers carry, built as `npm run build` builds them.
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { build, type Rollup } from "vite";
import { expect, it } from "vitest";

const ui = resolve(import.meta.dirname, "../..");
const policy = (app: string) => (JSON.parse(readFileSync(resolve(ui, "../..", app, "tauri.conf.json"), "utf8")) as { app: { security: { csp: Record<string, string> } } }).app.security.csp;

it("loads pictures and fonts from its own files, the only place both windows' content policy allows", async () => {
  expect(policy("secs2r")).toMatchObject({ "img-src": "'self'", "font-src": "'self'" });
  expect(policy("secs2r-host-shell")).toEqual(policy("secs2r"));

  const built = (await build({ root: ui, mode: "app", logLevel: "silent", build: { write: false } })) as Rollup.RollupOutput;
  const inlined = built.output.flatMap((file) => {
    const text = file.type === "chunk" ? file.code : String(file.source);
    return [...text.matchAll(/data:(?:image|font)\/[a-z0-9+.-]+/g)].map((match) => `${file.fileName}: ${match[0]}`);
  });
  expect(inlined).toEqual([]);
}, 60_000);
