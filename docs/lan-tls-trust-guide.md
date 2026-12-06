# LAN HTTPS/TLS & Local CA Trust Guide

OrderiX automatically generates a local Root CA (`rcgen`) for LAN PWAs (`/lite`, KDS, Server App) on `:3001`–`:3003`.

1. Export the local CA certificate from **Settings → Network & TLS**.
2. Verify the displayed **SHA-256 fingerprint** matches the OrderiX terminal screen.
3. Install the certificate in your Android/iOS/Windows trust store to enable offline-first LAN HTTPS without browser warnings.
