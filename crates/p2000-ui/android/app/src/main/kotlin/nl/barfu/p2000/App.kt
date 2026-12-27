package nl.barfu.p2000

import android.app.Application
import android.app.NotificationChannel
import android.app.NotificationManager
import android.os.Build
import com.google.firebase.messaging.FirebaseMessaging

/** Maakt het notificatiekanaal en registreert het FCM-token bij de server. */
class App : Application() {
    override fun onCreate() {
        super.onCreate()
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            val kanaal = NotificationChannel("p2000", "P2000-meldingen", NotificationManager.IMPORTANCE_HIGH)
            kanaal.description = "Meldingen in de buurt"
            getSystemService(NotificationManager::class.java).createNotificationChannel(kanaal)
        }
        FirebaseMessaging.getInstance().token.addOnCompleteListener { t ->
            if (t.isSuccessful) {
                Registratie.stuur(this, t.result)
            } else {
                android.util.Log.w("p2000", "FCM-token ophalen mislukt", t.exception)
            }
        }
    }
}
