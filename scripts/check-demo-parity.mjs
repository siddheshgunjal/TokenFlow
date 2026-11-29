#!/usr/bin/env node
/**
 * Verify that shared dashboard files stay free of desktop-only Tauri imports,
 * and—when the sibling `tokenflow-website` repo is checked out locally—verify
 * (or `--sync`) demo file parity and TypeScript compilation against it.
 *
 * Usage:
 *   node scripts/check-demo-parity.mjs          # check isolation + sibling parity
 *   node scripts/check-demo-parity.mjs --sync   # sync shared files to website + typecheck
 */

import { spawnSync } from "node:child_process";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { dirname, join, posix, relative, resolve, sep } from "node:path";
import { fileURLToPath } from "node:url";

const appRoot = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const appSrcRoot = join(appRoot, "src");
const configuredWebsiteDir =
  process.env.TOKENFLOW_WEBSITE_DIR ?? "../tokenflow-website";
const websiteRoot = resolve(appRoot, configuredWebsiteDir);
const websiteParityScript = join(websiteRoot, "scripts/check-demo-parity.mjs");

const syncMode = process.argv.includes("--sync");

// Files under src/{components,lib,pages} that belong exclusively to the desktop app
// or have a dedicated demo override in tokenflow-website.
const APP_ONLY = new Set([
  "components/Sidebar.tsx",
  "lib/api.ts",
  "lib/useCoreSnapshot.ts",
  "pages/Settings.tsx",
]);

const SHARED_DIRS = ["components", "lib", "pages"];
const FORBIDDEN_TOKENS = ["@tauri-apps/"];
const FORBIDDEN_IMPORT = /\b(?:from|import)\s*\(?["'][^"']*useCoreSnapshot["']/;

function toPosix(relPath) {
  return relPath.split(sep).join(posix.sep);
}

function* walk(directory) {
  if (!existsSync(directory)) return;
  for (const entry of readdirSync(directory, { withFileTypes: true })) {
    const fullPath = join(directory, entry.name);
    if (entry.isDirectory()) yield* walk(fullPath);
    else yield fullPath;
  }
}

// 1. Always enforce demo import isolation inside TokenFlow/src/ (works in CI without website repo).
let failures = 0;

for (const dir of SHARED_DIRS) {
  for (const file of walk(join(appSrcRoot, dir))) {
    if (!/\.(ts|tsx)$/.test(file)) continue;
    const relFromSrc = toPosix(relative(appSrcRoot, file));
    if (APP_ONLY.has(relFromSrc)) continue;

    const text = readFileSync(file, "utf8");
    const label = `src/${relFromSrc}`;

    for (const token of FORBIDDEN_TOKENS) {
      if (text.includes(token)) {
        console.error(
          `demo:check failed: shared file ${label} references desktop-only "${token}".`,
        );
        failures += 1;
      }
    }

    if (FORBIDDEN_IMPORT.test(text)) {
      console.error(
        `demo:check failed: shared file ${label} imports desktop-only "useCoreSnapshot".`,
      );
      failures += 1;
    }
  }
}

if (failures > 0) {
  process.exit(1);
}

// 2. If sibling website repo is present, run cross-repo parity check (or --sync) + website typecheck.
if (!existsSync(websiteParityScript)) {
  if (syncMode) {
    console.error(
      `demo:sync failed: website repo not found at ${websiteRoot}.`,
    );
    console.error(
      "Clone siddheshgunjal/tokenflow-website at ../tokenflow-website or set TOKENFLOW_WEBSITE_DIR.",
    );
    process.exit(1);
  }

  console.log(
    `demo:check passed: shared app files are Tauri-isolated (${configuredWebsiteDir} not found; skipped cross-repo diff).`,
  );
  process.exit(0);
}

const parityArgs = [websiteParityScript, ...(syncMode ? ["--sync"] : [])];
const parityResult = spawnSync(process.execPath, parityArgs, {
  cwd: websiteRoot,
  env: { ...process.env, TOKENFLOW_APP_DIR: appRoot },
  stdio: "inherit",
});

if ((parityResult.status ?? 1) !== 0) {
  if (!syncMode) {
    console.error(
      "Tip: run `npm run demo:sync` from TokenFlow to sync updated shared files into tokenflow-website.",
    );
  }
  process.exit(parityResult.status ?? 1);
}

if (existsSync(join(websiteRoot, "node_modules"))) {
  const npmCmd = process.platform === "win32" ? "npm.cmd" : "npm";
  const typecheckResult = spawnSync(npmCmd, ["run", "typecheck"], {
    cwd: websiteRoot,
    stdio: "inherit",
  });
  if ((typecheckResult.status ?? 1) !== 0) {
    console.error(
      "Website typecheck failed after demo check. If src/lib/api.ts gained new functions, add matching mocks in tokenflow-website/src/demo/lib/api.ts.",
    );
    process.exit(typecheckResult.status ?? 1);
  }
}
