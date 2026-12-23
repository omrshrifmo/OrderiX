#!/usr/bin/env node
/**
 * OrderiX v6.2.0 — Native Android APK Compiler & Signer (Owner + Customer)
 * Uses official Android SDK Build-Tools (ecj + d8 + aapt + zipalign + apksigner)
 * and embeds Rust JNI liborderix_iroh.so (arm64-v8a + armeabi-v7a) into OrderiX Owner.
 */
'use strict';

const fs = require('fs');
const os = require('os');
const path = require('path');
const { execFileSync, execSync } = require('child_process');

const rootDir = path.resolve(__dirname, '..');
const releaseDir = path.join(rootDir, 'release');
function resolveSdkDir() {
  if (process.env.ORDERIX_ANDROID_SDK) return process.env.ORDERIX_ANDROID_SDK;
  const legacy = path.join(os.homedir(), '.local', 'opt', 'android-sdk');
  if (fs.existsSync(legacy)) return legacy;
  if (fs.existsSync('/opt/android-sdk')) return '/opt/android-sdk';
  return legacy;
}

function latestChild(dir, matcher) {
  if (!fs.existsSync(dir)) return null;
  const entries = fs.readdirSync(dir).filter((name) => matcher(name)).sort().reverse();
  return entries.length > 0 ? path.join(dir, entries[0]) : null;
}

const sdkDir = resolveSdkDir();
const ecjJar = path.join(sdkDir, 'ecj.jar');
const hasEcj = fs.existsSync(ecjJar);
const platformJar = fs.existsSync(path.join(sdkDir, 'platform', 'android.jar'))
  ? path.join(sdkDir, 'platform', 'android.jar')
  : path.join(latestChild(path.join(sdkDir, 'platforms'), (n) => n.startsWith('android-')) || '', 'android.jar');
const btDir = fs.existsSync(path.join(sdkDir, 'build-tools', 'aapt'))
  ? path.join(sdkDir, 'build-tools')
  : latestChild(path.join(sdkDir, 'build-tools'), (n) => /^\d/.test(n)) || path.join(sdkDir, 'build-tools');
const d8Jar = path.join(btDir, 'lib', 'd8.jar');
const apksignerJar = path.join(btDir, 'lib', 'apksigner.jar');
const aaptBin = path.join(btDir, 'aapt');
const zipalignBin = path.join(btDir, 'zipalign');

const pkgJson = JSON.parse(fs.readFileSync(path.join(rootDir, 'package.json'), 'utf8'));
const VERSION_NAME = pkgJson.version || '6.3.3';
const VERSION_CODE = '60303';

function compileJava(classesDir, sourceFiles) {
  if (hasEcj) {
    execFileSync('java', ['-jar', ecjJar, '-source', '1.8', '-target', '1.8', '-cp', platformJar, '-d', classesDir, ...sourceFiles], {
      stdio: 'inherit',
    });
    return;
  }
  execFileSync('javac', ['-source', '1.8', '-target', '1.8', '-cp', platformJar, '-d', classesDir, ...sourceFiles], {
    stdio: 'inherit',
  });
}

function loadSigningEnv() {
  const envFile = path.join(rootDir, '.secrets', 'android-signing.env');
  if (fs.existsSync(envFile)) {
    const raw = fs.readFileSync(envFile, 'utf8');
    for (const line of raw.split('\n')) {
      const m = /^\s*(?:export\s+)?(ORDERIX_[A-Z0-9_]+)\s*=\s*"?([^"]*)"?\s*$/.exec(line);
      if (m && !process.env[m[1]]) {
        process.env[m[1]] = m[2];
      }
    }
  }
  const keystorePath = process.env.ORDERIX_KEYSTORE_PATH;
  const keystorePass = process.env.ORDERIX_KEYSTORE_PASS;
  const keyAlias = process.env.ORDERIX_KEY_ALIAS;
  const keyPass = process.env.ORDERIX_KEY_PASS || keystorePass;

  if (!keystorePath || !fs.existsSync(keystorePath) || !keystorePass || !keyAlias) {
    throw new Error(
      'Missing Android signing credentials. Set ORDERIX_KEYSTORE_PATH, ORDERIX_KEYSTORE_PASS, ORDERIX_KEY_ALIAS, ORDERIX_KEY_PASS or create .secrets/android-signing.env'
    );
  }
  return { keystorePath, keystorePass, keyAlias, keyPass };
}

function assertToolchain() {
  for (const [label, filePath] of [
    ['android.jar', platformJar],
    ['d8.jar', d8Jar],
    ['apksigner.jar', apksignerJar],
    ['aapt', aaptBin],
    ['zipalign', zipalignBin],
  ]) {
    if (!fs.existsSync(filePath)) {
      throw new Error(`Missing Android toolchain binary (${label}) at ${filePath}`);
    }
  }
  if (!hasEcj) {
    execFileSync('javac', ['-version'], { stdio: 'ignore' });
  }
}

function buildNetworkSecurityXml() {
  return `<?xml version="1.0" encoding="utf-8"?>
<network-security-config>
  <base-config cleartextTrafficPermitted="false">
    <trust-anchors>
      <certificates src="system" />
      <certificates src="user" />
    </trust-anchors>
  </base-config>
</network-security-config>
`;
}

function signApk(alignedApk, outApk, signing) {
  execFileSync(
    'java',
    [
      '-jar',
      apksignerJar,
      'sign',
      '--ks',
      signing.keystorePath,
      '--ks-key-alias',
      signing.keyAlias,
      '--ks-pass',
      `env:ORDERIX_KS_PASS_TEMP`,
      '--key-pass',
      `env:ORDERIX_KEY_PASS_TEMP`,
      '--v1-signing-enabled',
      'true',
      '--v2-signing-enabled',
      'true',
      '--v3-signing-enabled',
      'true',
      '--out',
      outApk,
      alignedApk,
    ],
    {
      stdio: 'inherit',
      env: {
        ...process.env,
        ORDERIX_KS_PASS_TEMP: signing.keystorePass,
        ORDERIX_KEY_PASS_TEMP: signing.keyPass,
      },
    }
  );
  execFileSync('java', ['-jar', apksignerJar, 'verify', '--verbose', outApk], { stdio: 'inherit' });
}

function buildOwnerApk(signing) {
  console.log('\n=== Building OrderiX Owner APK (com.orderix.owner) ===');
  const pkg = 'com.orderix.owner';
  const staging = path.join(rootDir, 'dist', 'android-owner-staging');
  fs.rmSync(staging, { recursive: true, force: true });
  const javaDir = path.join(staging, 'src', 'com', 'orderix', 'owner');
  const classesDir = path.join(staging, 'classes');
  const resXmlDir = path.join(staging, 'res', 'xml');
  const resDrawDir = path.join(staging, 'res', 'drawable');
  const assetsDir = path.join(staging, 'assets');
  const jniBaseDir = path.join(rootDir, 'dist', 'android-jniLibs');

  for (const d of [javaDir, classesDir, resXmlDir, resDrawDir, assetsDir]) {
    fs.mkdirSync(d, { recursive: true });
  }

  for (const abi of ['arm64-v8a', 'armeabi-v7a']) {
    const so = path.join(jniBaseDir, abi, 'liborderix_iroh.so');
    if (!fs.existsSync(so)) {
      throw new Error(`Missing compiled Rust JNI library at ${so}. Run cargo-ndk first.`);
    }
  }

  const ownerHtml = fs.readFileSync(path.join(rootDir, 'owner-system', 'orderix-owner-control.html'), 'utf8');
  fs.writeFileSync(path.join(assetsDir, 'orderix-owner-control.html'), ownerHtml);
  fs.copyFileSync(path.join(rootDir, 'assets', 'icon-512.png'), path.join(resDrawDir, 'icon.png'));
  fs.writeFileSync(path.join(resXmlDir, 'network_security_config.xml'), buildNetworkSecurityXml());

  const irohBridgeJava = `package ${pkg};

public final class IrohBridge {
    private static volatile boolean loaded = false;

    static {
        try {
            System.loadLibrary("orderix_iroh");
            loaded = true;
        } catch (Throwable ignored) {
            loaded = false;
        }
    }

    public static boolean isNativeLoaded() {
        return loaded;
    }

    public static native String nativeInitNode(String dataDir);
    public static native String nativeVerifyTicket(String rawTicket);
    public static native String nativeRequestPulse(String rawTicket, String action, String payloadJson);
}
`;

  const mainActivityJava = `package ${pkg};

import android.annotation.SuppressLint;
import android.app.Activity;
import android.os.Bundle;
import android.webkit.JavascriptInterface;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;

public class MainActivity extends Activity {
    private WebView webView;

    public final class JsBridge {
        @JavascriptInterface
        public String initIrohNode() {
            if (!IrohBridge.isNativeLoaded()) {
                return "{\\"online\\":false,\\"error\\":\\"JNI not loaded\\"}";
            }
            return IrohBridge.nativeInitNode(getFilesDir().getAbsolutePath());
        }

        @JavascriptInterface
        public String verifyPairingTicket(String rawTicket) {
            return IrohBridge.nativeVerifyTicket(rawTicket == null ? "" : rawTicket);
        }

        @JavascriptInterface
        public String requestPulse(String rawTicket, String action, String payloadJson) {
            return IrohBridge.nativeRequestPulse(
                rawTicket == null ? "" : rawTicket,
                action == null ? "" : action,
                payloadJson == null ? "{}" : payloadJson
            );
        }
    }

    @SuppressLint("SetJavaScriptEnabled")
    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        webView = new WebView(this);
        WebSettings ws = webView.getSettings();
        ws.setJavaScriptEnabled(true);
        ws.setDomStorageEnabled(true);
        ws.setAllowFileAccess(false);
        ws.setAllowContentAccess(false);
        ws.setMixedContentMode(WebSettings.MIXED_CONTENT_NEVER_ALLOW);

        webView.addJavascriptInterface(new JsBridge(), "OrderixIroh");
        webView.setWebViewClient(new WebViewClient() {
            @Override
            public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
                return false;
            }
        });

        setContentView(webView);
        String html = readAsset("orderix-owner-control.html");
        webView.loadDataWithBaseURL("https://appassets.orderix.local/", html, "text/html", "UTF-8", null);
    }

    private String readAsset(String name) {
        try (InputStream is = getAssets().open(name);
             ByteArrayOutputStream bos = new ByteArrayOutputStream()) {
            byte[] buf = new byte[4096];
            int n;
            while ((n = is.read(buf)) > 0) {
                bos.write(buf, 0, n);
            }
            return new String(bos.toByteArray(), StandardCharsets.UTF_8);
        } catch (Exception e) {
            return "<!DOCTYPE html><html><body><h1>OrderiX Owner</h1><p>" + e.getMessage() + "</p></body></html>";
        }
    }

    @Override
    public void onBackPressed() {
        if (webView != null && webView.canGoBack()) {
            webView.goBack();
        } else {
            super.onBackPressed();
        }
    }
}
`;

  const bridgePath = path.join(javaDir, 'IrohBridge.java');
  const mainPath = path.join(javaDir, 'MainActivity.java');
  fs.writeFileSync(bridgePath, irohBridgeJava);
  fs.writeFileSync(mainPath, mainActivityJava);

  const manifest = `<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android"
    package="${pkg}"
    android:versionCode="${VERSION_CODE}"
    android:versionName="${VERSION_NAME}">

    <uses-sdk android:minSdkVersion="24" android:targetSdkVersion="34" />
    <uses-permission android:name="android.permission.INTERNET" />
    <uses-permission android:name="android.permission.ACCESS_NETWORK_STATE" />

    <application
        android:label="OrderiX Owner"
        android:icon="@drawable/icon"
        android:networkSecurityConfig="@xml/network_security_config"
        android:allowBackup="false"
        android:theme="@android:style/Theme.NoTitleBar"
        android:hardwareAccelerated="true">
        <activity
            android:name="${pkg}.MainActivity"
            android:label="OrderiX Owner"
            android:exported="true"
            android:configChanges="orientation|screenSize|keyboardHidden">
            <intent-filter>
                <action android:name="android.intent.action.MAIN" />
                <category android:name="android.intent.category.LAUNCHER" />
            </intent-filter>
        </activity>
    </application>
</manifest>
`;
  const manifestPath = path.join(staging, 'AndroidManifest.xml');
  fs.writeFileSync(manifestPath, manifest);

  compileJava(classesDir, [bridgePath, mainPath]);

  const classFiles = [
    path.join(classesDir, 'com', 'orderix', 'owner', 'IrohBridge.class'),
    path.join(classesDir, 'com', 'orderix', 'owner', 'MainActivity.class'),
    path.join(classesDir, 'com', 'orderix', 'owner', 'MainActivity$JsBridge.class'),
    path.join(classesDir, 'com', 'orderix', 'owner', 'MainActivity$1.class'),
  ].filter((f) => fs.existsSync(f));

  execFileSync('java', ['-cp', d8Jar, 'com.android.tools.r8.D8', '--min-api', '24', '--lib', platformJar, '--output', staging, ...classFiles], {
    stdio: 'inherit',
  });

  const unaligned = path.join(staging, 'unaligned.apk');
  execFileSync(
    aaptBin,
    ['package', '-f', '-M', manifestPath, '-S', path.join(staging, 'res'), '-A', assetsDir, '-I', platformJar, '-F', unaligned],
    { stdio: 'inherit' }
  );

  // Copy native JNI .so libs into staging/lib/<abi>/ and add uncompressed via zip -0
  const libDir = path.join(staging, 'lib');
  for (const abi of ['arm64-v8a', 'armeabi-v7a']) {
    const dst = path.join(libDir, abi);
    fs.mkdirSync(dst, { recursive: true });
    fs.copyFileSync(path.join(jniBaseDir, abi, 'liborderix_iroh.so'), path.join(dst, 'liborderix_iroh.so'));
  }
  execSync(`zip -u unaligned.apk classes.dex && zip -r -0 -u unaligned.apk lib`, { cwd: staging, stdio: 'inherit' });

  const aligned = path.join(staging, 'aligned.apk');
  execFileSync(zipalignBin, ['-f', '-p', '4', unaligned, aligned], { stdio: 'inherit' });

  const finalApk = path.join(releaseDir, `OrderiX-Owner-${VERSION_NAME}.apk`);
  signApk(aligned, finalApk, signing);
  console.log(`✅ Built signed Owner APK: ${finalApk}`);
}

function buildCustomerApk(signing) {
  console.log('\n=== Building OrderiX Customer APK (com.orderix.customer) ===');
  const pkg = 'com.orderix.customer';
  const staging = path.join(rootDir, 'dist', 'android-customer-staging');
  fs.rmSync(staging, { recursive: true, force: true });
  const javaDir = path.join(staging, 'src', 'com', 'orderix', 'customer');
  const classesDir = path.join(staging, 'classes');
  const resXmlDir = path.join(staging, 'res', 'xml');
  const resDrawDir = path.join(staging, 'res', 'drawable');
  const assetsDir = path.join(staging, 'assets');

  for (const d of [javaDir, classesDir, resXmlDir, resDrawDir, assetsDir]) {
    fs.mkdirSync(d, { recursive: true });
  }

  fs.copyFileSync(path.join(rootDir, 'assets', 'icon-512.png'), path.join(resDrawDir, 'icon.png'));
  fs.writeFileSync(path.join(resXmlDir, 'network_security_config.xml'), buildNetworkSecurityXml());

  const customerShellHtml = `<!DOCTYPE html>
<html lang="en" dir="ltr">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1" />
<title>OrderiX Customer</title>
<style>
  :root{--bg:#090A0F;--card:#121521;--teal:#0F766E;--amber:#B45309;--text:#F0F4FF;--border:#24293D}
  body{margin:0;background:var(--bg);color:var(--text);font-family:system-ui,sans-serif;padding:18px}
  .card{background:var(--card);border:1px solid var(--border);border-radius:14px;padding:16px;margin-bottom:14px}
  input,button{width:100%;padding:12px;border-radius:10px;border:1px solid var(--border);margin-top:8px;font-size:15px}
  input{background:#0E1019;color:var(--text)} button{background:var(--teal);color:#fff;font-weight:700;border:0}
  .amber{background:var(--amber)}
</style>
</head>
<body>
  <div class="card">
    <h2 style="margin:0 0 6px">OrderiX Customer App</h2>
    <p style="margin:0;opacity:.75;font-size:13px">LAN QR Menu, Loyalty Wallet & Nearby Geofence Alerts</p>
  </div>
  <div class="card">
    <label>Store LAN / Tunnel HTTPS URL</label>
    <input id="hubUrl" placeholder="https://192.168.1.10:3001/customer-app" />
    <button onclick="openMenu()">Open Live Store Menu</button>
    <button class="amber" onclick="enableGeo()">Enable Store Proximity Alerts</button>
  </div>
  <div class="card">
    <label>Phone (Loyalty Wallet Offline Cache)</label>
    <input id="phone" placeholder="+20..." />
    <div id="status" style="margin-top:10px;font-size:13px;opacity:.85"></div>
  </div>
<script>
function openMenu(){
  var u = document.getElementById('hubUrl').value.trim();
  if(!u) return;
  localStorage.setItem('orderix_hub_url', u);
  location.href = u;
}
function enableGeo(){
  if(window.OrderixCustomer){
    var ok = window.OrderixCustomer.registerGeofence(30.0444, 31.2357, 250.0, 'OrderiX Store');
    window.OrderixCustomer.notifyCustomer('OrderiX Alerts Active', 'You will receive proximity offers near participating stores.');
    document.getElementById('status').textContent = ok ? 'Geofence alert registered natively.' : 'Grant background location permission in Settings.';
  }
}
document.getElementById('hubUrl').value = localStorage.getItem('orderix_hub_url') || '';
</script>
</body>
</html>`;
  fs.writeFileSync(path.join(assetsDir, 'customer-shell.html'), customerShellHtml);

  const receiverJava = `package ${pkg};

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.location.LocationManager;
import android.os.Build;

public class GeofenceReceiver extends BroadcastReceiver {
    public static final String CHANNEL_ID = "orderix_proximity";
    public static final String ACTION_PROXIMITY = "com.orderix.customer.ACTION_PROXIMITY_ALERT";

    @Override
    public void onReceive(Context context, Intent intent) {
        if (intent == null) return;
        String action = intent.getAction();
        if (Intent.ACTION_BOOT_COMPLETED.equals(action)) {
            GeofenceHelper.restoreSavedGeofence(context);
            return;
        }
        if (ACTION_PROXIMITY.equals(action)) {
            boolean entering = intent.getBooleanExtra(LocationManager.KEY_PROXIMITY_ENTERING, true);
            if (entering) {
                String store = intent.getStringExtra("store_name");
                if (store == null || store.isEmpty()) store = "OrderiX";
                showNotification(context, store + " is nearby!", "Tap to view your loyalty wallet and active rewards.");
            }
        }
    }

    public static void showNotification(Context context, String title, String body) {
        NotificationManager nm = (NotificationManager) context.getSystemService(Context.NOTIFICATION_SERVICE);
        if (nm == null) return;
        if (Build.VERSION.SDK_INT >= 26) {
            NotificationChannel ch = new NotificationChannel(CHANNEL_ID, "OrderiX Nearby Offers", NotificationManager.IMPORTANCE_HIGH);
            nm.createNotificationChannel(ch);
        }
        Intent launch = new Intent(context, MainActivity.class);
        launch.setFlags(Intent.FLAG_ACTIVITY_NEW_TASK | Intent.FLAG_ACTIVITY_CLEAR_TOP);
        int piFlags = Build.VERSION.SDK_INT >= 23 ? PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE : PendingIntent.FLAG_UPDATE_CURRENT;
        PendingIntent pi = PendingIntent.getActivity(context, 1001, launch, piFlags);

        Notification.Builder builder = Build.VERSION.SDK_INT >= 26
            ? new Notification.Builder(context, CHANNEL_ID)
            : new Notification.Builder(context);
        builder.setSmallIcon(android.R.drawable.ic_dialog_info)
            .setContentTitle(title)
            .setContentText(body)
            .setAutoCancel(true)
            .setContentIntent(pi);
        nm.notify((int) (System.currentTimeMillis() & 0xFFFF), builder.build());
    }
}
`;

  const helperJava = `package ${pkg};

import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.location.LocationManager;
import android.os.Build;

public final class GeofenceHelper {
    private static final String PREFS = "orderix_geofence_prefs";

    public static boolean registerGeofence(Context ctx, double lat, double lng, float radiusMeters, String storeName) {
        SharedPreferences sp = ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
        sp.edit()
            .putString("lat", String.valueOf(lat))
            .putString("lng", String.valueOf(lng))
            .putFloat("radius", radiusMeters)
            .putString("store", storeName == null ? "OrderiX" : storeName)
            .apply();
        return applyProximityAlert(ctx, lat, lng, radiusMeters, storeName);
    }

    public static void restoreSavedGeofence(Context ctx) {
        SharedPreferences sp = ctx.getSharedPreferences(PREFS, Context.MODE_PRIVATE);
        if (!sp.contains("lat") || !sp.contains("lng")) return;
        double lat = Double.parseDouble(sp.getString("lat", "0"));
        double lng = Double.parseDouble(sp.getString("lng", "0"));
        float radius = sp.getFloat("radius", 250.0f);
        String store = sp.getString("store", "OrderiX");
        applyProximityAlert(ctx, lat, lng, radius, store);
    }

    private static boolean applyProximityAlert(Context ctx, double lat, double lng, float radiusMeters, String storeName) {
        try {
            LocationManager lm = (LocationManager) ctx.getSystemService(Context.LOCATION_SERVICE);
            if (lm == null) return false;
            Intent intent = new Intent(ctx, GeofenceReceiver.class);
            intent.setAction(GeofenceReceiver.ACTION_PROXIMITY);
            intent.putExtra("store_name", storeName);
            int flags = Build.VERSION.SDK_INT >= 31
                ? PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_MUTABLE
                : PendingIntent.FLAG_UPDATE_CURRENT;
            PendingIntent pi = PendingIntent.getBroadcast(ctx, 2002, intent, flags);
            lm.addProximityAlert(lat, lng, Math.max(50.0f, radiusMeters), -1L, pi);
            return true;
        } catch (SecurityException se) {
            return false;
        } catch (Exception e) {
            return false;
        }
    }
}
`;

  const mainActivityJava = `package ${pkg};

import android.annotation.SuppressLint;
import android.app.Activity;
import android.os.Build;
import android.os.Bundle;
import android.webkit.JavascriptInterface;
import android.webkit.WebResourceRequest;
import android.webkit.WebSettings;
import android.webkit.WebView;
import android.webkit.WebViewClient;
import java.io.ByteArrayOutputStream;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;

public class MainActivity extends Activity {
    private WebView webView;

    public final class CustomerBridge {
        @JavascriptInterface
        public boolean registerGeofence(double lat, double lng, float radiusMeters, String storeName) {
            return GeofenceHelper.registerGeofence(MainActivity.this, lat, lng, radiusMeters, storeName);
        }

        @JavascriptInterface
        public void notifyCustomer(String title, String body) {
            GeofenceReceiver.showNotification(MainActivity.this, title, body);
        }
    }

    @SuppressLint("SetJavaScriptEnabled")
    @Override
    protected void onCreate(Bundle savedInstanceState) {
        super.onCreate(savedInstanceState);
        if (Build.VERSION.SDK_INT >= 23) {
            requestPermissions(new String[]{
                "android.permission.ACCESS_FINE_LOCATION",
                "android.permission.ACCESS_COARSE_LOCATION",
                "android.permission.POST_NOTIFICATIONS"
            }, 301);
        }

        webView = new WebView(this);
        WebSettings ws = webView.getSettings();
        ws.setJavaScriptEnabled(true);
        ws.setDomStorageEnabled(true);
        ws.setAllowFileAccess(false);
        ws.setAllowContentAccess(false);
        ws.setMixedContentMode(WebSettings.MIXED_CONTENT_NEVER_ALLOW);

        webView.addJavascriptInterface(new CustomerBridge(), "OrderixCustomer");
        webView.setWebViewClient(new WebViewClient() {
            @Override
            public boolean shouldOverrideUrlLoading(WebView view, WebResourceRequest request) {
                return false;
            }
        });

        setContentView(webView);
        String html = readAsset("customer-shell.html");
        webView.loadDataWithBaseURL("https://appassets.orderix.local/", html, "text/html", "UTF-8", null);
    }

    private String readAsset(String name) {
        try (InputStream is = getAssets().open(name);
             ByteArrayOutputStream bos = new ByteArrayOutputStream()) {
            byte[] buf = new byte[4096];
            int n;
            while ((n = is.read(buf)) > 0) {
                bos.write(buf, 0, n);
            }
            return new String(bos.toByteArray(), StandardCharsets.UTF_8);
        } catch (Exception e) {
            return "<!DOCTYPE html><html><body><h1>OrderiX Customer</h1></body></html>";
        }
    }
}
`;

  const rPath = path.join(javaDir, 'GeofenceReceiver.java');
  const hPath = path.join(javaDir, 'GeofenceHelper.java');
  const mPath = path.join(javaDir, 'MainActivity.java');
  fs.writeFileSync(rPath, receiverJava);
  fs.writeFileSync(hPath, helperJava);
  fs.writeFileSync(mPath, mainActivityJava);

  const manifest = `<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android"
    package="${pkg}"
    android:versionCode="${VERSION_CODE}"
    android:versionName="${VERSION_NAME}">

    <uses-sdk android:minSdkVersion="24" android:targetSdkVersion="34" />
    <uses-permission android:name="android.permission.INTERNET" />
    <uses-permission android:name="android.permission.ACCESS_NETWORK_STATE" />
    <uses-permission android:name="android.permission.ACCESS_FINE_LOCATION" />
    <uses-permission android:name="android.permission.ACCESS_COARSE_LOCATION" />
    <uses-permission android:name="android.permission.ACCESS_BACKGROUND_LOCATION" />
    <uses-permission android:name="android.permission.POST_NOTIFICATIONS" />
    <uses-permission android:name="android.permission.RECEIVE_BOOT_COMPLETED" />

    <application
        android:label="OrderiX Customer"
        android:icon="@drawable/icon"
        android:networkSecurityConfig="@xml/network_security_config"
        android:allowBackup="false"
        android:theme="@android:style/Theme.NoTitleBar"
        android:hardwareAccelerated="true">
        <activity
            android:name="${pkg}.MainActivity"
            android:label="OrderiX Customer"
            android:exported="true"
            android:configChanges="orientation|screenSize|keyboardHidden">
            <intent-filter>
                <action android:name="android.intent.action.MAIN" />
                <category android:name="android.intent.category.LAUNCHER" />
            </intent-filter>
        </activity>
        <receiver
            android:name="${pkg}.GeofenceReceiver"
            android:exported="false">
            <intent-filter>
                <action android:name="android.intent.action.BOOT_COMPLETED" />
                <action android:name="com.orderix.customer.ACTION_PROXIMITY_ALERT" />
            </intent-filter>
        </receiver>
    </application>
</manifest>
`;
  const manifestPath = path.join(staging, 'AndroidManifest.xml');
  fs.writeFileSync(manifestPath, manifest);

  compileJava(classesDir, [rPath, hPath, mPath]);

  const classFiles = [
    path.join(classesDir, 'com', 'orderix', 'customer', 'GeofenceReceiver.class'),
    path.join(classesDir, 'com', 'orderix', 'customer', 'GeofenceHelper.class'),
    path.join(classesDir, 'com', 'orderix', 'customer', 'MainActivity.class'),
    path.join(classesDir, 'com', 'orderix', 'customer', 'MainActivity$CustomerBridge.class'),
    path.join(classesDir, 'com', 'orderix', 'customer', 'MainActivity$1.class'),
  ].filter((f) => fs.existsSync(f));

  execFileSync('java', ['-cp', d8Jar, 'com.android.tools.r8.D8', '--min-api', '24', '--lib', platformJar, '--output', staging, ...classFiles], {
    stdio: 'inherit',
  });

  const unaligned = path.join(staging, 'unaligned.apk');
  execFileSync(
    aaptBin,
    ['package', '-f', '-M', manifestPath, '-S', path.join(staging, 'res'), '-A', assetsDir, '-I', platformJar, '-F', unaligned],
    { stdio: 'inherit' }
  );
  execSync('zip -u unaligned.apk classes.dex', { cwd: staging, stdio: 'inherit' });

  const aligned = path.join(staging, 'aligned.apk');
  execFileSync(zipalignBin, ['-f', '-p', '4', unaligned, aligned], { stdio: 'inherit' });

  const finalApk = path.join(releaseDir, `OrderiX-Customer-${VERSION_NAME}.apk`);
  signApk(aligned, finalApk, signing);
  console.log(`✅ Built signed Customer APK: ${finalApk}`);
}

function main() {
  assertToolchain();
  const signing = loadSigningEnv();
  fs.mkdirSync(releaseDir, { recursive: true });
  const rawArg = (process.argv[2] || 'all').replace(/^--/, '').replace(/-only$/, '');
  const target = rawArg || 'all';
  if (target === 'owner' || target === 'all') buildOwnerApk(signing);
  if (target === 'customer' || target === 'all') buildCustomerApk(signing);
}

main();
