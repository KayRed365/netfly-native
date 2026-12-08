package com.lagradost.cloudstream3.syncproviders;

/**
 * Desktop stand-in for CloudStream's SyncAPI (Android app module upstream).
 * No sync account exists on the bridge, so every call reports "nothing".
 */
public abstract class SyncAPI {
    public static final int $stable = 0;

    private boolean requireLibraryRefresh = false;

    public String getName() { return "sync"; }

    public String getIdPrefix() { return "sync"; }

    public boolean getRequiresLogin() { return true; }

    public boolean getRequireLibraryRefresh() { return requireLibraryRefresh; }

    public void setRequireLibraryRefresh(boolean v) { requireLibraryRefresh = v; }
}
