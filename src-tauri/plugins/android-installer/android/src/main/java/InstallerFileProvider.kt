package dev.imal.tauri.androidinstaller

import androidx.core.content.FileProvider

/**
 * A distinct [FileProvider] subclass so the plugin's `<provider>` doesn't
 * collide with one the host app already declares.
 *
 * Android's manifest merger keys providers by `android:name` (the class), not by
 * authority. Reusing `androidx.core.content.FileProvider` — which Tauri apps
 * already declare for the file chooser/camera — makes the merger collapse the two
 * into one and silently drop this plugin's authority + `file_paths`, so
 * `getUriForFile(..., "<pkg>.installer.fileprovider", ...)` throws at runtime.
 * A unique subclass name avoids the collision; the authority is unchanged.
 */
class InstallerFileProvider : FileProvider()
