package android.content.res;

/**
 * Desktop mock of android.content.res.Resources.
 *
 * <p>Plugins that declare requiresResources receive one; the French plugins
 * we target declare requiresResources=false, so this only needs to exist as
 * a type for Plugin.resources to link.
 */
public class Resources {
    public String getString(int id) { return ""; }
    public int getIdentifier(String name, String defType, String defPackage) { return 0; }
}
