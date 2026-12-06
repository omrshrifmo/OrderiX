# White-Label iOS & Android App Store Build Template

1. Copy or edit `mobile/whitelabel.config.json` with the tenant's `brandName`, `iosBundleId`, `androidApplicationId`, `apiBaseUrl`, and brand colors.
2. Run `node scripts/apply-mobile-whitelabel.cjs` to stamp `mobile/ios-pos/Info.plist` and generate `mobile/whitelabel.resolved.json`.
3. Build signed deliverables:
   - iOS IPA: `bash scripts/package-ios-ipa.sh`
   - Android APK/AAB: `node scripts/build-android-apks.cjs`
