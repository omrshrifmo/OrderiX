# Pending Physical Hardware & External VM Bench Items (`v6.0.0`)

All software drivers and deterministic local harnesses are implemented; run these 1-command scripts on your physical hardware desk before tagging `v6.0.0` GA:

1. **Egypt ETA Live USB Token Bench:** `bash scripts/bench/bench-eta-pkcs11.sh` (requires physical ePass2003 / WatchData PKCS#11 USB e-Seal token).
2. **KSA ZATCA E-Invoicing Sandbox Bench:** `bash scripts/bench/bench-zatca-csid.sh` (export `ZATCA_CSID_PEM` for live ZATCA sandbox submission & validator app TLV QR scan).
3. **Counter Peripherals Bench:** `bash scripts/bench/bench-peripherals.sh` (export `ORDERIX_PRINTER_HOST=<lan-ip>` for physical 80mm/76mm thermal/impact print + RJ11 drawer, BT thermal, HID scanner, RS-232 scale, RFID/NFC).
4. **RTSP / ONVIF DVR Event Bookmark Bench:** `bash scripts/bench/bench-rtsp-dvr.sh` (export `ORDERIX_RTSP_URL=rtsp://...` for live Hikvision/Dahua DVR stream probe).
5. **External Store/VM Packaging:** Windows 11 clean-VM EV-signed NSIS smoke + Android NDK / Xcode `.ipa` builds execute in `.github/workflows/release.yml` runners.
