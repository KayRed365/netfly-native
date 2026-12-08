package com.lagradost.cloudstream3.syncproviders;

import com.lagradost.cloudstream3.syncproviders.providers.SimklApi;

/**
 * Desktop stand-in for AccountManager. Kotlin code reading
 * {@code AccountManager.simklApi} compiles to
 * {@code AccountManager.Companion.getSimklApi()}.
 */
public abstract class AccountManager {
    public static final int NONE_ID = -1;
    public static final Companion Companion = new Companion();

    public static final class Companion {
        private final SimklApi simkl = new SimklApi();

        Companion() {}

        public SimklApi getSimklApi() { return simkl; }
    }
}
