package com.lagradost.cloudstream3.syncproviders.providers;

import com.lagradost.cloudstream3.syncproviders.SyncAPI;

/** Desktop stand-in for the AniList sync provider.
 *  TorraStream reads {@code AccountManager.aniListApi}, which the Kotlin
 *  compiler lowers to {@code AccountManager.Companion.getAniListApi()}. */
public class AniListApi extends SyncAPI {
    public static final int $stable = 0;

    @Override public String getName() { return "AniList"; }

    @Override public String getIdPrefix() { return "anilist"; }
}
