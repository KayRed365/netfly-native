package com.lagradost.cloudstream3.syncproviders.providers;

import com.lagradost.cloudstream3.syncproviders.SyncAPI;

/** Desktop stand-in for the Simkl sync provider. */
public class SimklApi extends SyncAPI {
    public static final int $stable = 0;

    @Override public String getName() { return "Simkl"; }

    @Override public String getIdPrefix() { return "simkl"; }
}
