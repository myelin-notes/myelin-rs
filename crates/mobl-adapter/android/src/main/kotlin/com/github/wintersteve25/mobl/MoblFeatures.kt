package com.github.wintersteve25.mobl

import android.content.Intent
import android.net.Uri
import android.util.Log
import androidx.documentfile.provider.DocumentFile
import com.android.billingclient.api.AcknowledgePurchaseParams
import com.android.billingclient.api.BillingClient
import com.android.billingclient.api.BillingClient.BillingResponseCode
import com.android.billingclient.api.BillingClient.ProductType
import com.android.billingclient.api.BillingClientStateListener
import com.android.billingclient.api.BillingFlowParams
import com.android.billingclient.api.BillingResult
import com.android.billingclient.api.PendingPurchasesParams
import com.android.billingclient.api.Purchase
import com.android.billingclient.api.QueryProductDetailsParams
import com.android.billingclient.api.QueryPurchasesParams
import com.google.android.gms.tasks.Tasks
import com.google.mlkit.common.MlKitException
import com.google.mlkit.common.model.DownloadConditions
import com.google.mlkit.common.model.RemoteModelManager
import com.google.mlkit.vision.digitalink.recognition.DigitalInkRecognition
import com.google.mlkit.vision.digitalink.recognition.DigitalInkRecognitionModel
import com.google.mlkit.vision.digitalink.recognition.DigitalInkRecognitionModelIdentifier
import com.google.mlkit.vision.digitalink.recognition.DigitalInkRecognizer
import com.google.mlkit.vision.digitalink.recognition.DigitalInkRecognizerOptions
import com.google.mlkit.vision.digitalink.recognition.Ink
import org.json.JSONArray
import org.json.JSONObject
import java.io.FileNotFoundException
import java.io.IOException
import java.util.Locale
import java.util.concurrent.Executors

/** `handwriting.*`, `store.*` and `folders.*` calls (ported from myelin's Tauri plugins). Answers go through `MoblBridge.complete`. */
object MoblFeatures {
    /** The id of the folder pick in flight. */
    private var folderPickId = 0L

    fun invoke(id: Long, method: String, json: JSONObject) {
        when (method) {
            "handwriting.recognize" -> recognize(id, json.getJSONArray("lines"))
            "store.purchasePro" -> purchasePro(id, json.getString("productId"))
            "store.proEntitlement" -> proEntitlement(id, json.getString("productId"))
            "folders.pick" -> {
                folderPickId = id
                (MoblBridge.activity ?: throw IllegalStateException("no Activity")).pickFolder()
            }
            "folders.readDir", "folders.exists", "folders.createDir", "folders.removeDir",
            "folders.openRead", "folders.openWrite" -> folderWorker.execute {
                try {
                    MoblBridge.complete(id, folder(method, json), null)
                } catch (e: Exception) {
                    MoblBridge.complete(id, null, e.toString())
                }
            }
            else -> MoblBridge.complete(id, null, "unsupported")
        }
    }

    // ---- handwriting ----

    // Tasks.await must not run on the main thread, and one thread keeps the first model download
    // from racing a second one.
    private val inkWorker = Executors.newSingleThreadExecutor()
    private var recognizer: DigitalInkRecognizer? = null

    private fun recognize(id: Long, lines: JSONArray) = inkWorker.execute {
        try {
            val client = recognizer ?: createRecognizer().also { recognizer = it }
            val texts = JSONArray()
            for (l in 0 until lines.length()) {
                val ink = Ink.builder()
                val line = lines.getJSONArray(l)
                for (s in 0 until line.length()) {
                    val points = line.getJSONArray(s)
                    val stroke = Ink.Stroke.builder()
                    for (i in 0 until points.length() / 2) {
                        stroke.addPoint(Ink.Point.create(points.getDouble(2 * i).toFloat(), points.getDouble(2 * i + 1).toFloat()))
                    }
                    ink.addStroke(stroke.build())
                }
                texts.put(Tasks.await(client.recognize(ink.build())).candidates.firstOrNull()?.text ?: "")
            }
            MoblBridge.complete(id, texts.toString(), null)
        } catch (e: Exception) {
            MoblBridge.complete(id, null, e.message ?: "Handwriting recognition failed.")
        }
    }

    // The first call downloads the ~20MB model for the device language.
    private fun createRecognizer(): DigitalInkRecognizer {
        val locale = Locale.getDefault()
        val identifier = modelFor(locale.toLanguageTag()) ?: modelFor(locale.language) ?: modelFor("en-US")!!
        val model = DigitalInkRecognitionModel.builder(identifier).build()
        val models = RemoteModelManager.getInstance()
        if (!Tasks.await(models.isModelDownloaded(model))) {
            Tasks.await(models.download(model, DownloadConditions.Builder().build()))
        }
        return DigitalInkRecognition.getClient(DigitalInkRecognizerOptions.builder(model).build())
    }

    // null when ML Kit has no model for the tag; malformed tags throw.
    private fun modelFor(tag: String): DigitalInkRecognitionModelIdentifier? =
        try {
            DigitalInkRecognitionModelIdentifier.fromLanguageTag(tag)
        } catch (e: MlKitException) {
            null
        }

    // ---- store (Play Billing) ----

    private var purchaseId: Long? = null
    private var purchaseProductId: String? = null

    private val billing: BillingClient by lazy {
        BillingClient.newBuilder(MoblBridge.activity!!.applicationContext)
            .setListener { result, purchases -> onPurchasesUpdated(result, purchases) }
            .enablePendingPurchases(PendingPurchasesParams.newBuilder().enableOneTimeProducts().build())
            .enableAutoServiceReconnection()
            .build()
            // Auto reconnection handles later drops; calls made before setup finishes wait for it.
            .also {
                it.startConnection(object : BillingClientStateListener {
                    override fun onBillingSetupFinished(result: BillingResult) {}
                    override fun onBillingServiceDisconnected() {}
                })
            }
    }

    private fun purchasePro(id: Long, productId: String) {
        if (purchaseId != null) return MoblBridge.complete(id, null, "Another purchase is already in progress.")
        val params = QueryProductDetailsParams.newBuilder()
            .setProductList(listOf(
                QueryProductDetailsParams.Product.newBuilder().setProductId(productId).setProductType(ProductType.INAPP).build(),
            ))
            .build()
        billing.queryProductDetailsAsync(params) { result, details ->
            val product = details.productDetailsList.firstOrNull()
            val offerToken = product?.oneTimePurchaseOfferDetailsList?.firstOrNull()?.offerToken
            if (result.responseCode != BillingResponseCode.OK || product == null || offerToken == null) {
                return@queryProductDetailsAsync MoblBridge.complete(id, null, "Pro is not available in Google Play right now.")
            }
            val flow = BillingFlowParams.newBuilder()
                .setProductDetailsParamsList(listOf(
                    BillingFlowParams.ProductDetailsParams.newBuilder().setProductDetails(product).setOfferToken(offerToken).build(),
                ))
                .build()
            val activity = MoblBridge.activity
                ?: return@queryProductDetailsAsync MoblBridge.complete(id, null, "no Activity")
            activity.runOnUiThread {
                purchaseId = id
                purchaseProductId = productId
                val launch = billing.launchBillingFlow(activity, flow)
                if (launch.responseCode != BillingResponseCode.OK) onPurchasesUpdated(launch, null)
            }
        }
    }

    // Also called for purchases that finish outside `purchasePro`, e.g. an approved pending one.
    private fun onPurchasesUpdated(result: BillingResult, purchases: List<Purchase>?) {
        purchases?.forEach(::acknowledge)
        val id = purchaseId ?: return
        val productId = purchaseProductId ?: return
        purchaseId = null
        purchaseProductId = null
        when (result.responseCode) {
            BillingResponseCode.OK -> MoblBridge.complete(id, entitlement(owned(purchases, productId)), null)
            BillingResponseCode.ITEM_ALREADY_OWNED -> proEntitlement(id, productId)
            // Cancelled and pending purchases resolve inactive, matching the App Store.
            BillingResponseCode.USER_CANCELED -> MoblBridge.complete(id, entitlement(null), null)
            else -> MoblBridge.complete(id, null, "The purchase failed: ${result.debugMessage}")
        }
    }

    private fun proEntitlement(id: Long, productId: String) {
        val params = QueryPurchasesParams.newBuilder().setProductType(ProductType.INAPP).build()
        billing.queryPurchasesAsync(params) { result, purchases ->
            if (result.responseCode != BillingResponseCode.OK) {
                return@queryPurchasesAsync MoblBridge.complete(id, null, "Could not reach Google Play: ${result.debugMessage}")
            }
            val purchase = owned(purchases, productId)
            purchase?.let(::acknowledge)
            MoblBridge.complete(id, entitlement(purchase), null)
        }
    }

    private fun owned(purchases: List<Purchase>?, productId: String): Purchase? =
        purchases?.firstOrNull { it.products.contains(productId) && it.purchaseState == Purchase.PurchaseState.PURCHASED }

    // Play refunds purchases left unacknowledged for 3 days; entitlement checks retry failures.
    private fun acknowledge(purchase: Purchase) {
        if (purchase.purchaseState != Purchase.PurchaseState.PURCHASED || purchase.isAcknowledged) return
        billing.acknowledgePurchase(AcknowledgePurchaseParams.newBuilder().setPurchaseToken(purchase.purchaseToken).build()) {
            if (it.responseCode != BillingResponseCode.OK) Log.w("mobl", "Acknowledge failed: ${it.debugMessage}")
        }
    }

    // The purchase token is what the Play Developer API looks purchases up by.
    private fun entitlement(purchase: Purchase?) = JSONObject().put("active", purchase != null)
        .apply { purchase?.let { put("transactionId", it.purchaseToken) } }.toString()

    // ---- folders (SAF) ----

    private val folderWorker = Executors.newSingleThreadExecutor()

    /** The tree [uri] the picker returned (null on cancel); keeps access across launches. */
    fun folderPicked(activity: MoblActivity, uri: Uri?) {
        val id = folderPickId
        if (uri == null) return MoblBridge.complete(id, "null", null)
        try {
            activity.contentResolver.takePersistableUriPermission(
                uri, Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION,
            )
            val name = DocumentFile.fromTreeUri(activity, uri)?.name
            MoblBridge.complete(id, JSONObject().put("id", uri.toString()).put("name", name ?: JSONObject.NULL).toString(), null)
        } catch (e: Exception) {
            MoblBridge.complete(id, null, e.toString())
        }
    }

    /** Logs the tree URIs the app still holds permission for. */
    fun logPersisted(activity: MoblActivity) {
        Log.i("mobl", "persisted folders: " + activity.contentResolver.persistedUriPermissions.map { it.uri })
    }

    private fun parts(path: String) = path.split('/').filter { it.isNotEmpty() }

    private fun walk(root: DocumentFile, path: String): DocumentFile? =
        parts(path).fold(root as DocumentFile?) { dir, name -> dir?.findFile(name) }

    // Without [recursive] only the last component is created.
    private fun mkdirs(root: DocumentFile, parts: List<String>, recursive: Boolean): DocumentFile {
        var dir = root
        parts.forEachIndexed { i, name ->
            dir = dir.findFile(name)
                ?: (if (recursive || i == parts.lastIndex) dir.createDirectory(name) else null)
                ?: throw FileNotFoundException(name)
        }
        return dir
    }

    /** Returns the JSON answer. */
    private fun folder(method: String, json: JSONObject): String {
        val activity = MoblBridge.activity ?: throw IllegalStateException("no Activity")
        val root = DocumentFile.fromTreeUri(activity, Uri.parse(json.getString("id")))
            ?: throw IllegalArgumentException("bad folder")
        val path = json.getString("path")
        val recursive = json.optBoolean("recursive")
        return when (method) {
            "folders.readDir" -> JSONArray().apply {
                val dir = walk(root, path) ?: throw FileNotFoundException(path)
                for (f in dir.listFiles()) put(JSONObject().put("name", f.name).put("isDir", f.isDirectory))
            }.toString()
            "folders.exists" -> (walk(root, path) != null).toString()
            "folders.createDir" -> { mkdirs(root, parts(path), recursive); "null" }
            "folders.removeDir" -> {
                val dir = walk(root, path) ?: throw FileNotFoundException(path)
                if (!recursive && dir.listFiles().isNotEmpty()) throw IOException("directory not empty: $path")
                if (!dir.delete()) throw IOException("could not remove $path")
                "null"
            }
            "folders.openRead" -> {
                val file = walk(root, path) ?: throw FileNotFoundException(path)
                activity.contentResolver.openFileDescriptor(file.uri, "r")!!.detachFd().toString()
            }
            else -> { // folders.openWrite
                val file = walk(root, path)
                    ?: mkdirs(root, parts(path).dropLast(1), recursive).createFile("application/octet-stream", parts(path).last())
                    ?: throw IOException("could not create $path")
                activity.contentResolver.openFileDescriptor(file.uri, "wt")!!.detachFd().toString()
            }
        }
    }
}
