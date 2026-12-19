package nl.barfu.p2000

import android.app.Notification
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Intent
import android.os.Build
import android.util.Log
import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage

/** Ontvangt FCM: vernieuwt het token en toont de melding. Op de achtergrond toont het systeem de
 *  notification-payload zelf; in de voorgrond doen we het hier. Een tik opent de bijbehorende melding. */
class FcmService : FirebaseMessagingService() {
    override fun onNewToken(token: String) {
        Registratie.stuur(this, token)
    }

    override fun onMessageReceived(message: RemoteMessage) {
        val n = message.notification
        val titel = n?.title ?: message.data["title"] ?: "P2000"
        val tekst = n?.body ?: message.data["body"] ?: ""
        val id = message.data["id"] ?: ""
        Log.i("p2000", "FCM ontvangen: $titel")
        toon(titel, tekst, id)
    }

    private fun toon(titel: String, tekst: String, id: String) {
        val b = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
            Notification.Builder(this, "p2000")
        } else {
            @Suppress("DEPRECATION")
            Notification.Builder(this)
        }
        // Tik opent de app via de trampoline (MainActivity), die de melding-id doorgeeft aan de UI.
        val intent = Intent(this, MainActivity::class.java).apply {
            addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TOP)
            if (id.isNotEmpty()) putExtra("id", id)
        }
        val pi = PendingIntent.getActivity(
            this,
            if (id.isNotEmpty()) id.hashCode() else 0,
            intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
        val melding = b
            .setContentTitle(titel)
            .setContentText(tekst)
            .setStyle(Notification.BigTextStyle().bigText(tekst))
            .setSmallIcon(android.R.drawable.ic_dialog_info)
            .setAutoCancel(true)
            .setContentIntent(pi)
            .build()
        getSystemService(NotificationManager::class.java).notify(tekst.hashCode(), melding)
    }
}
