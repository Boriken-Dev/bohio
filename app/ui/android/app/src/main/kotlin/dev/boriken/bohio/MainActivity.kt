package dev.boriken.bohio

import android.content.Context
import android.content.res.Configuration
import android.net.wifi.WifiManager
import android.os.Bundle
import android.system.Os
import io.flutter.embedding.android.FlutterActivity

class MainActivity : FlutterActivity() {
    /** While it is held, Wi-Fi hands over what is sent to everybody. Without it a search of the local network hears nothing on many devices. */
    private var hears: WifiManager.MulticastLock? = null

    /** Gives the native file what its Rust code needs of Android. */
    private external fun start(context: Context)

    /** What the app is told as it starts: that it is on a television, which nothing else of Flutter says. */
    override fun getDartEntrypointArgs(): List<String> {
        val kind = resources.configuration.uiMode and Configuration.UI_MODE_TYPE_MASK
        return if (kind == Configuration.UI_MODE_TYPE_TELEVISION) listOf("--television") else emptyList()
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        System.loadLibrary("bohio_app_native")
        // Android gives an app no home folder. Settings, known machines and vaults are looked for there.
        Os.setenv("HOME", filesDir.path, true)
        start(applicationContext)
        super.onCreate(savedInstanceState)
        hears = (applicationContext.getSystemService(Context.WIFI_SERVICE) as? WifiManager)
            ?.createMulticastLock("bohio")
            ?.apply { setReferenceCounted(false) }
    }

    // Only while it is on the screen: it costs battery.
    override fun onStart() {
        super.onStart()
        hears?.acquire()
    }

    override fun onStop() {
        hears?.release()
        super.onStop()
    }
}
