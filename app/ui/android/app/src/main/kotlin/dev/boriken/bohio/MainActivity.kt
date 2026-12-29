package dev.boriken.bohio

import android.content.Context
import android.os.Bundle
import android.system.Os
import io.flutter.embedding.android.FlutterActivity

class MainActivity : FlutterActivity() {
    /** Gives the native file what its Rust code needs of Android. */
    private external fun start(context: Context)

    override fun onCreate(savedInstanceState: Bundle?) {
        System.loadLibrary("bohio_app_native")
        // Android gives an app no home folder. Settings, known machines and vaults are looked for there.
        Os.setenv("HOME", filesDir.path, true)
        start(applicationContext)
        super.onCreate(savedInstanceState)
    }
}
