# `orx-starter-loyalty` (`.orxmod` Starter Template)

A minimal `ix-abi v1` (`1.0.0`) WASI/WASM plugin starter for third-party resellers.

## Build & Sign

```bash
# 1. Generate a partner Ed25519 keypair
node ../../scripts/orxmod-sdk.mjs keygen --out-dir .keys

# 2. Sign manifest.json + plugin.wat into a distributable .orxmod bundle
node ../../scripts/orxmod-sdk.mjs sign \
  --manifest manifest.json \
  --wasm plugin.wat \
  --key .keys/orxmod-signing.key.pem \
  --bundle orx-starter-loyalty.orxmod

# 3. Verify signature & ix-abi v1 contract
node ../../scripts/orxmod-sdk.mjs verify \
  --manifest manifest.json \
  --wasm plugin.wat \
  --pubkey .keys/orxmod-verify.pub.pem
```

To compile the Rust source (`src/lib.rs`) to WASI instead of using `plugin.wat`:

```bash
cargo build --release --target wasm32-wasip2
```
