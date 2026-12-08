package com.lagradost.cloudstream3.syncproviders;

/** Desktop stand-in for AuthRepo: no stored account, never available. */
public abstract class AuthRepo {
    public static final int $stable = 0;

    protected final SyncAPI baseApi;

    protected AuthRepo(SyncAPI api) { this.baseApi = api; }

    public String getIdPrefix() { return baseApi == null ? "" : baseApi.getIdPrefix(); }

    public String getName() { return baseApi == null ? "" : baseApi.getName(); }

    public boolean getRequiresLogin() { return true; }

    public boolean isAvailable() { return false; }

    public Object authData() { return null; }

    public Object authToken() { return null; }

    public Object authUser() { return null; }
}
