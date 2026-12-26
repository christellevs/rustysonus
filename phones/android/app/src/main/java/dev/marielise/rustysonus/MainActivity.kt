package dev.marielise.rustysonus

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.provider.Settings
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.lifecycleScope
import androidx.lifecycle.repeatOnLifecycle
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

class MainActivity : ComponentActivity() {
    private var view by mutableStateOf(View())
    private var busy by mutableStateOf(false)
    private var afterAsking: (Boolean) -> Unit = {}
    private var route: Pair<Boolean, Boolean>? = null

    private val permissions = registerForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) { afterAsking(micAllowed()) }

    private val devices = object : AudioDeviceCallback() {
        override fun onAudioDevicesAdded(added: Array<out AudioDeviceInfo>?) = tellRoute()
        override fun onAudioDevicesRemoved(removed: Array<out AudioDeviceInfo>?) = tellRoute()
    }

    override fun onCreate(state: Bundle?) {
        super.onCreate(state)
        enableEdgeToEdge()
        Core.open(applicationContext, filesDir.path)
        getSystemService(AudioManager::class.java).registerAudioDeviceCallback(devices, null)
        if (state == null) look(intent)
        setContent { Screens(view, busy, ::act) }
        lifecycleScope.launch {
            repeatOnLifecycle(Lifecycle.State.STARTED) {
                while (true) {
                    view = withContext(Dispatchers.Default) { Core.read() }
                    delay(80)
                }
            }
        }
    }

    override fun onResume() {
        super.onResume()
        // The permission may have changed in the phone's settings.
        if (view.room != null) later { Core.ask("mic", "on" to micAllowed()) }
    }

    override fun onDestroy() {
        getSystemService(AudioManager::class.java).unregisterAudioDeviceCallback(devices)
        super.onDestroy()
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        look(intent)
    }

    private fun look(i: Intent) {
        val link = i.data?.toString() ?: return
        later { Core.ask("look", "text" to link) }
    }

    private fun micAllowed() = checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED

    /** Joining may look up a server, so nothing here runs on the thread that draws. */
    private fun later(work: () -> Unit) {
        lifecycleScope.launch(Dispatchers.IO) { work() }
    }

    private fun act(a: Act) {
        when (a) {
            is Act.Tell -> later { Core.ask(a.what, *a.with) }
            is Act.Enter -> withMicrophone { mic ->
                busy = true
                lifecycleScope.launch {
                    val room = withContext(Dispatchers.IO) {
                        Core.ask(a.what, *a.with, "mic" to mic)
                        Core.read()
                    }
                    view = room
                    busy = false
                    room.room?.let { RoomService.start(this@MainActivity, it.title, mic) }
                }
            }
            Act.Leave -> {
                later { Core.ask("leave") }
                RoomService.stop(this)
            }
            is Act.Share -> startActivity(
                Intent.createChooser(
                    Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, "Come play music with me in RustySonus. Open the app and paste this:\n${a.invite}"),
                    null,
                ),
            )
            Act.TestSound -> withMicrophone { mic -> later { Core.ask("check", "mic" to mic) } }
            Act.AllowMicrophone -> withMicrophone { mic ->
                if (mic && view.room == null) {
                    act(Act.TestSound)
                } else if (mic) {
                    later { Core.ask("mic", "on" to true) }
                    view.room?.let { RoomService.start(this, it.title, true) }
                } else {
                    startActivity(Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS, Uri.fromParts("package", packageName, null)))
                }
            }
        }
    }

    private fun withMicrophone(then: (Boolean) -> Unit) {
        if (micAllowed()) return then(true)
        afterAsking = then
        val also = if (Build.VERSION.SDK_INT >= 33) arrayOf(Manifest.permission.POST_NOTIFICATIONS) else emptyArray()
        permissions.launch(arrayOf(Manifest.permission.RECORD_AUDIO, *also))
    }

    private fun tellRoute() {
        val types = getSystemService(AudioManager::class.java).getDevices(AudioManager.GET_DEVICES_OUTPUTS).map { it.type }
        val bluetooth = types.any { it == AudioDeviceInfo.TYPE_BLUETOOTH_A2DP || it == AudioDeviceInfo.TYPE_BLE_HEADSET }
        val wired = types.any {
            it == AudioDeviceInfo.TYPE_WIRED_HEADPHONES || it == AudioDeviceInfo.TYPE_WIRED_HEADSET || it == AudioDeviceInfo.TYPE_USB_HEADSET || it == AudioDeviceInfo.TYPE_USB_DEVICE
        }
        val now = Pair(!bluetooth && !wired, bluetooth)
        if (now == route) return
        val changed = route != null
        route = now
        later { Core.ask("route", "speakers" to now.first, "bluetooth" to now.second, "changed" to changed) }
    }
}
