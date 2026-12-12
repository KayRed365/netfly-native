package com.lagradost.cloudstream3.plugins;

import android.content.Context;
import android.content.res.Resources;
import kotlin.Unit;
import kotlin.jvm.functions.Function1;

/**
 * Mock de CloudStream `Plugin` — la classe dont le point d'entrée de chaque
 * .cs3 hérite. Elle vit dans le module *app* upstream et n'est PAS publiée par
 * `library-android` (seul `BasePlugin` l'est, avec registerMainAPI /
 * registerExtractorAPI). Même situation que le pont desktop jvm-bridge, qui
 * garde ce mock pour la même raison (voir
 * jvm-bridge/src/main/java/ai/netfly/bridge/mock/.../Plugin.java — port fidèle).
 *
 * Pourquoi JAVA et pas Kotlin : BasePlugin est compilé avec Kotlin 2.4, et un
 * fichier .kt du projet (compilateur 2.2.10, aligné sur le template tauri)
 * refuserait ses métadonnées. javac ignore les métadonnées Kotlin et hérite
 * sans problème — le mécanisme reste identique à l'exécution.
 *
 * Points délicats repris du mock desktop :
 *  - `$stable` : marqueur de stabilité Jetpack Compose. Les plugins compilés
 *    contre un `Plugin` avec ce champ font un `getstatic Plugin.$stable:I` au
 *    chargement de la classe ; sans lui -> "does not have member field
 *    'int $stable'" (VerifyError) sur ART aussi.
 *  - `openSettings` : les plugins qui proposent un réglage assignent ce
 *    champ dans load() ; il faut les accesseurs binaires exacts.
 */
public abstract class Plugin extends BasePlugin {

    /** Compose stability marker. 0 = "unstable", which is a safe default. */
    public static final int $stable = 0;

    /** Resources bundle quand le plugin déclare requiresResources. */
    public Resources resources = null;

    /** Conservé pour compatibilité binaire ; aucun dialog natif à afficher. */
    private Function1<Context, Unit> openSettings = null;

    public Function1<Context, Unit> getOpenSettings() {
        return openSettings;
    }

    public void setOpenSettings(Function1<Context, Unit> openSettings) {
        this.openSettings = openSettings;
    }

    /** Point d'entrée Android : délègue au load() cross-platform comme upstream. */
    public void load(Context context) throws Throwable {
        load();
    }
}
