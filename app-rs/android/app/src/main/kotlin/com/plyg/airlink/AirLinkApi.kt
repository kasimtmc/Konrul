package com.plyg.airlink

import android.app.Activity
import android.content.ContentProvider
import android.content.ContentValues
import android.content.Context
import android.content.Intent
import android.database.Cursor
import android.database.MatrixCursor
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.VibrationEffect
import android.os.Vibrator
import android.view.WindowManager

/**
 * AirLink for plyGround's own apps (Sergi, Raf and Tını): their "Send to
 * computer", what they read about AirLink's computers, and what they show when the phone is
 * flung. Guarded by the signature permission com.plyg.permission.AIRLINK_API: only apps signed
 * with AirLink's key reach it. Nothing here changes how AirLink works with any other app.
 * The contract: Sergi's docs/airlink-contract.md (v1, with §3a's progress: api_version 2).
 */
object AirLinkApi {
    const val VERSION = 5
    /** The provider's authority: com.plyg.airlink.api (a debug build's: com.plyg.airlink.debug.api). */
    fun authority(context: Context) = context.packageName + ".api"
    /** The signature permission (a debug build uses it without declaring it: src/debug/AndroidManifest.xml). */
    const val PERMISSION = "com.plyg.permission.AIRLINK_API"
    const val ACTION_SEND = "com.plyg.airlink.action.SEND_TO_DEVICE"
    const val EXTRA_DEVICE_ID = "com.plyg.airlink.extra.DEVICE_ID"
    const val EXTRA_FROM_FLING = "com.plyg.airlink.extra.FROM_FLING"
    const val EXTRA_ERROR = "com.plyg.airlink.extra.ERROR"
    const val ACTION_CANCEL = "com.plyg.airlink.action.CANCEL_TRANSFER"
    const val EXTRA_TRANSFER_ID = "com.plyg.airlink.extra.TRANSFER_ID"
    /** SEND_TO_DEVICE: files and folders by path, sent as they are (no copy), for a caller with
     *  All-files access; AirLink needs it too. */
    const val EXTRA_PATHS = "com.plyg.airlink.extra.PATHS"
    private const val KEEP_ENDED_MS = 60_000L

    /** plyGround's apps that tell AirLink what they show (`content://<package>.airlink/shown`). */
    val APPS = setOf("com.plyg.sergi", "com.plyg.raf", "com.plyg.tini")

    class Device(val id: String, val name: String, val platform: String, val online: Boolean, val takesFling: Boolean)

    /** The core's state (the last it told): the computer flings go to, and the paired computers. */
    @Volatile var flingTarget: String? = null
        private set
    @Volatile var devices: List<Device> = emptyList()
        private set

    /** From the core (publishApi): the fling target, then one tab-separated line per paired computer. */
    @JvmStatic
    fun setState(state: String) {
        val lines = state.split('\n')
        flingTarget = lines.firstOrNull()?.takeIf { it.isNotEmpty() }
        devices = lines.drop(1).mapNotNull { line ->
            val f = line.split('\t')
            if (f.size < 5) null else Device(f[0], f[1], f[2], f[3] == "1", f[4] == "1")
        }
        AirLinkService.appContext?.let(::changed)
    }

    /** A transfer as the core last told it (publishApiTransfers): a send an app started (origin
     *  "api"), or AirLink's own send or incoming files (origin "airlink"). */
    class Transfer(val id: String, val device: String, val name: String, val filesDone: Int, val filesTotal: Int,
                   val bytesDone: Long, val bytesTotal: Long, val state: String, val error: String?, val endedAt: Long,
                   val direction: String, val origin: String)

    private val transfers = java.util.concurrent.ConcurrentHashMap<String, Transfer>()

    @JvmStatic
    fun setTransfer(row: String) {
        val f = row.split('\t')
        if (f.size < 9) return
        val now = android.os.SystemClock.elapsedRealtime()
        val ended = f[7] == "done" || f[7] == "failed" || f[7] == "cancelled"
        transfers[f[0]] = Transfer(f[0], f[1], f[2], f[3].toIntOrNull() ?: 0, f[4].toIntOrNull() ?: 0,
                                   f[5].toLongOrNull() ?: 0, f[6].toLongOrNull() ?: 0, f[7], f[8].ifEmpty { null },
                                   if (ended) now else 0L, f.getOrNull(9) ?: "outgoing", f.getOrNull(10) ?: "api")
        transfers.values.removeIf { it.endedAt != 0L && now - it.endedAt > KEEP_ENDED_MS }
        try {
            AirLinkService.appContext?.let { it.contentResolver.notifyChange(Uri.parse("content://${authority(it)}/transfers/${f[0]}"), null) }
        } catch (_: Exception) { }
    }

    /** A transfer's progress; null if unknown or ended over a minute ago. */
    fun transfer(id: String): Transfer? = transfers[id]?.takeIf(::current)

    /** Every transfer running, or ended within the last minute. */
    fun transfers(): List<Transfer> = transfers.values.filter(::current)

    private fun current(t: Transfer) = t.endedAt == 0L || android.os.SystemClock.elapsedRealtime() - t.endedAt <= KEEP_ENDED_MS

    @JvmStatic
    fun changed(context: Context) {
        try {
            context.contentResolver.notifyChange(Uri.parse("content://${authority(context)}/"), null)
        } catch (_: Exception) { }
    }

    /** Whether `pkg` (a caller) has All-files access (Android 11+), or storage read before. */
    fun hasAllFiles(context: Context, pkg: String?): Boolean {
        if (pkg.isNullOrEmpty()) return false
        return try {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                val uid = context.packageManager.getApplicationInfo(pkg, 0).uid
                val ops = context.getSystemService(android.app.AppOpsManager::class.java)
                ops.unsafeCheckOpNoThrow("android:manage_external_storage", uid, pkg) ==
                    android.app.AppOpsManager.MODE_ALLOWED
            } else {
                context.packageManager.checkPermission(android.Manifest.permission.READ_EXTERNAL_STORAGE, pkg) ==
                    android.content.pm.PackageManager.PERMISSION_GRANTED
            }
        } catch (_: Exception) { false }
    }

    // ---- Messages from plyGround's apps on other devices (API 6's apps.*) --------------------

    /** A message for a plyGround app that isn't connected to Konrul now: an explicit broadcast to its package (which
     *  starts its process), that only holders of com.plyg.permission.AIRLINK_API may send. The app's manifest
     *  receiver reads EXTRA_DEVICE (the sending device's id), EXTRA_APP (the app that sent it, e.g. "tini") and
     *  EXTRA_BODY (the body, JSON text). A running app gets the same as an `apps.message` event instead. */
    const val ACTION_APP_MESSAGE = "com.plyg.airlink.action.APP_MESSAGE"
    const val EXTRA_DEVICE = "com.plyg.airlink.extra.DEVICE"
    const val EXTRA_APP = "com.plyg.airlink.extra.APP"
    const val EXTRA_BODY = "com.plyg.airlink.extra.BODY"

    /** plyGround's app `app` ("tini") is installed: com.plyg.<app>. */
    fun plygroundAppInstalled(context: Context, app: String): Boolean =
        context.packageManager.getLaunchIntentForPackage("com.plyg.$app") != null

    /** Hands a message to plyGround's app `app`, starting it: false if it isn't installed. A service of the app's
     *  that takes ACTION_APP_MESSAGE (exported, behind com.plyg.permission.AIRLINK_API) is started as a foreground
     *  service first, the same extras on its intent: a broadcast's receiver can't start one on Android 12 and later
     *  (to play, say). If the app has none, or Android refuses, the broadcast goes instead. */
    /** How the message went: "service" (it came with the service's start), "broadcast" (it came with the broadcast,
     *  which a phone may not deliver to an app that isn't running: the native side holds it for the app's first
     *  connection too), "" (the app isn't installed). */
    fun sendAppMessage(context: Context, app: String, device: String, from: String, body: String): String {
        if (!plygroundAppInstalled(context, app)) return ""
        val pkg = "com.plyg.$app"
        fun message() = Intent(ACTION_APP_MESSAGE).setPackage(pkg)
            .putExtra(EXTRA_DEVICE, device).putExtra(EXTRA_APP, from).putExtra(EXTRA_BODY, body)
        val service = context.packageManager.queryIntentServices(Intent(ACTION_APP_MESSAGE).setPackage(pkg), 0)
            .firstOrNull { it.serviceInfo.exported && it.serviceInfo.permission == PERMISSION }?.serviceInfo
        if (service != null) {
            try {
                context.startForegroundService(message().setClassName(pkg, service.name))
                return "service"
            } catch (_: Exception) {
                // (ForegroundServiceStartNotAllowedException, SecurityException: the broadcast instead)
            }
        }
        val intent = message().addFlags(Intent.FLAG_INCLUDE_STOPPED_PACKAGES or Intent.FLAG_RECEIVER_FOREGROUND)
        context.sendBroadcast(intent, PERMISSION)
        return "broadcast"
    }

    // ---- Fling while a plyGround app is on screen ---------------------------------------------

    class Shown(val uris: List<Uri>)

    /** The phone was flung: told to plyGround's apps as an ordered broadcast that only holders of
     *  com.plyg.permission.AIRLINK_API get. An app registers its receiver only while it is on screen (onResume to
     *  onPause), so only the app on screen answers: RESULT_OK with EXTRA_URIS, the content:// or file:// URIs of what
     *  it shows (an empty list: nothing to send). */
    const val ACTION_FLUNG = "com.plyg.airlink.action.FLUNG"
    const val EXTRA_URIS = "com.plyg.airlink.extra.URIS"

    /** Asks the plyGround app on screen what a fling sends: `done` (on the main thread) gets its URIs, or null if no
     *  app answered. */
    fun askOnScreen(context: Context, done: (List<Uri>?) -> Unit) {
        val answer = object : android.content.BroadcastReceiver() {
            override fun onReceive(c: Context, intent: Intent) {
                if (resultCode != Activity.RESULT_OK) return done(null)
                val uris = getResultExtras(false)?.getStringArrayList(EXTRA_URIS).orEmpty()
                done(uris.filter { it.isNotEmpty() }.map(Uri::parse))
            }
        }
        context.sendOrderedBroadcast(Intent(ACTION_FLUNG), "com.plyg.permission.AIRLINK_API", answer,
            android.os.Handler(android.os.Looper.getMainLooper()), Activity.RESULT_CANCELED, null, null)
    }

    /** What a plyGround app shows now, from its provider (`content://<package>.airlink/shown`, before ACTION_FLUNG):
     *  null if it has none. Blocking: off the main thread. */
    fun shown(context: Context, packageName: String): Shown? {
        if (packageName !in APPS) return null
        val uri = Uri.parse("content://$packageName.airlink/shown")
        val client = try {
            context.contentResolver.acquireUnstableContentProviderClient(uri)
        } catch (_: Exception) { null } ?: return null
        return try {
            client.query(uri, arrayOf("uri"), null, null, null)?.use { cursor ->
                val column = cursor.getColumnIndex("uri")
                val out = mutableListOf<Uri>()
                while (column >= 0 && cursor.moveToNext()) cursor.getString(column)?.takeIf { it.isNotEmpty() }?.let { out.add(Uri.parse(it)) }
                Shown(out)
            }
        } catch (_: Exception) {
            null
        } finally {
            @Suppress("DEPRECATION") if (Build.VERSION.SDK_INT >= 24) client.close() else client.release()
        }
    }

    // ---- Native ------------------------------------------------------------------------------

    /** Why `device` (empty: the fling target) can't take files now, or "" if it can. Main thread. */
    @JvmStatic external fun nativeCheck(device: String): String
    /** Sends: "error:<why>", else "<transfer id>\n<the note to show for a fling>". Main thread. */
    @JvmStatic external fun nativeSend(device: String, paths: Array<String>, fromFling: Boolean): String
    @JvmStatic external fun nativeCancel(transfer: String)
    /** A request of the local API (docs/desktop-api.md) for the app `uid`: its answer line. Any thread. */
    @JvmStatic external fun nativeCall(uid: Int, pkg: String, label: String, plyground: Boolean, signer: String, line: String, timeoutMs: Int): String

    private val signers = java.util.concurrent.ConcurrentHashMap<String, Pair<Long, String>>()

    /** An app's signing certificate's SHA-256 (hex; its first one if it rotated keys, which stays the same), "" if
     *  unknown. Kept until the app is updated. */
    fun signerOf(context: Context, pkg: String): String = try {
        val pm = context.packageManager
        val info = pm.getPackageInfo(pkg, android.content.pm.PackageManager.GET_SIGNING_CERTIFICATES)
        val known = signers[pkg]
        if (known != null && known.first == info.lastUpdateTime) {
            known.second
        } else {
            val signing = info.signingInfo
            val certs = if (signing == null) emptyArray() else if (signing.hasMultipleSigners()) signing.apkContentsSigners else signing.signingCertificateHistory.take(1).toTypedArray()
            val hex = certs.map { c ->
                java.security.MessageDigest.getInstance("SHA-256").digest(c.toByteArray()).joinToString("") { "%02x".format(it) }
            }.sorted().joinToString(",")
            signers[pkg] = info.lastUpdateTime to hex
            hex
        }
    } catch (_: Exception) {
        ""
    }
}

/** `content://com.plyg.airlink.api/status` and `/devices`, read-only. */
class AirLinkApiProvider : ContentProvider() {
    override fun onCreate() = true

    /** The local API (docs/desktop-api.md) on Android: `call(uri, "request", <JSON line>, null)`
     *  answers in the Bundle's "response" (one JSON line), waiting for it on the caller's binder
     *  thread (at most 25 s). Events: the method "events" (params.wait_ms: how long to wait). */
    override fun call(method: String, arg: String?, extras: Bundle?): Bundle? {
        val context = context ?: return null
        val response = if (method != "request" || arg.isNullOrEmpty()) {
            """{"id":null,"error":{"code":"bad_request"}}"""
        } else if (!MainActivity.nativeReady) {
            """{"id":null,"error":{"code":"not_ready"}}"""
        } else {
            // plyGround's apps (signed with AirLink's key) may do everything; any other app only what
            // the user allowed it (AirLink asks, the first time: app_state.cpp's apiRequest).
            val uid = android.os.Binder.getCallingUid()
            val plyground = context.checkCallingPermission(AirLinkApi.PERMISSION) ==
                android.content.pm.PackageManager.PERMISSION_GRANTED
            val pm = context.packageManager
            val pkg = pm.getPackagesForUid(uid)?.firstOrNull().orEmpty()
            val label = try {
                pm.getApplicationLabel(pm.getApplicationInfo(pkg, 0)).toString()
            } catch (_: Exception) {
                pkg
            }
            val answer = AirLinkApi.nativeCall(uid, pkg, label, plyground, AirLinkApi.signerOf(context, pkg), arg, 25_000)
            // (a binder answer past 1 MB never arrives: too_big instead; a String is 2 bytes a character in a Parcel)
            if (answer.length > 450_000) {
                val id = try { org.json.JSONObject(arg).opt("id") } catch (_: Exception) { null }
                org.json.JSONObject().put("id", id ?: org.json.JSONObject.NULL)
                    .put("error", org.json.JSONObject().put("code", "too_big")).toString()
            } else answer
        }
        return Bundle().apply { putString("response", response) }
    }

    override fun query(uri: Uri, projection: Array<out String>?, selection: String?, selectionArgs: Array<out String>?,
                       sortOrder: String?): Cursor? {
        val context = context ?: return null
        // (the queries are plyGround's apps' only, as before; other apps use call("request"))
        if (context.checkCallingPermission(AirLinkApi.PERMISSION) != android.content.pm.PackageManager.PERMISSION_GRANTED)
            throw SecurityException("AirLink's queries are for plyGround's apps; use call(\"request\") (docs/api)")
        return when (uri.pathSegments.firstOrNull()) {
            "status" -> MatrixCursor(arrayOf("api_version", "fling_enabled", "fling_target")).apply {
                addRow(arrayOf<Any?>(AirLinkApi.VERSION, if (FlingDetector.enabled(context)) 1 else 0, AirLinkApi.flingTarget))
            }
            "devices" -> MatrixCursor(arrayOf("id", "name", "platform", "online", "takes_fling")).apply {
                for (d in AirLinkApi.devices) addRow(arrayOf<Any?>(d.id, d.name, d.platform, if (d.online) 1 else 0, if (d.takesFling) 1 else 0))
            }
            "transfers" -> {
                val id = uri.pathSegments.getOrNull(1)
                val rows = if (id == null) AirLinkApi.transfers() else listOfNotNull(AirLinkApi.transfer(id))
                MatrixCursor(arrayOf("id", "device_id", "name", "files_done", "files_total", "bytes_done", "bytes_total", "state", "error",
                                     "direction", "origin")).apply {
                    for (t in rows) addRow(arrayOf<Any?>(t.id, t.device, t.name, t.filesDone, t.filesTotal, t.bytesDone, t.bytesTotal,
                                                         t.state, t.error, t.direction, t.origin))
                }
            }
            else -> null
        }?.also { it.setNotificationUri(context.contentResolver, Uri.parse("content://${AirLinkApi.authority(context)}/")) }
    }

    override fun getType(uri: Uri): String? = null
    override fun insert(uri: Uri, values: ContentValues?): Uri? = null
    override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?) = 0
    override fun update(uri: Uri, values: ContentValues?, selection: String?, selectionArgs: Array<out String>?) = 0
}

/**
 * A plyGround app's "Send to computer" (com.plyg.airlink.action.SEND_TO_DEVICE): invisible, stays
 * only while it copies the files (the caller's read grant lasts that long), then answers
 * RESULT_OK, or RESULT_CANCELED with the reason in EXTRA_ERROR.
 */
class AirLinkApiSendActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.addFlags(WindowManager.LayoutParams.FLAG_NOT_TOUCHABLE or WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE)
        val device = intent.getStringExtra(AirLinkApi.EXTRA_DEVICE_ID).orEmpty()
        val fromFling = intent.getBooleanExtra(AirLinkApi.EXTRA_FROM_FLING, false)
        val uris = sentUris(intent)
        val rawPaths = intent.getStringArrayExtra(AirLinkApi.EXTRA_PATHS)?.filter { it.isNotEmpty() }.orEmpty()
        if (intent.action != AirLinkApi.ACTION_SEND || !MainActivity.nativeReady) return fail("no_device")
        AirLinkApi.nativeCheck(device).takeIf { it.isNotEmpty() }?.let { return fail(it) }
        if (rawPaths.isNotEmpty()) return sendPaths(device, rawPaths, fromFling)
        if (uris.isEmpty()) return fail("read_failed")
        Thread({
            val paths = Staging.copy(this, uris).toTypedArray()
            runOnUiThread {
                done(if (paths.isEmpty()) "error:read_failed" else AirLinkApi.nativeSend(device, paths, fromFling), paths)
            }
        }, "airlink-api-send").start()
    }

    /** EXTRA_PATHS: the caller and AirLink both need All-files access; paths inside AirLink's own
     *  data are refused. Sent in place, folders with their structure. */
    private fun sendPaths(device: String, raw: List<String>, fromFling: Boolean) {
        if (!PhoneFiles.granted(this) || !AirLinkApi.hasAllFiles(this, callingPackage)) return fail("no_storage_access")
        val own = listOfNotNull(applicationInfo.dataDir, cacheDir.parent, externalCacheDir?.parentFile?.absolutePath)
            .map { java.io.File(it).canonicalPath + "/" }
        val paths = raw.mapNotNull { p ->
            val f = try { java.io.File(p).canonicalFile } catch (_: Exception) { null }
            f?.takeIf { it.exists() && it.canRead() && own.none { o -> (it.path + "/").startsWith(o) } }?.path
        }
        if (paths.size != raw.size) return fail("read_failed")
        done(AirLinkApi.nativeSend(device, paths.toTypedArray(), fromFling), emptyArray())
    }

    private fun done(answer: String, staged: Array<String>) {
        if (answer.startsWith("error:")) {
            staged.forEach(Staging::release)
            return fail(answer.removePrefix("error:"))
        }
        val transfer = answer.substringBefore('\n')
        val note = answer.substringAfter('\n', "")
        if (intent.getBooleanExtra(AirLinkApi.EXTRA_FROM_FLING, false)) {
            vibrate()
            ForegroundContent.report(this, note)
        }
        setResult(RESULT_OK, Intent().putExtra(AirLinkApi.EXTRA_TRANSFER_ID, transfer))
        finish()
    }

    private fun fail(error: String) {
        setResult(RESULT_CANCELED, Intent().putExtra(AirLinkApi.EXTRA_ERROR, error))
        finish()
    }

    override fun finish() {
        super.finish()
        @Suppress("DEPRECATION") overridePendingTransition(0, 0)
    }

    @Suppress("DEPRECATION")
    private fun vibrate() {
        val vibrator = getSystemService(Vibrator::class.java) ?: return
        if (Build.VERSION.SDK_INT >= 26) vibrator.vibrate(VibrationEffect.createOneShot(40, VibrationEffect.DEFAULT_AMPLITUDE))
        else vibrator.vibrate(40)
    }

    @Suppress("DEPRECATION")
    private fun sentUris(intent: Intent): List<Uri> {
        intent.getParcelableArrayListExtra<Uri>(Intent.EXTRA_STREAM)?.let { if (it.isNotEmpty()) return it }
        try { intent.getParcelableExtra<Uri>(Intent.EXTRA_STREAM)?.let { return listOf(it) } } catch (_: ClassCastException) { }
        val clip = intent.clipData ?: return emptyList()
        return (0 until clip.itemCount).mapNotNull { clip.getItemAt(it).uri }
    }
}

/** A plyGround app cancels a send it started (com.plyg.airlink.action.CANCEL_TRANSFER). Invisible. */
class AirLinkApiCancelActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val transfer = intent.getStringExtra(AirLinkApi.EXTRA_TRANSFER_ID).orEmpty()
        val known = transfer.isNotEmpty() && AirLinkApi.transfer(transfer) != null
        if (intent.action == AirLinkApi.ACTION_CANCEL && known && MainActivity.nativeReady) AirLinkApi.nativeCancel(transfer)
        setResult(if (known) RESULT_OK else RESULT_CANCELED)
        finish()
        @Suppress("DEPRECATION") overridePendingTransition(0, 0)
    }
}
