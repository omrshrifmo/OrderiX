#!/usr/bin/env node
/**
 * Stamps mobile/whitelabel.config.json into iOS (Info.plist) and Flutter/Android build templates.
 * Usage: node scripts/apply-mobile-whitelabel.cjs [--config path] [--dry-run]
 */
const fs = require('node:fs');
const path = require('node:path');

const args = process.argv.slice(2);
const dryRun = args.includes('--dry-run');
const cfgIdx = args.indexOf('--config');
const cfgPath = path.resolve(cfgIdx >= 0 && args[cfgIdx + 1] ? args[cfgIdx + 1] : 'mobile/whitelabel.config.json');

if (!fs.existsSync(cfgPath)) {
  console.error(`Whitelabel config not found: ${cfgPath}`);
  process.exit(1);
}

const cfg = JSON.parse(fs.readFileSync(cfgPath, 'utf8'));
for (const key of ['brandName', 'iosBundleId', 'androidApplicationId', 'apiBaseUrl']) {
  if (!cfg[key] || typeof cfg[key] !== 'string') {
    console.error(`Missing required string field in whitelabel config: ${key}`);
    process.exit(1);
  }
}

const iosPlistPath = path.resolve('mobile/ios-pos/Info.plist');
if (fs.existsSync(iosPlistPath)) {
  let plist = fs.readFileSync(iosPlistPath, 'utf8');
  plist = plist.replace(
    /(<key>CFBundleDisplayName<\/key>\s*<string>)[^<]*(<\/string>)/,
    `$1${cfg.brandName}$2`,
  );
  plist = plist.replace(
    /(<key>CFBundleIdentifier<\/key>\s*<string>)[^<]*(<\/string>)/,
    `$1${cfg.iosBundleId}$2`,
  );
  if (!dryRun) {
    fs.writeFileSync(iosPlistPath, plist, 'utf8');
  }
  console.log(`[whitelabel] iOS Info.plist ${dryRun ? '(dry-run) ' : ''}-> ${cfg.brandName} (${cfg.iosBundleId})`);
}

const outManifest = path.resolve('mobile/whitelabel.resolved.json');
if (!dryRun) {
  fs.writeFileSync(outManifest, JSON.stringify({ ...cfg, appliedAt: new Date().toISOString() }, null, 2), 'utf8');
}
console.log(`[whitelabel] Android/Flutter target -> ${cfg.androidApplicationId} @ ${cfg.apiBaseUrl}`);
