package com.lagradost.cloudstream3.plugins

import android.content.Context
import android.content.res.Resources

/**
 * Android host compatibility shim for CloudStream plugins.
 *
 * CloudStream's published library-android artifact contains BasePlugin but
 * the concrete Android Plugin subclass lives in the upstream app module.
 * Netfly embeds the library artifact, not the CloudStream app, so .cs3
 * classes extending com.lagradost.cloudstream3.plugins.Plugin otherwise
 * fail with ClassNotFoundException before load(Context) can run.
 *
 * Keep this ABI aligned with upstream Plugin.kt. UI-only VideoClickAction
 * registration is intentionally not exposed because its holder belongs to
 * the upstream app module and is not part of Netfly's plugin host contract.
 */
abstract class Plugin : BasePlugin() {
    /**
     * Called when a plugin is loaded. Preserve CloudStream's Android entry
     * point and its fallback to the cross-platform BasePlugin.load().
     */
    @Throws(Throwable::class)
    open fun load(context: Context) {
        load()
    }

    /** Optional plugin resources, populated by hosts that support them. */
    var resources: Resources? = null

    /** Optional settings callback; Netfly does not currently expose plugin UI. */
    var openSettings: ((context: Context) -> Unit)? = null
}
