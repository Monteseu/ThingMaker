import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";

const host = process.env.TAURI_DEV_HOST;
const shim = (name: string) => fileURLToPath(new URL(`./src/remote/shims/${name}.ts`, import.meta.url));

/**
 * The phone screens as a Home Screen web app (an iPhone's Safari): the
 * manifest, the icons and the tags iOS reads. Only the phone build gets them;
 * the Android app serves the same files and ignores them.
 */
function homeScreenApp(): Plugin {
  const icons = ["apple-touch-icon.png", "icon-192.png", "icon-256.png"];
  const manifest = {
    name: "ThingMaker",
    short_name: "ThingMaker",
    description: "Your ThingMaker sessions, from your phone.",
    start_url: "/app/",
    scope: "/app/",
    display: "standalone",
    background_color: "#111113",
    theme_color: "#111113",
    icons: [
      { src: "icon-192.png", sizes: "192x192", type: "image/png" },
      { src: "icon-256.png", sizes: "256x256", type: "image/png" },
    ],
  };
  const tags = [
    '<link rel="manifest" href="/app/manifest.webmanifest" />',
    '<link rel="apple-touch-icon" href="/app/apple-touch-icon.png" />',
    '<meta name="apple-mobile-web-app-capable" content="yes" />',
    '<meta name="mobile-web-app-capable" content="yes" />',
    '<meta name="apple-mobile-web-app-title" content="ThingMaker" />',
    '<meta name="apple-mobile-web-app-status-bar-style" content="black" />',
  ];
  return {
    name: "thingmaker-home-screen-app",
    apply: "build",
    generateBundle() {
      this.emitFile({ type: "asset", fileName: "manifest.webmanifest", source: JSON.stringify(manifest, null, 2) });
      for (const icon of icons) this.emitFile({ type: "asset", fileName: icon, source: readFileSync(new URL(`./src/remote/pwa/${icon}`, import.meta.url)) });
    },
    transformIndexHtml: (html) => html.replace("</head>", `${tags.map((tag) => `    ${tag}\n`).join("")}  </head>`),
  };
}

// https://v2.tauri.app/start/frontend/vite/
export default defineConfig(({ mode }) => {
  // `--mode remote` builds the phone's screens: the same renderer, with
  // Tauri's APIs replaced by the bridge to the Mac, served by the Mac at /app/.
  const remote = mode === "remote";
  return {
    plugins: remote ? [react(), homeScreenApp()] : [react()],
    clearScreen: false,
    base: remote ? "/app/" : "/",
    resolve: remote
      ? {
          alias: {
            "@tauri-apps/api/core": shim("core"),
            "@tauri-apps/api/event": shim("event"),
            "@tauri-apps/api/webview": shim("webview"),
            "@tauri-apps/plugin-notification": shim("notification"),
          },
        }
      : {},
    server: {
      port: 1420,
      strictPort: true,
      host: host ?? false,
      ...(host ? { hmr: { protocol: "ws", host, port: 1421 } } : {}),
      watch: { ignored: ["**/src-tauri/**"] },
    },
    envPrefix: ["VITE_", "TAURI_ENV_*"],
    build: {
      outDir: remote ? "dist-remote" : "dist",
      // The Android app's WebView, and Safari on an iPhone (iOS 16.4 and later).
      target: remote ? ["chrome100", "safari16"] : process.env.TAURI_ENV_PLATFORM === "windows" ? "chrome105" : "safari13",
      // Vite 8 minifies with Oxc by default; debug builds keep readable output.
      minify: !process.env.TAURI_ENV_DEBUG,
      sourcemap: !!process.env.TAURI_ENV_DEBUG,
    },
  };
});
