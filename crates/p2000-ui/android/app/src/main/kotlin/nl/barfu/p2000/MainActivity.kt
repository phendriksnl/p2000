package nl.barfu.p2000

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import java.io.File

/**
 * Onzichtbare start-activity (de launcher). Bij een getikte pushmelding staat de melding-id als extra "id"
 * in de intent (door het systeem uit de FCM-data, of door onze eigen notificatie). Die geven we via
 * `open_melding.txt` door aan de egui-NativeActivity, die hem oppakt en de melding opent. Op Android 13+
 * vragen we éénmalig het meldingsrecht (POST_NOTIFICATIONS) aan voordat de UI start.
 */
class MainActivity : Activity() {
    private var gestart = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val id = intent?.getStringExtra("id")
        if (!id.isNullOrEmpty()) {
            runCatching { File(filesDir, "open_melding.txt").writeText(id) }
        }
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
            checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            val prefs = getSharedPreferences("p2000_prefs", MODE_PRIVATE)
            if (!prefs.getBoolean("notif_gevraagd", false)) {
                prefs.edit().putBoolean("notif_gevraagd", true).apply()
                requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1001)
                return
            }
        }
        startUi()
    }

    override fun onRequestPermissionsResult(
        requestCode: Int,
        permissions: Array<out String>,
        grantResults: IntArray,
    ) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        startUi()
    }

    private fun startUi() {
        if (gestart) return
        gestart = true
        startActivity(
            Intent(this, android.app.NativeActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP)
        )
        finish()
    }
}
