package com.lagradost.cloudstream3.syncproviders;

import com.lagradost.cloudstream3.syncproviders.providers.AniListApi;
import com.lagradost.cloudstream3.syncproviders.providers.SimklApi;

/**
 * Desktop stand-in for AccountManager. Kotlin code reading
 * {@code AccountManager.simklApi} or {@code AccountManager.aniListApi}
 * compiles to accessors on {@code AccountManager.Companion}.
 */
public abstract class AccountManager {
    public static final int NONE_ID = -1;
    public static final Companion Companion = new Companion();

    public static final class Companion {
        private final SimklApi simkl = new SimklApi();
        private final AniListApi aniList = new AniListApi();

        Companion() {}

        public SimklApi getSimklApi() { return simkl; }

        public AniListApi getAniListApi() { return aniList; }
    }
}
