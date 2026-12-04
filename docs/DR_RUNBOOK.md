# Disaster Recovery Runbook (`DR_RUNBOOK.md`)

This runbook documents automated and manual recovery procedures for OrderiX `v6.0.0` installations.

## Pre-Upgrade Snapshots & 1-Click Rollback

1. Before any migration (`500` -> `600`), `orderix-db` executes `VACUUM INTO` into the backup directory, runs `PRAGMA integrity_check`, and writes a SHA-256 manifest.
2. If an upgrade must be reverted, execute `orderix-cli rollback --backup <path> --target <db_path>` or run the generated `.cmd` / `.ps1` / `.sh` rollback script.

## Nightly AES-256-GCM Backups & Recovery QR

1. Nightly 24h backups write encrypted `.orxbak` archives to local USB / backup storage with 30-day daily and 12-month monthly retention.
2. To restore onto a clean machine:
   - Install OrderiX `v6.0.0`.
   - Run `orderix-cli restore --backup <file.orxbak> --passphrase <passphrase> --out <orderix.db>`.
   - Verify `PRAGMA integrity_check = ok` (automatically enforced by `restore`).

## Power-Cut & Warm-Standby Failover

- **UPS Low-Battery Hook:** Triggers immediate `PRAGMA wal_checkpoint(TRUNCATE)` before OS shutdown.
- **LAN Warm-Standby:** Secondary PC/tablet promotes to Primary in `< 60s` when heartbeat lapses.
- **Fiscal Chain Safety:** Per-terminal `fiscal_sequences` are never CRDT-merged; monotonic clock-drift guard blocks backdated signing until RTC/NTP is corrected.
