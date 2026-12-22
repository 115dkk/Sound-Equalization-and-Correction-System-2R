import { existsSync } from "node:fs";
import { resolve } from "node:path";
import { describe, expect, it } from "vitest";
import { DEFAULT_LOGO, LOGOS, SMALL_LOGOS } from "./logo";

const upstream = resolve(import.meta.dirname, "../../../../../src/secs/wizard/assets");
const own = resolve(import.meta.dirname, "../../../icons/logo");

describe("logos", () => {
  it("are upstream's confirmed logo, the default, and SECS 2R's own", () => {
    expect(DEFAULT_LOGO).toBe("expert");
    for (const [icon, folder, file] of [["expert", upstream, "logo_b8"], ["civilian", own, "civilian"]] as const) {
      for (const [urls, name] of [[LOGOS, `${file}.svg`], [SMALL_LOGOS, `${file}_small.svg`]] as const) {
        expect(urls[icon]).toContain(name);
        expect(existsSync(resolve(folder, name))).toBe(true);
      }
    }
  });
});
