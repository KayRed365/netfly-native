package com.lagradost.cloudstream3.syncproviders;

import kotlin.coroutines.Continuation;

/**
 * Desktop stand-in for SyncRepo. Kotlin suspend functions returning
 * Result&lt;T&gt; compile to {@code Object name(args..., Continuation)}; with no
 * account on desktop they all resolve immediately to null (no sync data).
 */
public class SyncRepo extends AuthRepo {
    public static final int $stable = 0;

    public SyncRepo(SyncAPI api) { super(api); }

    public SyncAPI getApi() { return baseApi; }

    public String getSyncIdName() { return null; }

    public boolean getRequireLibraryRefresh() {
        return baseApi != null && baseApi.getRequireLibraryRefresh();
    }

    public void setRequireLibraryRefresh(boolean v) {
        if (baseApi != null) baseApi.setRequireLibraryRefresh(v);
    }

    public Object load(String id, Continuation<?> c) { return null; }

    public Object status(String id, Continuation<?> c) { return null; }

    public Object library(Continuation<?> c) { return null; }

    public Object updateStatus(String id, Object newStatus, Continuation<?> c) { return null; }
}
