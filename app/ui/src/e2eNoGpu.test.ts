// d127: the load rule is that browser tests never use the GPU.
// playwright.config.ts launches its one browser project with --disable-gpu; this guard fails if that
// flag goes, or if a spec starts its own browser some other way. Text checks only: nothing is launched.
import { readdirSync, readFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { describe, expect, test } from "vitest";

const UI = resolve(__dirname, "..");
/** The text with its comments taken out, so a commented-out flag or launch never counts. */
function stripComments(text: string): string {
  // A string literal is matched first and kept whole, so a "//" or "/*" inside it (a URL) is not
  // taken for a comment; only comments outside strings are dropped.
  return text.replace(
    /("(?:\\[\s\S]|[^"\\\n])*"|'(?:\\[\s\S]|[^'\\\n])*'|`(?:\\[\s\S]|[^`\\])*`)|\/\*[\s\S]*?\*\/|\/\/[^\n]*/g,
    (_match: string, literal: string | undefined) => literal ?? "",
  );
}
const read = (path: string) => stripComments(readFileSync(path, "utf8"));

/** Every launchOptions object in the text, and whether its args name --disable-gpu. */
function launchOptions(text: string): { body: string; noGpu: boolean }[] {
  return [...text.matchAll(/launchOptions\s*:\s*\{([^{}]*)\}/g)].map((m) => ({
    body: m[1],
    noGpu: /args\s*:\s*\[[^\]]*["'`]--disable-gpu["'`]/.test(m[1]),
  }));
}

/** Every WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS value in the text (e2e-app), split on whitespace. */
function webviewArgs(text: string): string[][] {
  return [...text.matchAll(/WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS\s*[:=]\s*(["'`])([\s\S]*?)\1/g)].map((m) =>
    m[2].split(/\s+/).filter(Boolean),
  );
}

/** Specs under e2e/, including support files. */
function specFiles(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((d) =>
    d.isDirectory() ? specFiles(join(dir, d.name)) : /\.(ts|tsx|js|mjs)$/.test(d.name) ? [join(dir, d.name)] : [],
  );
}

describe("browser tests never use the GPU (d127)", () => {
  // VB nit on bc224571: a "//" inside a string (a URL) is not a comment; cutting the rest of the
  // line there could hide a flag (a false failure) or a launch (a false pass).
  test("the comment stripper keeps // inside strings and still drops real comments", () => {
    expect(stripComments('const u = "http://127.0.0.1:9222"; chromium.launch();')).toContain(".launch(");
    expect(stripComments("args: [`ws://h`, '--disable-gpu'] // note")).toContain("'--disable-gpu'");
    expect(stripComments("env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = `--x=http://h --disable-gpu`;")).toContain(
      "--disable-gpu`",
    );
    expect(stripComments("x(); // chromium.launch()")).not.toContain(".launch(");
    expect(stripComments("/* args: ['--disable-gpu'] */ y();")).not.toContain("--disable-gpu");
    expect(stripComments('const s = "a \\" // b"; z.launch();')).toContain(".launch(");
  });

  test("the check tells a config with the flag from one without it", () => {
    expect(launchOptions('use: { launchOptions: { args: ["--disable-gpu"] } }')).toEqual([
      { body: ' args: ["--disable-gpu"] ', noGpu: true },
    ]);
    expect(launchOptions("use: { launchOptions: { args: [] } }")[0].noGpu).toBe(false);
    expect(launchOptions('use: { launchOptions: { headless: true } }')[0].noGpu).toBe(false);
    expect(launchOptions('use: { ...devices["Desktop Chrome"] }')).toEqual([]);
  });

  test("playwright.config.ts launches every browser project with --disable-gpu", () => {
    const config = read(join(UI, "playwright.config.ts"));
    const projects = [...config.matchAll(/\{\s*name\s*:\s*["'`]([^"'`]+)["'`]/g)].map((m) => m[1]);
    expect(projects.length).toBeGreaterThan(0);
    const opts = launchOptions(config);
    // One launchOptions per project, each with the flag.
    expect(opts.length).toBe(projects.length);
    for (const o of opts) expect(o.noGpu, o.body).toBe(true);
  });

  test("no e2e spec drops the flag or launches a browser of its own", () => {
    for (const file of specFiles(join(UI, "e2e"))) {
      const text = read(file);
      for (const o of launchOptions(text)) expect(o.noGpu, `${file}: ${o.body}`).toBe(true);
      expect(text, file).not.toMatch(/\.launch\(|launchPersistentContext|launchServer|connectOverCDP/);
    }
  });
});

// The real-app flows (e2e-app) drive the real Whisper window, so they can't be headless. The rule's
// other two parts apply: the app's WebView2 runs with --disable-gpu, and one worker. They reach the
// WebView2 over CDP, which only support/app.ts may do.
describe("the real-app flows never use the GPU either (d127, e2e-app)", () => {
  const APP = join(UI, "e2e-app");

  test("the check reads the WebView2 args and wants the exact flag", () => {
    expect(webviewArgs("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port} --disable-gpu`,")).toEqual([
      ["--remote-debugging-port=${port}", "--disable-gpu"],
    ]);
    expect(webviewArgs('env.WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS = "--disable-gpu-compositing";')[0]).not.toContain(
      "--disable-gpu",
    );
    expect(webviewArgs("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS: `--remote-debugging-port=${port}`,")[0]).not.toContain(
      "--disable-gpu",
    );
    expect(webviewArgs("is WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS honoured?")).toEqual([]);
  });

  test("every WebView2 the flows start runs with --disable-gpu", () => {
    const found = specFiles(APP).flatMap((file) => webviewArgs(read(file)).map((args) => ({ file, args })));
    // support/app.ts starts the app; a flow that sets the args anywhere else is checked too.
    expect(found.some((f) => f.file.endsWith(join("support", "app.ts")))).toBe(true);
    for (const f of found) expect(f.args, f.file).toContain("--disable-gpu");
  });

  test("the flows run one at a time", () => {
    expect(read(join(APP, "playwright.config.ts"))).toMatch(/workers\s*:\s*1\s*,/);
  });

  test("no flow starts a browser of its own, and only support/app.ts connects over CDP", () => {
    for (const file of specFiles(APP)) {
      const text = read(file);
      for (const o of launchOptions(text)) expect(o.noGpu, `${file}: ${o.body}`).toBe(true);
      expect(text, file).not.toMatch(/\.launch\(|launchPersistentContext|launchServer/);
      if (!file.endsWith(join("support", "app.ts"))) expect(text, file).not.toMatch(/connectOverCDP/);
    }
  });
});
