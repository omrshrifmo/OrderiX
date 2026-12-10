# Certified Hardware Compatibility Sheet (`v6.1.1`)

- **Receipt & Kitchen Printers:** Epson TM-T20/T88, Star TSP100/SP700 (76mm impact), Bixolon SRP-350, Xprinter XP-80, Rongta RP80 (USB, LAN TCP `9100`, Bluetooth BLE/SPP).
- **Cash Drawers:** Standard RJ11 24V drawers connected via printer kick port (`ESC p 0/1`).
- **Barcode & RFID:** Any USB HID keyboard-wedge 1D/2D scanner (zero-focus auto-capture) and USB HID RFID/NFC staff badge reader.
- **Scales:** Toledo, CAS, and Mettler RS-232/USB serial scales + EAN-13 weight/price-embedded PLUs.
- **SoftPOS Phones:** Unrooted Android 10+ with NFC and Google Play Integrity (Paymob Tap-on-Phone, Geidea SoftPOS).
- **Local CCTV / DVR:** RTSP/ONVIF IP cameras, Hikvision/Dahua DVRs (event-only `< 5 MB` RAM mode on Tier 0/1).
- **Power Protection:** Budget 600VA–1000VA USB-HID UPS recommended for automatic WAL checkpoint on power loss.
