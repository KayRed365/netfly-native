package com.lagradost.cloudstream3.plugins

import android.content.Context
import android.content.res.Resources
import kotlin.jvm.functions.Function1

/**
 * Mock de CloudStream `Plugin` — la classe dont le point d'entrée de chaque
 * .cs3 hérite. Elle vit dans le module *app* upstream et n'est PAS publiée par
 * `library-android` (seul `BasePlugin` l'est, avec registerMainAPI /
 * registerExtractorAPI). Même situation que le pont desktop jvm-bridge, qui
 * garde ce mock pour la même raison (voir
 * jvm-bridge/src/main/java/ai/netfly/bridge/mock/.../Plugin.java — port fidèle).
 *
 * Points délicats repris du mock desktop :
 *  - `$stable` : marqueur de stabilité Jetpack Compose. Les plugins compilés
 *    contre un `Plugin` avec ce champ font un `getstatic Plugin.$stable:I` au
 *    chargement de la classe ; sans lui -> "does not have member field
 *    'int $stable'" (VerifyError) sur ART aussi. @JvmField dans le companion
 *    génère bien un champ STATIQUE sur la classe englobante.
 *  - `openSettings` : Kotlin compile `var openSettings: ((Context) -> Unit)?`
 *    en getOpenSettings()/setOpenSettings(Function1) ; les plugins qui
 *    proposent un réglage l'assignent dans load(). On conserve le callback.
 */
abstract class Plugin : BasePlugin() {

    companion object {
        /** Compose stability marker. 0 = "unstable", safe default. */
        @JvmField
        val `$stable`: Int = 0
    }

    /** Resources bundle quand le plugin déclare requiresResources. */
    var resources: Resources? = null

    /** Conservé pour compatibilité binaire ; aucun dialog natif à afficher. */
    var openSettings: ((Context) -> Unit)? = null

    /** Point d'entrée Android : délègue au load() cross-platform comme upstream. */
    @Throws(Throwable::class)
    open fun load(context: Context) {
        load()
    }
}
