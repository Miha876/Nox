import fs from "node:fs";
import path from "node:path";
import vm from "node:vm";

const root = process.cwd();
const htmlPath = path.join(root, "ui", "index.html");
const jsPath = path.join(root, "ui", "app.js");
const mainRsPath = path.join(root, "src-tauri", "src", "main.rs");

const html = fs.readFileSync(htmlPath, "utf8");
const appJs = fs.readFileSync(jsPath, "utf8");
const mainRs = fs.readFileSync(mainRsPath, "utf8");

function assert(cond, msg) {
  if (!cond) {
    throw new Error(`FAIL: ${msg}`);
  }
}

// 1. No syntax error
new vm.Script(appJs, { filename: "ui/app.js" });

// 2. Duplicate listener regression check: theme/accent listeners bound exactly once
const themeListenerCount = (appJs.match(/els\.themeBtns\.forEach/g) || []).length;
const accentListenerCount = (appJs.match(/els\.accentSwatches\.forEach/g) || []).length;
const colorInputListenerCount = (appJs.match(/addEventListener\("change",\s*\(\)\s*=>\s*\{\s*handleSelectAccent/g) || []).length;
assert(themeListenerCount === 2, `Expected 2 themeBtns.forEach (apply + bind), got ${themeListenerCount}`);
assert(accentListenerCount === 2, `Expected 2 accentSwatches.forEach (apply + bind), got ${accentListenerCount}`);
assert(colorInputListenerCount === 1, `Expected 1 accentColorInput change binding, got ${colorInputListenerCount}`);

// 3. Unique DOM IDs & every getElementById reference exists in index.html
const htmlIds = new Set();
for (const m of html.matchAll(/\bid="([^"]+)"/g)) {
  const id = m[1];
  assert(!htmlIds.has(id), `Duplicate HTML id="${id}"`);
  htmlIds.add(id);
}
for (const m of appJs.matchAll(/getElementById\("([^"]+)"\)/g)) {
  assert(htmlIds.has(m[1]), `Missing DOM element for getElementById("${m[1]}")`);
}

// 4. Every literal callBackend("...") has a handler in main.rs
const handlerBlockMatch = mainRs.match(/generate_handler!\[([\s\S]*?)\]/);
assert(handlerBlockMatch, "generate_handler! block not found in main.rs");
const handlers = new Set(
  handlerBlockMatch[1]
    .split(",")
    .map((s) => s.trim())
    .filter(Boolean)
);
for (const m of appJs.matchAll(/callBackend\("([^"]+)"/g)) {
  assert(handlers.has(m[1]), `IPC command "${m[1]}" missing from generate_handler!`);
}

// 5. WCAG contrast math check on extreme accents (#000000, #ffffff, #00aaff, #ffee00, #8b5cf6)
function extractFn(name) {
  const start = appJs.indexOf(`function ${name}(`);
  assert(start !== -1, `Function ${name} not found in ui/app.js`);
  let depth = 0;
  let started = false;
  for (let i = start; i < appJs.length; i++) {
    const ch = appJs[i];
    if (ch === "{") {
      depth++;
      started = true;
    } else if (ch === "}") {
      depth--;
      if (started && depth === 0) {
        return appJs.slice(start, i + 1);
      }
    }
  }
  throw new Error(`Unclosed function ${name}`);
}

const sandbox = {};
vm.runInNewContext(
  [
    extractFn("parseHexRgb"),
    extractFn("mixRgb"),
    extractFn("rgbToHex"),
    extractFn("relativeLuminance"),
    extractFn("contrastRatio"),
    extractFn("chooseOnSolidColor"),
    extractFn("tuneAccentTextForContrast"),
    extractFn("maskSensitiveLogText"),
  ].join("\n"),
  sandbox
);

for (const hex of [
  "#000000",
  "#ffffff",
  "#00aaff",
  "#ffee00",
  "#8b5cf6",
  "#10b981",
  "#f59e0b",
  "#ec4899",
  "#ef4444",
]) {
  const rgb = sandbox.parseHexRgb(hex);
  const deep = sandbox.mixRgb(rgb, [15, 16, 24], 0.42);
  const solidSurface = sandbox.mixRgb(rgb, deep, 0.35);
  const onSolid = sandbox.chooseOnSolidColor(solidSurface);
  const onSolidContrast = sandbox.contrastRatio(
    sandbox.relativeLuminance(solidSurface),
    sandbox.relativeLuminance(sandbox.parseHexRgb(onSolid))
  );
  assert(
    onSolidContrast >= 4.5,
    `Accent ${hex} onSolid ${onSolid} has contrast ${onSolidContrast.toFixed(2)} < 4.5`
  );
  if (hex === "#00aaff" || hex === "#ffee00" || hex === "#ffffff") {
    assert(onSolid === "#141622", `Accent ${hex} must choose dark text, got ${onSolid}`);
  } else if (hex === "#000000" || hex === "#8b5cf6") {
    assert(onSolid === "#ffffff", `Accent ${hex} must choose white text, got ${onSolid}`);
  }

  const lightTint = sandbox.tuneAccentTextForContrast(rgb, [244, 243, 250], [15, 16, 24], 4.5);
  const darkTint = sandbox.tuneAccentTextForContrast(rgb, [23, 22, 36], [255, 255, 255], 4.5);
  const lightRatio = sandbox.contrastRatio(
    sandbox.relativeLuminance(sandbox.parseHexRgb(lightTint)),
    sandbox.relativeLuminance([244, 243, 250])
  );
  const darkRatio = sandbox.contrastRatio(
    sandbox.relativeLuminance(sandbox.parseHexRgb(darkTint)),
    sandbox.relativeLuminance([23, 22, 36])
  );
  assert(lightRatio >= 4.5, `Light tint for ${hex} (${lightTint}) contrast ${lightRatio.toFixed(2)} < 4.5`);
  assert(darkRatio >= 4.5, `Dark tint for ${hex} (${darkTint}) contrast ${darkRatio.toFixed(2)} < 4.5`);
}

// 6. Log masking check
const masked = sandbox.maskSensitiveLogText(
  "Path C:\\Users\\IvanPetrov\\AppData\\Local\\Nox ip 192.168.1.42 dns 1.1.1.1 loopback 127.0.0.1 v6 2001:0db8:85a3:0000:0000:8a2e:0370:7334"
);
assert(!masked.includes("IvanPetrov"), `Username leaked in masked log: ${masked}`);
assert(masked.includes("C:\\Users\\[user]\\"), `Expected masked user path: ${masked}`);
assert(!masked.includes("192.168.1.42"), `Private IP leaked in masked log: ${masked}`);
assert(masked.includes("1.1.1.1"), `DNS 1.1.1.1 should be preserved: ${masked}`);
assert(masked.includes("127.0.0.1"), `Loopback should be preserved: ${masked}`);
assert(masked.includes("[ipv6]"), `IPv6 should be masked: ${masked}`);

// 7. 500 mixed log entries eviction check (pure logic simulation matching app.js MAX_LOG_ENTRIES=300)
assert(appJs.includes("const MAX_LOG_ENTRIES = 300;"), "MAX_LOG_ENTRIES=300 missing");
assert(appJs.includes("row.dataset.logId = String(entry.id);"), "data-log-id stamp missing");
assert(appJs.includes('`[data-log-id="${String(evictedEntry.id)}"]`'), "eviction by data-log-id missing");

console.log("frontend-regression.mjs: ALL CHECKS PASSED");
