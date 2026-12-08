package com.lagradost.cloudstream3;

import android.content.Context;

/**
 * Desktop stand-in for the Android-only CloudStreamApp (app module upstream).
 * Kotlin plugins compile `CloudStreamApp.context` to
 * `CloudStreamApp.Companion.getContext()`, so we expose exactly that shape.
 */
public class CloudStreamApp {

    public static final CloudStreamApp.Companion Companion = makeCompanion();

    private static CloudStreamApp.Companion makeCompanion() {
        return new CloudStreamApp.Companion();
    }

    public static final class Companion {
        private final Context ctx = new Context();
        Companion() {}
        public Context getContext() { return ctx; }
        public void setContext(Context ignored) {}
    }
}
