/**
 * OTA update check.
 *
 * Two very different mechanisms behind one API, because Tauri v2 only ships
 * its updater plugin for desktop targets:
 *
 *  - Desktop (Windows): @tauri-apps/plugin-updater. The CI publishes a
 *    signed latest.json next to the installer in the GitHub Release. The
 *    plugin verifies the minisign signature, downloads and installs
 *    silently, then we relaunch().
 *
 *  - Android: no plugin. We fetch latest-android.json ourselves, compare
 *    semver against the version compiled into the binary, and hand the APK
 *    URL to the system, which runs its own package installer. There is no
 *    silent install on Android without being a device owner app.
 *
 * Anything that throws (offline, no release yet, no signing key configured)
 * is swallowed: an update check must never block startup.
 */

const ANDROID_MANIFEST =
  "https://github.com/KayRed365/netfly-native/releases/latest/download/latest-android.json";

export interface AvailableUpdate {
  version: string;
  currentVersion: string;
  notes?: string;
  /** Desktop: install through the plugin. Android: open the APK URL. */
  kind: "desktop" | "android";
  /** Android only. */
  url?: string;
  /** Desktop only: the plugin's Update handle, kept opaque here. */
  handle?: unknown;
}

/** `1.2.10` > `1.2.9`. Returns true when `candidate` is newer than `current`. */
export function isNewer(candidate: string, current: string): boolean {
  const norm = (v: string) =>
    v
      .replace(/^v/i, "")
      .split(/[.-]/)
      .map((part) => Number.parseInt(part, 10))
      .map((n) => (Number.isFinite(n) ? n : 0));

  const a = norm(candidate);
  const b = norm(current);
  const len = Math.max(a.length, b.length);

  for (let i = 0; i < len; i += 1) {
    const left = a[i] ?? 0;
    const right = b[i] ?? 0;
    if (left !== right) return left > right;
  }
  return false;
}

async function currentVersion(): Promise<string> {
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    return await invoke<string>("native_version");
  } catch {
    return "0.0.0";
  }
}

async function platform(): Promise<string> {
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    return await invoke<string>("native_platform");
  } catch {
    return "web";
  }
}

async function checkAndroid(current: string): Promise<AvailableUpdate | null> {
  const response = await fetch(`${ANDROID_MANIFEST}?t=${Date.now()}`, {
    cache: "no-store"
  });
  if (!response.ok) return null;

  const manifest = (await response.json()) as {
    version?: string;
    url?: string;
    notes?: string;
  };

  if (!manifest.version || !manifest.url) return null;
  if (!isNewer(manifest.version, current)) return null;

  return {
    kind: "android",
    version: manifest.version,
    currentVersion: current,
    notes: manifest.notes,
    url: manifest.url
  };
}

async function checkDesktop(current: string): Promise<AvailableUpdate | null> {
  const { check } = await import("@tauri-apps/plugin-updater");
  const update = await check();
  if (!update) return null;

  return {
    kind: "desktop",
    version: update.version,
    currentVersion: current,
    notes: update.body,
    handle: update
  };
}

/** Returns the available update, or null when up to date / unavailable. */
export async function checkForUpdate(): Promise<AvailableUpdate | null> {
  try {
    const [target, current] = await Promise.all([platform(), currentVersion()]);
    if (target === "web") return null;
    if (target === "android") return await checkAndroid(current);
    return await checkDesktop(current);
  } catch (error) {
    console.warn("[updater] check failed", error);
    return null;
  }
}

/**
 * Applies the update.
 *
 * Desktop: downloads + installs, reporting progress, then relaunches.
 * Android: opens the APK; the OS installer takes over and this app is killed
 * by the package manager, so there is nothing to relaunch.
 */
export async function applyUpdate(
  update: AvailableUpdate,
  onProgress?: (percent: number | null) => void
): Promise<void> {
  if (update.kind === "android") {
    const { open } = await import("@tauri-apps/plugin-shell");
    await open(update.url!);
    return;
  }

  const handle = update.handle as {
    downloadAndInstall: (
      cb: (event: { event: string; data?: { contentLength?: number; chunkLength?: number } }) => void
    ) => Promise<void>;
  };

  let total = 0;
  let received = 0;

  await handle.downloadAndInstall((event) => {
    if (event.event === "Started") {
      total = event.data?.contentLength ?? 0;
      onProgress?.(total > 0 ? 0 : null);
    } else if (event.event === "Progress") {
      received += event.data?.chunkLength ?? 0;
      onProgress?.(total > 0 ? Math.round((received / total) * 100) : null);
    } else if (event.event === "Finished") {
      onProgress?.(100);
    }
  });

  const { relaunch } = await import("@tauri-apps/plugin-process");
  await relaunch();
}
