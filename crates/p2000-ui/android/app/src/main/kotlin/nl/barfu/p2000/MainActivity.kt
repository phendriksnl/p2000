package nl.barfu.p2000

import android.app.Activity
import android.content.Intent
import android.os.Bundle
import java.io.File

/**
 * Onzichtbare start-activity (de launcher). Bij een getikte pushmelding staat de melding-id als extra "id"
 * in de intent (door het systeem uit de FCM-data, of door onze eigen notificatie). Die geven we via
 * `open_melding.txt` door aan de egui-NativeActivity, die hem oppakt en de melding opent. Een gewone start
 * (app-icoon) heeft geen id en start gewoon de UI.
 */
class MainActivity : Activity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val id = intent?.getStringExtra("id")
        if (!id.isNullOrEmpty()) {
            runCatching { File(filesDir, "open_melding.txt").writeText(id) }
        }
        startActivity(
            Intent(this, android.app.NativeActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP)
        )
        finish()
    }
}
