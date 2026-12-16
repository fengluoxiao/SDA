package app.sda.mobile.sda

import android.content.Context
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.media.AudioAttributes
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import com.sda.nativebridge.SdaEngine
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.UUID

/** Native configuration lifecycle. No device lookup is called from song open. */
class HeadphoneProfiles(private val context: Context, private val onSelectionChanged: () -> Unit = {}) {
    private var selectionKey = ""
    val handle = SdaEngine.nativeHeadphoneCreate(File(context.filesDir, "HeadphoneProfiles").absolutePath)
    private val audio = context.getSystemService(AudioManager::class.java)
    private var sessionId = UUID.randomUUID().toString()
    private val handler = Handler(Looper.getMainLooper())
    private val callback = object : AudioDeviceCallback() {
        override fun onAudioDevicesAdded(devices: Array<out AudioDeviceInfo>) { sessionId = UUID.randomUUID().toString(); refreshRoute() }
        override fun onAudioDevicesRemoved(devices: Array<out AudioDeviceInfo>) { sessionId = UUID.randomUUID().toString(); refreshRoute() }
    }
    private val routingEvents = object : android.content.BroadcastReceiver() {
        override fun onReceive(context: Context?, intent: android.content.Intent?) { refreshRoute() }
    }
    init {
        val filter = android.content.IntentFilter().apply {
            addAction(AudioManager.ACTION_AUDIO_BECOMING_NOISY); addAction(android.content.Intent.ACTION_HEADSET_PLUG)
            addAction("android.bluetooth.a2dp.profile.action.ACTIVE_DEVICE_CHANGED"); addAction("android.media.action.HDMI_AUDIO_PLUG")
        }
        if (Build.VERSION.SDK_INT >= 33) context.registerReceiver(routingEvents, filter, Context.RECEIVER_EXPORTED)
        else context.registerReceiver(routingEvents, filter)
        check(handle != 0L) { "耳机配置库无法创建" }; audio.registerAudioDeviceCallback(callback, handler); refreshRoute() }
    fun command(op: String, args: JSONObject = JSONObject()): JSONObject = unwrap(SdaEngine.nativeHeadphoneCommand(handle, op, args.toString()))
    private fun unwrap(json: String): JSONObject {
        val result = JSONObject(json); check(result.optBoolean("ok")) { result.optString("error", "耳机配置服务未响应") }
        return result.getJSONObject("value")
    }
    @Suppress("DEPRECATION")
    fun refreshRoute() {
        val routed = if (Build.VERSION.SDK_INT >= 33) runCatching {
            audio.getAudioDevicesForAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).setContentType(AudioAttributes.CONTENT_TYPE_MUSIC).build())
        }.getOrDefault(emptyList()) else {
            val devices = audio.getDevices(AudioManager.GET_DEVICES_OUTPUTS).toList()
            when {
                audio.isBluetoothA2dpOn -> devices.filter { it.type == AudioDeviceInfo.TYPE_BLUETOOTH_A2DP }
                audio.isWiredHeadsetOn -> devices.filter { it.type == AudioDeviceInfo.TYPE_WIRED_HEADPHONES || it.type == AudioDeviceInfo.TYPE_WIRED_HEADSET }
                else -> emptyList()
            }
        }
        val device = routed.singleOrNull()
        // Older systems without a public route identity get a manual session
        // selection, never a fabricated persistent hardware identifier.
        val address = if (device != null && Build.VERSION.SDK_INT >= 28) runCatching { device.address }.getOrDefault("") else ""
        val stable = address.isNotBlank() && address.length <= 384 && address != "02:00:00:00:00:00" && address != "00:00:00:00:00:00"
        val uid = if (device != null && stable) "android-address:${device.type}:$address"
            else "session:$sessionId:${device?.type ?: 0}:${device?.id ?: 0}"
        val state = command("route", JSONObject().put("platform", "android").put("uid", uid)
            .put("transport", device?.type?.toString() ?: "manual-session")
            .put("name", device?.productName?.toString()?.take(128) ?: if (routed.size > 1) "多个音频输出" else "当前媒体输出（仅本次会话）")
            .put("singleOutput", routed.size <= 1))
        val key = uid + ":" + (state.optJSONObject("selected")?.optString("id") ?: "reference")
        if (key != selectionKey) { selectionKey = key; onSelectionChanged() }
    }
    fun bind(uid: String, id: String): JSONObject {
        refreshRoute()
        val state = command("bind", JSONObject().put("uid", uid).put("id", id))
        if (selectionKey != "$uid:$id") { selectionKey = "$uid:$id"; onSelectionChanged() }
        return state
    }
    fun importFile(uriString: String): JSONObject {
        val uri = Uri.parse(uriString)
        val bytes = ByteArrayOutputStream()
        context.contentResolver.openInputStream(uri).use { input ->
            check(input != null) { "耳机配置文件无法读取" }
            val buffer = ByteArray(8192)
            while (true) { val n = input.read(buffer); if (n < 0) break
                check(bytes.size() + n <= 262144) { "耳机配置不能超过 256 KiB" }; bytes.write(buffer, 0, n) }
        }
        val result = unwrap(SdaEngine.nativeHeadphoneImport(handle, bytes.toByteArray()))
        if (uri.scheme == "file") {
            val file = File(uri.path ?: "").canonicalFile
            if (file.parentFile == File(context.cacheDir, "DocumentPicker").canonicalFile) file.delete()
        }
        return result
    }
    fun exportFile(id: String): JSONObject {
        val file = File(context.cacheDir, UUID.randomUUID().toString() + ".sdaheadphone")
        command("export", JSONObject().put("id", id).put("path", file.absolutePath))
        val uri = androidx.core.content.FileProvider.getUriForFile(context, context.packageName + ".FileSystemFileProvider", file)
        val send = android.content.Intent(android.content.Intent.ACTION_SEND).setType("application/vnd.sda.headphone")
            .putExtra(android.content.Intent.EXTRA_STREAM, uri).addFlags(android.content.Intent.FLAG_GRANT_READ_URI_PERMISSION)
        handler.post { context.startActivity(android.content.Intent.createChooser(send, "分享耳机配置").addFlags(android.content.Intent.FLAG_ACTIVITY_NEW_TASK)) }
        return JSONObject().put("uri", uri.toString())
    }
    fun attach(ptr: Long) { unwrap(SdaEngine.nativeHeadphoneAttach(ptr, handle)) }
    fun debugState(): JSONObject {
        val state = command("debugStatus")
        if (!state.optBoolean("enabled")) return state.put("addresses", org.json.JSONArray())
        val hosts = runCatching { java.util.Collections.list(java.net.NetworkInterface.getNetworkInterfaces()).filter { it.isUp && !it.isLoopback && (it.name.startsWith("wlan") || it.name.startsWith("ap") || it.name.startsWith("eth") || it.name.startsWith("swlan") || it.name.startsWith("bridge")) }
            .flatMap { java.util.Collections.list(it.inetAddresses) }.filter { !it.isLoopbackAddress && !it.isLinkLocalAddress }
            .mapNotNull { it.hostAddress }.map { if (it.contains(":")) "[$it]" else it } }.getOrDefault(emptyList())
        return state.put("addresses", org.json.JSONArray(hosts))
    }
    fun copyDebugConnection() {
        val state = debugState(); val hosts = state.getJSONArray("addresses"); check(state.getBoolean("enabled") && hosts.length() > 0) { "请连接局域网并开启电脑调试" }
        val info = JSONObject().put("kind", "sdaheadphone-debug/1").put("endpoint", "https://${hosts.getString(0)}:${state.getInt("port")}")
            .put("fingerprint", state.getString("fingerprint")).put("code", state.getString("code"))
        context.getSystemService(android.content.ClipboardManager::class.java).setPrimaryClip(android.content.ClipData.newPlainText("SDA 耳机调试", info.toString()))
    }
    fun close() { runCatching { command("debugStop") }; runCatching { context.unregisterReceiver(routingEvents) }; audio.unregisterAudioDeviceCallback(callback); SdaEngine.nativeHeadphoneClose(handle) }
}
